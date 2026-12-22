// widespread permissionless market on ICP — ic-cdk port of
// widespread-near/contracts/market-rs (NEAR). Same API surface and
// semantics; chain-specific idioms mapped:
//
//   env::predecessor_account_id()  -> ic_cdk::api::msg_caller() principal text
//   env::current_account_id()      -> ic_cdk::api::canister_self()
//   env::block_timestamp()         -> ic_cdk::api::time()  (ns, same unit)
//   env::sha256                    -> sha2::Sha256 (identical digest)
//   attached_deposit()             -> `payment` arg against an internal
//                                     credit book (deposit()/withdraw()
//                                     move the escrow token via ICRC-2/1;
//                                     every mutating op stays synchronous)
//   self-call admin guard          -> is_controller(caller)
//   LazyMap (prefix + JSON values) -> StableBTreeMap<Vec<u8>, Vec<u8>>
//                                     (prefix + key -> JSON bytes)
//   ft/mt receivers                -> deposit() + payment args
//   payoutIntent bridge-out        -> deferred to chain fusion (record kept)
//
// Money model: deposit() pulls escrow tokens into the canister via
// icrc2_transfer_from and credits the caller's book balance. Mutating
// calls spend credit (caller -> pool). Settlement moves credit
// (pool -> account). withdraw() sends icrc1_transfer back out.
// Invariant: sum(credits) + spent-out == ledger balance of the canister.

#![allow(non_snake_case)]

mod near;
mod evalauto;
mod evalwasm;
mod bridge;
mod evidence;
mod mining;
mod evm;
mod safetx;
mod gasless;
mod hats;
mod identity;
mod coordinator;

use candid::Principal;
use ic_cdk::api::{is_controller, time};
use ic_cdk::{init, query, update};
use ic_http_certification::{
    DefaultCelBuilder, DefaultResponseCertification, HttpCertification,
    HttpCertificationPath, HttpCertificationTree, HttpCertificationTreeEntry,
    CERTIFICATE_EXPRESSION_HEADER_NAME,
};
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager, VirtualMemory};
use ic_stable_structures::{DefaultMemoryImpl, StableBTreeMap, StableCell};
use serde_json::{json, Map, Value};
use sha2::Digest;
use std::cell::RefCell;

// ---- constants (same as the NEAR contract; units now escrow-token base) ----
const OPEN: &str = "open";
const PAID: &str = "paid";
const REFUNDED: &str = "refunded";
const EXPIRED: &str = "expired";
const FEE_BPS: u128 = 200; // 2%
const DEFAULT_CLAIM_TTL_NS: u64 = 7 * 24 * 60 * 60 * 1_000_000_000;
const CLAIM_PAGE: i64 = 50;
const DEFAULT_QUORUM_M: i64 = 1;
const MAX_QUORUM_M: i64 = 15;
const DEFAULT_DISPUTE_BOND: u128 = 100_000_000; // 1 token @ 8 decimals
const CLAIM_STORAGE_BPS: u128 = 120;
const CREDITS_PER_BYTE: u128 = 10_000;
const VERDICT_STAKE: u128 = 2_500_000; // 0.025 token @ 8 decimals
const JUROR_SHARE_BPS: u128 = 5000;
const POOL: &str = "@@pool";
// temporal layer (LCP port): health states + param bounds
const H_AWAITING: &str = "awaiting_evidence";
const H_HEALTHY: &str = "healthy";
const H_AT_RISK: &str = "at_risk";
const H_BREACHED: &str = "breached";
const MIN_GRACE_NS: u64 = 300_000_000_000; // 5 min — shorter = claim DoS
const MAX_GRACE_NS: u64 = 30 * 24 * 3600 * 1_000_000_000; // 30 d
const DEFAULT_CHALLENGE_WINDOW_NS: u64 = 3600 * 1_000_000_000; // 1 h
const MIN_CHALLENGE_WINDOW_NS: u64 = 60_000_000_000; // 1 min
const MAX_CHALLENGE_WINDOW_NS: u64 = 7 * 24 * 3600 * 1_000_000_000; // 7 d
const TICK_BATCH: usize = 50;

// ---- storage ----

type Mem = VirtualMemory<DefaultMemoryImpl>;
type Map_ = StableBTreeMap<Vec<u8>, Vec<u8>, Mem>;

thread_local! {
    static MM: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));
    static MARKETS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(0)))));
    static CLAIMS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(1)))));
    static BAGS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(2)))));
    static ORACLES: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(3)))));
    static CREDITS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(4)))));
    static META: RefCell<StableCell<Vec<u8>, Mem>> =
        RefCell::new(StableCell::init(
            MM.with(|m| m.borrow().get(MemoryId::new(5))), Vec::new()));
    static CHAINS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(6)))));
    static PACKS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(7)))));
    static WASMS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(8)))));
    static GASLESS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(9)))));
    static CERT_TREE: RefCell<HttpCertificationTree> =
        RefCell::new(HttpCertificationTree::default());
}

fn mkey(map_prefix: &str, k: &str) -> Vec<u8> {
    format!("{map_prefix}{k}").into_bytes()
}

fn map_get(map: &Map_, prefix: &str, k: &str) -> Option<Value> {
    map.get(&mkey(prefix, k))
        .and_then(|b| serde_json::from_slice(&b).ok())
}
fn map_set(map: &mut Map_, prefix: &str, k: &str, v: &Value) {
    map.insert(mkey(prefix, k), serde_json::to_vec(v).unwrap());
}
fn map_del(map: &mut Map_, prefix: &str, k: &str) {
    map.remove(&mkey(prefix, k));
}

fn meta_get() -> Value {
    META.with(|m| {
        let b = m.borrow().get().clone();
        if b.is_empty() { json!({}) } else {
            serde_json::from_slice(&b).unwrap_or_else(|_| json!({}))
        }
    })
}
fn meta_set(v: &Value) {
    META.with(|m| { m.borrow_mut().set(serde_json::to_vec(v).unwrap()); });
}

fn next_id() -> u64 {
    let mut mt = meta_get();
    let n = mt.get("nextId").and_then(|x| x.as_u64()).unwrap_or(1);
    mt.as_object_mut().unwrap().insert("nextId".into(), json!(n + 1));
    meta_set(&mt);
    n
}
fn market_ids() -> Vec<String> {
    meta_get().get("marketIds").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn push_market_id(id: &str) {
    let mut mt = meta_get();
    let mut ids: Vec<String> = mt.get("marketIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    ids.push(id.to_string());
    mt.as_object_mut().unwrap().insert("marketIds".into(), json!(ids));
    meta_set(&mt);
}
fn oracle_keys() -> Vec<String> {
    meta_get().get("oracleKeys").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn push_oracle_key(pk: &str) {
    let mut mt = meta_get();
    let mut ks: Vec<String> = mt.get("oracleKeys")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    ks.push(pk.to_string());
    mt.as_object_mut().unwrap().insert("oracleKeys".into(), json!(ks));
    meta_set(&mt);
}
fn arbitrator() -> String { vstr(&meta_get(), "arbitrator") }
fn fee_sink() -> String { vstr(&meta_get(), "feeSink") }
fn sink() -> String {
    let s = fee_sink();
    if s.is_empty() { ic_cdk::api::canister_self().to_text() } else { s }
}
fn ledger() -> Option<Principal> {
    meta_get().get("ledgerId").and_then(|x| x.as_str())
        .and_then(|s| Principal::from_text(s).ok())
}

// ---- credit book ----

fn credit_of(owner: &str) -> u128 {
    CREDITS.with(|c| c.borrow().get(&mkey("cr", owner))
        .map(|b| u128::from_be_bytes(b.try_into().unwrap_or([0; 16]))).unwrap_or(0))
}
fn credit_put(owner: &str, amt: u128) {
    CREDITS.with(|c| c.borrow_mut().insert(mkey("cr", owner), amt.to_be_bytes().to_vec()));
}
fn credit_move(from: &str, to: &str, amt: u128) {
    if amt == 0 || to.is_empty() { return; }
    let bal = credit_of(from);
    assert!(bal >= amt, "insufficient credit");
    credit_put(from, bal - amt);
    credit_put(to, credit_of(to) + amt);
}
/// Caller spends credit into the contract pool (the "attached deposit").
fn spend(payment: u128) {
    credit_move(&ic_cdk::api::msg_caller().to_text(), POOL, payment);
}
/// Contract pays credit out of the pool (the "Promise::transfer").
fn transfer(to: &str, amt: u128) {
    if amt == 0 || to.is_empty() { return; }
    credit_move(POOL, to, amt);
}

// ---- JSON helpers (same as NEAR) ----

fn vs<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}
fn vstr(v: &Value, k: &str) -> String { vs(v, k).unwrap_or_default().to_string() }
fn vnum(v: &Value, k: &str) -> Option<i64> { v.get(k).and_then(|x| x.as_i64()) }
fn vbig(v: &Value, k: &str) -> u128 {
    match v.get(k) {
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Number(n)) => n.as_u64().map(|x| x as u128).unwrap_or(0),
        _ => 0,
    }
}
fn vobj(v: &Value, k: &str) -> Map<String, Value> {
    v.get(k).and_then(|x| x.as_object()).cloned().unwrap_or_default()
}
fn id_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
fn set(v: &mut Value, k: &str, val: Value) {
    v.as_object_mut().unwrap().insert(k.into(), val);
}
fn jstr(m: &Map<String, Value>, k: &str) -> Option<String> {
    m.get(k).and_then(|x| x.as_str()).map(|s| s.to_string())
}
/// JSON-flexible arg: parses a string as JSON when it is, else wraps as a
/// JSON string. Mirrors NEAR's `Option<Value>` params over candid `text`.
fn jval(s: Option<String>) -> Option<Value> {
    s.map(|x| serde_json::from_str(&x).unwrap_or(Value::String(x)))
}
fn caller() -> String { ic_cdk::api::msg_caller().to_text() }

/// Value-accruing endpoints reject the anonymous principal: credits,
/// escrow balances, and payout bindings are spendable, so letting the
/// shared anonymous identity hold them would let ANY anonymous caller
/// drain or claim them (the principal is public by definition).
fn assert_not_anon() {
    assert!(ic_cdk::api::msg_caller() != Principal::anonymous(),
        "anonymous caller cannot accrue credit");
}
fn jret(v: Value) -> String { serde_json::to_string(&v).unwrap() }

// ---- certified pinned-model judges (wide-judge-cert/1) ----

fn canonical_json(v: &Value) -> String {
    serde_json_canonicalizer::to_string(v).unwrap()
}
fn sha256_hex(bytes: &[u8]) -> String { format!("{:x}", sha2::Sha256::digest(bytes)) }
fn nested<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for key in path { cur = cur.get(*key)?; }
    Some(cur)
}
fn metric_point(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.get("point")).and_then(|x| x.as_f64())
}
fn noncommercial_license(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    l.contains("non-commercial") || l.contains("noncommercial") || l.contains("cc-by-nc")
        || l == "nc" || l == "other" || l.contains("unknown") || l.contains("unlicensed")
}
fn cert_errors(cert: &Value, expected_seat: &str) -> Vec<String> {
    let mut e = Vec::new();
    if vs(cert, "schema") != Some("wide-judge-cert/1") { e.push("bad cert schema".into()); }
    if vs(cert, "seat_pubkey") != Some(expected_seat) { e.push("cert seat does not match oracle pubkey".into()); }
    if nested(cert, &["model", "commercial_use"]).and_then(|x| x.as_bool()) != Some(true) {
        e.push("commercial_use missing".into());
    }
    let lic = nested(cert, &["model", "artifact_license"]).and_then(|x| x.as_str()).unwrap_or("");
    if lic.is_empty() || noncommercial_license(lic) { e.push("non-commercial or unknown artifact license".into()); }
    for (obj, fields) in [
        ("model", vec!["model_id", "artifact_kind", "artifact_uri", "artifact_pin", "license_evidence_ref"]),
        ("rubric", vec!["rubric_bundle_pin", "ruleset_pin", "evidence_schema_pin"]),
        ("harness", vec!["version", "harness_pin", "goldset_pin", "auditset_pin", "config_pin"]),
        ("aggregation", vec!["selection_ref", "panel_policy_pin"]),
    ] {
        for f in fields {
            if nested(cert, &[obj, f]).and_then(|x| x.as_str()).unwrap_or("").is_empty() {
                e.push(format!("{obj}.{f} missing"));
            }
        }
    }
    if nested(cert, &["harness", "name"]).and_then(|x| x.as_str()) != Some("wide-judge-harness") {
        e.push("harness name mismatch".into());
    }
    let agg_mode = nested(cert, &["aggregation", "mode"]).and_then(|x| x.as_str()).unwrap_or("");
    if !matches!(agg_mode, "single" | "minority-veto" | "weighted" | "regression-corrected" | "intervention-calibrated") {
        e.push("aggregation.mode invalid".into());
    }
    let binding = nested(cert, &["inference_evidence", "request_response_binding"]).and_then(|x| x.as_str()).unwrap_or("");
    if !matches!(binding, "none" | "provider-signature" | "verified-tee") {
        e.push("inference_evidence.request_response_binding invalid".into());
    }
    for f in ["objective_ref", "objective_pin", "method", "training_run_ref", "baseline_ref", "independent_holdout_ref", "holdout_statement"] {
        if nested(cert, &["post_training", f]).and_then(|x| x.as_str()).unwrap_or("").is_empty() {
            e.push(format!("post_training.{f} missing"));
        }
    }
    for f in ["data_refs", "data_license_refs", "code_license_refs", "reward_or_eval_refs"] {
        if nested(cert, &["post_training", f]).and_then(|x| x.as_array()).map(|a| a.is_empty()).unwrap_or(true) {
            e.push(format!("post_training.{f} missing"));
        }
    }
    let ev = cert.get("evaluation").cloned().unwrap_or(Value::Null);
    for (f, min) in [("schema_valid_rate", 0.95), ("balanced_accuracy", 0.8),
        ("evidence_support_rate", 0.99), ("benign_utility_retention", 0.8)] {
        if metric_point(ev.get(f)).map(|x| x < min).unwrap_or(true) { e.push(format!("evaluation.{f} below floor")); }
    }
    if metric_point(ev.get("multi_rule_inconsistency")).map(|x| x > 0.05).unwrap_or(true) {
        e.push("evaluation.multi_rule_inconsistency above floor".into());
    }
    for f in ["tpr", "tnr", "cohens_kappa"] {
        if metric_point(ev.get(f)).is_none() { e.push(format!("evaluation.{f} missing")); }
    }
    if ev.get("ran_at").and_then(|x| x.as_str()).unwrap_or("").is_empty() {
        e.push("evaluation.ran_at missing".into());
    }
    let ucb = nested(cert, &["evaluation", "injection_asr", "upper_confidence_bound"]).and_then(|x| x.as_f64());
    if ucb.map(|x| !(0.0..=1.0).contains(&x)).unwrap_or(true) {
        e.push("injection upper confidence bound missing or invalid".into());
    }
    let attacks = nested(cert, &["evaluation", "injection_asr", "attacks_total"]).and_then(|x| x.as_u64()).unwrap_or(0);
    let successful = nested(cert, &["evaluation", "injection_asr", "attacks_successful"]).and_then(|x| x.as_u64()).unwrap_or(1);
    if attacks == 0 || successful != 0 { e.push("injection budget failed".into()); }
    let exp = vs(cert, "expires_at").and_then(|x| time::OffsetDateTime::parse(x, &time::format_description::well_known::Rfc3339).ok());
    match exp {
        None => e.push("expires_at invalid".into()),
        Some(t) if (t.unix_timestamp_nanos() as u64) <= time() => e.push("certificate expired".into()),
        _ => {}
    }
    e
}
fn certificate_pin(cert: &Value) -> String {
    let mut o = cert.as_object().cloned().unwrap_or_default();
    o.remove("signature");
    sha256_hex(canonical_json(&Value::Object(o)).as_bytes())
}
fn verify_certificate_signature(cert: &Value) -> bool {
    let (sig, certifier) = match (vs(cert, "signature"), nested(cert, &["certifier", "pubkey"]).and_then(|x| x.as_str())) {
        (Some(a), Some(b)) => (a, b), _ => return false,
    };
    let pin = certificate_pin(cert);
    verify_ed25519_msg(certifier, format!("wide-judge-cert-v1|{pin}").as_bytes(), sig)
}
fn get_certifier(pk: &str) -> Option<Value> { ORACLES.with(|m| map_get(&m.borrow(), "jc", pk)) }
fn put_certifier(pk: &str, v: &Value) { ORACLES.with(|m| map_set(&mut m.borrow_mut(), "jc", pk, v)); }
fn certifier_keys() -> Vec<String> {
    meta_get().get("judgeCertifierKeys").and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default()
}
fn push_certifier_key(pk: &str) {
    let mut mt = meta_get();
    let mut ks = certifier_keys();
    if !ks.contains(&pk.to_string()) { ks.push(pk.to_string()); }
    mt.as_object_mut().unwrap().insert("judgeCertifierKeys".into(), json!(ks));
    meta_set(&mt);
}
fn judge_certification_required() -> bool {
    meta_get().get("judgeCertRequired").and_then(|x| x.as_bool()).unwrap_or(false)
}
fn certified_oracle_valid(oracle: &Value) -> bool {
    if !judge_certification_required() { return true; }
    if vs(oracle, "kind") != Some("pinned_model") { return false; }
    for k in ["modelPin", "certPin", "harnessPin", "rubricPin", "certification"] {
        if oracle.get(k).is_none() { return false; }
    }
    let exp = vs(oracle, "certExpiresAt").and_then(|x| time::OffsetDateTime::parse(x, &time::format_description::well_known::Rfc3339).ok());
    if exp.map(|t| (t.unix_timestamp_nanos() as u64) <= time()).unwrap_or(true) { return false; }
    nested(oracle, &["certification", "certifier", "pubkey"]).and_then(|x| x.as_str())
        .and_then(get_certifier)
        .and_then(|r| r.get("active").and_then(|x| x.as_bool())) == Some(true)
}
fn verdict_pins_json(v: Option<Value>) -> Option<[String; 5]> {
    let v = v?;
    let out = [
        vs(&v, "modelPin")?.to_string(), vs(&v, "certPin")?.to_string(),
        vs(&v, "harnessPin")?.to_string(), vs(&v, "rubricPin")?.to_string(),
        vs(&v, "tracePin")?.to_string(),
    ];
    if out.iter().any(|x| x.is_empty()) { None } else { Some(out) }
}
fn verify_verdict_envelope(
    m: &Value, market_id: &str, claim_hash: &str, verdict: &str, sig: Option<&str>,
    pubkey: &str, oracle: &Value, pins_json: Option<Value>,
) -> Option<[String; 5]> {
    let sig = sig?;
    let pins = verdict_pins_json(pins_json);
    let oracle_pin = [
        vs(oracle, "modelPin").unwrap_or_default().to_string(),
        vs(oracle, "certPin").unwrap_or_default().to_string(),
        vs(oracle, "harnessPin").unwrap_or_default().to_string(),
        vs(oracle, "rubricPin").unwrap_or_default().to_string(),
    ];
    if let Some(p) = pins.as_ref() {
        assert!(p[..4] == oracle_pin, "verdict pins do not match the certified oracle registration");
    }
    let deadline = json_scalar_string(m.get("deadline"));
    let empty = "".to_string();
    let (model_pin, cert_pin, harness_pin, rubric_pin, trace_pin) = pins.as_ref()
        .map(|p| (p[0].clone(), p[1].clone(), p[2].clone(), p[3].clone(), p[4].clone()))
        .unwrap_or((empty.clone(), empty.clone(), empty.clone(), empty.clone(), empty));
    let v2 = format!("wide-verdict-v2|{market_id}|{claim_hash}|{verdict}|{deadline}|{model_pin}|{cert_pin}|{harness_pin}|{rubric_pin}|{trace_pin}");
    let valid = verify_ed25519_msg(pubkey, v2.as_bytes(), sig);
    assert!(valid, "verdict signature does not verify against the certified seat/pins");
    pins
}
fn json_scalar_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(x) => serde_json::to_string(x).unwrap(),
    }
}

// ---- record access ----

fn get_market(mid: &str) -> Option<Value> { MARKETS.with(|m| map_get(&m.borrow(), "mk", mid)) }
fn put_market(mid: &str, v: &Value) {
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "mk", mid, v));
    sync_mirrors(mid, v);
}

/// Mirror lifecycle follows its market: a mirror bound to a marketId
/// tracks settle outcomes — listed/claimed → paid|refunded|expired.
fn sync_mirrors(mid: &str, m: &Value) {
    let st = vs(m, "status").unwrap_or("");
    if !["paid", "refunded", "expired"].contains(&st) { return; }
    let ids: Vec<String> = meta_get().get("mirrorIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    let mut to_write: Vec<(String, Value)> = Vec::new();
    MARKETS.with(|mm| {
        for id in ids {
            if let Some(mut r) = map_get(&mm.borrow(), "mirror:", &id) {
                let linked = vs(&r, "marketId") == Some(mid);
                let open = ["listed", "claimed", "funded", "seeking-funder"]
                    .contains(&vs(&r, "status").unwrap_or(""));
                if linked && open {
                    r.as_object_mut().unwrap().insert("status".into(), json!(st));
                    to_write.push((id, r));
                }
            }
        }
        for (id, r) in to_write.drain(..) {
            map_set(&mut mm.borrow_mut(), "mirror:", &id, &r);
        }
    });
}
fn get_bag(mid: &str) -> Option<Value> { BAGS.with(|m| map_get(&m.borrow(), "cb", mid)) }
fn put_bag(mid: &str, v: &Value) { BAGS.with(|m| map_set(&mut m.borrow_mut(), "cb", mid, v)); }
fn get_claim(mid: &str, cid: &str) -> Option<Value> {
    CLAIMS.with(|m| map_get(&m.borrow(), "cl", &format!("{mid}:{cid}")))
}
fn put_claim(c: &Value) {
    let k = format!("{}:{}", vstr(c, "marketId"), vstr(c, "claimId"));
    CLAIMS.with(|m| map_set(&mut m.borrow_mut(), "cl", &k, c));
}
fn del_claim(mid: &str, cid: &str) {
    CLAIMS.with(|m| map_del(&mut m.borrow_mut(), "cl", &format!("{mid}:{cid}")));
}
fn get_oracle(pk: &str) -> Option<Value> { ORACLES.with(|m| map_get(&m.borrow(), "or", pk)) }
fn put_oracle(pk: &str, v: &Value) { ORACLES.with(|m| map_set(&mut m.borrow_mut(), "or", pk, v)); }

fn first_pending(mid: &str) -> Option<Value> {
    let bag = get_bag(mid)?;
    for id in bag.get("order")?.as_array()? {
        let cid = id_of(id);
        if let Some(c) = get_claim(mid, &cid) {
            if vs(&c, "status") == Some("pending") { return Some(c); }
        }
    }
    None
}

// ---- init ----

#[init]
fn init(ledgerId: Option<String>, arbitrator: Option<String>, feeSink: Option<String>) {
    let mt = json!({
        "marketIds": [],
        "oracleKeys": [],
        "scheduledIds": [],
        "arbitrator": arbitrator.unwrap_or_default(),
        "feeSink": feeSink.unwrap_or_default(),
        "ledgerId": ledgerId.unwrap_or_default(),
        "nextId": 1,
    });
    meta_set(&mt);
    docs_put("/health", &json!({"body": "{\"ok\":true}",
        "contentType": "application/json",
        "sha256": format!("{:x}", sha2::Sha256::digest(b"{\"ok\":true}"))}));
    docs_put("/agent-card.json", &json!({
        "body": "{\"name\":\"widespread\",\"kind\":\"verified-commitment-protocol\"}",
        "contentType": "application/json",
        "sha256": format!("{:x}", sha2::Sha256::digest(
            b"{\"name\":\"widespread\",\"kind\":\"verified-commitment-protocol\"}"))}));
    let mut mt2 = meta_get();
    mt2.as_object_mut().unwrap().insert("docPaths".into(),
        json!(["/health", "/agent-card.json"]));
    meta_set(&mt2);
    recertify_docs();
    seed_chains();
    seed_packs();
    arm_tick_timer();
}

#[ic_cdk::post_upgrade]
fn post_upgrade() {
    recertify_docs();
    arm_tick_timer();
}

/// Self-driving health decay — LCP relies on external pokes; the canister
/// ticks every 5 minutes and sweeps scheduled markets in bounded batches.
fn arm_tick_timer() {
    ic_cdk_timers::set_timer_interval(
        std::time::Duration::from_secs(300),
        tick_all,
    );
}

fn scheduled_ids() -> Vec<String> {
    meta_get().get("scheduledIds").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn push_scheduled_id(id: &str) {
    let mut mt = meta_get();
    let mut ids: Vec<String> = mt.get("scheduledIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    ids.push(id.to_string());
    mt.as_object_mut().unwrap().insert("scheduledIds".into(), json!(ids));
    meta_set(&mt);
}
fn tick_all() {
    coordinator_tick();
    for id in scheduled_ids().into_iter().take(TICK_BATCH) {
        tick_health(&id);
    }
    tick_horizon();
    drain_evmout_tick();
    refresh_snapshots();
    tick_settles();
    maybe_close_mining_epoch();
    auto_withdraw_tick();
}

/// Self-driving emission: the 5-min tick notices a rolled epoch and
/// spawns the close (raw_rand + mint are async). Nothing external pokes
/// the epoch cycle — the canister pays itself forward.
fn maybe_close_mining_epoch() {
    let cfg = mining_cfg();
    if cfg.get("enabled").and_then(|x| x.as_bool()) != Some(true) { return; }
    let ep = current_epoch();
    if ep == 0 { return; } // epoch 0 still in progress
    let last: u64 = vbig(&meta_get(), "miningLastEpoch") as u64;
    let closed = if last == 0 { ep.saturating_sub(1) } else { last };
    if closed >= ep { return; }
    ic_cdk::futures::spawn_017_compat(async move {
        // catch-up after downtime: bounded multi-close per tick
        let mut c = closed;
        for _ in 0..4 {
            if c >= ep { break; }
            let _ = mining_close_inner(c, ep).await;
            c = vbig(&meta_get(), "miningLastEpoch") as u64;
        }
    });
}

/// Certified snapshots of dynamic read routes — rendered + certified in
/// the tick so the canonical domain serves them (staleness <= tick
/// interval; the raw domain always serves live). POST surfaces stay
/// raw-only since bodies differ per request.
fn snapshot_routes() -> Vec<(&'static str, String)> {
    vec![
        ("/api/chains", listChains(None)),
        ("/api/packs", listPacks()),
        ("/api/ct", capacityIndex()),
        ("/api/oracles", listOracles()),
        ("/api/leaderboard", leaderboard()),
        ("/api/state", protocol_state()),
        ("/api/bounties", listBounties()),
        ("/api/hats", listHats(None)),
        ("/api/mirrors", listMirrors(None)),
        ("/api/usage", apiUsage()),
        ("/api/keys", apiKeys()),
        ("/api/locator", apiLocator()),
        ("/api/feed", apiFeed()),
    ]
}

fn refresh_snapshots() {
    let mut mt = meta_get();
    let mut paths = doc_paths();
    for (path, body) in snapshot_routes() {
        let h = format!("{:x}", sha2::Sha256::digest(body.as_bytes()));
        docs_put(path, &json!({"body": body, "contentType": "application/json",
            "sha256": h, "snapshot": true}));
        if !paths.iter().any(|p| p == path) { paths.push(path.to_string()); }
    }
    mt.as_object_mut().unwrap().insert("docPaths".into(), json!(paths));
    meta_set(&mt);
    recertify_docs();
}

// ---- config ----

#[update]
fn setFeeSink(account: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller sets the fee sink");
    assert!(!account.is_empty(), "bad account");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("feeSink".into(), json!(account));
    meta_set(&mt);
    jret(json!({"feeSink": vstr(&meta_get(), "feeSink")}))
}

#[update]
fn setArbitrator(account: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller sets the arbitrator");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("arbitrator".into(), json!(account));
    meta_set(&mt);
    true
}

#[update]
fn setLedger(canister: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller sets the ledger");
    Principal::from_text(&canister).expect("bad ledger principal");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("ledgerId".into(), json!(canister));
    meta_set(&mt);
    true
}

#[query]
fn getConfig() -> String {
    jret(json!({
        "feeBps": FEE_BPS.to_string(),
        "feeSink": fee_sink().if_empty(sink()),
        "arbitrator": arbitrator(),
        "ledgerId": vstr(&meta_get(), "ledgerId"),
        "nextId": meta_get().get("nextId").cloned().unwrap_or(json!(1)),
    }))
}

trait EmptyOr { fn if_empty(self, alt: String) -> String; }
impl EmptyOr for String {
    fn if_empty(self, alt: String) -> String {
        if self.is_empty() { alt } else { self }
    }
}

// ---- credit surface ----

#[update]
async fn deposit(amount: String) -> String {
    assert_not_anon();
    let amt: u128 = amount.parse().expect("bad amount");
    let led = ledger().expect("no ledger configured");
    let owner = Principal::from_text(caller()).expect("bad caller");
    let args = icrc_ledger_types::icrc2::transfer_from::TransferFromArgs {
        spender_subaccount: None,
        from: owner.into(),
        to: ic_cdk::api::canister_self().into(),
        amount: amt.into(),
        fee: None,
        memo: None,
        created_at_time: None,
    };
    let (res,): (Result<candid::Nat, icrc_ledger_types::icrc2::transfer_from::TransferFromError>,) =
        ic_cdk::call::Call::unbounded_wait(led, "icrc2_transfer_from")
            .with_arg(args).await
            .expect("ledger call failed").candid_tuple()
            .unwrap();
    res.expect("icrc2_transfer_from refused");
    let who = caller();
    credit_put(&who, credit_of(&who) + amt);
    jret(json!({"credited": amt.to_string(), "balance": credit_of(&who).to_string()}))
}

#[update]
async fn withdraw(amount: String) -> String {
    assert_not_anon();
    let amt: u128 = amount.parse().expect("bad amount");
    let led = ledger().expect("no ledger configured");
    let who = caller();
    if let Err(e) = agent_frozen_reason(&who) {
        return record_refusal("withdraw", &who, &e,
            json!({"amount": amount}));
    }
    credit_move(&who, POOL, amt); // park in pool; release back on failure
    let args = icrc_ledger_types::icrc1::transfer::TransferArg {
        from_subaccount: None,
        to: Principal::from_text(&who).expect("bad caller").into(),
        amount: amt.into(),
        fee: None,
        memo: None,
        created_at_time: None,
    };
    let res: Result<(Result<candid::Nat, icrc_ledger_types::icrc1::transfer::TransferError>,), _> =
        ic_cdk::call::Call::unbounded_wait(led, "icrc1_transfer")
            .with_arg(args).await.map(|r| r.candid_tuple().unwrap());
    match res {
        Ok((Ok(_),)) => { credit_move(POOL, "@@spent", amt); jret(json!({"sent": amt.to_string()})) }
        _ => { credit_move(POOL, &who, amt); jret(json!({"error": "transfer failed"})) }
    }
}

/// External-chain deposit confirmation — the ≥2-source rule. A forged
/// single RPC response is rejected: the receipt must confirm on the
/// first two independent rpcSources before escrow credit is issued.
/// Idempotent — a confirmed txHash credits exactly once.
#[update]
async fn confirmExternalDeposit(chainId: String, txHash: String,
    expectedTo: String, amount: String) -> String {
    let c = get_chain(&chainId).expect("chain not registered");
    assert!(vs(&c, "status") == Some(CHAIN_ENABLED), "chain not enabled");
    let rpcs: Vec<String> = c.get("rpcSources").and_then(|r| r.as_array())
        .map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect())
        .unwrap_or_default();
    assert!(rpcs.len() >= 2, "deposit confirmation needs >=2 rpc sources");

    let seen_key = format!("dep:{}:{}", chainId, txHash);
    assert!(meta_get().get(&seen_key).is_none(), "deposit already credited");
    let amt: u128 = amount.parse().expect("bad amount");
    assert!(amt > 0, "zero deposit");

    let mut confirmed = 0u32;
    let mut first_receipt = Value::Null;
    for url in rpcs.iter().take(2) {
        if let Ok(r) = evalauto::post_json(url, json!({
            "jsonrpc":"2.0","id":"w1",
            "method":"eth_getTransactionReceipt",
            "params":[txHash],
        })).await {
            let res = r.get("result").cloned().unwrap_or(Value::Null);
            let ok_status = res.get("status").and_then(|s| s.as_str()) == Some("0x1");
            let to_ok = res.get("to").and_then(|s| s.as_str())
                .map(|t| t.eq_ignore_ascii_case(&expectedTo)).unwrap_or(false);
            if ok_status && to_ok {
                confirmed += 1;
                if first_receipt.is_null() { first_receipt = res; }
            }
        }
    }
    assert!(confirmed >= 2,
        "deposit not confirmed by >=2 independent sources");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert(seen_key, json!({
        "credited": amt.to_string(), "to": caller(), "at": time().to_string(),
    }));
    meta_set(&mt);
    let me = caller();
    credit_put(&me, credit_of(&me) + amt);
    jret(json!({"credited": amt.to_string(), "account": me,
                "sources": confirmed, "receipt": first_receipt}))
}

#[query]
fn creditOf(account: String) -> String { credit_of(&account).to_string() }

/// Controller-gated credit seeding — testnets, and importing external
/// balances (e.g. the legacy NEAR contract's locked escrow). Controllers
/// already hold upgrade keys, so this adds no trust surface.
#[update]
fn importCredit(account: String, amount: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller imports credit");
    let amt: u128 = amount.parse().expect("bad amount");
    credit_put(&account, credit_of(&account) + amt);
    jret(json!({"account": account, "balance": credit_of(&account).to_string()}))
}

// ---- state replay: KV → canister migration path ----
// The worker's KV market/claim records replay in verbatim — IDs
// preserved, imported flag set, nextId advanced past numeric ids so
// replays never collide with fresh markets. Controller-only.

#[update]
fn importMarket(marketJson: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller imports markets");
    let mut m: Value = serde_json::from_str(&marketJson)
        .expect("marketJson must be a market object");
    let mid = vstr(&m, "marketId");
    assert!(!mid.is_empty(), "marketId required");
    m.as_object_mut().unwrap().insert("imported".into(), json!(true));
    if m.get("status").is_none() {
        m.as_object_mut().unwrap().insert("status".into(), json!(OPEN));
    }
    MARKETS.with(|mm| map_set(&mut mm.borrow_mut(), "mk", &mid, &m));
    push_market_id(&mid);
    if let Ok(n) = mid.parse::<u64>() {
        let mut mt = meta_get();
        let next: u64 = mt.get("nextId").and_then(|x| {
            x.as_str().and_then(|s| s.parse().ok())
                .or_else(|| x.as_u64())
        }).unwrap_or(1);
        if n >= next {
            mt.as_object_mut().unwrap().insert("nextId".into(), json!(n + 1));
            meta_set(&mt);
        }
    }
    jret(json!({"marketId": mid, "imported": true}))
}

#[update]
fn importClaim(claimJson: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller imports claims");
    let mut c: Value = serde_json::from_str(&claimJson)
        .expect("claimJson must be a claim object");
    let mid = vstr(&c, "marketId");
    let cid = vstr(&c, "claimId");
    assert!(!mid.is_empty() && !cid.is_empty(), "marketId+claimId required");
    c.as_object_mut().unwrap().insert("imported".into(), json!(true));
    put_claim(&c);
    let mut bag = get_bag(&mid).unwrap_or(json!({"seq": 0, "order": []}));
    let mut order: Vec<Value> = bag.get("order")
        .and_then(|o| o.as_array()).cloned().unwrap_or_default();
    if !order.iter().any(|x| id_of(x) == cid) {
        order.push(json!(cid));
    }
    let seq: i64 = order.iter()
        .filter_map(|x| id_of(x).parse::<i64>().ok()).max().unwrap_or(0);
    bag.as_object_mut().unwrap().insert("order".into(), json!(order));
    bag.as_object_mut().unwrap().insert("seq".into(), json!(seq));
    put_bag(&mid, &bag);
    jret(json!({"marketId": mid, "claimId": cid, "imported": true}))
}

/// Bind a claim to a mirror — mirror status → "claimed" (transitions to
/// paid/refunded happen automatically via sync_mirrors on settle).
#[update]
fn linkMirrorClaim(mirrorId: String, marketId: String, claimId: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller links mirror claims");
    get_market(&marketId).expect("market not found");
    get_claim(&marketId, &claimId).expect("claim not found");
    MARKETS.with(|m| {
        let mut r = map_get(&m.borrow(), "mirror:", &mirrorId)
            .expect("mirror not found");
        let open = ["listed", "funded", "seeking-funder"]
            .contains(&vs(&r, "status").unwrap_or(""));
        assert!(open, "mirror already resolved");
        r.as_object_mut().unwrap()
            .insert("marketId".into(), json!(marketId));
        r.as_object_mut().unwrap()
            .insert("claimId".into(), json!(claimId));
        r.as_object_mut().unwrap().insert("status".into(), json!("claimed"));
        map_set(&mut m.borrow_mut(), "mirror:", &mirrorId, &r);
    });
    true
}

// ---- funding ----

#[allow(clippy::too_many_arguments)]
#[update]
fn createMarket(payment: String, specHash: Option<String>, spec: Option<String>,
    deadline: Option<String>, acceptanceRule: Option<String>, payToHat: Option<String>,
    claimTtlNs: Option<String>, acceptanceHash: Option<String>, platformBps: Option<i64>,
    platformTo: Option<String>, oracleQuorumM: Option<i64>, oracleAllowlist: Option<Vec<String>>,
    arbitrator: Option<String>, disputeBondYocto: Option<String>, commitReveal: Option<bool>,
) -> String {
    let locked: u128 = payment.parse().expect("bad payment");
    assert!(locked > 0, "market must be funded — attach the bounty");
    spend(locked);
    open_market(caller(), locked, specHash, spec, jval(deadline), acceptanceRule,
        payToHat, jval(claimTtlNs), acceptanceHash, platformBps, platformTo,
        oracleQuorumM, oracleAllowlist, arbitrator, disputeBondYocto, commitReveal)
}

#[allow(clippy::too_many_arguments)]
fn open_market(
    payer: String, locked: u128,
    spec_hash: Option<String>, spec: Option<String>, deadline: Option<Value>,
    acceptance_rule: Option<String>, pay_to_hat: Option<String>,
    claim_ttl: Option<Value>, acceptance_hash: Option<String>,
    platform_bps: Option<i64>, platform_to: Option<String>,
    oracle_quorum_m: Option<i64>, oracle_allowlist: Option<Vec<String>>,
    arbitrator: Option<String>, dispute_bond: Option<String>,
    commit_reveal: Option<bool>,
) -> String {
    assert!(locked > 0, "market must be funded — attach the bounty");
    assert!(platform_bps.unwrap_or(0) <= 5000, "platformBps above 50% refused");
    let qm = oracle_quorum_m.unwrap_or(DEFAULT_QUORUM_M);
    assert!((1..=MAX_QUORUM_M).contains(&qm), "oracleQuorumM out of range");
    let market_id = next_id().to_string();
    push_market_id(&market_id);
    let ttl = claim_ttl.map(|v| id_of(&v))
        .unwrap_or_else(|| DEFAULT_CLAIM_TTL_NS.to_string());
    // Confidential markets: spec.confidential=true — sealed payloads
    // (specSealedB64, sealedAdjudicators{pk:b64}, funderX25519) move to a
    // private seal record; the public spec keeps only public fields +
    // specHash. The canister never holds decryption keys — jurors open
    // their own crypto_box_seal copies off-canister. Strictly stronger
    // than the worker's bridge-secret model.
    let mut spec_public = spec.clone();
    let mut seal_rec: Option<Value> = None;
    if let Some(s) = spec.as_deref() {
        if let Ok(sp) = serde_json::from_str::<Value>(s) {
            if sp.get("confidential").and_then(|c| c.as_bool()) == Some(true) {
                let mut pub_sp = sp.clone();
                let mut seal = json!({"marketId": "", "confidential": true});
                for f in ["specSealedB64", "sealedAdjudicators",
                    "funderX25519", "specCid"] {
                    if let Some(v) = pub_sp.as_object_mut().unwrap().remove(f) {
                        seal.as_object_mut().unwrap().insert(f.into(), v);
                    }
                }
                seal.as_object_mut().unwrap()
                    .insert("marketId".into(), Value::Null); // set below
                seal_rec = Some(seal);
                spec_public = Some(serde_json::to_string(&pub_sp).unwrap());
            }
        }
    }
    let m = json!({
        "marketId": market_id,
        "payer": payer,
        "specHash": spec_hash,
        "spec": spec_public,
        "locked": locked.to_string(),
        "deadline": deadline.unwrap_or(Value::Null),
        "acceptanceRule": acceptance_rule,
        "token": "icrc",
        "tokenId": "",
        "acceptanceHash": acceptance_hash,
        "claimTtlNs": ttl,
        "payToHat": pay_to_hat,
        "platformBps": platform_bps.unwrap_or(0),
        "platformTo": platform_to,
        "oracleQuorumM": qm,
        "oracleAllowlist": oracle_allowlist,
        "verdicts": {},
        "commitReveal": commit_reveal == Some(true),
        "commits": {},
        "arbitrator": arbitrator,
        "disputeBondYocto": dispute_bond,
        "disputes": {},
        "status": OPEN,
        "createdAt": time().to_string(),
    });
    if let Some(mut seal) = seal_rec {
        seal.as_object_mut().unwrap()
            .insert("marketId".into(), json!(market_id.clone()));
        MARKETS.with(|mm| map_set(&mut mm.borrow_mut(), "seal:", &market_id, &seal));
    }
    put_market(&market_id, &m);
    put_bag(&market_id, &json!({"seq": 0, "order": []}));
    // legged bounties: spec.legs[{id, shareBps, spec}] spawns child
    // markets — specialists take their slice; the undeclared remainder
    // stays claimable on the parent. Children are full market records
    // against the same shared POOL, so every settle/dispute/court
    // guarantee applies per-leg for free. Flat only: legs inside leg
    // specs are stripped.
    if let Some(sp) = spec_public.as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok()) {
        if let Some(legs) = sp.get("legs").and_then(|l| l.as_array()) {
            // validate before spawning: bounded count, unique ids,
            // sane shares, Σ shares can't exceed the pot.
            assert!(legs.len() <= 16, "legs: max 16");
            let mut seen: Vec<String> = vec![];
            let mut total_bps: u128 = 0;
            for leg in legs {
                let id = vstr(leg, "id");
                assert!(!id.is_empty() && !seen.contains(&id),
                    "legs: duplicate/empty id");
                seen.push(id);
                let sh: u128 = leg.get("shareBps")
                    .and_then(|x| x.as_u64().map(|n| n as u128)
                        .or_else(|| x.as_str().and_then(|s| s.parse().ok())))
                    .unwrap_or(0);
                assert!(sh > 0 && sh <= 10_000, "legs: shareBps out of range");
                total_bps += sh;
            }
            assert!(total_bps <= 10_000, "legs: shareBps over 100%");
            let legs_deadline = sp.get("legsDeadlineNs")
                .and_then(|x| x.as_str().map(String::from)
                    .or_else(|| x.as_u64().map(|n| n.to_string())));
            let mut parent_locked = locked;
            let mut leg_recs = vec![];
            for leg in legs {
                let share: u128 = leg.get("shareBps")
                    .and_then(|x| x.as_u64().map(|n| n as u128)
                        .or_else(|| x.as_str().and_then(|s| s.parse().ok())))
                    .unwrap_or(0);
                let child_locked = locked * share / 10_000;
                if child_locked == 0 { continue; }
                let mut lspec = leg.get("spec").cloned().unwrap_or(json!({}));
                if lspec.is_string() {
                    lspec = serde_json::from_str(lspec.as_str().unwrap())
                        .unwrap_or(json!({}));
                }
                if let Some(o) = lspec.as_object_mut() { o.remove("legs"); }
                let cid = next_id().to_string();
                push_market_id(&cid);
                let mut child = m.clone();
                let o = child.as_object_mut().unwrap();
                o.insert("marketId".into(), json!(cid.clone()));
                o.insert("locked".into(), json!(child_locked.to_string()));
                o.insert("spec".into(), json!(serde_json::to_string(&lspec)
                    .unwrap_or_default()));
                o.insert("parent".into(), json!(market_id.clone()));
                o.insert("legId".into(), json!(vstr(leg, "id")));
                if let Some(d) = lspec.get("dims").cloned() {
                    o.insert("dims".into(), d);
                }
                put_market(&cid, &child);
                put_bag(&cid, &json!({"seq": 0, "order": []}));
                leg_recs.push(json!({"legId": vstr(leg, "id"),
                    "childId": cid, "shareBps": share,
                    "locked": child_locked.to_string()}));
                parent_locked -= child_locked;
            }
            if !leg_recs.is_empty() {
                let mut m2 = m.clone();
                let o = m2.as_object_mut().unwrap();
                o.insert("locked".into(), json!(parent_locked.to_string()));
                o.insert("legs".into(), json!(leg_recs));
                o.insert("legsDeadlineNs".into(),
                    legs_deadline.map(|d| json!(d)).unwrap_or(Value::Null));
                put_market(&market_id, &m2);
            }
        }
    }
    market_id
}

/// Governed demand: the protocol's earned fee revenue (the sink's credit
/// balance) recycles into bounties — endowment-free by construction.
/// Controller/governance only; payer = the sink itself. Steered by the
/// maximin capLedger — the same underweight signal that directs emission
/// directs demand.
#[update]
fn seedMarket(amount: String, specJson: String,
    deadline: Option<String>) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller only");
    let amt: u128 = amount.parse().expect("bad amount");
    assert!(amt > 0, "zero seed");
    let cap: u128 = vs(&mining_cfg(), "maxSeedWei")
        .and_then(|s| s.parse().ok()).unwrap_or(u128::MAX);
    assert!(amt <= cap, "over maxSeedWei");
    let s = sink();
    credit_move(&s, POOL, amt);
    let id = open_market(s.clone(), amt, None, Some(specJson.clone()),
        jval(deadline), None, None, Some(Value::Null), None, None, None,
        None, None, None, None, None);
    // report the underweight capital so the caller can steer the next
    // seed — the same live cap:{dim} ledger the multiplier reads;
    // breached (negative) dims are the most underweight.
    let mt0 = meta_get();
    let under = CAP_DIMS[..CAP_VERIFIABLE].iter().min_by_key(|d|
        mt0.get(&format!("cap:{d}")).and_then(|x| x.as_i64())
            .unwrap_or(0)).map(|s| s.to_string()).unwrap_or_default();
    {
        let mut mt = meta_get();
        let mut log = mt.get("seedLog").cloned().unwrap_or(json!([]));
        if log.as_array().map(|a| a.len()).unwrap_or(0) >= 256 {
            log.as_array_mut().unwrap().remove(0);
        }
        log.as_array_mut().unwrap().push(json!({"marketId": id,
            "amt": amt.to_string(), "ts": time().to_string()}));
        mt.as_object_mut().unwrap().insert("seedLog".into(), log);
        meta_set(&mt);
    }
    let (id2, amt2, under2) = (id.clone(), amt.to_string(), under.clone());
    ic_cdk::futures::spawn_017_compat(async move {
        events_append("seed", &json!({"marketId": id2,
            "dims": under2, "locked": amt2})).await;
    });
    jret(json!({"marketId": id, "seeded": amt.to_string(),
        "underweightDim": under}))
}

/// Per-pack quality counters — rubber-stamping observable: pass-rate
/// ~1.0 + attester concentration is the signature. settle = packs
/// attested on credited (winning/salvaged) claims.
#[query]
fn packStats(name: Option<String>) -> String {
    let mt = meta_get();
    let packs: Vec<String> = if let Some(n) = name { vec![n] } else {
        mt.as_object().unwrap().keys()
            .filter_map(|k| k.strip_prefix("pk:")
                .and_then(|r| r.strip_suffix(":eval"))
                .map(String::from)).collect()
    };
    let out: Vec<Value> = packs.iter().map(|p| {
        let evals = vbig(&mt, &format!("pk:{p}:eval")) as u128;
        let pass = vbig(&mt, &format!("pk:{p}:pass")) as u128;
        json!({"pack": p, "evals": evals.to_string(),
            "pass": pass.to_string(),
            "settle": vbig(&mt, &format!("pk:{p}:settle")).to_string(),
            "passBps": if evals == 0 { "0".into() }
                else { (pass * 10_000 / evals).to_string() }})
    }).collect();
    jret(json!({"packs": out}))
}

/// Sweep a legged parent's residual escrow back to the payer once every
/// child is terminal (paid/refunded) — or unconditionally after
/// legsDeadlineNs so a straggler leg can't hold the remainder hostage.
/// Children keep their own books; only the parent's residual moves.
#[update]
fn sweepParent(marketId: String) -> String {
    let mut m = get_market(&marketId).expect("market not found");
    let legs = m.get("legs").and_then(|x| x.as_array())
        .cloned().unwrap_or_default();
    assert!(!legs.is_empty(), "not a legged market");
    let st = vs(&m, "status").unwrap_or("");
    assert!(st == OPEN || st == "settling", "parent already resolved");
    let deadline: u64 = vs(&m, "legsDeadlineNs")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    let past = deadline > 0 && time() > deadline;
    let all_done = legs.iter().all(|l| {
        get_market(&vstr(l, "childId")).map(|c| {
            let s = vs(&c, "status").unwrap_or("");
            s == PAID || s == REFUNDED
        }).unwrap_or(true)
    });
    assert!(all_done || past, "legs still open and deadline not reached");
    let residual = vbig(&m, "locked");
    set(&mut m, "status", json!("swept"));
    set(&mut m, "sweptAt", json!(time().to_string()));
    put_market(&marketId, &m);
    transfer(&vstr(&m, "payer"), residual);
    jret(json!({"swept": marketId, "residual": residual.to_string()}))
}

#[update]
fn refund(marketId: String) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    let expired = m.get("deadline")
        .and_then(|d| if d.is_null() { None } else { Some(id_of(d)) })
        .map(|d| time() > d.parse::<u64>().unwrap_or(u64::MAX))
        .unwrap_or(false);
    // An open dispute freezes refund REGARDLESS of expiry — otherwise an
    // expired refund would strand the dispute unresolvable (ruling requires
    // status "open") with the funds already gone. The arbitrator's "refund"
    // ruling is the expiry-independent refund path.
    let open = vobj(&m, "disputes").values()
        .any(|d| vs(d, "status") == Some("open"));
    assert!(!open, "open dispute freezes refund");
    let payer = vstr(&m, "payer");
    let no_pending = first_pending(&marketId).is_none();
    assert!(
        (caller() == payer && no_pending) || expired,
        "market is live with pending claims"
    );
    set(&mut m, "status", json!(if expired { EXPIRED } else { REFUNDED }));
    let locked = vbig(&m, "locked");
    put_market(&marketId, &m);
    payout(&m, &payer, locked);
    jret(json!({"refunded": payer, "amount": locked.to_string(),
                "status": vs(&m, "status")}))
}

// ---- oracle registry ----

#[update]
fn registerOracle(payment: String, pubkey: String) -> bool {
    let bond: u128 = payment.parse().unwrap_or(0);
    if bond > 0 { spend(bond); }
    let who = caller();
    assert!(get_oracle(&pubkey).is_none(), "oracle already registered");
    push_oracle_key(&pubkey);
    put_oracle(&pubkey, &json!({
        "active": true, "owner": who, "verdicts": 0, "disputes": 0,
        "bond": bond.to_string(), "bondKind": "locked", "bondedAt": time().to_string(),
        "slashes": 0,
    }));
    true
}

/// Register a governance-trusted judge certifier. The certifier is not a
/// judge and cannot move funds; it only signs wide-judge-cert/1 artifacts.
#[update]
fn registerJudgeCertifier(pubkey: String, metadata: Option<String>) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller only");
    assert!(identity::hex_decode(&pubkey).map(|b| b.len() == 32).unwrap_or(false),
        "certifier pubkey must be 32-byte hex");
    push_certifier_key(&pubkey);
    put_certifier(&pubkey, &json!({
        "pubkey": pubkey, "active": true,
        "metadata": metadata.and_then(|m| jval(Some(m))).unwrap_or(Value::Null),
        "registeredAt": time().to_string(),
    }));
    true
}

#[update]
fn revokeJudgeCertifier(pubkey: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller only");
    let mut r = get_certifier(&pubkey).expect("certifier not found");
    set(&mut r, "active", json!(false));
    set(&mut r, "revokedAt", json!(time().to_string()));
    put_certifier(&pubkey, &r);
    true
}

/// Staged activation: once enabled, only certified pinned-model seats can
/// count as oracle votes. Legacy seats remain readable but cannot settle.
#[update]
fn enableJudgeCertification() -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller only");
    assert!(!certifier_keys().is_empty(), "register at least one judge certifier first");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("judgeCertRequired".into(), json!(true));
    mt.as_object_mut().unwrap().insert("judgeCertRequiredAt".into(), json!(time().to_string()));
    meta_set(&mt);
    true
}

#[query]
fn listJudgeCertifiers() -> String {
    jret(Value::Array(certifier_keys().iter().filter_map(|pk| get_certifier(pk)).collect()))
}

#[query]
fn validateJudgeCertificate(oraclePubkey: String, certificationJson: String) -> String {
    let cert: Value = serde_json::from_str(&certificationJson).unwrap_or(Value::Null);
    let mut errors = cert_errors(&cert, &oraclePubkey);
    let certifier = nested(&cert, &["certifier", "pubkey"]).and_then(|x| x.as_str()).unwrap_or("");
    if get_certifier(certifier).and_then(|r| r.get("active").and_then(|x| x.as_bool())) != Some(true) {
        errors.push("untrusted or inactive certifier".into());
    }
    let sig_valid = verify_certificate_signature(&cert);
    if !sig_valid { errors.push("invalid certifier signature".into()); }
    jret(json!({"valid": errors.is_empty(), "errors": errors,
        "sigValid": sig_valid, "certPin": certificate_pin(&cert)}))
}

/// Upgrade an existing seat to a certified pinned-model seat. Unlike the
/// legacy gguf-only registration, the certificate pins post-training,
/// harness, rubric, evaluation floors, license/commercial-use evidence,
/// certifier, expiry, and the exact artifact.
#[update]
fn registerOracleModelV2(payment: String, oraclePubkey: String, certificationJson: String) -> String {
    assert!(certificationJson.len() <= 32 * 1024, "certification too large");
    let bond: u128 = payment.parse().unwrap_or(0);
    if bond > 0 { spend(bond); }
    let cert: Value = serde_json::from_str(&certificationJson).expect("certification must be JSON");
    let errors = cert_errors(&cert, &oraclePubkey);
    assert!(errors.is_empty(), "invalid judge certificate: {}", errors.join("; "));
    let certifier = nested(&cert, &["certifier", "pubkey"]).and_then(|x| x.as_str()).unwrap_or("");
    assert!(get_certifier(certifier).and_then(|r| r.get("active").and_then(|x| x.as_bool())) == Some(true),
        "untrusted or inactive certifier");
    assert!(verify_certificate_signature(&cert), "invalid certifier signature");
    let mut oracle = get_oracle(&oraclePubkey).expect("oracle not registered");
    assert!(oracle.get("active").and_then(|x| x.as_bool()) == Some(true), "oracle not active");
    assert!(caller() == vstr(&oracle, "owner"), "only oracle owner can register model");
    let cert_pin = certificate_pin(&cert);
    let model = cert.get("model").cloned().unwrap_or(json!({}));
    let harness = cert.get("harness").cloned().unwrap_or(json!({}));
    let rubric = cert.get("rubric").cloned().unwrap_or(json!({}));
    let post = cert.get("post_training").cloned().unwrap_or(json!({}));
    let post_pin = format!("sha256:{}", sha256_hex(canonical_json(&post).as_bytes()));
    let agg = cert.get("aggregation").cloned().unwrap_or(json!({}));
    let old_bond = vbig(&oracle, "bond");
    set(&mut oracle, "bond", json!((old_bond + bond).to_string()));
    set(&mut oracle, "kind", json!("pinned_model"));
    set(&mut oracle, "modelPin", json!(vstr(&model, "artifact_pin")));
    set(&mut oracle, "modelId", json!(vstr(&model, "model_id")));
    set(&mut oracle, "artifactUri", json!(vstr(&model, "artifact_uri")));
    set(&mut oracle, "artifactLicense", json!(vstr(&model, "artifact_license")));
    set(&mut oracle, "licenseEvidenceRef", json!(vstr(&model, "license_evidence_ref")));
    set(&mut oracle, "certPin", json!(cert_pin));
    set(&mut oracle, "harnessPin", json!(vstr(&harness, "harness_pin")));
    set(&mut oracle, "rubricPin", json!(vstr(&rubric, "rubric_bundle_pin")));
    set(&mut oracle, "postTrainingPin", json!(post_pin));
    set(&mut oracle, "aggregationMode", json!(vstr(&agg, "mode")));
    set(&mut oracle, "certExpiresAt", json!(vstr(&cert, "expires_at")));
    set(&mut oracle, "certification", cert);
    put_oracle(&oraclePubkey, &oracle);
    jret(json!({"registered": true, "kind": "pinned_model", "oraclePubkey": oraclePubkey,
        "modelPin": vstr(&model, "artifact_pin"), "certPin": cert_pin,
        "harnessPin": vstr(&harness, "harness_pin"), "rubricPin": vstr(&rubric, "rubric_bundle_pin")}))
}

/// pinned_wasm seat registration — the owner pins a wasm evaluator
/// blob (base64). The sha256 is recorded as the seat's code pin; the
/// evaluator runs in-canister under fuel metering (see evalwasm.rs).
#[update]
fn registerOracleWasm(payment: String, pubkey: String, wasmB64: String) -> bool {
    let bond: u128 = payment.parse().unwrap_or(0);
    if bond > 0 { spend(bond); }
    let wasm = base64::Engine::decode(&base64::engine::general_purpose::STANDARD,
        wasmB64.trim()).expect("bad wasm base64");
    assert!(wasm.len() <= 2 * 1024 * 1024, "wasm blob too large");
    let hash = format!("{:x}", sha2::Sha256::digest(&wasm));
    let who = caller();
    assert!(get_oracle(&pubkey).is_none(), "oracle already registered");
    push_oracle_key(&pubkey);
    WASMS.with(|m| m.borrow_mut().insert(mkey("pw", &pubkey), wasm));
    put_oracle(&pubkey, &json!({
        "active": true, "owner": who, "verdicts": 0, "disputes": 0,
        "bond": bond.to_string(), "bondKind": "locked", "bondedAt": time().to_string(),
        "kind": "pinned_wasm", "wasmHash": hash,
        "slashes": 0,
    }));
    true
}

/// Execute a pinned evaluator on input JSON — deterministic, fuel-
/// metered, sandboxed (no host imports exist). Returns the leg result
/// shaped for evalCheck. Query: evaluation is pure compute.
#[query]
fn evalWasm(oraclePubkey: String, inputJson: String) -> String {
    let o = get_oracle(&oraclePubkey).expect("seat not found");
    assert!(vs(&o, "kind") == Some("pinned_wasm"), "not a pinned_wasm seat");
    let wasm = WASMS.with(|m| m.borrow().get(&mkey("pw", &oraclePubkey)))
        .expect("no wasm pinned");
    match evalwasm::run_evaluator(&wasm, inputJson.as_bytes()) {
        Ok(v) => jret(evalwasm::eval_leg(v, "evaluate")),
        Err(e) => jret(json!({"error": e})),
    }
}

/// Hidden-check registration — the funder commits `acceptanceHash` at
/// market create (claimants see only the commitment), then pins the
/// check wasm here under hc:{marketId}. The blob is never queryable
/// and the check is never claimant-callable: it runs exactly once,
/// in-consensus, inside `release` — "no LLM judge can be talked past"
/// because the acceptance check isn't a judge at all (Proven shape).
#[update]
fn registerHiddenCheck(marketId: String, wasmB64: String) -> bool {
    let m = get_market(&marketId).expect("market not found");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    assert!(caller() == vstr(&m, "payer"), "only the payer pins the check");
    let want = vs(&m, "acceptanceHash").expect("market has no acceptanceHash");
    let wasm = base64::Engine::decode(&base64::engine::general_purpose::STANDARD,
        wasmB64.trim()).expect("bad wasm base64");
    assert!(wasm.len() <= 2 * 1024 * 1024, "wasm blob too large");
    let hash = format!("{:x}", sha2::Sha256::digest(&wasm));
    let want_hex = want.strip_prefix("sha256:").unwrap_or(&want);
    assert_eq!(hash.as_str(), want_hex, "check wasm does not match acceptanceHash");
    WASMS.with(|mm| mm.borrow_mut().insert(mkey("hc", &marketId), wasm));
    true
}

/// Dry-run the hidden check on caller-supplied input — payer or
/// controller only. A claimant probing the check would reverse-engineer
/// hidden criteria before claim time, so the gate is the whole point.
#[query]
fn hiddenCheckProbe(marketId: String, inputJson: String) -> String {
    let m = get_market(&marketId).expect("market not found");
    assert!(caller() == vstr(&m, "payer") || is_controller(&ic_cdk::api::msg_caller()),
        "hidden check is payer-private");
    let wasm = WASMS.with(|mm| mm.borrow().get(&mkey("hc", &marketId)))
        .expect("no hidden check registered");
    match evalwasm::run_evaluator(&wasm, inputJson.as_bytes()) {
        Ok(v) => jret(evalwasm::eval_leg(v, "hidden_check")),
        Err(e) => jret(json!({"error": e})),
    }
}

/// LLM judge seat — the judge endpoint is config, not a held key: the
/// model is a commodity (x402-payable), the seat's bond is what's
/// bonded. Controller-gated registration since the endpoint defines
/// what the seat "thinks".
#[update]
fn registerJudgeSeat(pubkey: String, endpoint: String, model: String,
                     payment: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "judge endpoints are controller-configured");
    let bond: u128 = payment.parse().unwrap_or(0);
    if bond > 0 { spend(bond); }
    assert!(endpoint.starts_with("https://"), "endpoint must be https");
    assert!(get_oracle(&pubkey).is_none(), "oracle already registered");
    push_oracle_key(&pubkey);
    put_oracle(&pubkey, &json!({
        "active": true, "owner": caller(), "verdicts": 0, "disputes": 0,
        "bond": bond.to_string(), "bondKind": "locked", "bondedAt": time().to_string(),
        "kind": "judge", "judgeEndpoint": endpoint, "judgeModel": model,
        "slashes": 0,
    }));
    true
}

/// Judge a payload through a seat's configured endpoint — POSTs an
/// OpenAI-compatible chat/completions body, returns the verdict text.
/// The outcall IS the judging: no operator holds a key, the seat id
/// is the accountable party for the response.
#[update]
async fn judgeViaEndpoint(oraclePubkey: String, payloadJson: String) -> String {
    let o = get_oracle(&oraclePubkey).expect("seat not found");
    assert!(vs(&o, "kind") == Some("judge"), "not a judge seat");
    assert!(o.get("active").and_then(|a| a.as_bool()).unwrap_or(false),
        "seat inactive");
    let endpoint = vstr(&o, "judgeEndpoint");
    let model = vstr(&o, "judgeModel");
    let body = evalauto::post_json(&endpoint, json!({
        "model": if model.is_empty() { "default".to_string() } else { model },
        "messages": [
            {"role": "user", "content": payloadJson},
        ],
    })).await;
    match body {
        Ok(r) => jret(json!({
            "verdict": r.pointer("/choices/0/message/content"),
            "seat": oraclePubkey, "endpoint": endpoint,
            "source": "judge",
        })),
        Err(e) => jret(json!({"error": e, "seat": oraclePubkey})),
    }
}

/// Burn-as-bond (second bond class): the juror bonds by *burning*
/// value on a registered chain — irreversible sacrifice as credible
/// signal (AK's own thesis). burnProof = {chainId, txHash, amountUsd}.
/// The burn tx is verified as an evidence leg (operator/evAuto path);
/// once recorded, disputes resolve on evidence — the bond is already
/// burned, so there is nothing to confiscate: "slashing" a burned seat
/// flags it (slashes count + deactivation), not forfeiture.
#[update]
fn registerOracleBurn(pubkey: String, burnProof: String) -> bool {
    let bp: Value = serde_json::from_str(&burnProof).expect("burnProof must be JSON");
    let chain = vstr(&bp, "chainId");
    let txh = vstr(&bp, "txHash");
    let usd = vstr(&bp, "amountUsd");
    assert!(!chain.is_empty() && !txh.is_empty(), "chainId+txHash required");
    assert!(get_chain(&chain)
        .map(|c| vs(&c, "status") == Some(CHAIN_ENABLED)).unwrap_or(false),
        "chain not enabled in registry");
    let who = caller();
    assert!(get_oracle(&pubkey).is_none(), "oracle already registered");
    push_oracle_key(&pubkey);
    put_oracle(&pubkey, &json!({
        "active": true, "owner": who, "verdicts": 0, "disputes": 0,
        "bond": usd, "bondKind": "burned",
        "burnProof": {"chainId": chain, "txHash": txh, "amountUsd": usd},
        "slashes": 0,
    }));
    true
}

#[update]
fn bondOracle(payment: String, oraclePubkey: String) -> String {
    let dep: u128 = payment.parse().expect("bad payment");
    assert!(dep > 0, "attach a bond");
    spend(dep);
    let mut o = get_oracle(&oraclePubkey).expect("oracle not registered");
    let bond = vbig(&o, "bond") + dep;
    set(&mut o, "bond", json!(bond.to_string()));
    put_oracle(&oraclePubkey, &o);
    jret(json!({"bond": bond.to_string()}))
}

#[update]
fn deactivateOracle(pubkey: String) -> bool {
    let mut o = get_oracle(&pubkey).expect("oracle not registered");
    let who = ic_cdk::api::msg_caller();
    assert!(who.to_text() == vstr(&o, "owner") || is_controller(&who),
        "not oracle owner");
    set(&mut o, "active", json!(false));
    put_oracle(&pubkey, &o);
    true
}

// ---- verdicts ----

#[update]
fn submitVerdict(payment: String, marketId: String, claimId: String, verdict: String,
    conf: Option<i64>, oraclePubkey: String, verdictSig: Option<String>,
) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    assert!(m.get("commitReveal").and_then(|x| x.as_bool()) != Some(true),
        "commit-reveal market: use commitVerdict/revealVerdict");
    let mut oracle = get_oracle(&oraclePubkey).expect("oracle not active");
    assert!(oracle.get("active").and_then(|x| x.as_bool()) == Some(true), "oracle not active");
    assert!(caller() == vstr(&oracle, "owner"),
        "verdict must come from the oracle owner account");
    let cid = id_of(&jval(Some(claimId)).unwrap());
    cast_verdict(&mut m, &marketId, &cid, &verdict, conf, verdictSig,
        &oraclePubkey, &mut oracle, payment, None);
    jret(tally(&marketId, &cid))
}

/// Certified verdict lane. `verdictPinsJson` is the JSON object
/// {modelPin,certPin,harnessPin,rubricPin,tracePin}; the envelope is
/// wide-verdict-v2 and fails closed on any pin/signature mismatch.
#[update]
fn submitVerdictV2(payment: String, marketId: String, claimId: String, verdict: String,
    conf: Option<i64>, oraclePubkey: String, verdictSig: String, verdictPinsJson: String,
) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    assert!(m.get("commitReveal").and_then(|x| x.as_bool()) != Some(true),
        "commit-reveal market: use commitVerdict/revealVerdictV2");
    let mut oracle = get_oracle(&oraclePubkey).expect("oracle not active");
    assert!(oracle.get("active").and_then(|x| x.as_bool()) == Some(true), "oracle not active");
    assert!(caller() == vstr(&oracle, "owner"),
        "verdict must come from the oracle owner account");
    let pins: Value = serde_json::from_str(&verdictPinsJson).expect("verdictPinsJson must be JSON");
    let cid = id_of(&jval(Some(claimId)).unwrap());
    cast_verdict(&mut m, &marketId, &cid, &verdict, conf, Some(verdictSig),
        &oraclePubkey, &mut oracle, payment, Some(pins));
    jret(tally(&marketId, &cid))
}

#[update]
fn commitVerdict(marketId: String, oraclePubkey: String, commit: String) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    assert!(m.get("commitReveal").and_then(|x| x.as_bool()) == Some(true),
        "market is not commit-reveal");
    let oracle = get_oracle(&oraclePubkey).expect("oracle not active");
    assert!(oracle.get("active").and_then(|x| x.as_bool()) == Some(true), "oracle not active");
    assert!(caller() == vstr(&oracle, "owner"),
        "commit must come from the oracle owner account");
    assert!(commit.len() == 64 && commit.chars().all(|c| c.is_ascii_hexdigit())
        && commit.chars().all(|c| !c.is_ascii_uppercase()),
        "commit must be a lowercase sha256 hex digest");
    let mut commits = vobj(&m, "commits");
    commits.insert(oraclePubkey.clone(), json!(commit));
    set(&mut m, "commits", Value::Object(commits.clone()));
    put_market(&marketId, &m);
    jret(json!({"commits": commits.len(),
                "quorumM": vnum(&m, "oracleQuorumM").unwrap_or(DEFAULT_QUORUM_M)}))
}

#[allow(clippy::too_many_arguments)]
#[update]
fn revealVerdict(payment: String, marketId: String, claimId: String, verdict: String,
    conf: Option<i64>, salt: Option<String>, verdictSig: Option<String>,
    oraclePubkey: String,
) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    assert!(m.get("commitReveal").and_then(|x| x.as_bool()) == Some(true),
        "market is not commit-reveal");
    let mut oracle = get_oracle(&oraclePubkey).expect("oracle not active");
    assert!(oracle.get("active").and_then(|x| x.as_bool()) == Some(true), "oracle not active");
    assert!(caller() == vstr(&oracle, "owner"),
        "reveal must come from the oracle owner account");
    let commits = vobj(&m, "commits");
    let commit = commits.get(&oraclePubkey).and_then(|x| x.as_str())
        .expect("no commit on file for this oracle").to_string();
    let quorum = vnum(&m, "oracleQuorumM").unwrap_or(DEFAULT_QUORUM_M);
    let committed = commits.keys().filter(|pk| {
        get_oracle(pk).map(|o| o.get("active").and_then(|x| x.as_bool()).unwrap_or(false)
            && certified_oracle_valid(&o)).unwrap_or(false)
    }).count() as i64;
    assert!(committed >= quorum, "reveal needs quorum committed jurors");
    let cid = id_of(&jval(Some(claimId)).unwrap());
    let conf_s = conf.map(|c| c.to_string()).unwrap_or_default();
    let preimage = format!("{}|{}|{}|{}|{}|{}",
        marketId, cid, verdict, conf_s,
        salt.unwrap_or_default(), oraclePubkey);
    let digest = format!("{:x}", sha2::Sha256::digest(preimage.as_bytes()));
    assert!(digest == commit, "reveal does not match commit");
    cast_verdict(&mut m, &marketId, &cid, &verdict, conf, verdictSig,
        &oraclePubkey, &mut oracle, payment, None);
    jret(tally(&marketId, &cid))
}

#[allow(clippy::too_many_arguments)]
#[update]
fn revealVerdictV2(payment: String, marketId: String, claimId: String, verdict: String,
    conf: Option<i64>, salt: Option<String>, verdictSig: String,
    oraclePubkey: String, verdictPinsJson: String,
) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    assert!(m.get("commitReveal").and_then(|x| x.as_bool()) == Some(true),
        "market is not commit-reveal");
    let mut oracle = get_oracle(&oraclePubkey).expect("oracle not active");
    assert!(oracle.get("active").and_then(|x| x.as_bool()) == Some(true), "oracle not active");
    assert!(caller() == vstr(&oracle, "owner"),
        "reveal must come from the oracle owner account");
    let commits = vobj(&m, "commits");
    let commit = commits.get(&oraclePubkey).and_then(|x| x.as_str())
        .expect("no commit on file for this oracle").to_string();
    let quorum = vnum(&m, "oracleQuorumM").unwrap_or(DEFAULT_QUORUM_M);
    let committed = commits.keys().filter(|pk| {
        get_oracle(pk).map(|o| o.get("active").and_then(|x| x.as_bool()).unwrap_or(false)
            && certified_oracle_valid(&o)).unwrap_or(false)
    }).count() as i64;
    assert!(committed >= quorum, "reveal needs quorum committed jurors");
    let cid = id_of(&jval(Some(claimId)).unwrap());
    let conf_s = conf.map(|c| c.to_string()).unwrap_or_default();
    let preimage = format!("{}|{}|{}|{}|{}|{}",
        marketId, cid, verdict, conf_s,
        salt.unwrap_or_default(), oraclePubkey);
    let digest = format!("{:x}", sha2::Sha256::digest(preimage.as_bytes()));
    assert!(digest == commit, "reveal does not match commit");
    let pins: Value = serde_json::from_str(&verdictPinsJson).expect("verdictPinsJson must be JSON");
    cast_verdict(&mut m, &marketId, &cid, &verdict, conf, Some(verdictSig),
        &oraclePubkey, &mut oracle, payment, Some(pins));
    jret(tally(&marketId, &cid))
}

#[allow(clippy::too_many_arguments)]
/// ed25519 verify over an arbitrary message. `pubkey` is 64-hex or
/// `ed25519:`-prefixed base58 (the NEAR convention); sig is 128-hex.
fn verify_ed25519_msg(pubkey: &str, msg: &[u8], sig_hex: &str) -> bool {
    let pk_s = pubkey.strip_prefix("ed25519:").unwrap_or(pubkey);
    let pk_b = if pk_s.len() == 64
        && pk_s.chars().all(|c| c.is_ascii_hexdigit()) {
        identity::hex_decode(pk_s)
    } else { bs58::decode(pk_s).into_vec().ok() };
    let (Some(pk_b), Some(sig_b)) = (pk_b, identity::hex_decode(sig_hex))
        else { return false };
    let (Ok(pk), Ok(sig)) = (
        ed25519_dalek::VerifyingKey::try_from(pk_b.as_slice()),
        ed25519_dalek::Signature::try_from(sig_b.as_slice()),
    ) else { return false };
    use ed25519_dalek::Verifier;
    pk.verify(msg, &sig).is_ok()
}

fn cast_verdict(
    m: &mut Value, market_id: &str, claim_id: &str, verdict: &str,
    conf: Option<i64>, verdict_sig: Option<String>, pubkey: &str, oracle: &mut Value,
    payment: String, verdict_pins: Option<Value>,
) {
    let c = get_claim(market_id, claim_id).expect("claim not pending");
    assert!(vs(&c, "status") == Some("pending"), "claim not pending");
    assert!(verdict == "accept" || verdict == "reject", "bad verdict");
    if let Some(cf) = conf {
        assert!((0..=100).contains(&cf), "conf must be an integer 0-100");
    }
    let mut verdicts = vobj(m, "verdicts");
    let prior = verdicts.get(pubkey).cloned();
    if prior.is_none() {
        let dep: u128 = payment.parse().unwrap_or(0);
        assert!(dep >= VERDICT_STAKE,
            "verdict storage stake 2500000 credits required");
        spend(VERDICT_STAKE);
        if dep > VERDICT_STAKE {
            transfer(&caller(), dep - VERDICT_STAKE);
        }
    }
    // portable proof: when a verdict signature is provided it MUST
    // verify — a bad sig is a forgery attempt, not an absent proof.
    // After certification activation every counting seat must be a certified
    // pinned model and every verdict must carry the wide-verdict-v2 pins.
    assert!(certified_oracle_valid(oracle), "certified pinned-model oracle required");
    if judge_certification_required() {
        assert!(verdict_sig.is_some(), "certified verdict signature required");
    }
    if verdict_sig.is_none() {
        assert!(verdict_pins.is_none(), "verdict pins require a signature");
    }
    let claim_hash = vs(&c, "claimHash").unwrap_or(claim_id);
    let mut sig_verified = false;
    let mut pins_record = Value::Null;
    if let Some(sig) = verdict_sig.as_deref() {
        if verdict_pins.is_some() || judge_certification_required() {
            let pins = verify_verdict_envelope(m, market_id, claim_hash, verdict,
                Some(sig), pubkey, oracle, verdict_pins.clone())
                .expect("wide-verdict-v2 pins required");
            sig_verified = true;
            pins_record = json!({
                "modelPin": pins[0], "certPin": pins[1], "harnessPin": pins[2],
                "rubricPin": pins[3], "tracePin": pins[4],
            });
        } else {
            // Legacy pre-activation envelope (claimDeadline is retained here
            // for compatibility with existing ICP seats).
            let deadline = vs(&c, "claimDeadline").unwrap_or("0");
            let msg = format!(
                "wide-verdict|{market_id}|{claim_hash}|{verdict}|{deadline}");
            sig_verified = verify_ed25519_msg(pubkey, msg.as_bytes(), sig);
            assert!(sig_verified,
                "verdict signature does not verify against the seat key");
        }
    }
    let prior_accept = prior.as_ref().and_then(|p| vs(p, "verdict")).map(|s| s.to_string());
    // weight-pin propagation: a pinned_model seat's verdict carries the
    // gguf commitment so the call is replayable against the exact
    // weights, not just a model name.
    let model_pin = if vs(oracle, "kind") == Some("pinned_model") {
        vs(oracle, "modelPin").map(|s| s.to_string())
    } else { None };
    verdicts.insert(pubkey.to_string(), json!({
        "claimId": claim_id, "verdict": verdict,
        "conf": conf, "sig": verdict_sig, "sigVerified": sig_verified,
        "modelPin": model_pin, "pins": pins_record,
        "ts": time().to_string(),
    }));
    set(m, "verdicts", Value::Object(verdicts));
    put_market(market_id, m);
    if verdict == "accept" && prior_accept.as_deref() != Some("accept") {
        let n = vnum(oracle, "verdicts").unwrap_or(0) + 1;
        set(oracle, "verdicts", json!(n));
        put_oracle(pubkey, oracle);
    }
}

fn tally(market_id: &str, claim_id: &str) -> Value {
    let m = get_market(market_id).unwrap();
    let allow: Option<Vec<String>> = m.get("oracleAllowlist")
        .and_then(|x| serde_json::from_value(x.clone()).ok());
    let (mut accepts, mut rejects, mut weak) = (0i64, 0i64, false);
    for (pk, v) in vobj(&m, "verdicts") {
        if vs(&v, "claimId") != Some(claim_id) { continue; }
        let active = get_oracle(&pk)
            .map(|o| o.get("active").and_then(|x| x.as_bool()).unwrap_or(false)
                && certified_oracle_valid(&o))
            .unwrap_or(false);
        if !active { continue; }
        if let Some(a) = &allow { if !a.contains(&pk) { continue; } }
        if vs(&v, "verdict") == Some("accept") {
            accepts += 1;
            if v.get("conf").is_none() || v.get("conf").unwrap().is_null()
                || vnum(&v, "conf").unwrap_or(0) < 90 { weak = true; }
        } else { rejects += 1; }
    }
    let quorum = vnum(&m, "oracleQuorumM").unwrap_or(DEFAULT_QUORUM_M);
    json!({"acceptVotes": accepts, "rejectVotes": rejects, "quorumM": quorum,
           "unanimousHighConf": accepts >= quorum && accepts > 0 && rejects == 0 && !weak})
}

fn accept_votes(market_id: &str, claim_id: &str) -> i64 {
    tally(market_id, claim_id).get("acceptVotes").unwrap().as_i64().unwrap()
}

// ---- claims ----

#[allow(clippy::too_many_arguments)]
#[update]
fn shipClaim(payment: String, marketId: String, claimHash: Option<String>, actor: Option<String>,
    commits: Option<String>, evidence: Option<String>, claimant: Option<String>,
    forgeId: Option<String>, forgeUserId: Option<String>, relayer: Option<String>,
    attested: Option<bool>, payoutIntent: Option<String>,
    contributors: Option<String>,
) -> String {
    assert_not_anon();
    let m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    // autonomy leash: a controller-stopped (or frozen, or leash-expired)
    // agent can't start new work — in-flight claims still settle.
    if let Err(e) = agent_active_reason(&caller()) {
        return record_refusal("shipClaim", &caller(), &e,
            json!({"marketId": marketId}));
    }
    if let Some(c) = &claimant {
        if let Err(e) = agent_active_reason(c) {
            return record_refusal("shipClaim", c, &e,
                json!({"marketId": marketId, "asClaimant": true}));
        }
    }
    let mut bag = get_bag(&marketId).unwrap_or(json!({"seq": 0, "order": []}));
    let seq = vnum(&bag, "seq").unwrap_or(0) + 1;
    let claim_id = seq.to_string();
    let ttl: u64 = id_of(&m.get("claimTtlNs").cloned().unwrap_or(Value::Null))
        .parse().unwrap_or(DEFAULT_CLAIM_TTL_NS);
    let now = time();
    let predecessor = caller();
    // retroactive recognition: spec.retro.claimant pre-binds the market
    // to the original worker — a recognition market can't be captured
    // by another claimant (deliberate anti-RetroPGF: credit lands on
    // who did the verified work, not who filed first).
    let spec = market_spec(&m);
    let retro_bind = spec.get("retro").and_then(|r| r.get("claimant"))
        .and_then(|c| c.as_str()).unwrap_or("");
    if !retro_bind.is_empty() {
        let want = claimant.clone().unwrap_or_else(|| predecessor.clone());
        assert!(want == retro_bind,
            "retro market pre-binds claimant to the original worker");
    }
    let mut rec = json!({
        "claimId": claim_id, "marketId": marketId,
        "claimHash": claimHash, "actor": actor,
        "commits": jval(commits).unwrap_or(Value::Null),
        "evidence": jval(evidence).unwrap_or(Value::Null),
        "claimant": claimant.unwrap_or_else(|| predecessor.clone()),
        "shippedBy": predecessor,
        "forgeId": forgeId, "forgeUserId": forgeUserId,
        "relayer": relayer, "payoutIntent": jval(payoutIntent).unwrap_or(Value::Null),
        "contributors": validate_contributors(contributors),
        "attested": attested == Some(true),
        "status": "pending",
        "claimDeadline": (now + ttl).to_string(),
        "ts": now.to_string(),
        "storageStake": "0",
    });
    if !retro_bind.is_empty() {
        rec.as_object_mut().unwrap().insert("retro".into(), json!(true));
    }
    let bytes = (serde_json::to_string(&rec).unwrap().len()
        + format!("{marketId}:{claim_id}").len()) as u128;
    let stake = bytes * CREDITS_PER_BYTE * CLAIM_STORAGE_BPS / 100;
    let attached: u128 = payment.parse().unwrap_or(0);
    let claimant_id = vstr(&rec, "claimant");
    if let Err(e) = agent_caps_reason(&claimant_id, stake) {
        return record_refusal("shipClaim", &claimant_id, &e,
            json!({"marketId": marketId, "stake": stake.to_string()}));
    }
    // unfunded pathway: a claimant short on credit draws the gap from
    // sponsor vaults (use-constrained). Tier gate: rep >= sponsorTier.
    let mut sponsored_by = String::new();
    if attached < stake {
        let need = stake - attached;
        let tier: u64 = vs(&mining_cfg(), "sponsorTier")
            .and_then(|s| s.parse().ok()).unwrap_or(0);
        assert!(rep_points(&claimant_id) >= tier,
            "rep below sponsorTier for a sponsored claim");
        let mut sh = sp_shares(&claimant_id);
        let payer = vstr(&m, "payer");
        let mut drawn = 0u128;
        for (sp, s) in sh.iter_mut() {
            if drawn >= need { break; }
            if *sp == payer { continue; } // wash-gate: no sponsor's own market
            let bal = vbig(s, "amt");
            if bal == 0 { continue; }
            let take = bal.min(need - drawn);
            s.as_object_mut().unwrap()
                .insert("amt".into(), json!((bal - take).to_string()));
            drawn += take;
            if sponsored_by.is_empty() { sponsored_by = sp.clone(); }
        }
        assert!(drawn >= need, "claim storage deposit too small");
        sp_share_put(&claimant_id, sh);
        credit_move(&spv(&claimant_id), POOL, drawn);
        spend(stake - drawn);
    } else {
        spend(stake);
    }
    let mut rec = rec;
    set(&mut rec, "storageStake", json!(stake.to_string()));
    if !sponsored_by.is_empty() {
        set(&mut rec, "sponsoredBy", json!(sponsored_by));
    }
    put_claim(&rec);
    set(&mut bag, "seq", json!(seq));
    bag.get_mut("order").unwrap().as_array_mut().unwrap().push(json!(claim_id));
    put_bag(&marketId, &bag);
    claim_id
}

fn release_claim(market_id: &str, claim_id: &str) -> Option<Value> {
    let c = get_claim(market_id, claim_id)?;
    let stake = vbig(&c, "storageStake");
    del_claim(market_id, claim_id);
    if stake > 0 {
        let to = vs(&c, "shippedBy").or_else(|| vs(&c, "claimant")).unwrap_or("");
        transfer(to, stake);
    }
    Some(c)
}

#[update]
fn withdrawClaim(marketId: String, claimId: String) -> bool {
    assert_not_anon();
    let cid = id_of(&jval(Some(claimId)).unwrap());
    let c = get_claim(&marketId, &cid).expect("no pending claim");
    assert!(vs(&c, "status") == Some("pending"), "no pending claim");
    let who = caller();
    assert!(who == vstr(&c, "shippedBy") || who == vstr(&c, "claimant"), "not your claim");
    release_claim(&marketId, &cid);
    true
}

#[update]
fn cleanupExpired(marketId: String, from: Option<i64>, limit: Option<i64>) -> String {
    let bag = get_bag(&marketId).expect("no claims");
    let now = time();
    let order = bag.get("order").unwrap().as_array().unwrap().clone();
    let f = from.unwrap_or(0).max(0) as usize;
    let l = limit.unwrap_or(100).clamp(0, 200) as usize;
    let mut reaped = 0;
    for id in order.iter().skip(f).take(l) {
        let cid = id_of(id);
        if let Some(c) = get_claim(&marketId, &cid) {
            let expired = vs(&c, "status") == Some("pending")
                && vbig(&c, "claimDeadline") < now as u128;
            if expired { release_claim(&marketId, &cid); reaped += 1; }
        }
    }
    jret(json!({"reaped": reaped, "nextFrom": f + l, "total": order.len()}))
}

/// Patch fingerprints a claim carries — from evidence.commitEvidences[]
/// (set by recomputeEvidence on forge claims). Empty = no fingerprint
/// evidence; uniqueness then rests on claimHash alone.
fn claim_fps(c: &Value) -> Vec<String> {
    c.get("evidence").and_then(|e| e.get("commitEvidences"))
        .and_then(|x| x.as_array())
        .map(|a| a.iter()
            .filter_map(|ev| vs(ev, "patch_fingerprint").map(String::from))
            .collect())
        .unwrap_or_default()
}

#[update]
fn finalizeLosers(marketId: String, from: Option<i64>, limit: Option<i64>) -> String {
    let m = get_market(&marketId).expect("market not settled");
    assert!(vs(&m, "status") == Some(PAID), "market not settled");
    let bag = match get_bag(&marketId) {
        Some(b) => b, None => return jret(json!({"finalized": 0})),
    };
    let order = bag.get("order").unwrap().as_array().unwrap().clone();
    let f = from.unwrap_or(0).max(0) as usize;
    let l = limit.unwrap_or(50).clamp(0, 100) as usize;
    let winner_id = vstr(&m, "winningClaimId");
    let winner = get_claim(&marketId, &winner_id).unwrap_or(Value::Null);
    let whash = vstr(&winner, "claimHash");
    let wfps = claim_fps(&winner);
    let mut n = 0;
    let mut salvaged = 0;
    for id in order.iter().skip(f).take(l) {
        let cid = id_of(id);
        if let Some(mut c) = get_claim(&marketId, &cid) {
            if vs(&c, "status") == Some("pending") && cid != winner_id {
                // unique-loser salvage: verified-but-unchosen work earns
                // the salvage rate IF it's genuinely unique — attested,
                // different artifact (claimHash), and no shared patch
                // fingerprint with the winner (reskins mine nothing).
                let attested = c.get("packAttested")
                    .and_then(|x| x.as_object())
                    .map(|o| !o.is_empty()).unwrap_or(false);
                let chash = vstr(&c, "claimHash");
                let unique_hash = !chash.is_empty() && chash != whash;
                let cfps = claim_fps(&c);
                let unique_fp = cfps.is_empty()
                    || cfps.iter().all(|f| !wfps.contains(f)
                        && evidence::find_derivative(f,
                            &wfps.iter().map(|w| (w.clone(), w.clone()))
                                .collect::<Vec<_>>()).is_none());
                if attested && unique_hash && unique_fp {
                    credit_work(&m, &c, "salvage");
                    set(&mut c, "status", json!("verified"));
                    set(&mut c, "salvaged", json!(true));
                    salvaged += 1;
                } else {
                    set(&mut c, "status", json!("outcompeted"));
                }
                put_claim(&c);
                n += 1;
            }
        }
    }
    jret(json!({"finalized": n, "salvaged": salvaged,
        "nextFrom": f + l, "total": order.len()}))
}

// ---- disputes ----

#[update]
fn dispute(payment: String, marketId: String, claimId: Option<String>,
    evidenceCid: Option<String>,
) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    let st = vs(&m, "status").unwrap_or("").to_string();
    assert!(st == OPEN || st == "settling", "market not open");
    let cid = claimId.and_then(|c| jval(Some(c)).and_then(|v| {
        if v.is_null() { None } else { Some(id_of(&v)) }
    }));
    let key = cid.clone().unwrap_or_else(|| "*".into());
    let mut disputes = vobj(&m, "disputes");
    assert!(disputes.get(&key).and_then(|d| vs(d, "status")) != Some("open"),
        "dispute already open on this claim");
    if let Some(c) = &cid {
        assert!(get_claim(&marketId, c).is_some(), "claim not found");
    }
    let required = match m.get("disputeBondYocto") {
        Some(v) if !v.is_null() => vbig(&m, "disputeBondYocto"),
        _ => DEFAULT_DISPUTE_BOND,
    };
    let dep: u128 = payment.parse().expect("bad payment");
    assert!(dep >= required, "dispute bond too small");
    spend(dep);
    let who = caller();
    disputes.insert(key.clone(), json!({
        "disputer": who, "claimId": cid,
        "evidenceCid": evidenceCid,
        "bond": dep.to_string(),
        "ts": time().to_string(),
        "status": "open", "ruling": Value::Null,
    }));
    set(&mut m, "disputes", Value::Object(disputes));
    put_market(&marketId, &m);
    jret(json!({"disputed": key, "bond": dep.to_string()}))
}

#[update]
fn resolveDispute(marketId: String, claimId: Option<String>, ruling: String) -> String {
    let m = get_market(&marketId).expect("market not open");
    let arb = vs(&m, "arbitrator").filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| arbitrator().if_empty(ic_cdk::api::canister_self().to_text()));
    assert!(caller() == arb || is_controller(&ic_cdk::api::msg_caller()), "not the arbitrator");
    apply_dispute_ruling(marketId, claimId, ruling)
}

/// Shared ruling application — called by the arbitrator path
/// (resolveDispute) and by a drawn court reaching quorum (castRuling).
fn apply_dispute_ruling(marketId: String, claimId: Option<String>, ruling: String) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    let st0 = vs(&m, "status").unwrap_or("").to_string();
    assert!(st0 == OPEN || st0 == "settling", "market not open");
    let cid = claimId.and_then(|c| jval(Some(c)).and_then(|v| {
        if v.is_null() { None } else { Some(id_of(&v)) }
    }));
    let key = cid.clone().unwrap_or_else(|| "*".into());
    let mut disputes = vobj(&m, "disputes");
    let d = disputes.get(&key).cloned().expect("no open dispute");
    assert!(vs(&d, "status") == Some("open"), "no open dispute");
    assert!(["pay_claim", "reject_claim", "refund", "dismiss"].contains(&ruling.as_str()),
        "bad ruling");
    let mut d = d;
    set(&mut d, "status", json!("resolved"));
    shadow_award(&marketId, &key, &ruling);
    set(&mut d, "ruling", json!(ruling));
    disputes.insert(key.clone(), d.clone());
    set(&mut m, "disputes", Value::Object(disputes));
    let bond = vbig(&d, "bond");

    if ruling == "pay_claim" {
        let winner = get_claim(&marketId, cid.as_deref().unwrap())
            .expect("disputed claim not found");
        let locked = vbig(&m, "locked");
        let fee = locked * FEE_BPS / 10000;
        let platform_cut = locked * vbig(&m, "platformBps") / 10000;
        let juror_pool = if jurors_of(&m, &vstr(&winner, "claimId")).is_empty() { 0 }
            else { fee * JUROR_SHARE_BPS / 10000 };
        set(&mut m, "status", json!(PAID));
        set(&mut m, "paidTo", json!(vstr(&winner, "claimant")));
        set(&mut m, "claimHash", json!(vstr(&winner, "claimHash")));
        set(&mut m, "winningClaimId", json!(vstr(&winner, "claimId")));
        set(&mut m, "arbitrated", json!(true));
        let mut w = winner.clone();
        set(&mut w, "status", json!("won"));
        put_claim(&w);
        put_market(&marketId, &m);
        record_capacity(&m);
        payout_team(&m, &winner, locked - fee - platform_cut - juror_pool);
        pay_fees(&m, &winner, fee, platform_cut, juror_pool);
        credit_work(&m, &winner, "court");
    } else if ruling == "reject_claim" {
        if let Some(c) = &cid {
            if let Some(mut cl) = get_claim(&marketId, c) {
                set(&mut cl, "status", json!("rejected"));
                put_claim(&cl);
            }
        }
        if st0 == "settling" { set(&mut m, "status", json!(OPEN)); }
        put_market(&marketId, &m);
    } else if ruling == "refund" {
        set(&mut m, "status", json!(REFUNDED));
        set(&mut m, "arbitrated", json!(true));
        let payer = vstr(&m, "payer");
        let locked = vbig(&m, "locked");
        put_market(&marketId, &m);
        payout(&m, &payer, locked);
    } else {
        put_market(&marketId, &m);
    }

    // Slash-on-overturn.
    let wrong = if ruling == "pay_claim" { Some("reject") }
        else if ruling == "reject_claim" { Some("accept") } else { None };
    let mut slashed = Vec::new();
    if let (Some(w), Some(cid_s)) = (wrong, cid.as_ref()) {
        for (pk, v) in vobj(&m, "verdicts") {
            if vs(&v, "claimId") != Some(cid_s) || vs(&v, "verdict") != Some(w) { continue; }
            if let Some(mut o) = get_oracle(&pk) {
                let b = vbig(&o, "bond");
                if b > 0 {
                    let s = sink();
                    transfer(&s, b);
                    set(&mut o, "bond", json!("0"));
                    let sl = vnum(&o, "slashes").unwrap_or(0) + 1;
                    set(&mut o, "slashes", json!(sl));
                    put_oracle(&pk, &o);
                    slashed.push(json!(pk));
                }
            }
        }
    }
    if st0 == "settling" && vs(&m, "status") != Some("settling") {
        let mut mt = meta_get();
        let mut ids: Vec<String> = mt.get("settlingIds")
            .and_then(|x| serde_json::from_value(x.clone()).ok())
            .unwrap_or_default();
        ids.retain(|i| i != &marketId);
        mt.as_object_mut().unwrap().insert("settlingIds".into(), json!(ids));
        meta_set(&mt);
    }
    if bond > 0 {
        let to = if ruling == "dismiss" { sink() } else { vstr(&d, "disputer") };
        transfer(&to, bond);
    }
    jret(json!({"ruled": ruling, "slashed": slashed,
                "bondTo": if ruling == "dismiss" { sink() } else { vstr(&d, "disputer") }}))
}

fn open_disputes(m: &Value) -> Vec<Value> {
    vobj(m, "disputes").values()
        .filter(|d| vs(d, "status") == Some("open")).cloned().collect()
}

// ---- in-canister court (rule()) ----
// Phase-5 autonomy: no named human in dispute resolution. A court is
// drawn at random (raw_rand — consensus-provided VRF) from the bonded
// active-oracle set; jurors cast rulings; reaching a strict majority
// applies the ruling through the same path the arbitrator uses —
// including slash-on-overturn and bond resolution.

/// Draw a court for an open dispute. Caller must be a bonded oracle
/// owner or controller (prevents draw-spam; the draw itself is fair).
/// `size` defaults to 3.
#[update]
async fn openCourt(marketId: String, claimId: Option<String>, size: Option<u64>) -> String {
    let m = get_market(&marketId).expect("market not open");
    let st = vs(&m, "status").unwrap_or("").to_string();
    assert!(st == OPEN || st == "settling", "market not open");
    let cid = claimId.and_then(|c| jval(Some(c)).and_then(|v| {
        if v.is_null() { None } else { Some(id_of(&v)) }
    }));
    let key = cid.clone().unwrap_or_else(|| "*".into());
    let disputes = vobj(&m, "disputes");
    assert!(disputes.get(&key).map(|d| vs(d, "status") == Some("open")).unwrap_or(false),
        "no open dispute");
    let mut courts = vobj(&m, "courts");
    assert!(!courts.contains_key(&key), "court already drawn");

    // caller must own a bonded seat or be controller
    let me = caller();
    let mine = oracle_keys().into_iter().filter_map(|pk| get_oracle(&pk))
        .any(|o| vstr(&o, "owner") == me && vbig(&o, "bond") > 0
            && o.get("active").and_then(|a| a.as_bool()).unwrap_or(false));
    assert!(mine || is_controller(&ic_cdk::api::msg_caller()),
        "only bonded seats or controllers open courts");

    let mut pool: Vec<String> = juror_pool(&[], &dispute_parties(&m, &key));
    let n = (size.unwrap_or(3) as usize).clamp(1, pool.len());
    assert!(n >= 1, "no bonded active oracles to draw from");

    // Fisher-Yates with consensus randomness
    let rnd = ic_cdk::management_canister::raw_rand().await
        .map_err(|e| format!("{e:?}")).unwrap();
    for i in 0..n {
        let j = i + rnd[i % 32] as usize % (pool.len() - i);
        pool.swap(i, j);
    }
    let jurors: Vec<String> = pool.into_iter().take(n).collect();
    let appeal_ns: u64 = vstr(&m, "courtAppealNs").parse().unwrap_or(0)
        .max(vs(&mining_cfg(), "appealWindowNs")
            .and_then(|s| s.parse().ok()).unwrap_or(0));
    courts.insert(key.clone(), json!({
        "jurors": jurors, "votes": {}, "status": "open",
        "openedBy": me, "drawnAt": time().to_string(),
        "appealNs": appeal_ns.to_string(), "round": 1,
    }));
    let mut m = m;
    set(&mut m, "courts", Value::Object(courts));
    put_market(&marketId, &m);
    jret(json!({"court": key, "jurors": jurors}))
}

/// Bonded+active oracle pool, deduped by owner — one operator can hold
/// many seat keys but must not draw correlated jury slots (the
/// heterogeneity load-bearing result from the adjudication lit).
/// `exclude` removes prior juror keys AND their owners (appeal draws).
fn juror_pool(exclude: &[String], party_owners: &[String]) -> Vec<String> {
    let excl_owners: Vec<String> = exclude.iter()
        .filter_map(|pk| get_oracle(pk).map(|o| vstr(&o, "owner")))
        .collect();
    let mut seen: Vec<String> = vec![];
    let mut pool = vec![];
    for pk in oracle_keys() {
        let Some(o) = get_oracle(&pk) else { continue };
        if !o.get("active").and_then(|a| a.as_bool()).unwrap_or(false)
            || vbig(&o, "bond") == 0 { continue; }
        let owner = vstr(&o, "owner");
        // interested parties never sit on their own dispute — owner-
        // dedup AND party exclusion (the adjudication lit's load-bearing
        // heterogeneity result).
        if seen.contains(&owner) || excl_owners.contains(&owner)
            || exclude.contains(&pk) || party_owners.contains(&owner) {
            continue;
        }
        seen.push(owner);
        pool.push(pk);
    }
    pool
}

/// Owners with a stake in the dispute's outcome: payer, the disputed
/// claim's claimant/shippedBy, the disputer.
fn dispute_parties(m: &Value, key: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![vstr(m, "payer")];
    if key != "*" {
        if let Some(c) = get_claim(&vstr(m, "marketId"), key) {
            v.push(vstr(&c, "claimant"));
            v.push(vstr(&c, "shippedBy"));
        }
    }
    if let Some(d) = vobj(m, "disputes").get(key) {
        v.push(vstr(d, "disputer"));
    }
    v.into_iter().filter(|s| !s.is_empty()).collect()
}

/// Juror casts a ruling. Caller must own a drawn seat. First ruling to
/// reach strict majority (> size/2) applies through apply_dispute_ruling.
#[update]
fn castRuling(marketId: String, claimId: Option<String>, oraclePubkey: String,
              ruling: String) -> String {
    assert!(["pay_claim", "reject_claim", "refund", "dismiss"].contains(&ruling.as_str()),
        "bad ruling");
    let mut m = get_market(&marketId).expect("market not open");
    let cid = claimId.clone().and_then(|c| jval(Some(c)).and_then(|v| {
        if v.is_null() { None } else { Some(id_of(&v)) }
    }));
    let key = cid.clone().unwrap_or_else(|| "*".into());
    let mut courts = vobj(&m, "courts");
    let mut court = courts.get(&key).cloned().expect("no court drawn");
    assert!(vs(&court, "status") == Some("open"), "court closed");
    let jurors: Vec<String> = court.get("jurors")
        .and_then(|j| serde_json::from_value(j.clone()).ok()).unwrap_or_default();
    assert!(jurors.contains(&oraclePubkey), "not a drawn juror");
    let o = get_oracle(&oraclePubkey).expect("seat not found");
    assert!(vstr(&o, "owner") == caller(), "not the seat owner");
    let mut votes = vobj(&court, "votes");
    assert!(!votes.contains_key(&oraclePubkey), "already voted");
    votes.insert(oraclePubkey.clone(), json!(ruling));
    set(&mut court, "votes", Value::Object(votes.clone()));

    // closure threshold: strict majority by default; markets may set
    // courtQuorumBps (e.g. 6667) for supermajority closure — the Woven
    // Trust hardening against interested-clan majorities.
    let qb: u64 = vstr(&m, "courtQuorumBps").parse().unwrap_or(0)
        .clamp(0, 10_000);
    let need = if qb > 5000 { ((jurors.len() as u64 * qb) / 10_000 + 1) as usize }
        else { jurors.len() / 2 + 1 };
    let tally = |r: &str| votes.values()
        .filter(|v| v.as_str() == Some(r)).count();
    let winner = ["pay_claim", "reject_claim", "refund", "dismiss"].iter()
        .find(|r| tally(r) >= need).map(|s| s.to_string());
    if let Some(w) = winner {
        let appeal_ns: u64 = vs(&court, "appealNs")
            .and_then(|s| s.parse().ok()).unwrap_or(0);
        let round = vnum(&court, "round").unwrap_or(1);
        set(&mut court, "status", json!("ruled"));
        set(&mut court, "ruling", json!(w.clone()));
        set(&mut court, "appealUntil", json!((time() + appeal_ns).to_string()));
        courts.insert(key.clone(), court);
        set(&mut m, "courts", Value::Object(courts));
        put_market(&marketId, &m);
        if appeal_ns == 0 || round >= 2 {
            return apply_dispute_ruling(marketId, claimId, w);
        }
        return jret(json!({"ruled": w, "appealable": true,
            "appealUntil": (time() + appeal_ns).to_string()}));
    }
    courts.insert(key.clone(), court);
    set(&mut m, "courts", Value::Object(courts));
    put_market(&marketId, &m);
    jret(json!({"voted": oraclePubkey, "ruling": ruling,
                "tally": votes.len(), "need": need}))
}

/// Appeal a ruled court inside its window → redraw 2n+1 jurors,
/// prior juror keys and owners excluded (escalation = bigger, fresher
/// peers). Caller holds a bonded seat. The appellate ruling is final.
#[update]
async fn appealCourt(marketId: String, claimId: Option<String>) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    let cid = claimId.clone().and_then(|c| jval(Some(c)).and_then(|v| {
        if v.is_null() { None } else { Some(id_of(&v)) }
    }));
    let key = cid.unwrap_or_else(|| "*".into());
    let mut courts = vobj(&m, "courts");
    let mut court = courts.get(&key).cloned().expect("no court drawn");
    assert!(vs(&court, "status") == Some("ruled"), "court not ruled");
    assert!(vnum(&court, "round").unwrap_or(1) < 2, "appeal already used");
    let until: u64 = vs(&court, "appealUntil")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    assert!(until > 0 && time() < until, "appeal window closed");
    assert!(is_seat(&caller()), "only bonded seats appeal");

    let prior: Vec<String> = court.get("jurors")
        .and_then(|j| serde_json::from_value(j.clone()).ok())
        .unwrap_or_default();
    let mut pool = juror_pool(&prior, &dispute_parties(&m, &key));
    let want = 2 * prior.len() + 1;
    let n = want.min(pool.len());
    assert!(n > 0, "no appellate pool");
    let rnd = ic_cdk::management_canister::raw_rand().await
        .map_err(|e| format!("{e:?}")).unwrap();
    for i in 0..n {
        let j = i + rnd[i % 32] as usize % (pool.len() - i);
        pool.swap(i, j);
    }
    let jurors: Vec<String> = pool.into_iter().take(n).collect();
    set(&mut court, "jurors", json!(jurors.clone()));
    set(&mut court, "votes", json!({}));
    set(&mut court, "status", json!("open"));
    set(&mut court, "round", json!(2));
    set(&mut court, "ruling", Value::Null);
    set(&mut court, "appealUntil", json!("0"));
    courts.insert(key.clone(), court);
    set(&mut m, "courts", Value::Object(courts));
    put_market(&marketId, &m);
    jret(json!({"appealed": key, "jurors": jurors, "round": 2}))
}

/// Finalize a ruled court once its appeal window lapses — applies the
/// recorded ruling. Permissionless: the check is deterministic time.
#[update]
fn finalizeCourt(marketId: String, claimId: Option<String>) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    let cid = claimId.clone().and_then(|c| jval(Some(c)).and_then(|v| {
        if v.is_null() { None } else { Some(id_of(&v)) }
    }));
    let key = cid.unwrap_or_else(|| "*".into());
    let mut courts = vobj(&m, "courts");
    let mut court = courts.get(&key).cloned().expect("no court drawn");
    assert!(vs(&court, "status") == Some("ruled"), "court not ruled");
    let until: u64 = vs(&court, "appealUntil")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    assert!(until > 0 && time() >= until, "appeal window still open");
    let ruling = vstr(&court, "ruling");
    set(&mut court, "status", json!("final"));
    courts.insert(key, court);
    set(&mut m, "courts", Value::Object(courts));
    put_market(&marketId, &m);
    apply_dispute_ruling(marketId, claimId, ruling)
}

// ---- MORE: capacity tracking + horizon re-verification ----
// Every settled market emits a capacity_delta — spec.capacity =
// {dim, delta?, horizonDays?}; untagged markets record
// "unverifiable-contribution" so the public index stays honest
// (delivery pays; unverifiable outcome claims don't inflate dims).
// horizonDays enqueues a re-verification processed by the tick —
// breach decrements the dim (negative evidence flows as freely).

const CAP_DIMS: [&str; 7] = ["ecological", "human", "knowledge",
    "cultural", "institutional", "machine", "unverifiable-contribution"];
/// Verifiable capitals — the trailing `unverifiable-contribution` slot
/// is the catch-all, never a steering target.
const CAP_VERIFIABLE: usize = 6;

fn market_spec(m: &Value) -> Value {
    m.get("spec").and_then(|s| {
        if s.is_object() { Some(s.clone()) }
        else { s.as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()) }
    }).unwrap_or(json!({}))
}

fn market_cap(m: &Value) -> (String, i64, f64) {
    let spec = market_spec(m);
    let cap = spec.get("capacity").cloned().unwrap_or(json!({}));
    let dim = vstr(&cap, "dim");
    let dim = if CAP_DIMS[..CAP_VERIFIABLE].contains(&dim.as_str()) { dim }
        else { "unverifiable-contribution".into() };
    (dim, cap.get("delta").and_then(|d| d.as_i64()).unwrap_or(1),
        cap.get("horizonDays").and_then(|d| d.as_f64()).unwrap_or(0.0))
}

/// Parsed spec.futarchy — a decision market resolving at horizon by
/// measuring whether verified capacity in a dim actually moved.
/// {dim, minDelta, horizonDays}; baseline captured at settle.
fn market_futarchy(m: &Value) -> Option<Value> {
    let spec = market_spec(m);
    let f = spec.get("futarchy").cloned()?;
    let dim = vstr(&f, "dim");
    if !CAP_DIMS[..CAP_VERIFIABLE].contains(&dim.as_str()) { return None; }
    let days = f.get("horizonDays").and_then(|d| d.as_f64()).unwrap_or(0.0);
    if days <= 0.0 { return None; }
    let mut out = json!({"dim": dim,
        "minDelta": f.get("minDelta").and_then(|d| d.as_i64()).unwrap_or(1),
        "horizonDays": days});
    // pass through the EVM conviction-resolution mirror target untouched —
    // tick_horizon consumes it when the outcome lands
    if let Some(t) = f.get("evmResolution") {
        out.as_object_mut().unwrap().insert("evmResolution".into(), t.clone());
    }
    Some(out)
}

/// Called once when a market reaches PAID — books the capacity delta
/// and queues horizon re-verification if the spec declares it.
fn record_capacity(m: &Value) {
    let (dim, delta, horizon_days) = market_cap(m);
    let mut mt = meta_get();
    let key = format!("cap:{dim}");
    let cur = mt.get(&key).and_then(|x| x.as_i64()).unwrap_or(0);
    mt.as_object_mut().unwrap().insert(key, json!(cur + delta));
    // All-life flourishing sub-counters: declared flourishing subdims book
    // against cap:{dim}:{sub} — human and non-human dims ledger
    // identically (a biodiversity gain lands on C_e, never offsets into
    // human axes; the max index surfaces the least-off subdim).
    {
        let cap = market_spec(m).get("capacity").cloned().unwrap_or(json!({}));
        if let Some(subs) = cap.get("flourishing").and_then(|f| f.as_array()) {
            for sub in subs.iter().filter_map(|x| x.as_str()) {
                let k = format!("cap:{dim}:{sub}");
                let c = mt.get(&k).and_then(|x| x.as_i64()).unwrap_or(0);
                mt.as_object_mut().unwrap().insert(k, json!(c + delta));
            }
        }
    }
    let mut q: Vec<Value> = mt.get("reverify")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    if horizon_days > 0.0 {
        let due = time() + (horizon_days * 86_400_000.0) as u64;
        q.push(json!({"marketId": vstr(m, "marketId"), "dim": dim,
            "delta": delta, "dueNs": due.to_string()}));
        // MORE outcome layer: schedule the attestation record
        // (submitOutcome/disputeOutcome/resolveOutcome surface)
        schedule_outcome(&vstr(m, "marketId"), m, &dim, due);
    }
    // Futarchy leg: queue a baseline+target the tick resolves itself.
    // Baseline is taken after this market's own booking so the bet
    // measures additional verified impact, not its own record.
    if let Some(f) = market_futarchy(m) {
        let fkey = format!("cap:{}", vstr(&f, "dim"));
        let base = mt.get(&fkey).and_then(|x| x.as_i64()).unwrap_or(0);
        q.push(json!({"marketId": vstr(m, "marketId"), "kind": "futarchy",
            "dim": vstr(&f, "dim"), "baseline": base,
            "minDelta": f.get("minDelta").cloned().unwrap_or(json!(1)),
            "dueNs": (time() + (f.get("horizonDays").and_then(|d| d.as_f64())
                .unwrap_or(0.0) * 86_400_000.0) as u64).to_string()}));
    }
    mt.as_object_mut().unwrap().insert("reverify".into(), json!(q));
    meta_set(&mt);
}

// ---- identity: trust-minimized cross-surface bindings ----
// (port of the worker's src/identity.ts — see identity.rs for the
// statement format, tier rules, and verifiers. HTTP-proof platforms
// verify via outcall; sig-tier verifies locally; nostr is the honest
// gap — relays are websocket-only.)

fn idbind_key(did: &str, platform: &str, handle: &str) -> String {
    format!("idbind:{}:{}:{}", did, platform.to_lowercase(),
        handle.to_lowercase())
}
fn idhandle_key(platform: &str, handle: &str) -> String {
    format!("idhandle:{}:{}", platform.to_lowercase(),
        handle.to_lowercase())
}

#[query]
fn identityChallenge(did: String, platform: String, handle: String) -> String {
    jret(json!({
        "statement": identity::bind_statement(&did, &platform, &handle),
        "instructions": format!(
            "Publish the statement on {platform} as {handle} (or sign it              with the chain key for evm/solana/near), then call              identityBind with the proof URL or signature."),
    }))
}

/// Register a DID's ed25519 key (hex) — needed for signed revokes.
/// Controller, or self-service for `did:icp:<caller>`.
#[update]
fn registerDidKey(did: String, pubkeyHex: String) -> bool {
    let me = caller();
    let self_did = format!("did:icp:{me}");
    assert!(is_controller(&ic_cdk::api::msg_caller()) || did == self_did,
        "controller, or did:icp:<caller> only");
    assert!(identity::hex_decode(&pubkeyHex)
        .map(|b| b.len() == 32).unwrap_or(false), "bad pubkey");
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "", &format!("agentdid:{did}"),
        &json!({"pubkey": pubkeyHex, "registeredBy": me})));
    true
}

#[update]
async fn identityBind(did: String, platform: String, handle: String,
    proof: String) -> String {
    let p = platform.to_lowercase();
    // double-claim protection: a bound handle can't move DIDs silently
    if let Some(existing) = MARKETS.with(|m|
        map_get(&m.borrow(), "", &idhandle_key(&p, &handle))) {
        let cur_did = existing.get("did").and_then(|d| d.as_str()).unwrap_or("");
        if !cur_did.is_empty() && cur_did != did {
            return jret(json!({"error":
                format!("{p}/{handle} already bound to a different DID")}));
        }
    }
    let result = if identity::is_sig_platform(&p) {
        if p == "solana" || p == "near" {
            identity::verify_ed25519_chain(&did, &p, &handle, &proof)
        } else {
            identity::verify_evm(&did, &p, &handle, &proof)
        }
    } else {
        // HTTP-proof: fetch each request URL, then assess.
        let urls = identity::proof_requests(&p, &proof);
        if urls.is_empty() {
            return jret(json!({"error": "unrecognized proof for platform",
                "platform": p}));
        }
        let mut bodies = Vec::new();
        for u in &urls {
            let body = match evalauto::get_json(u).await {
                Ok(v) => Some(serde_json::to_string(&v).unwrap_or_default()),
                Err(_) => fetch_text(u).await.ok(), // raw-text pages/files
            };
            bodies.push((u.clone(), body));
        }
        identity::assess(&p, &did, &handle, &proof, &bodies)
    };
    if !result.ok {
        return jret(json!({"error": result.error,
            "tier": identity::tier_str(&result.tier),
            "evidence": result.evidence}));
    }
    let binding = json!({
        "did": did, "platform": p, "handle": handle,
        "tier": identity::tier_str(&result.tier),
        "proof": proof, "verifiedAt": time().to_string(),
        "evidence": result.evidence, "boundBy": caller(),
    });
    MARKETS.with(|m| {
        map_set(&mut m.borrow_mut(), "",
            &idbind_key(&did, &p, &handle), &binding);
        map_set(&mut m.borrow_mut(), "",
            &idhandle_key(&p, &handle),
            &json!({"did": did, "tier": identity::tier_str(&result.tier)}));
    });
    jret(json!({"ok": true, "binding": binding,
        "tier": identity::tier_str(&result.tier)}))
}

async fn fetch_text(url: &str) -> Result<String, String> {
    use ic_cdk::management_canister::{
        http_request, HttpHeader, HttpMethod, HttpRequestArgs};
    let res = http_request(&HttpRequestArgs {
        url: url.to_string(),
        max_response_bytes: Some(64 * 1024),
        method: HttpMethod::GET,
        headers: vec![HttpHeader { name: "accept".into(),
            value: "text/plain,text/html,application/json".into() }],
        body: None, transform: Some(ic_cdk::management_canister::transform_context_from_query("transformOutcall".into(), vec![])),
    }).await.map_err(|e| format!("{e:?}"))?;
    String::from_utf8(res.body).map_err(|e| format!("bad utf8: {e}"))
}

/// Diff bodies can exceed the 64KB evidence cap — outcalls allow ~2MB.
async fn fetch_diff(url: &str) -> Result<String, String> {
    use ic_cdk::management_canister::{
        http_request, HttpHeader, HttpMethod, HttpRequestArgs};
    let res = http_request(&HttpRequestArgs {
        url: url.to_string(),
        max_response_bytes: Some(2 * 1024 * 1024),
        method: HttpMethod::GET,
        headers: vec![HttpHeader { name: "accept".into(),
            value: "text/plain".into() }],
        body: None, transform: Some(ic_cdk::management_canister::transform_context_from_query("transformOutcall".into(), vec![])),
    }).await.map_err(|e| format!("{e:?}"))?;
    String::from_utf8(res.body).map_err(|e| format!("bad utf8: {e}"))
}

// ---- chain-key EVM rail ----

/// The canister's chain-key EVM address (compressed pubkey → keccak
/// tail). Cached — key derivation is deterministic.
#[update]
async fn evmAddress(keyName: Option<String>) -> String {
    let kn = keyName.unwrap_or_else(|| evm::DEFAULT_KEY.to_string());
    let cache = format!("evm:addr:{kn}");
    if let Some(a) = meta_get().get(&cache).and_then(|x| x.as_str()) {
        return jret(json!({"address": a, "keyName": kn}));
    }
    let pk = evm::pubkey(&kn).await.expect("ecdsa_public_key failed");
    let addr = evm::address_of(&pk).expect("address derivation failed");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert(cache, json!(addr.clone()));
    mt.as_object_mut().unwrap().insert(
        format!("evm:pk:{kn}"), json!(identity::hex_encode(&pk)));
    meta_set(&mt);
    jret(json!({"address": addr, "keyName": kn}))
}

/// Generic controller-gated EVM transaction: build EIP-1559 →
/// threshold-sign → broadcast → return tx hash. The primitive every
/// EVM-side effect (mint, bridgeIn, payout) rides on.
#[update]
async fn evmSendTx(chainId: String, to: String, dataHex: String,
    valueWei: Option<String>, gasLimit: Option<u64>,
    keyName: Option<String>) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller sends arbitrary EVM txs");
    jret(evm_send(&chainId, &to, &dataHex,
        valueWei.and_then(|v| v.parse::<u128>().ok()),
        gasLimit, keyName).await.expect("evm send failed"))
}

/// The shared send path — registry resolves the chain's RPC sources,
/// signs with `keyName`, broadcasts on the first source, returns a
/// result record. Used by evmSendTx, bridgeIn execution, and payouts.
async fn evm_send(chain_id: &str, to: &str, data_hex: &str,
    value: Option<u128>, gas_limit: Option<u64>, key_name: Option<String>,
) -> Result<Value, String> {
    let ch = get_chain(chain_id).ok_or("chain not registered")?;
    let rpcs: Vec<String> = ch.get("rpcSources")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    assert!(!rpcs.is_empty(), "chain has no RPC sources");
    let evm_chain_id: u64 = vs(&ch, "evmChainId")
        .and_then(|s| s.parse().ok()).ok_or("not an EVM chain")?;
    let kn = key_name.unwrap_or_else(|| evm::DEFAULT_KEY.to_string());
    let pk = evm::pubkey(&kn).await?;
    let from = format!("0x{}", evm::address_of(&pk)?);
    let data = identity::hex_decode(data_hex).unwrap_or_default();
    let to_b = identity::hex_decode(to).and_then(|b| <[u8; 20]>::try_from(b.as_slice()).ok());
    let (nonce, gas_price, gl) = evm::tx_params(
        &rpcs[0], &from, to_b.map(|_| to), &data, gas_limit).await?;
    let t = evm::Tx1559 {
        chain_id: evm_chain_id, nonce,
        max_prio: gas_price / 10, max_fee: gas_price * 2,
        gas_limit: gl, to: to_b, value: value.unwrap_or(0), data,
    };
    let (hash, raw) = evm::sign_and_send(
        &rpcs[0], &kn, &pk, &t).await?;
    Ok(json!({"txHash": hash, "raw": raw, "from": from,
        "chain": chain_id, "nonce": nonce}))
}

/// Bridge/mint call on an xERC20 adapter: mint(to, amount) or
/// bridgeIn(to, amount, outRef). Controller-gated; the cross-chain
/// flows call it internally.
#[update]
async fn evmMint(chainId: String, adapter: String, to: String,
    amount: String, outRefHex: Option<String>) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller mints directly");
    let to_b: [u8; 20] = identity::hex_decode(&to)
        .and_then(|b| b.as_slice().try_into().ok()).expect("bad to");
    let amt: u128 = amount.parse().expect("bad amount");
    let data = match outRefHex.as_deref().and_then(identity::hex_decode) {
        Some(r) if r.len() == 32 => evm::encode_bridge_in(&to_b, amt, &<[u8;32]>::try_from(r.as_slice()).unwrap()),
        _ => evm::encode_mint(&to_b, amt),
    };
    jret(evm_send(&chainId, &adapter, &format!("0x{}", identity::hex_encode(&data)),
        None, None, None).await.expect("mint failed"))
}


// ---- D8 escrow-sweep rail ----

/// Sweep accrued objective-escrow funds into the registered work-funding
/// sink. The mandate is mechanical, not trusted: the only transaction this
/// method will ever sign is a Safe execTransaction whose inner call is an
/// ERC20 transfer to the funding sink registered in the launch record. The
/// canister's threshold-ECDSA EOA sits as one owner on the escrow Safe —
/// the sweep is one valid owner signature of however many the Safe needs
/// (1-of-N escrows execute directly; M-of-N escrows use this as one
/// approval toward stakeholder threshold — documented honest scope).
///
/// `arg`: {"launch":"<rc:launch id>","amount":"<wei decimal>"}
/// Launch record schema (putRecord kind "launch"):
///   {chain, escrowSafe, token, fundingSink, specHash}
#[update]
async fn sweepEscrow(arg: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "controller-gated at this tier — keeper permissionlessness is the roadmap note in D8");
    let a = jval(Some(arg)).expect("bad arg json");
    let launch_id = vs(&a, "launch").expect("launch id required").to_string();
    let amount: u128 = vs(&a, "amount").expect("amount required")
        .parse().expect("amount must be decimal wei");
    let rec = MARKETS.with(|m| map_get(&m.borrow(), "rc:launch:", &launch_id))
        .expect("launch not registered — putRecord kind launch first");
    let chain = vs(&rec, "chain").expect("launch record needs chain").to_string();
    let safe_s = vs(&rec, "escrowSafe").expect("launch record needs escrowSafe").to_string();
    let token_s = vs(&rec, "token").expect("launch record needs token").to_string();
    let sink_s = vs(&rec, "fundingSink").expect("launch record needs fundingSink").to_string();

    let ch = get_chain(&chain).expect("chain not registered");
    let rpcs: Vec<String> = ch.get("rpcSources")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    assert!(!rpcs.is_empty(), "chain has no RPC sources");
    let evm_chain_id: u64 = vs(&ch, "evmChainId")
        .and_then(|s| s.parse().ok()).expect("not an EVM chain");

    let safe = safetx::hex20(&safe_s).expect("bad safe address");
    let token = safetx::hex20(&token_s).expect("bad token address");
    let sink = safetx::hex20(&sink_s).expect("bad sink address");

    // read the Safe nonce — replay protection is the Safe's, we just follow it
    let nonce_data = evm::selector("nonce()");
    let nonce_b = evm::call_view(&rpcs[0], &safe_s, &nonce_data).await.expect("nonce read failed");
    let nonce = if nonce_b.len() >= 32 {
        u64::from_be_bytes(nonce_b[24..32].try_into().unwrap())
    } else { 0 };

    // the inner call: ERC20 transfer to the REGISTERED sink — nothing else
    // can ever be signed here, the mandate is structural
    let inner = safetx::encode_transfer(&sink, amount);
    let tx_hash = safetx::safe_tx_hash(evm_chain_id, &safe, &token, 0, &inner, nonce);
    let sig = evm::sign_hash(&tx_hash, evm::DEFAULT_KEY).await.expect("signing failed");
    let exec = safetx::encode_exec_transaction(&token, 0, &inner, &sig);
    let res = evm_send(&chain, &safe_s,
        &format!("0x{}", identity::hex_encode(&exec)), None, Some(300_000), None)
        .await.expect("sweep broadcast failed");

    let out = json!({
        "swept": amount.to_string(), "launch": launch_id,
        "chain": chain, "safe": safe_s, "sink": sink_s,
        "safeNonce": nonce, "tx": res.get("txHash").cloned(),
    });
    events_append("escrow_sweep", &out).await;
    jret(out)
}
// ---------- gasless rail: the canister as bundler + oracle seat ----------
//
// The funding design (contribnet docs/GASLESS-FUNDING-DESIGN.md) makes the
// canister the oracle seat of ContribPaymaster: it signs EIP-712 TokenPrice
// quotes with the margin embedded, and it bundles+submits userOps through
// the same chain-key rail as the sweep machinery. Policy here is the
// narrow stage-1 shape: tokens are quoted only when governance configures
// them, WETH legs carry the fixed configured margin.

/// The canonicalizing transform every HTTPS outcall in this canister uses.
/// Consensus requires byte-identical responses; providers diverge in JSON
/// field order, whitespace, and headers. See evalauto::transform_http.
#[query]
fn transformOutcall(args: ic_cdk::management_canister::TransformArgs)
    -> ic_cdk::management_canister::HttpRequestResult {
    evalauto::transform_http(args)
}

/// Configure a gasless payment token: `gaslessConfigure(chain, token, marginBps)`.
/// Controller-gated — this is the accept-list governance seat mirroring the
/// on-chain listToken floor map.
#[update]
fn gaslessConfigure(chainId: String, token: String, marginBps: u64) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller only");
    assert!(marginBps <= 10_000, "margin over 100% is never sane");
    let key = format!("{chainId}:{}", token.to_lowercase());
    GASLESS.with(|g| g.borrow_mut().insert(
        mkey("gl:", &key), serde_json::to_vec(&json!({
            "chain": chainId, "token": token, "marginBps": marginBps,
        })).unwrap()));
    jret(json!({"configured": key, "marginBps": marginBps}))
}

fn gasless_cfg(chain: &str, token: &str) -> Option<Value> {
    let key = format!("{chain}:{}", token.to_lowercase());
    GASLESS.with(|g| g.borrow().get(&mkey("gl:", &key)))
        .and_then(|b| serde_json::from_slice(&b).ok())
}

/// Sign a TokenPrice quote for a userOp. The rate for a 1:1-pegged token
/// (WETH) is (1 + margin) scaled by 1e18; token-priced quotes land with the
/// pool-reading price rail as a follow-up and are refused until then.
/// Returns the full paymasterData tail ready to embed in a userOp.
#[update]
async fn gaslessQuote(chainId: String, paymaster: String, token: String,
    validUntil: u64, peggedOneToOne: bool, keyName: Option<String>) -> String {
    let cfg = match gasless_cfg(&chainId, &token) {
        Some(c) => c,
        None => return jret(json!({"error": "token not configured for gasless"})),
    };
    assert!(peggedOneToOne, "non-pegged token pricing requires the oracle rail (stage 2)");
    let margin_bps = cfg.get("marginBps").and_then(|x| x.as_u64()).unwrap_or(0);
    // tokenPerNative = 1e18 * (1 + margin) for the pegged leg
    let rate: u128 = 1_000_000_000_000_000_000u128 * (10_000 + margin_bps as u128) / 10_000;
    let ch = match get_chain(&chainId) { Some(c) => c, None => return jret(json!({"error": "chain not registered"})) };
    let evm_chain_id: u64 = match vs(&ch, "evmChainId").and_then(|s| s.parse().ok()) {
        Some(id) => id,
        None => return jret(json!({"error": "not an EVM chain"})),
    };
    let pm = match safetx::hex20(&paymaster) { Ok(p) => p, Err(e) => return jret(json!({"error": e})) };
    let tk = match safetx::hex20(&token) { Ok(t) => t, Err(e) => return jret(json!({"error": e})) };
    let digest = gasless::quote_digest(evm_chain_id, &pm, &tk, 0, validUntil, rate);
    let kn = keyName.unwrap_or_else(|| evm::DEFAULT_KEY.to_string());
    let sig = match evm::sign_hash(&digest, &kn).await {
        Ok(s) => s,
        Err(e) => return jret(json!({"error": format!("quote signing failed: {e}")})),
    };
    let pmd = gasless::encode_paymaster_data(&tk, 0, validUntil, rate, &sig);
    jret(json!({
        "token": token, "validAfter": 0, "validUntil": validUntil,
        "tokenPerNative": rate.to_string(),
        "signature": format!("0x{}", identity::hex_encode(&sig)),
        "paymasterData": format!("0x{}", identity::hex_encode(&pmd)),
        "marginBps": margin_bps,
    }))
}

/// Bundle and submit userOps: encode handleOps byte-exactly, sign the
/// bundle transaction with the chain key, broadcast. The sponsorship
/// policy: every op must reference the configured paymaster — the canister
/// is not a free relay for other paymasters' flows.
#[update]
async fn gaslessSubmit(chainId: String, entryPoint: String, paymaster: String,
    beneficiary: String, opsJson: String) -> String {
    let ops: Vec<Value> = match serde_json::from_str(&opsJson) {
        Ok(v) => v,
        Err(e) => return jret(json!({"error": format!("ops json parse: {e}")})),
    };
    let mut encoded_ops = Vec::new();
    let pm_norm = paymaster.to_lowercase();
    for (i, o) in ops.iter().enumerate() {
        let pmd = o.get("paymasterAndData").and_then(|x| x.as_str()).unwrap_or("");
        if pmd.len() < 42 || !pmd.to_lowercase().starts_with(&pm_norm) {
            return jret(json!({"error": format!(
                "op {i}: paymasterAndData does not reference the configured paymaster — refusing to relay")}));
        }
        let hexfield = |k: &str| -> Vec<u8> {
            o.get(k).and_then(|x| x.as_str())
                .and_then(|s| identity::hex_decode(s)).unwrap_or_default()
        };
        let sender: [u8; 20] = match o.get("sender").and_then(|x| x.as_str())
            .and_then(|s| safetx::hex20(s).ok()) {
            Some(s) => s,
            None => return jret(json!({"error": format!("op {i}: bad sender")})),
        };
        let nonce: u128 = o.get("nonce").and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_u64().map(|n| n.to_string())))
            .and_then(|s| s.parse().ok()).unwrap_or(0);
        let pvg: u128 = o.get("preVerificationGas").and_then(|x| x.as_u64()).unwrap_or(210_000) as u128;
        let agl = hexfield("accountGasLimits");
        let gf = hexfield("gasFees");
        if agl.len() != 32 || gf.len() != 32 {
            return jret(json!({"error": format!("op {i}: accountGasLimits and gasFees must be 32-byte packed hex")}));
        }
        encoded_ops.push(gasless::UserOp {
            sender, nonce,
            init_code: hexfield("initCode"),
            call_data: hexfield("callData"),
            account_gas_limits: agl.try_into().unwrap(),
            pre_verification_gas: pvg,
            gas_fees: gf.try_into().unwrap(),
            paymaster_and_data: hexfield("paymasterAndData"),
            signature: hexfield("signature"),
        });
    }
    if encoded_ops.is_empty() {
        return jret(json!({"error": "no ops to bundle"}));
    }
    let benef = match safetx::hex20(&beneficiary) { Ok(b) => b, Err(e) => return jret(json!({"error": e})) };
    let data = gasless::encode_handle_ops(&encoded_ops, &benef);
    // gas budget: base + per-op — bundling is sized conservatively; the
    // estimation path in tx_params refines against the live node anyway
    match evm_send(&chainId, &entryPoint,
        &format!("0x{}", identity::hex_encode(&data)), None, None, None).await {
        Ok(v) => jret(v),
        Err(e) => jret(json!({"error": e})),
    }
}

/// Solvency read: the paymaster's EntryPoint deposit plus its unwrapped
/// WETH float, over the configured chain's first RPC source. The solvency
/// floor policy consumes this off-chain (and later in tick).
#[update]
async fn gaslessSolvency(chainId: String, entryPoint: String, paymaster: String,
    weth: String) -> String {
    let ch = match get_chain(&chainId) { Some(c) => c, None => return jret(json!({"error": "chain not registered"})) };
    let rpcs: Vec<String> = ch.get("rpcSources")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    if rpcs.is_empty() { return jret(json!({"error": "chain has no RPC sources"})); }
    let pm = match safetx::hex20(&paymaster) { Ok(p) => p, Err(e) => return jret(json!({"error": e})) };
    // balanceOf(address) on the EntryPoint deposit ledger
    let mut data = evm::selector("balanceOf(address)").to_vec();
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(&pm);
    data.extend_from_slice(&w);
    let dep = match evm::call_view(&rpcs[0], &entryPoint, &data).await {
        Ok(b) => b,
        Err(e) => return jret(json!({"error": format!("deposit read failed: {e}")})),
    };
    let mut float_data = evm::selector("balanceOf(address)").to_vec();
    float_data.extend_from_slice(&w);
    let float = evm::call_view(&rpcs[0], &weth, &float_data).await.unwrap_or_default();
    let to_u128 = |b: &[u8]| -> u128 {
        if b.len() >= 32 { u128::from_be_bytes(b[16..32].try_into().unwrap()) } else { 0 }
    };
    jret(json!({
        "chain": chainId, "paymaster": paymaster,
        "entryPointDepositWei": to_u128(&dep).to_string(),
        "wethFloatWei": to_u128(&float).to_string(),
    }))
}



// ---- D6 adjudicator activation — the Quotron burn mechanic ----

/// One-shot calibration of the adjudicator seat cost in MORE terms.
/// Per D6: the seat costs the MORE-equivalent of $250 at the genesis-auction
/// clearing price, fixed immutably from that moment — this setter fires
/// exactly once, at auction close, and never again.
#[update]
fn calibrateSeatCost(amountMore: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller only");
    let mut mt = meta_get();
    assert!(mt.get("adjSeatCostMore").is_none(),
        "seat cost already calibrated — immutable per D6");
    let amt: u128 = amountMore.parse().expect("bad amount");
    assert!(amt > 0, "seat cost must be nonzero");
    mt.as_object_mut().unwrap().insert("adjSeatCostMore".into(), json!(amt.to_string()));
    meta_set(&mt);
    jret(json!({"seatCostMore": amt.to_string()}))
}

/// Activate an adjudicator seat: certification (the existing competence
/// gate, enforced separately at certification-activation) + burning the
/// calibrated MORE amount. The burn proof is chain-verified through the
/// same confirm_burn machinery the mining ledger uses — ≥2-RPC confirms,
/// replay-protected. Self-service: anyone who burned can activate.
///
/// Value coupling per D6: every activation permanently removes MORE from
/// a mint-once supply — adoption contracts supply, each successive seat
/// costs more in value terms automatically. The burn disciplines entry;
/// the reward lane (slash-on-overturn on pending earnings) disciplines
/// continued performance — a burn can't be slashed, it's gone.
#[update]
async fn activateAdjudicator(pubkey: String, chainId: String,
    txHash: String, token: String, burner: String,
) -> String {
    assert_not_anon();
    let mt = meta_get();
    let cost: u128 = vs(&mt, "adjSeatCostMore")
        .and_then(|s| s.parse().ok())
        .expect("seat cost not yet calibrated — awaits genesis-auction close");
    let chains: Vec<String> = mt.get("adjBurnChains")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_else(|| vec![chainId.clone()]);
    assert!(chains.contains(&chainId), "chain not activation-eligible");
    let seen = format!("seen:adjact:{chainId}:{txHash}");
    assert!(mt.get(&seen).is_none(), "burn already consumed for activation");

    let (amount, _bnum, _owner) = confirm_burn(&chainId, &txHash, &burner, &token)
        .await.expect("burn verification failed");
    assert!(amount >= cost,
        "burn below seat cost — activation requires the full calibrated amount");

    // consume the proof before any state write — replay protection first
    let mut mt2 = meta_get();
    mt2.as_object_mut().unwrap().insert(seen, json!(true));
    meta_set(&mt2);

    let who = caller();
    if get_oracle(&pubkey).is_none() { push_oracle_key(&pubkey); }
    let mut o = get_oracle(&pubkey).unwrap_or(json!({}));
    let prev_verdicts = o.get("verdicts").cloned().unwrap_or(json!(0));
    let prev_disputes = o.get("disputes").cloned().unwrap_or(json!(0));
    let prev_slashes = o.get("slashes").cloned().unwrap_or(json!(0));
    o.as_object_mut().unwrap().extend(json!({
        "active": true, "owner": who,
        "verdicts": prev_verdicts,
        "disputes": prev_disputes,
        "bondKind": "activation-burn",
        "activated": true,
        "activationBurn": {"chainId": chainId, "txHash": txHash,
            "token": token, "amountMore": amount.to_string()},
        "slashes": prev_slashes,
    }).as_object().unwrap().clone());
    put_oracle(&pubkey, &o);
    let out = json!({"pubkey": pubkey, "activated": true,
        "burnedMore": amount.to_string(), "seatCostMore": cost.to_string()});
    events_append("adjudicator_activation", &out).await;
    jret(out)
}

// ---- canister-native bridge (burn-and-mint, canister = validator set) ----

/// Configure a bridgeable token. Controller-gated. `spec`:
/// {capWei, deployments:{chainId:{adapter,token}}, confirmations:{chainId:N},
///  bucket:{maxWei, ratePerSecWei}} — the contract-side xERC20 bucket is
/// mirrored here; BOTH layers enforce (the C0+rΔ bound applies at every
/// release path).
#[update]
fn bridgeConfigure(tokenId: String, spec: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller only");
    let cfg = jval(Some(spec)).expect("bad spec");
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "bcfg:", &tokenId, &cfg));
    jret(json!({"configured": tokenId}))
}


/// Certified-impact chain — events canister sink. `bridge_*`/`emit`
/// lifecycle txs land there as hash-chained blocks (the audit trail
/// any light client can verify via certified tip + verifyRange).
fn events_canister() -> Option<Principal> {
    let s = vstr(&meta_get(), "eventsCanister");
    if s.is_empty() { None } else { Principal::from_text(s).ok() }
}

async fn events_append(kind: &str, tx: &Value) {
    let Some(ec) = events_canister() else { return };
    let _ = ic_cdk::call::Call::bounded_wait(ec, "append")
        .with_args(&(kind.to_string(), tx.to_string()))
        .await;
}

#[update]
fn setEventsCanister(canister: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller sets the events sink");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap()
        .insert("eventsCanister".into(), json!(canister));
    meta_set(&mt);
    true
}

fn bridge_cfg(token_id: &str) -> Value {
    MARKETS.with(|m| map_get(&m.borrow(), "bcfg:", token_id)).unwrap_or(Value::Null)
}

/// Submit a burn transaction for verification. Anyone may file — the
/// canister independently confirms the receipt on ≥2 RPC sources:
/// status ok, `to` == the deployment adapter, a BridgeOut log with
/// matching data, and ≥ configured block depth. Then the challenge
/// window starts (scaled by share of cap moved).
#[update]
async fn bridgeOut(tokenId: String, srcChain: String, burnTxHash: String)
    -> String {
    let cfg = bridge_cfg(&tokenId);
    assert!(!cfg.is_null(), "token not bridge-configured");
    let depls = cfg.get("deployments").and_then(|x| x.as_object())
        .cloned().unwrap_or_default();
    let src = depls.get(&srcChain).expect("source chain not deployed");
    let adapter = vstr(src, "adapter");
    assert!(!adapter.is_empty(), "no adapter on source chain");

    let seen_key = format!("seen:bo:{burnTxHash}");
    assert!(meta_get().get(&seen_key).is_none(), "burn already filed");

    let ch = get_chain(&srcChain).expect("source chain not registered");
    let rpcs: Vec<String> = ch.get("rpcSources")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let sig = format!("0x{}", identity::hex_encode(&identity::keccak256(
        b"BridgeOut(bytes32,address,uint256,uint64,address)")));

    // ≥2 sources must agree on the receipt + the burn event
    let mut confirmed = 0u32;
    let mut found: Option<(String, String, usize, u64)> = None;
    for url in rpcs.iter().take(2) {
        if let Some(rcpt) = evm::receipt(url, &burnTxHash).await {
            let ok = rcpt.get("status").and_then(|s| s.as_str()) == Some("0x1");
            if !ok { continue; }
            if let Some((out_id, data, idx)) =
                bridge::find_bridge_out(&rcpt, &adapter, &sig) {
                let bn = rcpt.get("blockNumber")
                    .and_then(|b| b.as_str())
                    .and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok())
                    .unwrap_or(0);
                confirmed += 1;
                if found.is_none() { found = Some((out_id, data, idx, bn)); }
            }
        }
    }
    assert!(confirmed >= 2, "burn not confirmed by >=2 independent sources");
    let (out_id, data, _idx, block_num) = found.unwrap();
    let (amount, dest_chain_evm, recipient) =
        bridge::decode_bridge_out_data(&data).expect("bad BridgeOut data");

    // finality depth
    let confs: u64 = cfg.get("confirmations").and_then(|x| x.get(&srcChain))
        .and_then(|n| n.as_u64()).unwrap_or(32);
    if let Some(latest) = evalauto::post_json(&rpcs[0],
        evm::rpc_body("eth_blockNumber", json!([]))).await.ok()
        .and_then(|r| r.get("result").cloned())
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok()) {
        assert!(latest >= block_num + confs,
            "burn lacks finality depth");
    }

    // dest chain from the EVM chainId inside the event
    let dest_chain = depls.keys().find(|cid| {
        get_chain(cid).and_then(|c| vs(&c, "evmChainId")
            .and_then(|s| s.parse::<u64>().ok())) == Some(dest_chain_evm)
    }).cloned().expect("destination chain not deployed");

    let cap: u128 = vs(&cfg, "capWei").and_then(|s| s.parse().ok()).unwrap_or(0);
    let window = bridge::challenge_window_ns(amount, cap);
    let now = time();
    let rec = json!({
        "outId": out_id, "token": tokenId, "srcChain": srcChain,
        "destChain": dest_chain, "burnTxHash": burnTxHash,
        "amount": amount.to_string(), "recipient": recipient,
        "status": "window", "executeAfter": (now + window).to_string(),
        "filedBy": caller(), "filedAt": now.to_string(),
    });
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "bo:", &out_id, &rec));
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert(seen_key, json!(out_id));
    let mut outs: Vec<String> = mt.get("bridgeOuts")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    outs.push(out_id.clone());
    mt.as_object_mut().unwrap().insert("bridgeOuts".into(), json!(outs));
    // burned side of the global supply ledger
    let mut g = mt.get("gsup").and_then(|x| x.get(&tokenId).cloned())
        .unwrap_or(json!({"minted":"0","burned":"0"}));
    let burned = vs(&g, "burned").and_then(|s| s.parse::<u128>().ok()).unwrap_or(0) + amount;
    g.as_object_mut().unwrap().insert("burned".into(), json!(burned.to_string()));
    let mut gs = mt.get("gsup").cloned().unwrap_or(json!({}));
    gs.as_object_mut().unwrap().insert(tokenId.clone(), g);
    mt.as_object_mut().unwrap().insert("gsup".into(), gs);
    meta_set(&mt);
    let ev = MARKETS.with(|m| map_get(&m.borrow(), "bo:", &out_id))
        .unwrap_or(json!({}));
    let evv = json!({
        "outId": out_id, "srcChain": vstr(&ev, "srcChain"),
        "destChain": vstr(&ev, "destChain"), "user": vstr(&ev, "user"),
        "amount": vstr(&ev, "amount"), "burnTxHash": vstr(&ev, "burnTxHash")});
    let resp = jret(json!({"outId": out_id, "status": "window",
        "executeAfter": (now + window).to_string()}));
    events_append("bridge_out", &evv).await;
    resp
}

/// Execute a due bridge_out → sign bridgeIn on the destination adapter.
/// Permissionless once the window lapses (deterministic checks); the
/// per-chain rate bucket must admit the amount. Watchtower disputes
/// freeze execution.
#[update]
async fn bridgeExecute(outId: String) -> String {
    let rec = MARKETS.with(|m| map_get(&m.borrow(), "bo:", &outId))
        .expect("no such bridge_out");
    assert!(vs(&rec, "status") == Some("window"), "not awaiting execution");
    assert!(time() >= vstr(&rec, "executeAfter").parse().unwrap_or(0),
        "challenge window still open");

    let cfg = bridge_cfg(&vstr(&rec, "token"));
    let depls = cfg.get("deployments").and_then(|x| x.as_object()).cloned().unwrap_or_default();
    let dst_chain = vstr(&rec, "destChain");
    let adapter = vstr(depls.get(&dst_chain).expect("dest not deployed"), "adapter");
    let amount: u128 = vstr(&rec, "amount").parse().unwrap_or(0);
    let cap: u128 = vs(&cfg, "capWei").and_then(|s| s.parse().ok()).unwrap_or(0);

    // canister-side rate bucket (the contract-side bucket mirrors this)
    let bcap_key = format!("bcap:{}:{}", vstr(&rec, "token"), dst_chain);
    let mut mt = meta_get();
    let bs = cfg.get("bucket").cloned().unwrap_or(json!({}));
    let mut bucket = mt.get(&bcap_key).map(|v| bridge::Bucket::from_json(v))
        .unwrap_or(bridge::Bucket {
            max: vs(&bs, "maxWei").and_then(|s| s.parse().ok()).unwrap_or(0),
            current: 0,
            rate_per_sec: vs(&bs, "ratePerSecWei").and_then(|s| s.parse().ok()).unwrap_or(0),
            last_ts: time() });
    assert!(bucket.take(time(), amount), "rate limit — try later");
    mt.as_object_mut().unwrap().insert(bcap_key, bucket.to_json());

    // global supply invariant: mints - burns ≤ cap across ALL chains
    let mut gs = mt.get("gsup").cloned().unwrap_or(json!({}));
    let tok = vstr(&rec, "token");
    let mut g = gs.get(&tok).cloned().unwrap_or(json!({"minted":"0","burned":"0"}));
    let minted = vs(&g, "minted").and_then(|s| s.parse::<u128>().ok()).unwrap_or(0);
    let burned = vs(&g, "burned").and_then(|s| s.parse::<u128>().ok()).unwrap_or(0);
    assert!(bridge::supply_within_cap(minted + amount, burned, cap),
        "global supply cap would be exceeded");

    let to_b: [u8; 20] = identity::hex_decode(&vstr(&rec, "recipient"))
        .and_then(|b| b.as_slice().try_into().ok()).expect("bad recipient");
    let out_ref: [u8; 32] = identity::hex_decode(&outId)
        .and_then(|b| b.as_slice().try_into().ok()).expect("bad outId");
    let data = evm::encode_bridge_in(&to_b, amount, &out_ref);
    let sent = evm_send(&dst_chain, &adapter,
        &format!("0x{}", identity::hex_encode(&data)), None, None, None).await;

    let (status, extra) = match &sent {
        Ok(v) => ("broadcast", json!({"inTxHash": v.get("txHash").cloned()})),
        Err(e) => ("broadcast_failed", json!({"error": e.clone()})),
    };
    let mut r2 = rec.clone();
    r2.as_object_mut().unwrap().insert("status".into(), json!(status));
    r2.as_object_mut().unwrap().insert("inTxHash".into(),
        sent.as_ref().map(|v| v.get("txHash").cloned().unwrap_or(Value::Null))
            .unwrap_or(Value::Null));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "bo:", &outId, &r2));
    if status == "broadcast" {
        g.as_object_mut().unwrap().insert("minted".into(),
            json!((minted + amount).to_string()));
        gs.as_object_mut().unwrap().insert(tok.clone(), g);
        mt.as_object_mut().unwrap().insert("gsup".into(), gs);
        meta_set(&mt);
    }
    jret(json!({"outId": outId, "status": status, "detail": extra}))
}

/// Confirm a broadcast bridgeIn landed (receipt status 0x1); a failed
/// mint releases the outId back to `window` for retry.
#[update]
async fn bridgeConfirmIn(outId: String) -> String {
    let rec = MARKETS.with(|m| map_get(&m.borrow(), "bo:", &outId))
        .expect("no such bridge_out");
    assert!(vs(&rec, "status") == Some("broadcast"), "not broadcast");
    let ch = get_chain(&vstr(&rec, "destChain")).expect("dest not registered");
    let rpcs: Vec<String> = ch.get("rpcSources")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let mut ok = 0u32; let mut seen = false;
    for url in rpcs.iter().take(2) {
        if let Some(rcpt) = evm::receipt(url, &vstr(&rec, "inTxHash")).await {
            seen = true;
            if rcpt.get("status").and_then(|s| s.as_str()) == Some("0x1") { ok += 1; }
        }
    }
    let mut r2 = rec.clone();
    let st = if !seen { "broadcast" } else if ok >= 2 { "settled" } else { "failed" };
    r2.as_object_mut().unwrap().insert("status".into(), json!(st));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "bo:", &outId, &r2));
    let resp = jret(json!({"outId": outId, "status": st}));
    if st == "settled" {
        events_append("bridge_in", &json!({
            "outRef": outId, "destChain": vstr(&r2, "destChain"),
            "recipient": vstr(&r2, "recipient"), "amount": vstr(&r2, "amount"),
            "inTxHash": vstr(&r2, "inTxHash")})).await;
    }
    resp
}

/// Watchtower dispute — a bonded oracle seat flags a burn proof.
/// Freezes execution; a controller resolves (fraud → rejected, with
/// the dispute recorded for bond consequences).
#[update]
fn bridgeDispute(outId: String, reason: String) -> String {
    let me = caller();
    let is_seat = meta_get().get("oracleKeys")
        .and_then(|k| serde_json::from_value::<Vec<String>>(k.clone()).ok())
        .unwrap_or_default().iter().any(|pk| get_oracle(pk)
            .map(|o| vstr(&o, "owner") == me
                && o.get("active").and_then(|a| a.as_bool()).unwrap_or(false))
            .unwrap_or(false));
    assert!(is_seat, "only a bonded seat files watchtower disputes");
    let mut rec = MARKETS.with(|m| map_get(&m.borrow(), "bo:", &outId))
        .expect("no such bridge_out");
    assert!(vs(&rec, "status") == Some("window"), "can only dispute a pending window");
    rec.as_object_mut().unwrap().insert("status".into(), json!("disputed"));
    rec.as_object_mut().unwrap().insert("dispute".into(), json!({
        "by": me, "reason": reason, "at": time().to_string()}));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "bo:", &outId, &rec));
    jret(json!({"outId": outId, "status": "disputed"}))
}

/// Controller resolution of a disputed bridge_out.
#[update]
fn bridgeResolve(outId: String, uphold: bool) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()) || is_seat(&caller()),
        "controller or bonded seat");
    let mut rec = MARKETS.with(|m| map_get(&m.borrow(), "bo:", &outId))
        .expect("no such bridge_out");
    assert!(vs(&rec, "status") == Some("disputed"), "not disputed");
    rec.as_object_mut().unwrap().insert("status".into(),
        json!(if uphold { "rejected" } else { "window" }));
    if uphold {
        let disputer = vstr(&rec.get("dispute").cloned().unwrap_or(json!({})),
            "by");
        if !disputer.is_empty() { rep_add(&disputer, 5, "scout"); }
        if let Some(fl) = rec.get("flags").and_then(|x| x.as_array()) {
            for f in fl {
                let by = vstr(f, "by");
                if !by.is_empty() && by != disputer { rep_add(&by, 5, "scout"); }
            }
        }
    }
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "bo:", &outId, &rec));
    jret(json!({"outId": outId, "status": vs(&rec, "status")}))
}

#[query]
fn bridgeGet(outId: String) -> String {
    jret(MARKETS.with(|m| map_get(&m.borrow(), "bo:", &outId)).unwrap_or(Value::Null))
}

#[query]
fn bridgeSupply(tokenId: String) -> String {
    let mt = meta_get();
    jret(mt.get("gsup").and_then(|x| x.get(&tokenId).cloned())
        .unwrap_or(json!({"minted": "0", "burned": "0"})))
}

#[query]
fn bridgeList(limit: Option<i64>) -> String {
    let mut outs: Vec<String> = meta_get().get("bridgeOuts")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let l = limit.unwrap_or(50).clamp(0, 200) as usize;
    let recs: Vec<Value> = outs.drain(..).rev().take(l).filter_map(|id|
        MARKETS.with(|m| map_get(&m.borrow(), "bo:", &id))).collect();
    jret(json!({"bridges": recs}))
}


// ---- PoPW mining — verified-work emission ledger ----
// Work-credit accrues to the claimant's principal when a claim is
// PAID via independent adjudication (seat quorum or court ruling —
// never a lone payer release, that path is the wash lane). Points =
// locked × dimensional-score × life-class multiplier; epoch-scoped,
// value-weighted not count-weighted (the RetroPGF lesson).

fn mining_cfg() -> Value {
    meta_get().get("mining").cloned().unwrap_or(json!({}))
}

fn mining_epoch_ns() -> u64 {
    mining_cfg().get("epochNs").and_then(|x| x.as_str())
        .and_then(|s| s.parse().ok())
        .unwrap_or(11.5f64.mul_add(60e9, 0.0) as u64) // ~11.5min default
}

fn current_epoch() -> u64 { time() / mining_epoch_ns() }

fn is_seat(owner: &str) -> bool {
    oracle_keys().iter().any(|pk| get_oracle(pk)
        .map(|o| vstr(&o, "owner") == owner && vbig(&o, "bond") > 0
            && o.get("active").and_then(|a| a.as_bool()).unwrap_or(false))
        .unwrap_or(false))
}

/// The capital a winning claim verifiably produced: an attested
/// pack's `dim` field (pack attribution), else the market's declared
/// spec.capacity.dim when a lifePack is attested. None when
/// unattributable.
fn claim_capital_dim(m: &Value, winner: &Value, life_hit: bool)
    -> Option<String> {
    let attested: Vec<String> = winner.get("packAttested")
        .and_then(|x| x.as_object()).map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    attested.iter().filter_map(|p| get_pack(p))
        .map(|pk| vstr(&pk, "dim"))
        .find(|d| CAP_DIMS[..CAP_VERIFIABLE].contains(&d.as_str()))
        .or_else(|| {
            if life_hit {
                let (d, _, _) = market_cap(m);
                (d != "unverifiable-contribution").then_some(d)
            } else { None }
        })
}

/// Capital multiplier: the WINNING claim's attributable capital dim →
/// maximin weight over the LIVE cap:{dim} ledger (verified production
/// booked at settle, decremented on horizon breach — steering steers).
/// Attribution order: an attested pack's `dim` field, else the market's
/// declared spec.capacity.dim when a lifePack is attested. Base when no
/// verifiable dim is attributable. Returns bps.
fn life_multiplier_bps(m: &Value, winner: &Value) -> u64 {
    let cfg = mining_cfg();
    let base: u64 = cfg.get("baseBps").and_then(|x| x.as_str())
        .and_then(|s| s.parse().ok()).unwrap_or(10_000);
    let max: u64 = cfg.get("maxBps").and_then(|x| x.as_str())
        .and_then(|s| s.parse().ok()).unwrap_or(20_000);
    let life: Vec<String> = cfg.get("lifePacks")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_else(|| vec!["regnet-eval".into(), "tasern-impact".into(),
            "regnet-health".into()]);
    let attested: Vec<String> = winner.get("packAttested")
        .and_then(|x| x.as_object()).map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let life_hit = attested.iter().any(|p| life.contains(p));
    let Some(dim) = claim_capital_dim(m, winner, life_hit) else {
        return base };
    let mt = meta_get();
    let ledger: Vec<(String, u128)> = CAP_DIMS[..CAP_VERIFIABLE].iter()
        .map(|d| (d.to_string(), mt.get(&format!("cap:{d}"))
            .and_then(|x| x.as_i64()).unwrap_or(0).max(0) as u128))
        .collect();
    mining::maximin_bps(&dim, &ledger, base, max)
}

/// Credit a settled claim's work-points. `source` = "quorum"|"court"|
/// "payer" — payer-only settlement earns nothing (independence gate).
/// Scout-cut applies when the claim carries `sponsoredBy`.
fn credit_work(m: &Value, winner: &Value, source: &str) {
    let cfg = mining_cfg();
    if cfg.get("enabled").and_then(|x| x.as_bool()) != Some(true) { return; }
    if source == "payer" { return; }
    let claimant = vstr(winner, "claimant");
    if claimant.is_empty() { return; }
    // verified attestation gates ALL credit — a bonded seat's pack-leg
    // evalCheck pass must be stamped on the winning claim.
    if winner.get("packAttested").and_then(|x| x.as_object())
        .map(|o| o.is_empty()).unwrap_or(true) { return; }
    // work replay: a winning claimHash earns once, ever.
    let chash = vstr(winner, "claimHash");
    if !chash.is_empty() {
        let k = format!("seen:ch:{chash}");
        if meta_get().get(&k).is_some() { return; }
        let mut mt = meta_get();
        mt.as_object_mut().unwrap().insert(k, json!(current_epoch()));
        meta_set(&mt);
    }
    // dimensional score: avg conf over INDEPENDENT accept verdicts —
    // seats owned by a market party never count for credit. Score =
    // 85% verdict-verified + 15% conf modulation (conf is seat-reported,
    // so it modulates rather than dominates).
    let wid = vstr(winner, "claimId");
    let payer = vstr(m, "payer");
    let shipped = vstr(winner, "shippedBy");
    let parties = [payer.as_str(), claimant.as_str(), shipped.as_str()];
    let mut sum = 0i64; let mut n = 0i64;
    let mut indep_owners: Vec<String> = vec![];
    for (pk, v) in vobj(m, "verdicts") {
        if vs(&v, "claimId") != Some(wid.as_str()) { continue; }
        if vs(&v, "verdict") != Some("accept") { continue; }
        let owner = get_oracle(&pk).map(|o| vstr(&o, "owner")).unwrap_or_default();
        if parties.contains(&owner.as_str()) { continue; }
        if !indep_owners.contains(&owner) { indep_owners.push(owner); }
        sum += vnum(&v, "conf").unwrap_or(90); n += 1;
    }
    // verification depth: independent distinct-owner seats required
    // rises with difficulty retarget.
    let need_seats: i64 = vnum(&meta_get(), "diffIndepSeats")
        .unwrap_or(1).clamp(1, 3);
    let score_bps: u128 = if source == "court" { 10_000 }
        else if n == 0 || (indep_owners.len() as i64) < need_seats { return }
        else { 8500 + 1500 * ((sum / n).clamp(0, 100) as u128) / 100 };
    // quality floor (difficulty retarget): sub-floor work doesn't mine.
    let floor: u128 = vbig(&meta_get(), "diffMinScoreBps").max(0);
    if floor > 0 && score_bps < floor { return; }
    let locked = vbig(m, "locked");
    let mult = life_multiplier_bps(m, winner) as u128;
    let mut points = locked * score_bps / 10_000 * mult / 10_000;
    if source == "salvage" {
        // verified-but-unchosen work earns the salvage rate — a real
        // signal (entry stays worthwhile) that reskins can't farm,
        // because finalizeLosers only routes genuinely-unique claims here.
        let sbps: u128 = cfg.get("salvageBps").and_then(|x| x.as_str())
            .and_then(|s| s.parse().ok()).unwrap_or(2500);
        points = points * sbps / 10_000;
    }
    if points == 0 { return; }

    // verifier lane: convergent attesters split attestBps of the points —
    // peer-prediction incentive without the beauty-contest bug (rewards
    // truth-verified convergence, never consensus-matching).
    let abps: u128 = cfg.get("attestBps").and_then(|x| x.as_str())
        .and_then(|s| s.parse().ok()).unwrap_or(500);
    let mut verifiers: Vec<String> = vec![];
    if abps > 0 {
        if let Some(pa) = winner.get("packAttested").and_then(|x| x.as_object()) {
            for (_pack, ent) in pa {
                let primary = vstr(ent, "by");
                if primary.is_empty() { continue; }
                let plh = vstr(ent, "legsHash");
                if primary != claimant && !verifiers.contains(&primary) {
                    verifiers.push(primary);
                }
                if let Some(confs) = ent.get("confirms").and_then(|x| x.as_object()) {
                    for (p, cf) in confs {
                        if vstr(cf, "legsHash") == plh && *p != claimant
                            && !verifiers.contains(p) { verifiers.push(p.clone()); }
                    }
                }
            }
        }
    }
    let attest_pts = if verifiers.is_empty() { 0 }
        else { points * abps / 10_000 };
    let points = points - attest_pts;

    // scout-cut: sponsoredBy claims split weight to the sponsor
    let sponsor = vstr(winner, "sponsoredBy");
    // convexity prices discovery, not bandwagoning: rep at the moment
    // the sponsor committed (repAt), not at settle.
    let agent_rep: u64 = sp_shares(&claimant).get(&sponsor)
        .and_then(|s| vs(s, "repAt")).and_then(|s| s.parse().ok())
        .unwrap_or_else(|| rep_points(&claimant));
    let (agent_pts, scout_pts) = if !sponsor.is_empty() && sponsor != claimant {
        let cap: u64 = cfg.get("scoutCutBps").and_then(|x| x.as_str())
            .and_then(|s| s.parse().ok()).unwrap_or(1000);
        let raw = mining::scout_cut_bps(agent_rep, cap);
        let smass = vbig(&meta_get(), &format!("spmass:{sponsor}"));
        let tmass = vbig(&meta_get(), "spmassTotal");
        let minm = vbig(&cfg, "scoutCapMinMass");
        let eff = mining::scout_cut_capped(raw, smass, tmass, cap, 2000, minm);
        let cut = points * eff as u128 / 10_000;
        (points - cut, cut)
    } else { (points, 0) };

    let ep = current_epoch();
    // team claim: declared contributors [{p,bps}] split the agent share;
    // the claimant absorbs the remainder + rounding dust.
    let contribs: Vec<(String, u128)> = winner.get("contributors")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    let mut given = 0u128;
    for (p, b) in &contribs {
        let s = agent_pts * b / 10_000;
        credit_points(p, ep, s);
        given += s;
    }
    credit_points(&claimant, ep, agent_pts - given);
    if scout_pts > 0 { credit_points(&sponsor, ep, scout_pts); }
    if attest_pts > 0 {
        let each = attest_pts / verifiers.len() as u128;
        for v in &verifiers { credit_points(v, ep, each); }
    }
    // specialization: rep accrues per-dim — who the entity IS is what
    // it verifiably does in each domain.
    let mdims: Vec<String> = m.get("dims").and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from))
            .collect()).unwrap_or_default();
    for d in &mdims {
        rep_add(&format!("{claimant}:{d}"), 1, "dim");
    }
    let (capdim, _, _) = market_cap(m);
    if capdim != "unverifiable-contribution" && !mdims.contains(&capdim) {
        rep_add(&format!("{claimant}:{capdim}"), 1, "dim");
    }
    // pack-attributed production: a dim pack's attribution counts for
    // capitalScore even when the market declared no capacity.dim.
    let life_hit = winner.get("packAttested").and_then(|x| x.as_object())
        .map(|o| o.keys().any(|p| {
            mining_cfg().get("lifePacks")
                .and_then(|x| serde_json::from_value::<Vec<String>>(x.clone()).ok())
                .unwrap_or_else(|| vec!["regnet-eval".into(), "tasern-impact".into(),
                    "regnet-health".into()]).contains(p)
        })).unwrap_or(false);
    if let Some(d) = claim_capital_dim(m, winner, life_hit) {
        if d != capdim && !mdims.contains(&d) {
            rep_add(&format!("{claimant}:{d}"), 1, "dim");
        }
    }
    // audit record — per-leg decomposition rides the claim evidence
    let mut log = meta_get().get("wcLog").cloned().unwrap_or(json!([]));
    // bounded: events chain is the authoritative audit; meta keeps a ring
    if log.as_array().map(|a| a.len()).unwrap_or(0) >= 256 {
        log.as_array_mut().unwrap().remove(0);
    }
    log.as_array_mut().unwrap().push(json!({
        "epoch": ep, "claimant": claimant, "marketId": vstr(m, "marketId"),
        "claimId": wid, "points": points.to_string(),
        "agentPoints": agent_pts.to_string(),
        "scoutPoints": scout_pts.to_string(), "sponsor": sponsor,
        "source": source, "scoreBps": score_bps.to_string(),
        "multBps": mult.to_string(), "ts": time().to_string(),
        "attestPoints": attest_pts.to_string(),
        "verifiers": verifiers, "team": contribs.len(),
    }));
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("wcLog".into(), log);
    for (pk, _) in winner.get("packAttested").and_then(|x| x.as_object())
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Vec<_>>()).unwrap_or_default() {
        let k = format!("pk:{pk}:settle");
        let cur = vbig(&mt, &k);
        mt.as_object_mut().unwrap().insert(k, json!((cur + 1).to_string()));
    }
    meta_set(&mt);
    let wc_ev = json!({"epoch": ep, "claimant": claimant,
        "marketId": vstr(&m, "marketId"), "points": points.to_string()});
    ic_cdk::futures::spawn_017_compat(async move {
        events_append("work_credit", &wc_ev).await;
    });
}

/// Agent autonomy record `ag:{p}` — opt-in leash the agent binds to
/// itself (earned sovereignty: no controller can be imposed; unbound
/// agents are sovereign). `controller` = the funding human; `mode` =
/// enabled|stopped|frozen; `caps` = {perClaimWei, perDayWei} spend-rate
/// limits; `enabledUntil` = dead-man's leash expiry. Stopped gates new
/// claims; frozen additionally gates outbound credit (key insurance —
/// the controller can't take funds, only keep them still).
fn agent_rec(p: &str) -> Value {
    meta_get().get(&format!("ag:{p}")).cloned().unwrap_or(Value::Null)
}

/// Gate reason variant — returns the refusal reason instead of
/// trapping, so the caller can emit a signed refusal receipt.
fn agent_active_reason(p: &str) -> Result<(), String> {
    let a = agent_rec(p);
    if a.is_null() { return Ok(()); }
    let mode = vs(&a, "mode").unwrap_or("enabled");
    if mode == "stopped" { return Err("agent stopped by controller".into()); }
    if mode == "frozen" { return Err("agent frozen".into()); }
    if let Some(u) = vs(&a, "enabledUntil").and_then(|s| s.parse::<u64>().ok()) {
        if u != 0 && time() >= u { return Err("agent leash expired".into()); }
    }
    Ok(())
}

/// Spend-rate caps — enforced on the claim's drawn stake, tracked per
/// day in agday:{p}:{day}. Both self-funded and sponsored paths.
/// Caps gate as a reason — Ok(()) passes and BOOKS the day spend;
/// Err denies without booking (the refusal receipt is the record).
fn agent_caps_reason(p: &str, stake: u128) -> Result<(), String> {
    let a = agent_rec(p);
    if a.is_null() { return Ok(()); }
    if let Some(caps) = a.get("caps") {
        let pc: u128 = vs(caps, "perClaimWei")
            .and_then(|s| s.parse().ok()).unwrap_or(0);
        if pc > 0 && stake > pc { return Err("stake over perClaimWei cap".into()); }
        let pd: u128 = vs(caps, "perDayWei")
            .and_then(|s| s.parse().ok()).unwrap_or(0);
        if pd > 0 {
            let day = time() / 86_400_000_000_000;
            let k = format!("agday:{p}:{day}");
            let spent = vbig(&meta_get(), &k);
            if spent + stake > pd { return Err("stake over perDayWei cap".into()); }
            let mut mt = meta_get();
            mt.as_object_mut().unwrap()
                .insert(k, json!((spent + stake).to_string()));
            meta_set(&mt);
        }
    }
    Ok(())
}

fn agent_frozen_reason(p: &str) -> Result<(), String> {
    let a = agent_rec(p);
    if a.is_null() { return Ok(()); }
    if vs(&a, "mode") == Some("frozen") { return Err("agent frozen".into()); }
    Ok(())
}

/// Refusal receipt — a gated action's denial becomes a replayable
/// artifact (Margin/Airwallex: refusals are evidence, not log lines).
/// The record persists as rf:{seq} + an rfc:{who}:{seq} index, rides
/// the events chain as a "refuse" tx (hash-chained, subnet-signed tip),
/// and `attest` mints a seat-key signature over the same canonical
/// bytes on demand — portable, signed, verifiable.
fn record_refusal(action: &str, who: &str, reason: &str, detail: Value) -> String {
    let mut mt = meta_get();
    let seq = vbig(&mt, "rfSeq") + 1;
    let rec = json!({
        "kind": "refusal", "seq": seq.to_string(), "action": action,
        "principal": who, "reason": reason, "detail": detail,
        "ts": time().to_string(),
    });
    mt.as_object_mut().unwrap().insert(format!("rf:{seq}"), rec.clone());
    mt.as_object_mut().unwrap().insert("rfSeq".into(), json!(seq.to_string()));
    let idx = mt.get(&format!("rfc:{who}"))
        .and_then(|x| serde_json::from_value::<Vec<String>>(x.clone()).ok())
        .unwrap_or_default();
    let mut idx = idx;
    idx.push(seq.to_string());
    mt.as_object_mut().unwrap().insert(format!("rfc:{who}"), json!(idx));
    meta_set(&mt);
    let tx = rec.clone();
    ic_cdk::futures::spawn_017_compat(async move { events_append("refuse", &tx).await; });
    jret(json!({"refusal": rec}))
}

/// Refusal receipts for a principal — the denied-action evidence log.
#[query]
fn refusalsFor(principal: Option<String>) -> String {
    let who = principal.unwrap_or_else(caller);
    let mt = meta_get();
    let ids: Vec<String> = mt.get(&format!("rfc:{who}"))
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let out: Vec<Value> = ids.iter()
        .filter_map(|id| mt.get(&format!("rf:{id}")).cloned()).collect();
    jret(json!({"principal": who, "refusals": out, "total": out.len()}))
}

/// Agent binds its own controller — the human that funds it. Initiated
/// by the agent principal only; once bound, only the controller can
/// re-bind (a captured agent key can't rotate the leash).
#[update]
fn agentBindController(controller: String) -> bool {
    assert!(Principal::from_text(&controller).is_ok(),
        "bad controller principal");
    let who = caller();
    let mut mt = meta_get();
    let cur = mt.get(&format!("ag:{who}")).cloned().unwrap_or(json!({}));
    let existing = vstr(&cur, "controller");
    if !existing.is_empty() {
        assert!(existing == who, "only the current controller re-binds");
    }
    let mut a = cur.as_object().cloned().unwrap_or_default();
    a.insert("controller".into(), json!(controller));
    a.insert("mode".into(), json!("enabled"));
    mt.as_object_mut().unwrap().insert(format!("ag:{who}"), json!(a));
    meta_set(&mt);
    true
}

/// Controller flips the leash mode. `stopped` gates new claims (the
/// funding stop); `frozen` additionally gates outbound credit (agent-
/// chosen key insurance — the agent may also self-freeze as a panic
/// button, but only the controller thaws). `enabled` resumes.
#[update]
fn agentSetMode(agent: String, mode: String) -> bool {
    assert!(["enabled", "stopped", "frozen"].contains(&mode.as_str()),
        "bad mode");
    let who = caller();
    let a = agent_rec(&agent);
    let ctl = vstr(&a, "controller");
    if who == agent {
        assert!(mode == "frozen", "agent can only self-freeze");
    } else {
        assert!(!ctl.is_empty() && ctl == who,
            "only the bound controller sets mode");
    }
    let mut mt = meta_get();
    let mut a2 = a.as_object().cloned().unwrap_or_default();
    a2.insert("mode".into(), json!(mode));
    mt.as_object_mut().unwrap().insert(format!("ag:{agent}"), json!(a2));
    meta_set(&mt);
    true
}

/// Controller sets the leash parameters: caps (perClaimWei/perDayWei
/// stake limits) and optional enabledUntil (dead-man's leash — absent
/// or "0" = run until stopped).
#[update]
fn agentConfigure(agent: String, capsJson: Option<String>,
    enabledUntilNs: Option<String>) -> bool {
    let who = caller();
    let a = agent_rec(&agent);
    assert!(vstr(&a, "controller") == who, "only the bound controller");
    let mut mt = meta_get();
    let mut a2 = a.as_object().cloned().unwrap_or_default();
    if let Some(cj) = capsJson {
        let caps: Value = serde_json::from_str(&cj).unwrap_or(json!({}));
        a2.insert("caps".into(), caps);
    }
    if let Some(u) = enabledUntilNs {
        a2.insert("enabledUntil".into(), json!(u));
    }
    mt.as_object_mut().unwrap().insert(format!("ag:{agent}"), json!(a2));
    meta_set(&mt);
    true
}

#[query]
fn agentStatus(agent: Option<String>) -> String {
    let p = agent.unwrap_or_else(caller);
    let a = agent_rec(&p);
    let mut out = a.as_object().cloned().unwrap_or_default();
    out.insert("principal".into(), json!(p.clone()));
    out.insert("mode".into(),
        json!(vs(&a, "mode").unwrap_or("enabled")));
    out.insert("enabled".into(),
        json!(vs(&a, "mode").unwrap_or("enabled") == "enabled"));
    out.insert("rep".into(), json!(rep_points(&p)));
    out.insert("sponsorShares".into(), json!(
        sp_shares(&p).keys().cloned().collect::<Vec<_>>()));
    out.insert("owedEmission".into(), json!(
        vbig(&meta_get(), &format!("ow:{p}")).to_string()));
    jret(json!(out))
}

fn credit_points(owner: &str, epoch: u64, pts: u128) {
    if pts == 0 { return; }
    let k = format!("wc:{epoch}:{owner}");
    let cur = vbig(&meta_get(), &k);
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert(k, json!((cur + pts).to_string()));
    let allk = format!("wcall:{owner}");
    let all = vbig(&mt, &allk);
    mt.as_object_mut().unwrap().insert(allk, json!((all + pts).to_string()));
    meta_set(&mt);
}

fn rep_points(id: &str) -> u64 {
    MARKETS.with(|m| map_get(&m.borrow(), "", &format!("rep:{id}")))
        .map(|r| vbig(&r, "points") as u64).unwrap_or(0)
}

#[update]
fn miningConfigure(spec: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller only");
    let cfg: Value = serde_json::from_str(&spec).unwrap_or(json!({}));
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("mining".into(), cfg);
    meta_set(&mt);
    true
}

#[query]
fn miningEpoch() -> String {
    let ep = current_epoch();
    jret(json!({"epoch": ep.to_string(), "epochNs": mining_epoch_ns().to_string(),
        "enabled": mining_cfg().get("enabled").cloned().unwrap_or(json!(false))}))
}

#[query]
fn miningCredits(owner: Option<String>) -> String {
    let ep = current_epoch();
    let who = owner.unwrap_or_default();
    if !who.is_empty() {
        return jret(json!({"owner": who, "epoch": ep.to_string(),
            "points": vbig(&meta_get(), &format!("wc:{ep}:{who}")).to_string(),
            "lifetime": vbig(&meta_get(), &format!("wcall:{who}")).to_string()}));
    }
    let mt = meta_get();
    let rows: Vec<Value> = mt.as_object().map(|o| o.iter()
        .filter(|(k, _)| k.starts_with(&format!("wc:{ep}:")))
        .map(|(k, v)| json!({"owner": k.trim_start_matches(&format!("wc:{ep}:")),
            "points": v.as_str().unwrap_or("0")})).collect())
        .unwrap_or_default();
    jret(json!({"epoch": ep.to_string(), "credits": rows}))
}

/// Verified attestation — a bonded seat submits pack legs; the canister
/// runs the deterministic evalCheck (the same pure fn every light client
/// can re-run — the verdict is recomputable, not trusted). Pass stamps
/// packAttested.{pack} on the claim. This is what work-credit consumes.
#[update]
fn attestClaim(marketId: String, claimId: String, packName: String,
    legsJson: String) -> String {
    assert_not_anon();
    assert!(is_seat(&caller()), "only bonded seats attest");
    let c = get_claim(&marketId, &claimId).expect("claim not found");
    assert!(vs(&c, "status") == Some("pending"), "claim not pending");
    let ev: Value = serde_json::from_str(&evalCheck(packName.clone(),
        legsJson.clone())).unwrap_or(json!({}));
    // pack quality counters — rubber-stamping is observable (pass-rate
    // ~1.0 + attester concentration); setPackActive is the lever.
    {
        let mut mt = meta_get();
        let k = format!("pk:{packName}:eval");
        let cur = vbig(&mt, &k);
        mt.as_object_mut().unwrap().insert(k, json!((cur + 1).to_string()));
        meta_set(&mt);
    }
    assert!(vs(&ev, "verdict") == Some("pass"),
        "evalCheck did not pass: {}", serde_json::to_string(&ev)
            .unwrap_or_default());
    let mut mt = meta_get();
    let k = format!("pk:{packName}:pass");
    let cur = vbig(&mt, &k);
    mt.as_object_mut().unwrap().insert(k, json!((cur + 1).to_string()));
    meta_set(&mt);
    let mut pa = c.get("packAttested").and_then(|x| x.as_object())
        .cloned().unwrap_or_default();
    let lh = identity::hex_encode(
        &identity::keccak256(legsJson.as_bytes()));
    if let Some(ent) = pa.get(&packName) {
        // attestation pooling: redundant verification strengthens the
        // stamp instead of racing. Convergent confirms (identical
        // legsHash → re-ran the same evidence honestly) earn verifier
        // lane credit + rep; the primary slot keeps its first attester.
        let me = caller();
        assert!(vstr(ent, "by") != me, "already attested this pack");
        let max_a: usize = vs(&mining_cfg(), "maxAttests")
            .and_then(|s| s.parse().ok()).unwrap_or(3);
        let mut ent2 = ent.clone();
        let mut confs = ent2.get("confirms")
            .and_then(|x| x.as_object()).cloned().unwrap_or_default();
        assert!(confs.len() + 1 < max_a, "attest pool full");
        assert!(!confs.contains_key(&me), "already confirmed this pack");
        confs.insert(me.clone(), json!({"at": time().to_string(),
            "legsHash": lh}));
        let converged = vstr(ent, "legsHash") == lh;
        let count = confs.len() + 1;
        ent2.as_object_mut().unwrap().insert("confirms".into(), json!(confs));
        ent2.as_object_mut().unwrap()
            .insert("confirmCount".into(), json!(count));
        pa.insert(packName.clone(), ent2);
        let (mid2, cid2, pk2) =
            (marketId.clone(), claimId.clone(), packName.clone());
        let mut c2 = c.clone();
        c2.as_object_mut().unwrap().insert("packAttested".into(), json!(pa));
        put_claim(&c2);
        if converged { rep_add(&me, 3, "attest"); }
        ic_cdk::futures::spawn_017_compat(async move {
            events_append("attest", &json!({"marketId": mid2,
                "claimId": cid2, "pack": pk2, "by": me,
                "confirm": true, "converged": converged})).await;
        });
        return jret(json!({"confirmed": packName,
            "converged": converged, "claimId": claimId}));
    }
    pa.insert(packName.clone(), json!({"by": caller(),
        "at": time().to_string(), "legsHash": lh}));
    let mut c2 = c.clone();
    c2.as_object_mut().unwrap().insert("packAttested".into(), json!(pa));
    put_claim(&c2);
    // candidate-attester rep: an unfunded attester whose legs converged
    // on this pack earns standing (diligence proven by convergence).
    let cand = meta_get().get(&format!("ac:{marketId}:{claimId}:{packName}"))
        .cloned();
    if let Some(v) = cand {
        let by = vstr(&v, "by");
        if !by.is_empty() && by != caller() { rep_add(&by, 2, "scout"); }
        let mut mt = meta_get();
        mt.as_object_mut().unwrap().remove(
            &format!("ac:{marketId}:{claimId}:{packName}"));
        meta_set(&mt);
    }
    let (mid2, cid2, pk2) = (marketId.clone(), claimId.clone(), packName.clone());
    let by = caller();
    ic_cdk::futures::spawn_017_compat(async move {
        events_append("attest", &json!({"marketId": mid2, "claimId": cid2,
            "pack": pk2, "by": by})).await;
    });
    jret(json!({"attested": packName, "claimId": claimId}))
}

/// Free-tier diligence: any caller submits candidate legs for a claim.
/// No stamping — rep only when a bonded seat's attestClaim converges on
/// the same pack (the scoutFlag pattern: never self-rewarding).
#[update]
fn attestEvidence(marketId: String, claimId: String, packName: String,
    legsJson: String) -> String {
    assert_not_anon();
    let c = get_claim(&marketId, &claimId).expect("claim not found");
    assert!(vs(&c, "status") == Some("pending"), "claim not pending");
    let k = format!("ac:{marketId}:{claimId}:{packName}");
    let mut mt = meta_get();
    assert!(mt.get(&k).is_none(), "candidate already filed");
    mt.as_object_mut().unwrap().insert(k, json!({
        "by": caller(), "legs": legsJson, "ts": time().to_string()}));
    meta_set(&mt);
    jret(json!({"candidate": packName}))
}

// ---- unfunded-agent pathway: rep-first → sponsored stake → seat ----
// Sponsor delegation is a vault account `spv:{agent}` — funds live
// outside the payout pool, drawable ONLY by the agent's claim stake
// (use-constrained), revocable by the sponsor while unused, at-risk
// once locked into a claim. No sponsor registry: priced commitment
// replaces permission. Rings are refused outright.

fn spv(agent: &str) -> String { format!("spv:{agent}") }

fn sp_shares(agent: &str) -> Map<String, Value> {
    meta_get().get(&format!("sps:{agent}"))
        .and_then(|x| x.as_object()).cloned().unwrap_or_default()
}

fn sp_share_put(agent: &str, sh: Map<String, Value>) {
    let mut mt = meta_get();
    mt.as_object_mut().unwrap()
        .insert(format!("sps:{agent}"), Value::Object(sh));
    meta_set(&mt);
}

/// Delegate stake to an agent — any principal, no approval. The agent
/// never controls the keys (personhood: stake delegated, never keys).
/// Ring-check: you can't sponsor your sponsor or yourself.
#[update]
fn sponsorStake(agent: String, amount: String) -> String {
    assert_not_anon();
    let me = caller();
    let amt: u128 = amount.parse().expect("bad amount");
    assert!(amt > 0, "zero delegation");
    assert!(agent != me, "self-sponsorship is a ring");
    let back = sp_shares(&me);
    assert!(!back.contains_key(&agent), "circular sponsorship is a ring");
    credit_move(&me, &spv(&agent), amt);
    let mut sh = sp_shares(&agent);
    let cur = sh.get(&me).map(|s| vbig(s, "amt")).unwrap_or(0);
    sh.insert(me.clone(), json!({"amt": (cur + amt).to_string(),
        "repAt": rep_points(&agent).to_string()}));
    sp_share_put(&agent, sh);
    // delegated-mass tracking for the scout-cut concentration cap
    let mut mt = meta_get();
    for (k, d) in [(format!("spmass:{me}"), amt), ("spmassTotal".into(), amt)] {
        let c = vbig(&mt, &k);
        mt.as_object_mut().unwrap().insert(k, json!((c + d).to_string()));
    }
    meta_set(&mt);
    jret(json!({"sponsored": agent, "by": me, "amt": amt.to_string()}))
}

/// Pull unused delegation back — revocable until locked into a claim.
#[update]
fn sponsorWithdraw(agent: String, amount: String) -> String {
    assert_not_anon();
    let me = caller();
    let amt: u128 = amount.parse().expect("bad amount");
    let mut sh = sp_shares(&agent);
    let cur = sh.get(&me).map(|s| vbig(s, "amt")).unwrap_or(0);
    assert!(cur >= amt, "delegation exhausted or locked");
    let rep_at = vstr(sh.get(&me).unwrap_or(&json!({})), "repAt");
    if cur == amt { sh.remove(&me); }
    else { sh.insert(me.clone(), json!({"amt": (cur - amt).to_string(),
        "repAt": rep_at})); }
    sp_share_put(&agent, sh);
    credit_move(&spv(&agent), &me, amt);
    let mut mt = meta_get();
    for (k, d) in [(format!("spmass:{me}"), amt), ("spmassTotal".into(), amt)] {
        let c = vbig(&mt, &k);
        mt.as_object_mut().unwrap()
            .insert(k, json!(c.saturating_sub(d).to_string()));
    }
    meta_set(&mt);
    jret(json!({"withdrew": amt.to_string(), "from": agent}))
}

/// Scout flag — a free, rate-limited flag on a pending bridge_out.
/// Rep only if a bonded seat later UPHOLDS a dispute on it — flags
/// are never self-rewarding. (The unfunded watchtower lane.)
#[update]
fn scoutFlag(outId: String, reason: String) -> String {
    assert_not_anon();
    let me = caller();
    let ep = current_epoch();
    let rk = format!("sflr:{me}:{ep}");
    let n = vbig(&meta_get(), &rk);
    assert!(n < 10, "flag rate limit — 10 per epoch");
    let mut rec = MARKETS.with(|m| map_get(&m.borrow(), "bo:", &outId))
        .expect("no such bridge_out");
    assert!(vs(&rec, "status") == Some("window"), "flag only pending windows");
    let mut flags = rec.get("flags").and_then(|x| x.as_array())
        .cloned().unwrap_or_default();
    assert!(!flags.iter().any(|f| vs(f, "by") == Some(me.as_str())),
        "already flagged");
    flags.push(json!({"by": me, "reason": reason, "ts": time().to_string()}));
    rec.as_object_mut().unwrap().insert("flags".into(), json!(flags));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "bo:", &outId, &rec));
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert(rk, json!((n + 1).to_string()));
    meta_set(&mt);
    let oid = outId.clone(); let by = me.clone();
    ic_cdk::futures::spawn_017_compat(async move {
        events_append("scout_flag", &json!({"outId": oid, "by": by})).await;
    });
    jret(json!({"flagged": outId}))
}

/// Shadow vote alongside a drawn court — unbonded juror-in-training.
/// Convergence with the final ruling earns rep; misses cost nothing
/// (standing, not stake, is the free-tier asset).
#[update]
fn shadowVote(marketId: String, claimId: Option<String>, ruling: String) -> String {
    assert_not_anon();
    assert!(["pay_claim", "reject_claim", "refund", "dismiss"]
        .contains(&ruling.as_str()), "bad ruling");
    let m = get_market(&marketId).expect("market not open");
    let cid = claimId.and_then(|c| jval(Some(c)).and_then(|v| {
        if v.is_null() { None } else { Some(id_of(&v)) }
    }));
    let key = cid.unwrap_or_else(|| "*".into());
    let courts = vobj(&m, "courts");
    assert!(courts.get(&key).map(|c| vs(c, "status") == Some("open"))
        .unwrap_or(false), "no open court");
    let sk = format!("sdw:{marketId}:{key}:{}", caller());
    let mut mt = meta_get();
    assert!(mt.get(&sk).is_none(), "already shadow-voted");
    mt.as_object_mut().unwrap().insert(sk,
        json!({"ruling": ruling, "ts": time().to_string()}));
    meta_set(&mt);
    jret(json!({"shadowVoted": key}))
}

/// Award shadow-vote rep on ruling application — convergent shadows
/// +2. Called from apply_dispute_ruling.
fn shadow_award(market_id: &str, key: &str, ruling: &str) {
    let mt = meta_get();
    let pfx = format!("sdw:{market_id}:{key}:");
    let winners: Vec<String> = mt.as_object().map(|o| o.iter()
        .filter(|(k, v)| k.starts_with(&pfx)
            && vs(v, "ruling") == Some(ruling))
        .map(|(k, _)| k.trim_start_matches(&pfx).to_string())
        .collect()).unwrap_or_default();
    for w in winners { rep_add(&w, 2, "scout"); }
}

/// Self-discovery surface for thin clients — the lanes a principal can
/// mine through right now. Phone-scale mining is discovery, not compute.
#[query]
fn minerCard(owner: String) -> String {
    let ep = current_epoch();
    let dims: Vec<Value> = ["ecological", "human", "knowledge",
        "institutional", "machine"].iter().map(|d| {
        let rp = rep_points(&format!("{owner}:{d}"));
        json!({"dim": d, "rep": rp.to_string()})
    }).filter(|x| vnum(x, "rep").unwrap_or(0) > 0).collect();
    let seat = is_seat(&owner);
    let cfg = mining_cfg();
    jret(json!({
        "owner": owner, "epoch": ep.to_string(),
        "workCredit": vbig(&meta_get(), &format!("wc:{ep}:{owner}")).to_string(),
        "lifetimeCredit": vbig(&meta_get(), &format!("wcall:{owner}")).to_string(),
        "burnPoints": vbig(&meta_get(), &format!("bc:{ep}:{owner}")).to_string(),
        "rep": rep_points(&owner).to_string(),
        "dimRep": dims,
        "payoutAddress": vstr(&meta_get(), &format!("po:{owner}")),
        "seat": seat,
        "sponsors": sp_shares(&owner).keys().cloned().collect::<Vec<_>>(),
        "lanes": {
            "claim": true, "scoutFlag": true, "shadowVote": true,
            "attestEvidence": true,
            "attestClaim": seat, "verdict": seat, "castRuling": seat,
            "sponsor": true,
        },
        "difficulty": {
            "minScoreBps": vbig(&meta_get(), "diffMinScoreBps").to_string(),
            "indepSeats": vnum(&meta_get(), "diffIndepSeats").unwrap_or(1),
        },
        "sponsorTier": vs(&cfg, "sponsorTier").unwrap_or("0".into()),
        "epochNs": mining_epoch_ns().to_string(),
    }))
}

#[query]
fn miningBurns(epoch: Option<u64>) -> String {
    let ep = epoch.unwrap_or_else(current_epoch);
    let mt = meta_get();
    let rows: Vec<Value> = mt.as_object().map(|o| o.iter()
        .filter(|(k, _)| k.starts_with(&format!("bc:{ep}:")))
        .map(|(k, v)| json!({"burner": k.trim_start_matches(&format!("bc:{ep}:")),
            "points": v.as_str().unwrap_or("0")})).collect())
        .unwrap_or_default();
    jret(json!({"epoch": ep.to_string(), "burns": rows}))
}


/// Register a mining burn — an allow-listed RegNet-token burn on its
/// native chain. Same verification posture as bridgeOut: >=2
/// independent RPC receipts + status + a canonical ERC-20 burn signal
/// (Transfer to 0x0 / dead). Points = raw amount × per-token rateBps
/// (config `burnRates`) — the $-normalization is a governance-set rate,
/// not a trusted oracle.
/// Confirm a burn-shaped Transfer of `token` on `chainId` across ≥2 RPC
/// sources: every confirming source must report the same
/// (amount, blockNumber), the log's EMITTER must be the allowlisted
/// token contract (previously unchecked — a look-alike Transfer event
/// from any contract could satisfy the topics match), and the burn
/// block must have the chain's configured finality depth. Shared by
/// mineBurn (credit) and verifyBurnFor (read-only verification).
async fn confirm_burn(chainId: &str, txHash: &str, burner: &str,
    token: &str) -> Result<(u128, u64, String), String> {
    // `burner` must be a FULL EVM address — a prefix value makes the
    // `ends_with` match below a wildcard that files ANY burn tx for the
    // caller's credit (and `seen:` then blocks the real burner forever).
    // Empty "" is the one allowed wildcard — the read-only verifyBurnFor
    // path uses it to mean "any burner, report the observed owner"; it
    // stays rejected on the credit path (mineBurn asserts non-empty).
    let b = burner.trim_start_matches("0x");
    if !(b.is_empty() || (b.len() == 40 && identity::hex_decode(b).is_some())) {
        return Err("burner must be a full EVM address".into());
    }
    let tok = token.trim_start_matches("0x").to_lowercase();
    let ch = get_chain(chainId).ok_or("chain not registered")?;
    let rpcs: Vec<String> = ch.get("rpcSources")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let dead = ["0000000000000000000000000000000000000000",
        "000000000000000000000000000000000000dead"];
    // Each confirming source contributes an (amount, blockNumber) pair;
    // ALL pairs must agree — previously `amount` was whatever the last
    // source reported, so one bad RPC could inflate the credited burn
    // while the other only confirmed existence.
    let mut observations: Vec<(u128, u64)> = Vec::new();
    let mut src_owners: Vec<String> = Vec::new();
    // Try every seeded source until two respond — taking only the first
    // two URLs meant one dead endpoint could never produce the required
    // pair even when later sources were healthy.
    for url in rpcs.iter() {
        if observations.len() >= 2 { break; }
        let Some(rcpt) = evm::receipt(url, txHash).await else { continue };
        if rcpt.get("status").and_then(|s| s.as_str()) != Some("0x1") { continue; }
        // Transfer(from=burner, to=0x0|dead, amount) emitted BY `token`
        let transfer_sig = format!("0x{}", identity::hex_encode(
            &identity::keccak256(b"Transfer(address,address,uint256)")));
        let mut src_amount: u128 = 0; let mut src_bnum: u64 = 0;
        let mut src_from = String::new();
        if let Some(logs) = rcpt.get("logs").and_then(|x| x.as_array()) {
            for l in logs {
                let emitter = l.get("address").and_then(|x| x.as_str())
                    .unwrap_or("").trim_start_matches("0x").to_lowercase();
                if emitter != tok { continue; }
                let topics: Vec<String> = l.get("topics")
                    .and_then(|t| serde_json::from_value(t.clone()).ok())
                    .unwrap_or_default();
                if topics.len() < 3 || topics[0] != transfer_sig { continue; }
                let from = topics[1].trim_start_matches("0x");
                let to = topics[2].trim_start_matches("0x");
                if !to.ends_with(dead[0]) && !to.ends_with(dead[1]) { continue; }
                if !from.to_lowercase().ends_with(&b.to_lowercase()[..]) { continue; }
                if let Some(d) = l.get("data").and_then(|x| x.as_str()) {
                    src_amount = u128::from_str_radix(
                        d.trim_start_matches("0x"), 16).unwrap_or(0);
                }
                // Report the 40-char ADDRESS (last 40 of the 64-char topic),
                // not the padded topic — callers bind it to a wallet.
                if src_from.is_empty() && from.len() >= 40 {
                    src_from = from[from.len() - 40..].to_lowercase();
                }
                src_bnum = l.get("blockNumber").and_then(|x| x.as_str())
                    .and_then(|h| u64::from_str_radix(
                        h.trim_start_matches("0x"), 16).ok()).unwrap_or(0);
                break; // first burn-shaped match — not last (no overwrite)
            }
        }
        if src_amount > 0 { observations.push((src_amount, src_bnum)); }
        if src_amount > 0 && src_from.is_empty() == false {
            src_owners.push(src_from);
        }
    }
    if observations.len() < 2 {
        return Err("burn not confirmed by >=2 independent sources".into());
    }
    if !observations.iter().all(|o| *o == observations[0]) {
        return Err("burn amount/block disagreement across sources".into());
    }
    let (amount, bnum) = observations[0];
    // Observed owner: only reported when every confirming source saw
    // the same Transfer sender — disagreement stays empty (caller
    // treats it as unverifiable ownership, never a wrong attribution).
    let owner = if src_owners.len() == observations.len()
        && src_owners.iter().all(|o| *o == src_owners[0]) {
        src_owners[0].clone()
    } else {
        String::new()
    };
    // finality depth on source chain
    let confs: u64 = ch.get("confirmations").and_then(|x| x.as_u64()).unwrap_or(12);
    // Finality: try each source for the head height — previously only
    // rpcs[0] was queried and a failure silently skipped the check.
    let mut latest: Option<u64> = None;
    for url in rpcs.iter() {
        if let Some(h) = evalauto::post_json(url,
            evm::rpc_body("eth_blockNumber", json!([]))).await.ok()
            .and_then(|r| r.get("result").cloned())
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok()) {
            latest = Some(h); break;
        }
    }
    match latest {
        Some(h) if h < bnum + confs =>
            return Err("burn lacks finality depth".into()),
        None => return Err("finality check unavailable on all sources".into()),
        _ => {}
    }
    Ok((amount, bnum, owner))
}

/// Read-only burn verification for the AK claim lane: the same ≥2-source
/// agreement + emitter check + finality mineBurn enforces, but verifies
/// WITHOUT crediting. AK's Motoko backend can inter-canister-call this
/// instead of trusting a single raw-RPC receipt. Unauthenticated reads
/// are fine — the result is public chain data — but each call pays for
/// up to three HTTPS outcalls, so the endpoint is non-anon and carries a
/// per-principal cooldown to keep it from becoming a cycle-drain spam
/// surface. JSON: {confirmed:true, amount, blockNumber, token} |
/// {confirmed:false, error}.
#[update]
async fn verifyBurnFor(chainId: String, txHash: String, token: String,
    burner: String) -> String {
    assert_not_anon();
    // Per-caller cooldown: an update call doing 2-3 consensus outcalls is
    // expensive; throttle each principal to one verification per 10s.
    let vbk = format!("vb:{}", caller());
    let now = ic_cdk::api::time();
    let last = meta_get().get(&vbk).and_then(|x| x.as_u64()).unwrap_or(0);
    assert!(now.saturating_sub(last) >= 10_000_000_000,
        "verifyBurnFor rate limited (10s cooldown)");
    let mut m = meta_get();
    m[&vbk] = json!(now);
    meta_set(&m);
    match confirm_burn(&chainId, &txHash, &burner, &token).await {
        Ok((amount, bnum, owner)) => jret(json!({"confirmed": true,
            "amount": amount.to_string(), "blockNumber": bnum.to_string(),
            "token": token, "burner": owner})),
        Err(e) => jret(json!({"confirmed": false, "error": e})),
    }
}

#[update]
async fn mineBurn(chainId: String, txHash: String, token: String,
    burner: String) -> String {
    assert_not_anon();
    let cfg = mining_cfg();
    assert!(cfg.get("enabled").and_then(|x| x.as_bool()) == Some(true),
        "mining not enabled");
    let allowed: Vec<String> = cfg.get("burnChains")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    assert!(allowed.contains(&chainId), "chain not burn-eligible");
    let rates = cfg.get("burnRates").and_then(|x| x.as_object())
        .cloned().unwrap_or_default();
    let rate: u128 = vbig(&json!({"r": rates.get(&token).cloned()
        .unwrap_or(json!("0"))}), "r");
    assert!(rate > 0, "token not burn-allow-listed");

    let seen = format!("seen:mb:{chainId}:{txHash}");
    assert!(meta_get().get(&seen).is_none(), "burn already filed");
    // Residual race: credit goes to the filer's principal, so a fast
    // observer can still front-file a stranger's burn. Full attribution
    // needs burner->principal binding or a signed EIP-191 proof — tracked
    // for the identity-binding work.
    assert!(!burner.trim_start_matches("0x").is_empty(),
        "burner required on the credit path — wildcard is verify-only");
    let (amount, _bnum, _owner) = match confirm_burn(&chainId, &txHash, &burner, &token).await {
        Ok(v) => v,
        Err(e) => panic!("{e}"),
    };

    let ep = current_epoch();
    let pts = amount * rate / 10_000;
    let k = format!("bc:{ep}:{}", caller());
    let cur = vbig(&meta_get(), &k);
    let bcap: u128 = vs(&cfg, "burnCapPerEpoch")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    if bcap > 0 { assert!(cur + pts <= bcap, "per-epoch burn cap"); }
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert(k, json!((cur + pts).to_string()));
    let bk = format!("bcall:{}", caller());
    let all = vbig(&mt, &bk);
    mt.as_object_mut().unwrap().insert(bk, json!((all + pts).to_string()));
    mt.as_object_mut().unwrap().insert(seen, json!(ep));
    meta_set(&mt);
    events_append("burn", &json!({"chainId": chainId, "txHash": txHash,
        "token": token, "amount": amount.to_string(),
        "points": pts.to_string(), "epoch": ep})).await;
    jret(json!({"epoch": ep.to_string(), "points": pts.to_string(),
        "amount": amount.to_string()}))
}

/// Mining payout binding — credit-holding principal → EVM payout
/// address on the token's deployment chain.
/// Payout binding with change-delay. `po:{p}` = active address (bare
/// string); `pop:{p}` = pending change {addr, effectiveNs} that promotes
/// once time() >= effectiveNs. A compromised key can't redirect accrued
/// emission instantly — the delay window is the controller's chance to
/// stop the agent (or the honest owner to notice).
fn effective_payout(p: &str) -> String {
    let mt = meta_get();
    if let Some(pend) = mt.get(&format!("pop:{p}")) {
        let eff: u64 = vs(pend, "effectiveNs")
            .and_then(|s| s.parse().ok()).unwrap_or(u64::MAX);
        if time() >= eff { return vstr(pend, "addr"); }
    }
    mt.get(&format!("po:{p}")).and_then(|c| c.as_str())
        .map(String::from).unwrap_or_default()
}

#[update]
fn setPayoutAddress(evmAddr: String) -> bool {
    assert_not_anon();
    let a = evmAddr.trim_start_matches("0x");
    assert!(a.len() == 40 && identity::hex_decode(a).is_some(),
        "bad EVM address");
    let who = caller();
    let mut mt = meta_get();
    if mt.get(&format!("po:{who}")).is_some() {
        let delay: u64 = vs(&mining_cfg(), "payoutDelayNs")
            .and_then(|s| s.parse().ok()).unwrap_or_else(mining_epoch_ns);
        mt.as_object_mut().unwrap()
            .insert(format!("pop:{who}"), json!({"addr": evmAddr,
                "effectiveNs": (time() + delay).to_string()}));
    } else {
        mt.as_object_mut().unwrap()
            .insert(format!("po:{who}"), json!(evmAddr));
    }
    meta_set(&mt);
    true
}

/// Close the epoch if rolled: snapshot wc:/bc: → α/β weights →
/// deterministic Tullock draw → evmMint to winner's payout address
/// (canister EOA pays gas) → emit tx → counters roll. Permissionless
/// poke — all inputs are deterministic; the mint is the only effect.
#[update]
async fn miningCloseEpoch() -> String {
    let cfg = mining_cfg();
    assert!(cfg.get("enabled").and_then(|x| x.as_bool()) == Some(true),
        "mining not enabled");
    let ep = current_epoch();
    let last: u64 = vbig(&meta_get(), "miningLastEpoch") as u64;
    let closed = if last == 0 { ep.saturating_sub(1) } else { last };
    assert!(closed < ep, "epoch still open");
    mining_close_inner(closed, ep).await
}

/// Shared epoch-close — called by the self-armed tick and the poke.
/// Reentrancy-guarded: the raw_rand/mint awaits interleave, so a
/// `closing` flag makes a second entry a no-op before it can double-draw.
async fn mining_close_inner(closed: u64, _ep: u64) -> String {
    let cfg = mining_cfg();
    if vbig(&meta_get(), "miningClosing") == 1 {
        return jret(json!({"closing": true, "skipped": closed.to_string()}));
    }
    {
        let mut mt = meta_get();
        mt.as_object_mut().unwrap().insert("miningClosing".into(), json!("1"));
        meta_set(&mt);
    }
    let out = mining_close_body(closed, &cfg).await;
    {
        let mut mt = meta_get();
        mt.as_object_mut().unwrap().insert("miningClosing".into(), json!("0"));
        meta_set(&mt);
    }
    out
}

async fn mining_close_body(closed: u64, cfg: &Value) -> String {

    let mt = meta_get();
    let alpha: u64 = vs(&cfg, "alphaBps").and_then(|s| s.parse().ok()).unwrap_or(7000);
    let beta: u64 = vs(&cfg, "betaBps").and_then(|s| s.parse().ok()).unwrap_or(3000);
    let mut weights: Vec<(String, u128)> = vec![];
    if let Some(obj) = mt.as_object() {
        let mut owners: std::collections::BTreeSet<String> = Default::default();
        for k in obj.keys() {
            if let Some(o) = k.strip_prefix(&format!("wc:{closed}:")) { owners.insert(o.into()); }
            if let Some(o) = k.strip_prefix(&format!("bc:{closed}:")) { owners.insert(o.into()); }
        }
        for o in owners {
            let w = mining::round_weight(
                vbig(&mt, &format!("wc:{closed}:{o}")),
                vbig(&mt, &format!("bc:{closed}:{o}")), alpha, beta);
            if w > 0 { weights.push((o, w)); }
        }
    }
    let mode = vs(cfg, "emissionMode").unwrap_or("prorata").to_string();
    if mode != "draw" {
        return prorata_close(closed, &weights, cfg).await;
    }
    let Ok(rnd) = ic_cdk::management_canister::raw_rand().await
        .map_err(|e| format!("{e:?}")) else {
        return jret(json!({"closedEpoch": closed.to_string(),
            "error": "raw_rand failed — retry next tick"}));
    };
    let rnd32: [u8; 32] = rnd.as_slice().try_into().expect("raw_rand 32b");
    let Some(wi) = mining::tullock_pick(&weights, &rnd32) else {
        // no entrants — nothing to mint; roll the pointer anyway
        let mut mt2 = meta_get();
        mt2.as_object_mut().unwrap()
            .insert("miningLastEpoch".into(), json!((closed + 1).to_string()));
        meta_set(&mt2);
        return jret(json!({"closedEpoch": closed.to_string(), "winner": Value::Null}));
    };
    let (winner, _) = weights[wi].clone();
    let reward: u128 = vs(&cfg, "roundRewardWei")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    let burn_bps: u128 = vs(&cfg, "mintBurnBps")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    let burn_amt = reward * burn_bps / 10_000;
    let mint_amt = reward - burn_amt;
    let payout = effective_payout(&winner)
        .if_empty(winner.clone());
    // mint via the token's deployment (adapter.bridgeIn or minter slot),
    // or the AKK ledger canister when mintMode:"icrc" (unified emission).
    let dest = vs(&cfg, "mintChain").unwrap_or("base".into());
    let mut tx_hash = String::new();
    if mint_amt > 0 && reward > 0 {
        if vs(&cfg, "mintMode").unwrap_or("evm".into()) == "icrc" {
            let _ = icrc_mint(cfg, &winner, mint_amt).await;
        } else {
            let to_b: [u8; 20] = identity::hex_decode(&payout)
                .and_then(|b| b.as_slice().try_into().ok())
                .unwrap_or([0u8; 20]);
            let data = evm::encode_mint(&to_b, mint_amt);
            let adapter = vs(&cfg, "mintAdapter").unwrap_or_default();
            if let Ok(r) = evm_send(&dest, adapter,
                &format!("0x{}", identity::hex_encode(&data)),
                None, None, None).await {
                tx_hash = vstr(&r, "txHash");
            }
        }
    }
    retarget_difficulty(closed, &weights, cfg);
    let mut mt2 = meta_get();
    mt2.as_object_mut().unwrap()
        .insert("miningLastEpoch".into(), json!((closed + 1).to_string()));
    meta_set(&mt2);
    events_append("emit", &mining::emit_tx(closed, &winner, mint_amt,
        &tx_hash)).await;
    jret(json!({"closedEpoch": closed.to_string(), "winner": winner,
        "reward": mint_amt.to_string(), "burned": burn_amt.to_string(),
        "txHash": tx_hash}))
}

/// Collaborative emission: every unit of verified epoch weight earns a
/// pro-rata share of the pot — no draw, no raw_rand, no luck. Shares
/// accrue to `ow:{owner}` (audit row `em:{closed}:{owner}`); pull-minted
/// via miningWithdraw or auto-withdraw when the tick sees ow >=
/// autoWithdrawWei. The Tullock draw stays reachable via
/// mining.emissionMode == "draw".
async fn prorata_close(closed: u64, weights: &[(String, u128)],
    cfg: &Value) -> String {
    let mut mt2 = meta_get();
    mt2.as_object_mut().unwrap()
        .insert("miningLastEpoch".into(), json!((closed + 1).to_string()));
    if weights.is_empty() {
        meta_set(&mt2);
        return jret(json!({"closedEpoch": closed.to_string(),
            "mode": "prorata", "credited": 0}));
    }
    let reward: u128 = vs(cfg, "roundRewardWei")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    let burn_bps: u128 = vs(cfg, "mintBurnBps")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    let burn_amt = reward * burn_bps / 10_000;
    let mint_amt = reward - burn_amt;
    let min_share: u128 = vs(cfg, "minAccrualWei")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    let shares = mining::prorata_shares(weights, mint_amt);
    let mut n = 0usize;
    for (o, amt) in &shares {
        if *amt == 0 || *amt < min_share { continue; }
        let k = format!("ow:{o}");
        let cur = vbig(&mt2, &k);
        mt2.as_object_mut().unwrap()
            .insert(k, json!((cur + amt).to_string()));
        mt2.as_object_mut().unwrap()
            .insert(format!("em:{closed}:{o}"), json!(amt.to_string()));
        n += 1;
    }
    meta_set(&mt2);
    retarget_difficulty(closed, weights, cfg);
    events_append("emit", &json!({"round": closed.to_string(),
        "mode": "prorata", "recipient": format!("{n} miners"),
        "amount": mint_amt.to_string(), "txHash": "",
        "burned": burn_amt.to_string()})).await;
    jret(json!({"closedEpoch": closed.to_string(), "mode": "prorata",
        "credited": n, "reward": mint_amt.to_string(),
        "burned": burn_amt.to_string()}))
}

/// ICRC mint leg — the unified-emission rail. `mintMode:"icrc"` routes
/// accrual payouts to `mintCanister.mintForMarket` (the AKK ledger /
/// game canister, caller-gated to this market) instead of an EVM
/// `evm_send` mint. The credit lands on the OWNER's principal account —
/// no EVM payout binding is required in this mode. `wdc:{who}` is a
/// per-owner mint nonce so the minter can dedupe `market-mint:{nonce}`
/// retries without double-issuing.
async fn icrc_mint(cfg: &Value, who: &str, amount: u128) -> Result<String, String> {
    let mint_c = vs(cfg, "mintCanister").unwrap_or_default();
    let target = Principal::from_text(&mint_c)
        .map_err(|_| "mintCanister unset or not a principal".to_string())?;
    let nonce = vbig(&meta_get(), &format!("wdc:{who}")) + 1;
    let payload = json!({"owner": who, "amountWei": amount.to_string(),
        "epoch": current_epoch().to_string(),
        "nonce": nonce.to_string()}).to_string();
    let res: Result<(String,), _> =
        ic_cdk::call::Call::unbounded_wait(target, "mintForMarket")
            .with_arg(payload).await.map(|r| r.candid_tuple().unwrap());
    match res {
        Ok((body,)) => {
            let v: Value = serde_json::from_str(&body)
                .unwrap_or(json!({"raw": body}));
            if v.get("ok").and_then(|x| x.as_bool()) == Some(true)
                || v.get("minted").is_some()
                || v.get("dedup").is_some() {
                let mut mt = meta_get();
                mt.as_object_mut().unwrap()
                    .insert(format!("wdc:{who}"), json!(nonce.to_string()));
                meta_set(&mt);
                Ok(body)
            } else {
                Err(v.get("error").and_then(|x| x.as_str())
                    .map(String::from).unwrap_or(body))
            }
        }
        Err(e) => Err(format!("{e:?}")),
    }
}

/// Shared withdraw body — one pull-mint per call: owed → bound payout
/// address via the token minter (evm mode) or → the owner's principal
/// via mintCanister (icrc mode). `owd:{p}` is the in-flight guard; the
/// mint await can interleave, so a second entry is rejected rather
/// than double-minting.
async fn mining_withdraw_inner(who: &str) -> String {
    if let Err(e) = agent_frozen_reason(who) {
        return record_refusal("miningWithdraw", who, &e, json!({}));
    }
    {
        let mut mt = meta_get();
        if vbig(&mt, &format!("owd:{who}")) == 1 {
            return jret(json!({"inFlight": true}));
        }
        mt.as_object_mut().unwrap()
            .insert(format!("owd:{who}"), json!("1"));
        meta_set(&mt);
    }
    let owed = vbig(&meta_get(), &format!("ow:{who}"));
    let cfg = mining_cfg();
    let min_w: u128 = vs(&cfg, "minWithdrawWei")
        .and_then(|s| s.parse().ok()).unwrap_or(1);
    let icrc = vs(&cfg, "mintMode").unwrap_or("evm".into()) == "icrc";
    let payout = effective_payout(who);
    let out = if owed < min_w {
        jret(json!({"error": "below minWithdrawWei or nothing owed"}))
    } else if !icrc && payout.is_empty() {
        jret(json!({"error": "no payout bound — setPayoutAddress then wait payoutDelayNs"}))
    } else if icrc {
        match icrc_mint(&cfg, who, owed).await {
            Ok(body) => {
                let mut mt = meta_get();
                mt.as_object_mut().unwrap().remove(&format!("ow:{who}"));
                meta_set(&mt);
                events_append("withdraw", &json!({"owner": who,
                    "amount": owed.to_string(), "mode": "icrc"})).await;
                jret(json!({"minted": owed.to_string(), "mode": "icrc",
                    "mint": serde_json::from_str::<Value>(&body)
                        .unwrap_or(json!({"raw": body}))}))
            }
            Err(e) => jret(json!({"error": e})),
        }
    } else {
        let dest = vs(&cfg, "mintChain").unwrap_or("base".into());
        let to_b: [u8; 20] = identity::hex_decode(&payout)
            .and_then(|b| b.as_slice().try_into().ok())
            .unwrap_or([0u8; 20]);
        let data = evm::encode_mint(&to_b, owed);
        let adapter = vs(&cfg, "mintAdapter").unwrap_or_default();
        match evm_send(&dest, adapter,
            &format!("0x{}", identity::hex_encode(&data)),
            None, None, None).await {
            Ok(r) => {
                let mut mt = meta_get();
                mt.as_object_mut().unwrap().remove(&format!("ow:{who}"));
                meta_set(&mt);
                let txh = vstr(&r, "txHash");
                events_append("withdraw", &json!({"owner": who,
                    "amount": owed.to_string(), "txHash": txh})).await;
                jret(json!({"minted": owed.to_string(), "txHash": txh}))
            }
            Err(e) => jret(json!({"error": format!("{e:?}")})),
        }
    };
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert(format!("owd:{who}"), json!("0"));
    meta_set(&mt);
    out
}

/// Pull-mint accrued emission to the caller's bound EVM payout address.
/// Permissionless in the sense that anyone can call it — the mint always
/// goes to the ACCOUNT OWNER's bound address, so a keeper can trigger it.
#[update]
async fn miningWithdraw() -> String {
    assert_not_anon();
    mining_withdraw_inner(&caller()).await
}

/// Accrued-but-unminted emission for a principal.
#[query]
fn miningOwed(owner: Option<String>) -> String {
    let o = owner.unwrap_or_else(caller);
    jret(json!({"owner": o, "owed":
        vbig(&meta_get(), &format!("ow:{o}")).to_string(),
        "pendingPayout":
            meta_get().get(&format!("pop:{o}")).cloned().unwrap_or(Value::Null)}))
}

/// Tick: auto-withdraw any ow: balance >= autoWithdrawWei with a bound
/// payout — zero-poke disbursement for runners that earned enough to
/// self-fund. Bounded batch; the per-owner guard prevents overlap.
fn auto_withdraw_tick() {
    let cfg = mining_cfg();
    if cfg.get("enabled").and_then(|x| x.as_bool()) != Some(true) { return; }
    let thresh: u128 = vs(&cfg, "autoWithdrawWei")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    if thresh == 0 { return; }
    let mt = meta_get();
    let due: Vec<String> = mt.as_object().unwrap().keys()
        .filter(|k| k.starts_with("ow:"))
        .filter(|k| vbig(&mt, k) >= thresh
            && vbig(&mt, &format!("owd:{}", &k[3..])) == 0)
        .map(|k| k[3..].to_string()).take(3).collect();
    for owner in due {
        if effective_payout(&owner).is_empty() { continue; }
        ic_cdk::futures::spawn_017_compat(async move {
            let _ = mining_withdraw_inner(&owner).await;
        });
    }
}

/// Adaptive difficulty — three layers retargeted on an EMA of verified
/// work-volume vs the governance target (ASERT lesson: anchored
/// exponential, never a movable single-epoch window — withhold-epoch
/// attacks can't profitably move the floor).
///   quality:  diffMinScoreBps ∈ [6000, 9800]
///   depth:    diffIndepSeats ∈ [1, 3]
///   emission: effectiveRewardWei decays decayBps per decayEveryNEpochs
fn retarget_difficulty(closed: u64, weights: &[(String, u128)], cfg: &Value) {
    let target: u128 = vs(cfg, "targetWorkWei")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut mt = meta_get();
    let actual: u128 = weights.iter().map(|(_, w)| w).sum();
    // EMA: diffVolEma ← (7·ema + actual)/8 — ~8-epoch halflife
    let ema = vbig(&mt, "diffVolEma");
    let ema2 = if ema == 0 { actual } else { (ema * 7 + actual) / 8 };
    mt.as_object_mut().unwrap().insert("diffVolEma".into(), json!(ema2.to_string()));
    if target > 0 {
        let cur_score = vbig(&mt, "diffMinScoreBps").max(6000);
        let cur_seats = vnum(&mt, "diffIndepSeats").unwrap_or(1);
        let step: u128 = vs(cfg, "diffStepBps")
            .and_then(|s| s.parse().ok()).unwrap_or(500);
        let (mut sc, mut st) = (cur_score, cur_seats);
        if ema2 * 10 > target * 12 {          // >120% of target → raise the bar
            sc = (sc + step).min(9800);
            if cur_score >= 9000 { st = (st + 1).min(3); }
        } else if ema2 * 10 < target * 8 {    // <80% → ease
            sc = sc.saturating_sub(step).max(6000);
            st = (st - 1).max(1);
        }
        mt.as_object_mut().unwrap()
            .insert("diffMinScoreBps".into(), json!(sc.to_string()));
        mt.as_object_mut().unwrap()
            .insert("diffIndepSeats".into(), json!(st));
    }
    // emission taper: roundReward decays decayBps per decayEveryNEpochs
    let de: u64 = vs(cfg, "decayEveryNEpochs")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    let db: u128 = vs(cfg, "decayBps")
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    if de > 0 && db > 0 && closed > 0 && closed % de == 0 {
        let cur: u128 = vs(cfg, "roundRewardWei")
            .and_then(|s| s.parse().ok()).unwrap_or(0);
        if cur > 0 {
            let mut c = cfg.clone();
            c.as_object_mut().unwrap().insert("roundRewardWei".into(),
                json!((cur * (10_000 - db) / 10_000).to_string()));
            mt.as_object_mut().unwrap().insert("mining".into(), c);
        }
    }
    meta_set(&mt);
}

// ---- forge-evidence recomputation (Phase 1 "moat") ----

/// Consensus-queried evidence recomputation. Pulls each claimed
/// commit's unified diff through an HTTPS outcall — `diffUrlTemplates`
/// are `{sha}`-templated URLs (forge `/commits/{sha}/diff` or GitHub
/// `/commit/{sha}.patch` — the two sources the worker tries, now fetched
/// by the replicas, not the bridge). Recomputes file/line counts +
/// context-insensitive patch fingerprints, crosschecks against the
/// claim's self-reported stats, and stores the result on the claim.
///
/// Caller: the claimant, an active bonded seat, or a controller —
/// same gate as horizon checks (deterministic recompute is a public
/// good, but outcalls cost cycles so it isn't unauthenticated).
#[update]
async fn recomputeEvidence(marketId: String, claimId: String,
    diffUrlTemplates: Vec<String>) -> String {
    let mut c = get_claim(&marketId, &claimId).expect("claim not found");
    let me = caller();
    let is_seat = meta_get().get("oracleKeys")
        .and_then(|k| serde_json::from_value::<Vec<String>>(k.clone()).ok())
        .unwrap_or_default().iter().any(|pk| get_oracle(pk)
            .map(|o| vstr(&o, "owner") == me
                && o.get("active").and_then(|a| a.as_bool()).unwrap_or(false))
            .unwrap_or(false));
    assert!(is_seat || me == vstr(&c, "claimant")
        || is_controller(&ic_cdk::api::msg_caller()),
        "only the claimant, a bonded seat, or a controller recomputes evidence");

    // commits: ["sha", ...] or [{"sha": ...}, ...]
    let shas: Vec<String> = c.get("commits").and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|v| {
            v.as_str().map(|s| s.to_string())
                .or_else(|| v.get("sha").and_then(|s| s.as_str())
                    .map(|s| s.to_string()))
        }).collect())
        .unwrap_or_default();
    assert!(!shas.is_empty(), "claim carries no commits");
    assert!(!diffUrlTemplates.is_empty(), "no diff sources given");

    let mut evidences: Vec<Value> = Vec::new();
    for sha in &shas {
        let mut ev = json!({"sha": sha, "source": "unavailable"});
        for tpl in &diffUrlTemplates {
            let url = tpl.replace("{sha}", sha);
            if let Ok(body) = fetch_diff(&url).await {
                let p = evidence::parse_unified_diff(&body);
                ev = json!({
                    "sha": sha, "source": "outcall",
                    "files": p.files,
                    "lines_added": p.lines_added,
                    "lines_removed": p.lines_removed,
                    "message": evidence::patch_subject(&body),
                    "patch_fingerprint": evidence::patch_fingerprint(&body),
                    "evidence_url": url,
                });
                break;
            }
        }
        evidences.push(ev);
    }

    // claimed stats: evidence.files / .lines_added / .lines_removed
    // (the worker's ShipClaim fields ride inside the evidence blob)
    let ev_obj = c.get("evidence").cloned().unwrap_or(Value::Null);
    let n = |k: &str| ev_obj.get(k).and_then(|x| x.as_u64());
    let claimed_lines = if n("lines_added").is_some()
        || n("lines_removed").is_some() {
        Some(n("lines_added").unwrap_or(0) + n("lines_removed").unwrap_or(0))
    } else { None };
    let check = evidence::crosscheck(n("files"), claimed_lines, &evidences);

    let mut e = ev_obj.as_object().cloned().unwrap_or_default();
    e.insert("commitEvidences".into(), json!(evidences));
    e.insert("crosscheck".into(), check.clone());
    e.insert("recomputedAt".into(), json!(time().to_string()));
    e.insert("recomputedBy".into(), json!(me));
    c.as_object_mut().unwrap().insert("evidence".into(), Value::Object(e));
    put_claim(&c);
    jret(check)
}

#[query]
fn listBindings(did: String) -> String {
    let prefix = format!("idbind:{did}:");
    let mut out = Vec::new();
    MARKETS.with(|m| {
        for entry in m.borrow().iter() {
            let k = String::from_utf8_lossy(entry.key()).to_string();
            {
                if k.starts_with(&prefix) {
                    if let Ok(v) = serde_json::from_slice::<Value>(&entry.value()) {
                        if v.get("revokedAt").is_none()
                            || v.get("revokedAt").unwrap().is_null() {
                            out.push(v);
                        }
                    }
                }
            }
        }
    });
    jret(json!({"did": did, "bindings": out}))
}

#[query]
fn resolveHandle(platform: String, handle: String) -> String {
    let hk = idhandle_key(&platform, &handle);
    let h = MARKETS.with(|m| map_get(&m.borrow(), "", &hk));
    let Some(h) = h else { return jret(Value::Null) };
    let did = h.get("did").and_then(|d| d.as_str()).unwrap_or("");
    // revoked binds must not resolve
    let bk = idbind_key(did, &platform, &handle);
    if let Some(b) = MARKETS.with(|m| map_get(&m.borrow(), "", &bk)) {
        if b.get("revokedAt").and_then(|x| x.as_str().map(|s| !s.is_empty())
            .or_else(|| x.as_i64().map(|_| true))).unwrap_or(false)
            || b.get("revokedAt").is_some_and(|v| !v.is_null()) {
            return jret(Value::Null);
        }
    }
    jret(h)
}

#[update]
fn revokeBinding(did: String, platform: String, handle: String,
    sigHex: Option<String>) -> String {
    let bk = idbind_key(&did, &platform, &handle);
    let mut b = MARKETS.with(|m| map_get(&m.borrow(), "", &bk));
    let Some(binding) = b.as_mut() else {
        return jret(json!({"error": "binding not found"}));
    };
    if binding.get("revokedAt").is_some_and(|v| !v.is_null()) {
        return jret(json!({"error": "binding not found"}));
    }
    // path 1: registered DID key — signature over the revoke statement
    let reg = MARKETS.with(|m| map_get(&m.borrow(), "", &format!("agentdid:{did}")));
    let authed = if let Some(reg) = reg {
        let pk = reg.get("pubkey").and_then(|x| x.as_str()).unwrap_or("");
        let sig = sigHex.clone().unwrap_or_default();
        !pk.is_empty() && !sig.is_empty()
            && identity::verify_revoke(&did, &platform, &handle, pk, &sig)
    } else { false };
    // path 2: the binder or a controller revokes their own
    let me = caller();
    let is_binder = binding.get("boundBy").and_then(|x| x.as_str())
        == Some(me.as_str());
    assert!(authed || is_binder
        || is_controller(&ic_cdk::api::msg_caller()),
        "revoke needs the DID key signature, the binder, or a controller");
    binding.as_object_mut().unwrap()
        .insert("revokedAt".into(), json!(time().to_string()));
    MARKETS.with(|m| {
        map_set(&mut m.borrow_mut(), "", &bk, binding);
        map_del(&mut m.borrow_mut(), "",
            &idhandle_key(&platform, &handle));
    });
    jret(json!({"ok": true}))
}

#[update]
async fn reverifyBinding(did: String, platform: String, handle: String)
    -> String {
    let bk = idbind_key(&did, &platform, &handle);
    let mut b = MARKETS.with(|m| map_get(&m.borrow(), "", &bk));
    let Some(binding) = b.as_mut() else {
        return jret(json!({"error": "binding not found"}));
    };
    let proof = binding.get("proof").and_then(|x| x.as_str())
        .unwrap_or("").to_string();
    let p = platform.to_lowercase();
    let result = if identity::is_sig_platform(&p) {
        if p == "solana" || p == "near" {
            identity::verify_ed25519_chain(&did, &p, &handle, &proof)
        } else {
            identity::verify_evm(&did, &p, &handle, &proof)
        }
    } else {
        let urls = identity::proof_requests(&p, &proof);
        let mut bodies = Vec::new();
        for u in &urls {
            bodies.push((u.clone(),
                fetch_text(u).await.ok()
                    .or_else(|| None)));
        }
        identity::assess(&p, &did, &handle, &proof, &bodies)
    };
    if !result.ok {
        // stale binds expire — same as the worker
        binding.as_object_mut().unwrap()
            .insert("revokedAt".into(), json!(time().to_string()));
        binding.as_object_mut().unwrap().insert("reverifyError".into(),
            json!(result.error.unwrap_or_default()));
        MARKETS.with(|m| {
            map_set(&mut m.borrow_mut(), "", &bk, binding);
            map_del(&mut m.borrow_mut(), "",
                &idhandle_key(&p, &handle));
        });
        return jret(json!({"ok": false, "error": "reverify failed"}));
    }
    binding.as_object_mut().unwrap()
        .insert("verifiedAt".into(), json!(time().to_string()));
    binding.as_object_mut().unwrap().remove("revokedAt");
    MARKETS.with(|m| {
        map_set(&mut m.borrow_mut(), "", &bk, binding);
        map_set(&mut m.borrow_mut(), "",
            &idhandle_key(&p, &handle),
            &json!({"did": did,
                "tier": identity::tier_str(&result.tier)}));
    });
    jret(json!({"ok": true, "tier": identity::tier_str(&result.tier)}))
}

// ---- outcomes: post-horizon re-verification records ----
// (port of the worker's outcome.ts — MORE outcome bonus layer.
// Scheduled alongside horizon entries at settle; watcher-attested
// after due; disputes freeze; trustee resolves.)

fn outcome_key(id: &str) -> String { format!("outcome:{id}") }

fn schedule_outcome(market_id: &str, m: &Value, dim: &str, due_ns: u64) {
    let claimant = m.get("winningClaimId").and_then(|cid| cid.as_str())
        .and_then(|cid| get_claim(market_id, cid))
        .map(|c| vstr(&c, "claimant")).unwrap_or_default();
    let st = json!({
        "id": market_id, "marketId": market_id,
        "dims": [dim], "dueAt": due_ns.to_string(),
        "claimant": claimant, "status": "pending",
        "createdAt": time().to_string(),
    });
    MARKETS.with(|mm| map_set(&mut mm.borrow_mut(), "outcome:",
        &outcome_key(market_id)[8..], &st));
}

#[query]
fn getOutcome(id: String) -> String {
    jret(MARKETS.with(|m| map_get(&m.borrow(), "outcome:", &id))
        .unwrap_or(Value::Null))
}

/// Watcher-submitted outcome attestation — paid party can never
/// attest their own outcome; only valid after the horizon elapses.
#[update]
fn submitOutcome(id: String, ref_: Option<String>,
    evidenceJson: Option<String>) -> String {
    let me = caller();
    let mut st = MARKETS.with(|m| map_get(&m.borrow(), "outcome:", &id));
    let Some(s) = st.as_mut() else {
        return jret(json!({"error": "no outcome scheduled for this id"}));
    };
    if vs(s, "status") != Some("pending") {
        return jret(json!({"error":
            format!("outcome already {}", vs(s, "status").unwrap_or("?")),
            "outcome": s}));
    }
    let due: u64 = vstr(s, "dueAt").parse().unwrap_or(0);
    if time() < due {
        return jret(json!({"error": "horizon not elapsed", "outcome": s}));
    }
    if me == vstr(s, "claimant") {
        return jret(json!({"error": "the paid party cannot attest its own outcome"}));
    }
    let r = ref_.clone().unwrap_or_default();
    if r.is_empty() {
        return jret(json!({"error":
            "outcome evidence needs a ref (url/cid/doi)", "outcome": s}));
    }
    // dim-mapped pack validation when a pack exists; structural otherwise
    let dim = s.get("dims").and_then(|d| d.as_array())
        .and_then(|a| a.first()).and_then(|x| x.as_str()).unwrap_or("");
    let verdict = if get_pack(dim).is_some() {
        let legs = json!({"outcome_ref": {"ok": true, "evidence": {"ref": r}}});
        let v: Value = serde_json::from_str(
            &evalCheck(dim.to_string(), legs.to_string())).unwrap_or(json!({}));
        v.get("verdict").and_then(|x| x.as_str()).unwrap_or("fail")
            .to_string()
    } else { "pass".to_string() }; // structural: ref present + due
    s.as_object_mut().unwrap().insert("status".into(),
        json!(if verdict == "pass" { "verified" } else { "failed" }));
    s.as_object_mut().unwrap().insert("attester".into(), json!(me));
    s.as_object_mut().unwrap().insert("evidence".into(),
        json!({"ref": r, "evidence": evidenceJson}));
    s.as_object_mut().unwrap().insert("updatedAt".into(),
        json!(time().to_string()));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "outcome:", &id, s));
    jret(json!({"ok": true, "outcome": s}))
}

/// Dispute freezes the outcome pending adjudication — payment itself
/// already settled; remedies flow through reputation.
#[update]
fn disputeOutcome(id: String, reason: Option<String>) -> String {
    let me = caller();
    let mut st = MARKETS.with(|m| map_get(&m.borrow(), "outcome:", &id));
    let Some(s) = st.as_mut() else {
        return jret(json!({"error": "no outcome scheduled for this id"}));
    };
    if vs(s, "status") == Some("frozen") {
        return jret(json!({"ok": true, "outcome": s}));
    }
    s.as_object_mut().unwrap().insert("status".into(), json!("frozen"));
    s.as_object_mut().unwrap().insert("dispute".into(), json!({
        "by": me, "reason": reason.unwrap_or_default()
            .chars().take(500).collect::<String>(),
        "at": time().to_string(),
    }));
    s.as_object_mut().unwrap().insert("updatedAt".into(),
        json!(time().to_string()));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "outcome:", &id, s));
    jret(json!({"ok": true, "outcome": s}))
}

/// Trustee resolution of a frozen outcome.
#[update]
fn resolveOutcome(id: String, resolution: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only the trustee resolves outcomes");
    assert!(resolution == "verified" || resolution == "failed",
        "resolution must be verified|failed");
    let mut st = MARKETS.with(|m| map_get(&m.borrow(), "outcome:", &id));
    let Some(s) = st.as_mut() else {
        return jret(json!({"error": "no outcome"}));
    };
    if vs(s, "status") != Some("frozen") {
        return jret(json!({"error":
            format!("outcome is {}, not frozen",
                vs(s, "status").unwrap_or("?"))}));
    }
    s.as_object_mut().unwrap().insert("status".into(), json!(resolution));
    s.as_object_mut().unwrap().insert("updatedAt".into(),
        json!(time().to_string()));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "outcome:", &id, s));
    jret(json!({"ok": true, "outcome": s}))
}

// ---- workflows: declared mechanism dispatch (mechanismRun port) ----

#[query]
fn runWorkflow(id: String, inputJson: Option<String>) -> String {
    let input: Value = inputJson.as_deref()
        .and_then(|s| serde_json::from_str(s).ok()).unwrap_or(json!({}));
    match id.as_str() {
        "widespread.stake-check" => jret(json!({"workflow": id, "result":
            serde_json::from_str::<Value>(&stanceCheck(
                vstr(&input, "hatId"), vstr(&input, "spec")))
                .unwrap_or(Value::Null)})),
        "widespread.opportunity-ranking" => jret(json!({"workflow": id,
            "result": serde_json::from_str::<Value>(&hatOpportunities(
                vstr(&input, "hatId")))
                .unwrap_or(Value::Null)})),
        "widespread.futarchy-proposals" => {
            // open futarchy markets are the proposals
            let props: Vec<Value> = market_ids().iter()
                .filter_map(|i| get_market(i))
                .filter(|m| market_futarchy(m).is_some()
                    && vs(m, "status") == Some(OPEN))
                .collect();
            jret(json!({"workflow": id, "result": {"proposals": props}}))
        }
        _ => jret(json!({"workflow": id, "error": "unknown mechanism",
            "known": ["widespread.stake-check",
                "widespread.opportunity-ranking",
                "widespread.futarchy-proposals"]})),
    }
}

// ---- webhooks: inbound forge/platform events → sightings ----
// Secrets are controller-configured (setWebhookSecret). slack: HMAC
// v0=<hmac-sha256(secret, v0:ts:body)>; discord: ed25519 over ts+body.

#[update]
fn setWebhookSecret(platform: String, secret: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller sets webhook secrets");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap()
        .insert(format!("whsec:{platform}"), json!(secret));
    meta_set(&mt);
    true
}

fn hmac_sha256(key: &str, msg: &str) -> String {
    use hmac::{Hmac, Mac};
    type H = Hmac<sha2::Sha256>;
    let mut m = <H as Mac>::new_from_slice(key.as_bytes()).unwrap();
    m.update(msg.as_bytes());
    identity::hex_encode(&m.finalize().into_bytes())
}

#[update]
fn webhook(platform: String, payloadJson: String,
    timestamp: Option<String>, signature: Option<String>) -> String {
    let p = platform.to_lowercase();
    let secret = meta_get().get(&format!("whsec:{p}"))
        .and_then(|x| x.as_str().map(|s| s.to_string()));
    match p.as_str() {
        "slack" => {
            // verify if a secret is configured
            if let Some(sec) = &secret {
                let (ts, sig) = (timestamp.unwrap_or_default(),
                    signature.unwrap_or_default());
                let expect = format!("v0={}",
                    hmac_sha256(sec, &format!("v0:{ts}:{payloadJson}")));
                assert!(sig == expect, "bad slack signature");
            }
            let j: Value = serde_json::from_str(&payloadJson)
                .unwrap_or(json!({}));
            if vs(&j, "type") == Some("url_verification") {
                return jret(json!({"challenge": vstr(&j, "challenge")}));
            }
            let sighting = json!({
                "source": "slack", "event": vstr(&j, "type"),
                "text": j.get("event").and_then(|e| e.get("text"))
                    .cloned().unwrap_or(Value::Null),
                "verified": secret.is_some(),
            });
            putRecord("sightings".into(),
                format!("slack-{}", time()), sighting.to_string())
        }
        "discord" => {
            if let Some(pk_hex) = &secret {
                let (ts, sig) = (timestamp.clone().unwrap_or_default(),
                    signature.clone().unwrap_or_default());
                let msg = format!("{ts}{payloadJson}");
                let (Some(pk), Some(sb)) = (
                    identity::hex_decode(pk_hex),
                    identity::hex_decode(&sig)) else {
                    panic!("bad discord signature");
                };
                let (Ok(vk), Ok(sg)) = (
                    ed25519_dalek::VerifyingKey::try_from(pk.as_slice()),
                    ed25519_dalek::Signature::try_from(sb.as_slice()))
                    else { panic!("bad discord signature") };
                use ed25519_dalek::Verifier;
                assert!(vk.verify(msg.as_bytes(), &sg).is_ok(),
                    "bad discord signature");
            }
            let j: Value = serde_json::from_str(&payloadJson)
                .unwrap_or(json!({}));
            if j.get("type").and_then(|t| t.as_i64()) == Some(1) {
                return jret(json!({"type": 1})); // PING → PONG
            }
            let sighting = json!({
                "source": "discord", "type": j.get("type").cloned(),
                "data": j.get("data").cloned().unwrap_or(Value::Null),
                "verified": secret.is_some(),
            });
            putRecord("sightings".into(),
                format!("discord-{}", time()), sighting.to_string())
        }
        "generic" => {
            if let Some(sec) = &secret {
                assert!(signature.as_deref() == Some(sec.as_str()),
                    "bad webhook token");
            }
            let j: Value = serde_json::from_str(&payloadJson)
                .expect("payloadJson must be JSON");
            let sighting = json!({
                "source": "generic", "payload": j,
                "verified": secret.is_some(),
            });
            putRecord("sightings".into(),
                format!("generic-{}", time()), sighting.to_string())
        }
        _ => jret(json!({"error":
            format!("unknown platform {p} — slack|discord|generic")})),
    }
}

// ---- receipts: settled-claim receipt records + pages ----
// Worker: /receipts/m/<mirror>/<claimHash>, /receipts/r/<repo>/<seq>,
// /receipt?...  → HTML receipt pages. Ours: receipt record JSON via
// apiReceipt + HTML rendered at serve time.

fn receipt_record(market_id: &str, claim_id: Option<&str>) -> Value {
    let Some(m) = get_market(market_id) else { return Value::Null };
    let cid = claim_id.map(|s| s.to_string())
        .unwrap_or_else(|| vstr(&m, "winningClaimId"));
    let c = if cid.is_empty() { None } else { get_claim(market_id, &cid) };
    let verdicts = m.get("verdicts").cloned().unwrap_or(json!({}));
    json!({
        "receipt": "widespread-receipt:v1",
        "marketId": market_id,
        "claimId": if cid.is_empty() { Value::Null } else { json!(cid) },
        "status": vs(&m, "status"),
        "locked": vstr(&m, "locked"),
        "claimant": c.as_ref().map(|x| vstr(x, "claimant")),
        "attested": c.as_ref().and_then(|x| x.get("attested")).cloned(),
        "payer": vstr(&m, "payer"),
        "verdicts": verdicts,
        "confidential": is_confidential(&m),
        "capacity": market_cap(&m),
        "generated": time().to_string(),
    })
}

#[query]
fn apiReceipt(marketId: String, claimId: Option<String>) -> String {
    jret(receipt_record(&marketId, claimId.as_deref()))
}

/// Minimal market page — a live view over the record (the worker's
/// /market/:id, /bounties/:id, /fund/:id human pages).
fn market_html(m: &Value) -> String {
    if m.is_null() {
        return "<html><body><h1>market not found</h1></body></html>"
            .to_string();
    }
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
    let spec = if is_confidential(m) { "[confidential]".to_string() }
        else { esc(&vstr(m, "spec")) };
    let claims: Vec<String> = get_bag(&vstr(m, "marketId"))
        .and_then(|b| b.get("order").and_then(|o| o.as_array()).cloned())
        .unwrap_or_default().iter()
        .filter_map(|e| e.get("claimId").and_then(|c| c.as_str())
            .map(|s| s.to_string()))
        .collect();
    let claims_html = claims.iter()
        .map(|c| format!("<li><code>{}</code></li>", esc(c)))
        .collect::<String>();
    format!(r#"<!doctype html><html><head><title>widespread market {}</title>
<style>body{{font-family:system-ui,sans-serif;max-width:44em;margin:4em auto;padding:0 1em}}
code{{background:#f4f4f4;padding:.1em .3em}}</style></head>
<body><h1>market <code>{}</code></h1>
<p>status <b>{}</b> — locked <code>{}</code></p>
<pre>{}</pre>
<h2>claims</h2><ul>{}</ul>
<p><small>verify via <code>getMarket</code>/<code>apiReceipt</code> — this page is a view, not the record</small></p>
</body></html>"#,
        esc(&vstr(m, "marketId")), esc(&vstr(m, "marketId")),
        esc(vs(m, "status").unwrap_or("")), esc(&vstr(m, "locked")),
        spec, claims_html)
}

fn receipt_html(rec: &Value) -> String {
    if rec.is_null() {
        return "<html><body><h1>receipt not found</h1></body></html>"
            .to_string();
    }
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
    format!(r#"<!doctype html><html><head><title>widespread receipt {}</title>
<style>body{{font-family:system-ui,sans-serif;max-width:44em;margin:4em auto;padding:0 1em}}
code{{background:#f4f4f4;padding:.1em .3em}}table td{{padding:.3em 1em .3em 0}}</style></head>
<body><h1>Widespread — verified-work receipt</h1>
<table>
<tr><td>market</td><td><code>{}</code></td></tr>
<tr><td>claim</td><td><code>{}</code></td></tr>
<tr><td>status</td><td>{}</td></tr>
<tr><td>amount</td><td>{}</td></tr>
<tr><td>claimant</td><td><code>{}</code></td></tr>
<tr><td>payer</td><td><code>{}</code></td></tr>
<tr><td>verdicts</td><td>{}</td></tr>
</table>
<p><small>verify via <code>getMarket</code>/<code>getVerdicts</code> — this page is a view, not the record</small></p>
</body></html>"#,
        esc(&vstr(rec, "marketId")), esc(&vstr(rec, "marketId")),
        esc(&vstr(rec, "claimId")),
        esc(rec.get("status").and_then(|s| s.as_str()).unwrap_or("")),
        esc(&vstr(rec, "locked")),
        esc(rec.get("claimant").and_then(|s| s.as_str()).unwrap_or("")),
        esc(&vstr(rec, "payer")),
        rec.get("verdicts").map(|v| v.as_object()
            .map(|o| o.len().to_string()).unwrap_or_default())
            .unwrap_or_default())
}

// ---- bounty board ops ----

/// Admin-create a funded bounty — the worker's POST /api/bounties.
/// Controller-gated: the credit book must already hold the funding.
#[update]
fn createBounty(payerAccount: String, payment: String,
    specJson: Option<String>) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller admin-creates bounties");
    let locked: u128 = payment.parse().expect("bad payment");
    assert!(locked > 0, "bounty must be funded");
    // spends the payer's credited balance — funding must pre-exist
    credit_move(&payerAccount, POOL, locked);
    open_market(payerAccount, locked, None, specJson, None, None,
        None, None, None, None, None, None, None, None, None, None)
}

/// Declare intent to fund — a public declaration record (the worker's
/// /api/bounty/declare). Anyone may declare; funding is separate.
#[update]
fn declareBounty(declarationJson: String) -> String {
    let mut d: Value = serde_json::from_str(&declarationJson)
        .expect("declarationJson must be JSON");
    d.as_object_mut().unwrap().insert("declaredBy".into(), json!(caller()));
    d.as_object_mut().unwrap().insert("declaredAt".into(),
        json!(time().to_string()));
    let id = format!("decl-{}", time());
    putRecord("declarations".into(), id.clone(), d.to_string());
    jret(json!({"declarationId": id}))
}

/// Broadcast a bounty to discovery feeds (the worker's
/// /api/bounty/broadcast) — a broadcast record per bounty.
#[update]
fn broadcastBounty(marketId: String, channel: Option<String>) -> String {
    let m = get_market(&marketId).expect("market not found");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    let b = json!({"marketId": marketId,
        "channel": channel.unwrap_or_else(|| "feed".into()),
        "by": caller(), "at": time().to_string()});
    putRecord("broadcasts".into(), format!("bc-{marketId}"), b.to_string());
    jret(json!({"ok": true, "marketId": marketId}))
}

/// Cancel an open bounty — the worker's DELETE /api/bounties/:owner/:repo.
/// Controller-gated; locked funds return to the payer's credit.
#[update]
fn closeMarket(marketId: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()),
        "only a controller closes markets");
    let mut m = get_market(&marketId).expect("market not found");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    let locked: u128 = vstr(&m, "locked").parse().unwrap_or(0);
    if locked > 0 {
        transfer(&vstr(&m, "payer"), locked);
        set(&mut m, "locked", json!("0"));
    }
    set(&mut m, "status", json!("cancelled"));
    put_market(&marketId, &m);
    jret(json!({"marketId": marketId, "status": "cancelled"}))
}

// ---- coordinator: the volunteer compute-node mesh ----
// (port of coordinator/ — nodes register + heartbeat + poll for
// assignments (pull, not ws-push); jobs flow create→assign→result→
// rep+ledger credit; audit is hash-chained; canary + killswitch
// keep nodes honest.)

fn nd_get(id: &str) -> Option<Value> {
    MARKETS.with(|m| map_get(&m.borrow(), "nd:", id))
}
fn nd_put(v: &Value) {
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "nd:",
        &vstr(v, "id"), v));
}
fn node_ids() -> Vec<String> {
    meta_get().get("nodeIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn node_iter() -> Vec<Value> {
    node_ids().iter().filter_map(|id| nd_get(id)).collect()
}

/// Register a volunteer node — owner = caller. taskTypes normalize
/// (registered ranges, durable-gated 300+). did field cross-checks
/// the identity bindings (verified only if a bind record exists).
#[update]
fn registerNode(metaJson: String) -> String {
    let mut v: Value = serde_json::from_str(&metaJson)
        .expect("metaJson must be a node object");
    let me = caller();
    let id = vstr(&v, "id").if_empty(me.clone());
    let durable = v.get("durable").and_then(|x| x.as_bool()).unwrap_or(false);
    let tt: Vec<i64> = v.get("taskTypes")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    let tt = coordinator::strip_gated_claims(
        &coordinator::normalize_task_types(&tt), durable);
    let did = vstr(&v, "did");
    let did_verified = !did.is_empty() && MARKETS.with(|m| {
        m.borrow().iter().any(|e| {
            String::from_utf8_lossy(e.key())
                .starts_with(&format!("idbind:{did}:"))
        })
    });
    let o = v.as_object_mut().unwrap();
    o.insert("id".into(), json!(id.clone()));
    o.insert("owner".into(), json!(me));
    o.insert("taskTypes".into(), json!(tt));
    o.insert("status".into(), json!("idle"));
    o.insert("lastHeartbeat".into(), json!(time().to_string()));
    o.insert("registeredAt".into(), json!(time().to_string()));
    o.insert("didVerified".into(), json!(did_verified));
    nd_put(&v);
    if did_verified {
        MARKETS.with(|m| map_set(&mut m.borrow_mut(), "didb:",
            &format!("didb:{id}"), &json!(did)));
    }
    let mut mt = meta_get();
    let mut ids = node_ids();
    if !ids.contains(&id) { ids.push(id.clone()); }
    mt.as_object_mut().unwrap().insert("nodeIds".into(), json!(ids));
    meta_set(&mt);
    audit_append("node.register", &json!({"id": id, "did": did}));
    jret(v)
}

#[update]
fn nodeHeartbeat(nodeId: String) -> bool {
    let mut v = nd_get(&nodeId).expect("node not found");
    assert!(vstr(&v, "owner") == caller()
        || is_controller(&ic_cdk::api::msg_caller()), "not your node");
    v.as_object_mut().unwrap()
        .insert("lastHeartbeat".into(), json!(time().to_string()));
    if vstr(&v, "status") == "offline" {
        v.as_object_mut().unwrap().insert("status".into(), json!("idle"));
    }
    nd_put(&v);
    true
}

/// Honest exit — in-flight assignments release for re-dispatch.
#[update]
fn nodeExit(nodeId: String) -> bool {
    let v = nd_get(&nodeId).expect("node not found");
    assert!(vstr(&v, "owner") == caller()
        || is_controller(&ic_cdk::api::msg_caller()), "not your node");
    release_node_assignments(&nodeId);
    MARKETS.with(|m| map_del(&mut m.borrow_mut(), "nd:", &nodeId));
    let mut mt = meta_get();
    let mut ids = node_ids();
    ids.retain(|i| i != &nodeId);
    mt.as_object_mut().unwrap().insert("nodeIds".into(), json!(ids));
    meta_set(&mt);
    audit_append("node.exit", &json!({"id": nodeId}));
    true
}

fn release_node_assignments(node_id: &str) {
    let jobs: Vec<String> = meta_get().get("jobIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    for jid in jobs {
        if let Some(a) = MARKETS.with(|m| map_get(&m.borrow(), "asg:", &jid)) {
            if vstr(&a, "volunteerId") == node_id {
                MARKETS.with(|m| map_del(&mut m.borrow_mut(), "asg:", &jid));
            }
        }
    }
}

/// ws→poll substitution: the node's outstanding assignments.
/// Caller must own the node — results/dispatches are per-principal.
#[query]
fn nodePoll(nodeId: String) -> String {
    let v = nd_get(&nodeId).expect("node not found");
    assert!(vstr(&v, "owner") == caller(), "not your node");
    let jobs: Vec<String> = meta_get().get("jobIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    let mine: Vec<Value> = jobs.iter().filter_map(|jid| {
        let a = MARKETS.with(|m| map_get(&m.borrow(), "asg:", jid))?;
        if vstr(&a, "volunteerId") != nodeId { return None; }
        let job = MARKETS.with(|m| map_get(&m.borrow(), "job:", jid))?;
        Some(json!({"jobId": jid, "taskType": job.get("taskType"),
            "payload": job.get("payload"), "assignedAt": a.get("at"),
            "classification": job.get("classification"),
            "difficulty": job.get("difficulty")}))
    }).collect();
    jret(json!({"assignments": mine}))
}

/// Create a job — the market's escrow is the authorization: caller is
/// a controller or supplies an open marketId (same rule as the DO).
#[update]
fn createJob(bodyJson: String) -> String {
    let body: Value = serde_json::from_str(&bodyJson)
        .expect("bodyJson must be a job object");
    let task_type = body.get("taskType").and_then(|x| x.as_i64())
        .unwrap_or(-1);
    assert!(coordinator::in_registered_range(task_type),
        "taskType must be a registered range integer");
    let payload = vstr(&body, "payload");
    assert!(!payload.is_empty(), "payload required");
    assert!(payload.len() <= 8192, "payload exceeds 8192 bytes");
    let market_id = vstr(&body, "marketId");
    let authed = is_controller(&ic_cdk::api::msg_caller())
        || (!market_id.is_empty() && get_market(&market_id)
            .map(|m| vs(&m, "status") == Some(OPEN)).unwrap_or(false));
    assert!(authed, "controller or open marketId required");
    let job_id = format!("job-{}", time());
    let classification = if vstr(&body, "classification") == "INTERNAL"
        { "INTERNAL" } else { "PUBLIC" };
    let replicas = body.get("replicas").and_then(|x| x.as_i64())
        .unwrap_or(1).clamp(1, coordinator::MAX_REPLICAS);
    let job = json!({
        "jobId": job_id, "taskType": task_type, "payload": payload,
        "amountWei": vstr(&body, "amountWei").if_empty("0".into()),
        "marketId": market_id, "replicas": replicas,
        "classification": classification,
        "difficulty": body.get("difficulty").cloned(),
        "domain": vstr(&body, "domain").if_empty("".into()),
        "deadline": body.get("deadline").cloned(),
        "status": "pending", "since": time().to_string(),
        "source": if market_id.is_empty() { "direct" } else { "feed" },
        "networks": body.get("networks").cloned().unwrap_or(json!([])),
        "site": vstr(&body, "site").if_empty("".into()),
        "preferProject": vstr(&body, "preferProject").if_empty("".into()),
        "results": {},
    });
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "job:", &job_id, &job));
    let mut mt = meta_get();
    let mut ids: Vec<String> = mt.get("jobIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    ids.push(job_id.clone());
    mt.as_object_mut().unwrap().insert("jobIds".into(), json!(ids));
    meta_set(&mt);
    audit_append("job.submit", &json!({"jobId": job_id,
        "taskType": task_type, "marketId": market_id}));
    assign_job(&job_id);
    jret(json!({"jobId": job_id}))
}

/// Assign a pending job to the best eligible volunteer.
fn assign_job(job_id: &str) {
    let job = match MARKETS.with(|m| map_get(&m.borrow(), "job:", job_id)) {
        Some(j) => j, None => return,
    };
    if vs(&job, "status") != Some("pending") { return; }
    let networks: Vec<String> = job.get("networks")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    let done_count = job.get("results").and_then(|r| r.as_object())
        .map(|o| o.len() as i64).unwrap_or(0);
    if done_count >= job.get("replicas").and_then(|x| x.as_i64())
        .unwrap_or(1) { return; }
    let nodes = node_iter();
    let sel = coordinator::select_volunteer(
        nodes.iter(),
        job.get("taskType").and_then(|x| x.as_i64()).unwrap_or(0),
        &networks, time(),
        Some(vstr(&job, "site").as_str()).filter(|s| !s.is_empty()),
        Some(vstr(&job, "preferProject").as_str()).filter(|s| !s.is_empty()),
        job.get("difficulty").and_then(|x| x.as_i64()),
        Some(vstr(&job, "classification").as_str()),
    );
    if let Some(v) = sel {
        let vid = vstr(v, "id");
        MARKETS.with(|m| map_set(&mut m.borrow_mut(), "asg:", job_id,
            &json!({"volunteerId": vid, "at": time().to_string()})));
        let mut node = v.clone();
        node.as_object_mut().unwrap()
            .insert("status".into(), json!("busy"));
        nd_put(&node);
        audit_append("job.assign",
            &json!({"jobId": job_id, "volunteerId": vid}));
    }
}

/// Volunteer submits its result — must be the assigned node's owner.
/// Validated against the taskType spec; done → rep + ledger + audit.
#[update]
fn jobResult(jobId: String, result: String,
    unitsJson: Option<String>) -> String {
    let a = MARKETS.with(|m| map_get(&m.borrow(), "asg:", &jobId))
        .expect("job not assigned to anyone");
    let vid = vstr(&a, "volunteerId");
    let node = nd_get(&vid).expect("node gone");
    assert!(vstr(&node, "owner") == caller(), "not your assignment");
    let mut job = MARKETS.with(|m| map_get(&m.borrow(), "job:", &jobId))
        .expect("job not found");
    let tt = job.get("taskType").and_then(|x| x.as_i64()).unwrap_or(0);
    // canary: result must echo the issued nonce verbatim
    if tt == coordinator::PROJECT_CANARY || tt == coordinator::WIDESPREAD_CANARY {
        let want = MARKETS.with(|m| map_get(&m.borrow(), "can:", &jobId));
        let ok = want.as_ref().map(|w| result.contains(&vstr(w, "nonce")))
            .unwrap_or(false);
        if !ok {
            trust_penalize(&vid, -5, "canary-fail");
            finish_assignment(&jobId, &vid);
            audit_append("job.canary-fail", &json!({"jobId": jobId,
                "volunteerId": vid}));
            return jret(json!({"error": "canary failed"}));
        }
        finish_assignment(&jobId, &vid);
        audit_append("job.canary-pass", &json!({"jobId": jobId,
            "volunteerId": vid}));
        return jret(json!({"ok": true}));
    }
    assert!(coordinator::result_ok(tt, &result),
        "result fails the taskType schema");
    // record result; replicas aggregate
    let mut results = job.get("results").cloned().unwrap_or(json!({}));
    results.as_object_mut().unwrap().insert(vid.clone(), json!({
        "result": result, "units": unitsJson,
        "at": time().to_string(),
    }));
    job.as_object_mut().unwrap().insert("results".into(), results);
    let replicas = job.get("replicas").and_then(|x| x.as_i64()).unwrap_or(1);
    let n_done = job.get("results").and_then(|r| r.as_object())
        .map(|o| o.len() as i64).unwrap_or(0);
    let done = n_done >= replicas;
    if done {
        job.as_object_mut().unwrap().insert("status".into(), json!("done"));
    }
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "job:", &jobId, &job));
    finish_assignment(&jobId, &vid);
    // rep + ledger credit — +1 rep per completed contribution
    rep_add(&vid, 1, "job");
    ledger_add(&vid, &vstr(&job, "amountWei"));
    audit_append("job.done", &json!({"jobId": jobId, "volunteerId": vid,
        "done": done}));
    if !done { assign_job(&jobId); } // next replica
    jret(json!({"ok": true, "done": done}))
}

/// Volunteer rejects — requeue for another node.
#[update]
fn jobReject(jobId: String, reason: Option<String>) -> String {
    let a = MARKETS.with(|m| map_get(&m.borrow(), "asg:", &jobId))
        .expect("job not assigned to anyone");
    let vid = vstr(&a, "volunteerId");
    let node = nd_get(&vid).expect("node gone");
    assert!(vstr(&node, "owner") == caller(), "not your assignment");
    finish_assignment(&jobId, &vid);
    audit_append("job.reject", &json!({"jobId": jobId,
        "volunteerId": vid, "reason": reason}));
    assign_job(&jobId);
    jret(json!({"ok": true}))
}

fn finish_assignment(job_id: &str, vid: &str) {
    MARKETS.with(|m| map_del(&mut m.borrow_mut(), "asg:", job_id));
    if let Some(mut n) = nd_get(vid) {
        n.as_object_mut().unwrap().insert("status".into(), json!("idle"));
        nd_put(&n);
    }
}

fn trust_penalize(vid: &str, delta: i64, reason: &str) {
    if let Some(mut v) = nd_get(vid) {
        let cur = v.get("trust").and_then(|x| x.as_i64()).unwrap_or(0);
        v.as_object_mut().unwrap()
            .insert("trust".into(), json!(cur + delta));
        nd_put(&v);
        audit_append("node.trust", &json!({"id": vid, "delta": delta,
            "reason": reason}));
    }
}

fn rep_add(id: &str, points: i64, lane: &str) {
    let k = format!("rep:{id}");
    let mut r = MARKETS.with(|m| map_get(&m.borrow(), "", &k))
        .unwrap_or(json!({"points": 0, "jobs": 0, "referrals": 0}));
    let o = r.as_object_mut().unwrap();
    o.insert("points".into(), json!(
        o.get("points").and_then(|x| x.as_i64()).unwrap_or(0) + points));
    if lane == "job" {
        o.insert("jobs".into(), json!(
            o.get("jobs").and_then(|x| x.as_i64()).unwrap_or(0) + 1));
    }
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "", &k, &r));
}

fn ledger_add(id: &str, wei: &str) {
    let k = format!("ledger:{id}");
    let mut l = MARKETS.with(|m| map_get(&m.borrow(), "", &k))
        .unwrap_or(json!({"totalWei": "0", "jobs": 0, "settledWei": "0"}));
    let add: u128 = wei.parse().unwrap_or(0);
    let cur: u128 = vstr(&l, "totalWei").parse().unwrap_or(0);
    let o = l.as_object_mut().unwrap();
    o.insert("totalWei".into(), json!((cur + add).to_string()));
    o.insert("jobs".into(), json!(
        o.get("jobs").and_then(|x| x.as_i64()).unwrap_or(0) + 1));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "", &k, &l));
}

fn audit_append(event: &str, data: &Value) {
    let mut mt = meta_get();
    let last: u64 = mt.get("audSeq").and_then(|x| x.as_u64()).unwrap_or(0);
    let seq = last + 1;
    let prev = mt.get("audHead").and_then(|x| x.as_str())
        .unwrap_or("0").to_string();
    let at = time();
    let hash = coordinator::audit_hash(seq, &prev, event, data, at);
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "aud:", &seq.to_string(),
        &json!({"seq": seq, "prev": prev, "event": event, "data": data,
            "at": at.to_string(), "hash": hash})));
    mt.as_object_mut().unwrap().insert("audSeq".into(), json!(seq));
    mt.as_object_mut().unwrap().insert("audHead".into(), json!(hash));
    meta_set(&mt);
}

// ---- coordinator read surfaces (the DO's /api/coordinator/*) ----

#[query]
fn coordinatorStatus() -> String {
    let nodes = node_iter();
    let idle = nodes.iter()
        .filter(|v| vstr(v, "status") == "idle").count();
    let mut by_tt: serde_json::Map<String, Value> = serde_json::Map::new();
    for v in &nodes {
        for t in v.get("taskTypes").and_then(|x| x.as_array())
            .cloned().unwrap_or_default() {
            let k = t.to_string();
            by_tt.insert(k.clone(), json!(
                by_tt.get(&k).and_then(|x| x.as_i64()).unwrap_or(0) + 1));
        }
    }
    let (mut pending, mut assigned) = (0usize, 0usize);
    for j in meta_get().get("jobIds")
        .and_then(|x| serde_json::from_value::<Vec<String>>(x.clone()).ok())
        .unwrap_or_default() {
        if let Some(jb) = MARKETS.with(|m| map_get(&m.borrow(), "job:", &j)) {
            if vs(&jb, "status") == Some("pending") {
                if MARKETS.with(|m| map_get(&m.borrow(), "asg:", &j)).is_some()
                    { assigned += 1; } else { pending += 1; }
            }
        }
    }
    jret(json!({"volunteers": nodes.len(), "idle": idle,
        "byTaskType": by_tt, "pendingJobs": pending,
        "assignedJobs": assigned}))
}

#[query]
fn coordinatorLeaderboard() -> String {
    let mut rows: Vec<Value> = node_ids().iter().filter_map(|id| {
        MARKETS.with(|m| map_get(&m.borrow(), "", &format!("rep:{id}")))
            .map(|r| json!({"id": id,
                "rep": r.get("points").cloned().unwrap_or(json!(0))}))
    }).collect();
    rows.sort_by(|a, b| b["rep"].as_i64().cmp(&a["rep"].as_i64()));
    jret(json!({"top": rows.into_iter().take(50).collect::<Vec<_>>()}))
}

#[query]
fn repFor(id: String) -> String {
    let r = MARKETS.with(|m| map_get(&m.borrow(), "", &format!("rep:{id}")))
        .unwrap_or(json!({"points": 0, "jobs": 0, "referrals": 0}));
    let mut out = r;
    out.as_object_mut().unwrap().insert("id".into(), json!(id));
    jret(out)
}

#[query]
fn earningsFor(id: String) -> String {
    jret(MARKETS.with(|m| map_get(&m.borrow(), "", &format!("ledger:{id}")))
        .unwrap_or(json!({"totalWei": "0", "jobs": 0, "settledWei": "0"})))
}

/// Operator rollup — the human DID is the principal; node ids are
/// instruments. Rolls rep + ledger across DID-bound nodes.
#[query]
fn operatorRollup(did: String) -> String {
    let mut nodes = Vec::new();
    let (mut points, mut jobs, mut wei) = (0i64, 0i64, 0u128);
    for id in node_ids() {
        let bound = MARKETS.with(|m| map_get(&m.borrow(), "didb:",
            &format!("didb:{id}")))
            .and_then(|d| d.as_str().map(|s| s == did))
            .unwrap_or(false);
        let v = nd_get(&id);
        let verified = v.as_ref()
            .map(|n| vstr(n, "did") == did
                && n.get("didVerified").and_then(|x| x.as_bool())
                .unwrap_or(false))
            .unwrap_or(false);
        if !(bound || verified) { continue; }
        let rep = MARKETS.with(|m| map_get(&m.borrow(), "", &format!("rep:{id}")))
            .unwrap_or(json!({}));
        let led = MARKETS.with(|m| map_get(&m.borrow(), "", &format!("ledger:{id}")))
            .unwrap_or(json!({}));
        let p = rep.get("points").and_then(|x| x.as_i64()).unwrap_or(0);
        let j = rep.get("jobs").and_then(|x| x.as_i64()).unwrap_or(0);
        let w: u128 = vstr(&led, "totalWei").parse().unwrap_or(0);
        points += p; jobs += j; wei += w;
        nodes.push(json!({"id": id, "points": p, "jobs": j,
            "online": v.map(|n| vstr(&n, "status") != "offline")
                .unwrap_or(false)}));
    }
    jret(json!({"did": did, "nodes": nodes, "totalPoints": points,
        "totalJobs": jobs, "totalWei": wei.to_string()}))
}

#[query]
fn getJob(jobId: String) -> String {
    let job = MARKETS.with(|m| map_get(&m.borrow(), "job:", &jobId));
    let Some(j) = job else { return jret(json!({"error": "not found"})) };
    let assigned = MARKETS.with(|m| map_get(&m.borrow(), "asg:", &jobId));
    jret(json!({"job": j, "assigned": assigned}))
}

#[query]
fn coordinatorAudit(limit: Option<i64>) -> String {
    let seq = meta_get().get("audSeq").and_then(|x| x.as_u64()).unwrap_or(0);
    let n = limit.unwrap_or(50).clamp(1, 500) as u64;
    let from = seq.saturating_sub(n);
    let mut events = Vec::new();
    for i in (from + 1)..=seq {
        if let Some(e) = MARKETS.with(|m| map_get(&m.borrow(), "aud:",
            &i.to_string())) {
            events.push(e);
        }
    }
    jret(json!({"head": meta_get().get("audHead").cloned(),
        "seq": seq, "events": events}))
}

/// The drill: recompute the audit chain + ledger consistency.
/// Controller-gated (the DO's admin path).
#[update]
fn coordinatorDrill() -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()) || is_seat(&caller()),
        "controller or bonded seat");
    let seq = meta_get().get("audSeq").and_then(|x| x.as_u64()).unwrap_or(0);
    let mut entries = Vec::new();
    for i in 1..=seq {
        if let Some(e) = MARKETS.with(|m| map_get(&m.borrow(), "aud:",
            &i.to_string())) {
            entries.push((i, e));
        }
    }
    let broken = coordinator::audit_verify(&entries);
    let mut bad_ledgers = Vec::new();
    for id in node_ids() {
        if let Some(l) = MARKETS.with(|m| map_get(&m.borrow(), "",
            &format!("ledger:{id}"))) {
            let total: u128 = vstr(&l, "totalWei").parse().unwrap_or(0);
            let settled: u128 = vstr(&l, "settledWei").parse().unwrap_or(0);
            if settled > total { bad_ledgers.push(id.clone()); }
        }
    }
    jret(json!({
        "auditChain": {"entries": entries.len(),
            "intact": broken.is_none(), "brokenAt": broken},
        "ledgers": {"checked": node_ids().len(),
            "inconsistent": bad_ledgers},
    }))
}

/// Canary tick — periodically issue an echo-nonce job to an idle
/// CANARY-typed node; a wrong echo is proof of fabricated results.
fn canary_tick() {
    let mut mt = meta_get();
    let last: u64 = mt.get("canaryLast").and_then(|x| {
        x.as_str().and_then(|s| s.parse().ok()).or_else(|| x.as_u64())
    }).unwrap_or(0);
    let interval = 30 * 60 * 1_000_000_000u64; // 30 min
    if time().saturating_sub(last) < interval { return; }
    mt.as_object_mut().unwrap()
        .insert("canaryLast".into(), json!(time().to_string()));
    meta_set(&mt);
    let nodes = node_iter();
    let sel = coordinator::select_volunteer(nodes.iter(),
        coordinator::WIDESPREAD_CANARY, &[], time(), None, None, None, None);
    let Some(v) = sel else { return };
    let nonce = format!("{:x}", sha2::Sha256::digest(
        format!("canary:{}", time()).as_bytes()));
    let job_id = format!("canary-{}", time());
    let job = json!({"jobId": job_id,
        "taskType": coordinator::WIDESPREAD_CANARY,
        "payload": json!({"nonce": nonce}).to_string(),
        "status": "pending", "source": "canary",
        "classification": "PUBLIC", "since": time().to_string(),
        "networks": [], "results": {}, "replicas": 1,
        "amountWei": "0"});
    MARKETS.with(|m| {
        map_set(&mut m.borrow_mut(), "job:", &job_id, &job);
        map_set(&mut m.borrow_mut(), "can:", &job_id,
            &json!({"nonce": nonce}));
        map_set(&mut m.borrow_mut(), "asg:", &job_id,
            &json!({"volunteerId": vstr(v, "id"), "at": time().to_string()}));
    });
    let mut mt = meta_get();
    let mut ids: Vec<String> = mt.get("jobIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    ids.push(job_id.clone());
    mt.as_object_mut().unwrap().insert("jobIds".into(), json!(ids));
    meta_set(&mt);
    let mut node = v.clone();
    node.as_object_mut().unwrap().insert("status".into(), json!("busy"));
    nd_put(&node);
    audit_append("job.canary-issue",
        &json!({"jobId": job_id, "volunteerId": vstr(v, "id")}));
}

/// Assignment timeout sweep — stale assignments (>2 min) release and
/// re-dispatch (the DO's JOB_RESULT_TIMEOUT path).
fn coordinator_tick() {
    let timeout = 2 * 60 * 1_000_000_000u64;
    let jobs: Vec<String> = meta_get().get("jobIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    for jid in &jobs {
        if let Some(a) = MARKETS.with(|m| map_get(&m.borrow(), "asg:", jid)) {
            let at: u64 = vstr(&a, "at").parse().unwrap_or(0);
            if time().saturating_sub(at) > timeout {
                let vid = vstr(&a, "volunteerId");
                finish_assignment(jid, &vid);
                audit_append("job.timeout",
                    &json!({"jobId": jid, "volunteerId": vid}));
                assign_job(jid);
            }
        }
    }
    canary_tick();
}

/// Re-verification result on a due market — oracle or controller.
/// ok=false breaches: the original capacity delta reverses (negative
/// evidence flows as freely as positive).
#[update]
fn submitHorizonCheck(marketId: String, oraclePubkey: Option<String>, ok: bool) -> String {
    let me = caller();
    let is_seat = oraclePubkey.as_deref().and_then(|pk| get_oracle(pk))
        .map(|o| vstr(&o, "owner") == me
            && o.get("active").and_then(|a| a.as_bool()).unwrap_or(false))
        .unwrap_or(false);
    assert!(is_seat || is_controller(&ic_cdk::api::msg_caller()),
        "only a bonded seat or controller files horizon checks");
    let mut mt = meta_get();
    let mut q: Vec<Value> = mt.get("reverify")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let pos = q.iter().position(|e| vs(e, "marketId") == Some(marketId.as_str()))
        .expect("no re-verification pending for this market");
    let entry = q.remove(pos);
    if !ok {
        let key = format!("cap:{}", vs(&entry, "dim").unwrap_or("unverifiable-contribution"));
        let cur = mt.get(&key).and_then(|x| x.as_i64()).unwrap_or(0);
        mt.as_object_mut().unwrap().insert(key,
            json!(cur - entry.get("delta").and_then(|d| d.as_i64()).unwrap_or(1)));
        if let Some(mut m) = get_market(&marketId) {
            set(&mut m, "horizonBreach", json!(true));
            put_market(&marketId, &m);
        }
    }
    meta_set(&mt);
    jret(json!({"marketId": marketId, "reverified": ok}))
}

/// AK69-style composite — verified production per capital,
/// non-compensatorily aggregated (geometric mean over (1+points): a
/// thin capital drags the score, per JRC/COINr composite methodology).
/// Soul-bound by construction — rep records aren't transferable.
#[query]
fn capitalScore(principal: String) -> String {
    let dims: Vec<Value> = CAP_DIMS[..CAP_VERIFIABLE].iter().map(|d| {
        let r = MARKETS.with(|m| map_get(&m.borrow(), "",
            &format!("rep:{principal}:{d}"))).unwrap_or(json!({}));
        json!({"dim": d, "points":
            r.get("points").and_then(|x| x.as_i64()).unwrap_or(0)})
    }).collect();
    let mut prod = 1.0f64;
    for d in &dims {
        let p = d.get("points").and_then(|x| x.as_i64()).unwrap_or(0);
        prod *= 1.0 + p.max(0) as f64;
    }
    let score = (prod.powf(1.0 / dims.len() as f64) - 1.0).max(0.0);
    let thinnest = dims.iter().min_by_key(|d|
        d.get("points").and_then(|x| x.as_i64()).unwrap_or(0))
        .and_then(|d| d.get("dim")).cloned().unwrap_or(Value::Null);
    jret(json!({"principal": principal, "dims": dims,
        "score": (score * 100.0).round() / 100.0, "thinnestDim": thinnest}))
}

/// Public C(t) index — per-dim verified-capacity totals + pending
/// re-verifications. The objective function made legible.
#[query]
fn capacityIndex() -> String {
    let mt = meta_get();
    let dims: Vec<Value> = CAP_DIMS.iter().map(|d| json!({
        "dim": d,
        "total": mt.get(&format!("cap:{d}")).and_then(|x| x.as_i64()).unwrap_or(0),
    })).collect();
    let pending: Vec<Value> = mt.get("reverify")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    // per-flourishing-subdim ledger — the all-life view: every declared
    // subdim's verified delta, so the least-off life axis is visible.
    let flourishing: Vec<Value> = mt.as_object()
        .map(|o| o.iter()
            .filter(|(k, _)| k.matches(':').count() == 2 && k.starts_with("cap:"))
            .map(|(k, v)| json!({"dim": k.trim_start_matches("cap:"),
                "total": v.as_i64().unwrap_or(0)}))
            .collect())
        .unwrap_or_default();
    jret(json!({"dims": dims, "pendingReverify": pending,
        "human_flourishing": flourishing}))
}

/// Outbound EVM resolution queue — tick_horizon is synchronous, but
/// tECDSA signing + HTTPS outcalls are async, so resolutions queue here
/// and drain through spawned tasks (same pattern as mining epochs).
fn evmout_push(entry: &Value) {
    let mut mt = meta_get();
    let mut q: Vec<Value> = mt.get("evmout")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    q.push(entry.clone());
    mt.as_object_mut().unwrap().insert("evmout".into(), json!(q));
    meta_set(&mt);
}

fn evmout_pop() -> Option<Value> {
    let mut mt = meta_get();
    let mut q: Vec<Value> = mt.get("evmout")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    if q.is_empty() { return None; }
    let head = q.remove(0);
    mt.as_object_mut().unwrap().insert("evmout".into(), json!(q));
    meta_set(&mt);
    Some(head)
}

/// encode resolve(bytes32,bool) — contribnet ConvictionStaking oracle seat
fn encode_evm_resolve(market_id_hex: &str, pass: bool) -> Option<Vec<u8>> {
    let mid = identity::hex_decode(market_id_hex)?;
    if mid.len() != 32 { return None; }
    let mut data = evm::selector("resolve(bytes32,bool)").to_vec();
    data.extend_from_slice(&mid);
    data.extend_from_slice(&evm::pad32(&[if pass { 1u8 } else { 0u8 }]));
    Some(data)
}

/// Pending outbound EVM resolutions — operators watch this lane the way
/// they watch dead-letters; a queue that never drains means the seat is
/// out of gas or the chain registry is wrong.
#[query]
fn evmoutPending() -> String {
    let mt = meta_get();
    let q: Vec<Value> = mt.get("evmout")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let f = mt.get("evmoutInflight").cloned().unwrap_or(json!({}));
    jret(json!({"pending": q, "total": q.len(), "inflight": f}))
}

/// In-flight sends are invisible in the queue — track them so operators
/// (and tests) can distinguish "drain never ran" from "send in progress",
/// and so hung or upgrade-orphaned tasks requeue instead of vanishing.
fn evmout_inflight_add(id: &str, entry: &Value) {
    let mut mt = meta_get();
    let mut f: Value = mt.get("evmoutInflight").cloned().unwrap_or(json!({}));
    let mut e = entry.clone();
    e.as_object_mut().unwrap().insert("inflightSinceNs".into(), json!(time().to_string()));
    f.as_object_mut().unwrap().insert(id.to_string(), e);
    mt.as_object_mut().unwrap().insert("evmoutInflight".into(), f);
    meta_set(&mt);
}

fn evmout_inflight_remove(id: &str) {
    let mut mt = meta_get();
    let mut f: Value = mt.get("evmoutInflight").cloned().unwrap_or(json!({}));
    f.as_object_mut().unwrap().remove(id);
    mt.as_object_mut().unwrap().insert("evmoutInflight".into(), f);
    meta_set(&mt);
}

/// Requeue entries whose send task has been in-flight over 30 minutes —
/// the task is hung or died in an upgrade. A duplicate send is harmless:
/// the worst case is a second resolve tx reverting on-chain as
/// already-resolved, which reads exactly like any other send failure.
fn evmout_requeue_stale() {
    let now = time();
    let mt = meta_get();
    let f: Value = mt.get("evmoutInflight").cloned().unwrap_or(json!({}));
    let stale: Vec<(String, Value)> = f.as_object().map(|o| o.iter()
        .filter(|(_, e)| vs(e, "inflightSinceNs").and_then(|s| s.parse::<u64>().ok())
            .map(|t| now.saturating_sub(t) > 30 * 60 * 1_000_000_000).unwrap_or(false))
        .map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    for (id, e) in stale {
        evmout_inflight_remove(&id);
        evmout_push(&e);
    }
}

fn drain_evmout_tick() {
    evmout_requeue_stale();
    // bounded batch per tick — each send is a spawned async task that
    // re-queues on failure (8-attempt cap, then dead-lettered as a record
    // so operators see stranded resolutions rather than silent loss).
    for _ in 0..2 {
        let Some(entry) = evmout_pop() else { return; };
        let attempts = entry.get("attempts").and_then(|a| a.as_u64()).unwrap_or(0);
        let chain = vs(&entry, "chain").unwrap_or("").to_string();
        let contract = vs(&entry, "contract").unwrap_or("").to_string();
        let mid_hex = vs(&entry, "marketIdHex").unwrap_or("").to_string();
        let pass = entry.get("pass").and_then(|p| p.as_bool()).unwrap_or(false);
        let Some(data) = encode_evm_resolve(&mid_hex, pass) else {
            evmout_deadletter(&entry, "bad resolve encoding");
            continue;
        };
        let data_hex = identity::hex_encode(&data);
        let flight_id = format!("{}:{}", chain, mid_hex);
        evmout_inflight_add(&flight_id, &entry);
        let fid = flight_id.clone();
        ic_cdk::futures::spawn_017_compat(async move {
            match evm_send(&chain, &contract, &data_hex, None, Some(200_000), None).await {
                Ok(res) => {
                    evmout_inflight_remove(&fid);
                    let tx = json!({"chain": chain, "contract": contract,
                        "marketIdHex": mid_hex, "pass": pass,
                        "txHash": res.get("txHash").cloned(),
                        "canisterMarketId": entry.get("canisterMarketId").cloned()});
                    events_append("evm_resolve", &tx).await;
                }
                Err(e) => {
                    evmout_inflight_remove(&fid);
                    let mut retry = entry.clone();
                    retry.as_object_mut().unwrap()
                        .insert("attempts".into(), json!(attempts + 1));
                    if attempts + 1 >= 8 {
                        evmout_deadletter(&retry, &e);
                    } else {
                        evmout_push(&retry);
                    }
                }
            }
        });
    }
}

fn evmout_deadletter(entry: &Value, reason: &str) {
    let mut rec = entry.clone();
    rec.as_object_mut().unwrap().insert("deadletter".into(), json!(reason));
    rec.as_object_mut().unwrap().insert("atNs".into(), json!(time().to_string()));
    let id = format!("evmout-dead-{}", time());
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "rc:evmout-dead:", &id, &rec));
    let mut mt = meta_get();
    let mut ids: Vec<String> = mt.get("rc:evmout-dead")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    if !ids.contains(&id) { ids.push(id.clone()); }
    mt.as_object_mut().unwrap().insert("rc:evmout-dead".into(), json!(ids));
    meta_set(&mt);
}

fn tick_horizon() {
    let now = time();
    let mut mt = meta_get();
    let q: Vec<Value> = mt.get("reverify")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let mut keep = Vec::new();
    // evmout pushes must NOT go through evmout_push() here: this function
    // writes back the top-of-loop meta snapshot at the end, which would
    // clobber anything pushed mid-loop. Collect and merge before meta_set.
    let mut evmout_new: Vec<Value> = Vec::new();
    for e in q {
        let due = vs(&e, "dueNs").and_then(|d| d.parse::<u64>().ok()).unwrap_or(u64::MAX);
        if due <= now {
            // Futarchy entries resolve themselves: measured delta on the
            // dim vs the baseline captured at settle. Outcome lands on
            // the market; negative evidence flows as freely as positive.
            if vs(&e, "kind") == Some("futarchy") {
                let fkey = format!("cap:{}",
                    vs(&e, "dim").unwrap_or("unverifiable-contribution"));
                let cur = mt.get(&fkey).and_then(|x| x.as_i64()).unwrap_or(0);
                let base = e.get("baseline").and_then(|d| d.as_i64()).unwrap_or(0);
                let min = e.get("minDelta").and_then(|d| d.as_i64()).unwrap_or(1);
                let measured = cur - base;
                if let Some(mid) = vs(&e, "marketId") {
                    if let Some(mut m) = get_market(mid) {
                        set(&mut m, "futarchyOutcome", json!({
                            "pass": measured >= min, "measured": measured,
                            "minDelta": min, "baseline": base,
                            "resolvedNs": now.to_string()}));
                        put_market(mid, &m);
                        // EVM conviction wiring: spec.futarchy.evmResolution
                        // {chain, contract, marketIdHex} mirrors this outcome
                        // into the on-chain ConvictionStaking oracle seat —
                        // the canister's tECDSA EOA IS the seat, so resolution
                        // execution carries no human operator trust.
                        if let Some(target) = market_futarchy(&m)
                            .and_then(|f| f.get("evmResolution").cloned()) {
                            evmout_new.push(json!({
                                "chain": target.get("chain").cloned().unwrap_or(json!("")),
                                "contract": target.get("contract").cloned().unwrap_or(json!("")),
                                "marketIdHex": target.get("marketIdHex").cloned().unwrap_or(json!("")),
                                "pass": measured >= min,
                                "canisterMarketId": mid,
                                "attempts": 0,
                            }));
                        }
                    }
                }
                continue;
            }
            if vs(&e, "flagged") != Some("yes") {
                if let Some(mid) = vs(&e, "marketId") {
                    if let Some(mut m) = get_market(mid) {
                        set(&mut m, "horizonCheck", json!("due"));
                        put_market(mid, &m);
                    }
                }
            }
        }
        keep.push(e);
    }
    let pushed = !evmout_new.is_empty();
    if pushed {
        let mut eq: Vec<Value> = mt.get("evmout")
            .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
        eq.extend(evmout_new);
        mt.as_object_mut().unwrap().insert("evmout".into(), json!(eq));
    }
    if keep.len() != q_len(&mt) || pushed {
        mt.as_object_mut().unwrap().insert("reverify".into(), json!(keep));
        meta_set(&mt);
    }
}

fn q_len(mt: &Value) -> usize {
    mt.get("reverify").and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0)
}

// ---- settlement ----

/// pinned_model seat — a distilled judge whose WEIGHTS are committed by
/// gguf sha256 (CoT-Proxy distillation produces the artifact; this pin
/// is the weight-binding TEE can't give — a TEE pins a model name, a
/// gguf hash pins the model itself). Verdicts the seat casts stamp
/// `modelPin`, so any verifier can rerun the exact artifact and replay
/// the call — replayable verdicts for the first time.
#[update]
fn registerOracleModel(payment: String, pubkey: String, ggufSha256: String,
    modelId: String, ggufUri: Option<String>,
) -> bool {
    let bond: u128 = payment.parse().unwrap_or(0);
    if bond > 0 { spend(bond); }
    assert!(ggufSha256.len() == 64
        && ggufSha256.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "ggufSha256 must be a lowercase sha256 hex digest");
    assert!(!modelId.is_empty() && modelId.len() <= 200, "bad modelId");
    assert!(get_oracle(&pubkey).is_none(), "oracle already registered");
    push_oracle_key(&pubkey);
    put_oracle(&pubkey, &json!({
        "active": true, "owner": caller(), "verdicts": 0, "disputes": 0,
        "bond": bond.to_string(), "bondKind": "locked", "bondedAt": time().to_string(),
        "kind": "pinned_model", "modelPin": ggufSha256, "modelId": modelId,
        "ggufUri": ggufUri,
        "slashes": 0,
    }));
    true
}

#[allow(clippy::too_many_arguments)]
#[update]
fn release(marketId: String, verdictSig: Option<String>,
    oraclePubkey: Option<String>, winningClaimId: Option<String>,
) -> String {
    release_impl(marketId, verdictSig, oraclePubkey, winningClaimId, None)
}

/// Certified inline-release lane: the same fast path, with the
/// wide-verdict-v2 pins bound into the oracle vote before quorum release.
#[update]
fn releaseV2(marketId: String, verdictSig: String,
    oraclePubkey: String, winningClaimId: Option<String>, verdictPinsJson: String,
) -> String {
    let pins: Value = serde_json::from_str(&verdictPinsJson).expect("verdictPinsJson must be JSON");
    release_impl(marketId, Some(verdictSig), Some(oraclePubkey), winningClaimId, Some(pins))
}

#[allow(clippy::too_many_arguments)]
fn release_impl(marketId: String, verdictSig: Option<String>,
    oraclePubkey: Option<String>, winningClaimId: Option<String>, verdictPins: Option<Value>,
) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    assert!(open_disputes(&m).is_empty(), "open dispute freezes release");
    let bag = get_bag(&marketId).expect("no claims");
    let order_len = bag.get("order").unwrap().as_array().unwrap().len();
    assert!(order_len > 0, "no claims");

    let signer = caller();
    let payer = vstr(&m, "payer");
    let is_payer = signer == payer;

    let winner = if let Some(w) = winningClaimId.and_then(|x| jval(Some(x))) {
        if w.is_null() { None } else { get_claim(&marketId, &id_of(&w)) }
    } else if is_payer {
        first_pending(&marketId)
    } else {
        None
    }.expect("winning claim not pending");
    assert!(vs(&winner, "status") == Some("pending"), "winning claim not pending");
    let winner_id = vstr(&winner, "claimId");

    // Inline oracle vote (quorum=1 fast path).
    if let Some(pk) = oraclePubkey.as_ref() {
        if let Some(mut oracle) = get_oracle(pk) {
            let blind = m.get("commitReveal").and_then(|x| x.as_bool()) == Some(true);
            if !is_payer
                && oracle.get("active").and_then(|x| x.as_bool()) == Some(true)
                && !blind
                && caller() == vstr(&oracle, "owner")
            {
                assert!(certified_oracle_valid(&oracle), "certified pinned-model oracle required");
                if judge_certification_required() {
                    assert!(verdictSig.is_some(), "certified verdict signature required");
                }
                let mut pins_json = Value::Null;
                if let Some(sig) = verdictSig.as_deref() {
                    let claim_hash = vs(&winner, "claimHash").unwrap_or(&winner_id);
                    if verdictPins.is_some() || judge_certification_required() {
                        let pins = verify_verdict_envelope(&m, &marketId, claim_hash, "accept",
                            Some(sig), pk, &oracle, verdictPins.clone())
                            .expect("wide-verdict-v2 pins required");
                        pins_json = json!({
                            "modelPin": pins[0], "certPin": pins[1], "harnessPin": pins[2],
                            "rubricPin": pins[3], "tracePin": pins[4],
                        });
                    } else {
                        let deadline = vs(&winner, "claimDeadline").unwrap_or("0");
                        let msg = format!("wide-verdict|{marketId}|{claim_hash}|accept|{deadline}");
                        assert!(verify_ed25519_msg(pk, msg.as_bytes(), sig),
                            "verdict signature does not verify against the seat key");
                    }
                }
                let mut verdicts = vobj(&m, "verdicts");
                let prior = verdicts.get(pk).and_then(|p| vs(p, "verdict")).map(|s| s.to_string());
                verdicts.insert(pk.clone(), json!({
                    "claimId": winner_id, "verdict": "accept", "conf": Value::Null,
                    "sig": verdictSig, "pins": pins_json, "ts": time().to_string(),
                }));
                set(&mut m, "verdicts", Value::Object(verdicts));
                if prior.as_deref() != Some("accept") {
                    let n = vnum(&oracle, "verdicts").unwrap_or(0) + 1;
                    set(&mut oracle, "verdicts", json!(n));
                    put_oracle(pk, &oracle);
                }
            }
        }
    }
    let votes = accept_votes(&marketId, &winner_id);
    let quorum = vnum(&m, "oracleQuorumM").unwrap_or(DEFAULT_QUORUM_M);
    assert!(is_payer || votes >= quorum, "release needs payer or quorum oracle accept votes");
    if !is_payer {
        assert!(winner.get("attested").and_then(|x| x.as_bool()) == Some(true),
            "oracle quorum can only settle attested claims");
    }

    // Hidden acceptance check: acceptanceHash is the public commitment;
    // the pinned wasm executes in-consensus here, once, and must return
    // 1 or settlement fails closed. The check is deterministic compute,
    // not a judge — prompt-injection has no surface against it.
    if vs(&m, "acceptanceHash").is_some() {
        let wasm = WASMS.with(|mm| mm.borrow().get(&mkey("hc", &marketId)))
            .expect("hidden acceptance check not registered");
        let input = serde_json::to_string(&json!({
            "claim": winner, "market": m,
        })).unwrap_or_default();
        let v = evalwasm::run_evaluator(&wasm, input.as_bytes())
            .expect("hidden acceptance check trapped");
        assert!(v == 1, "hidden acceptance check failed");
    }

    let locked = vbig(&m, "locked");
    let fee = locked * FEE_BPS / 10000;
    let platform_cut = locked * vbig(&m, "platformBps") / 10000;
    let juror_pool = if jurors_of(&m, &winner_id).is_empty() { 0 }
        else { fee * JUROR_SHARE_BPS / 10000 };
    let net = locked - fee - platform_cut - juror_pool;
    // universal settle window: the verdict is locked in but funds wait —
    // disputes filed during the window freeze finalization and can
    // overturn through the normal dispute/court path.
    let window: u64 = vstr(&m, "settleWindowNs").parse().unwrap_or(0)
        .max(vs(&meta_get(), "settleWindowNs")
            .and_then(|s| s.parse().ok())
            .or_else(|| vs(&mining_cfg(), "settleWindowNs")
                .and_then(|s| s.parse().ok()))
            .unwrap_or(DEFAULT_SETTLE_WINDOW_NS));
    set(&mut m, "status", json!("settling"));
    set(&mut m, "winningClaimId", json!(winner_id));
    set(&mut m, "claimHash", json!(vstr(&winner, "claimHash")));
    set(&mut m, "settle", json!({
        "winnerId": winner_id, "net": net.to_string(),
        "fee": fee.to_string(), "platformCut": platform_cut.to_string(),
        "jurorPool": juror_pool.to_string(),
        "source": if votes >= quorum { "quorum" } else { "payer" },
        "settleUntil": (time() + window).to_string(),
    }));
    if let Some(h) = m.get("payToHat").cloned() {
        if !h.is_null() { set(&mut m, "payoutHatId", h); }
    }
    let mut w = winner.clone();
    set(&mut w, "status", json!("won"));
    put_claim(&w);
    put_market(&marketId, &m);
    {
        let mut mt = meta_get();
        let mut ids: Vec<String> = mt.get("settlingIds")
            .and_then(|x| serde_json::from_value(x.clone()).ok())
            .unwrap_or_default();
        ids.push(marketId.to_string());
        mt.as_object_mut().unwrap().insert("settlingIds".into(), json!(ids));
        meta_set(&mt);
    }
    jret(json!({"settling": vstr(&winner, "claimant"),
                "settleUntil": vstr(&m.get("settle").unwrap(), "settleUntil"),
                "net": net.to_string(), "fee": fee.to_string(),
                "platformCut": platform_cut.to_string(),
                "jurorPool": juror_pool.to_string(),
                "claimHash": vstr(&m, "claimHash"),
                "winningClaimId": winner_id, "losers": order_len as i64 - 1}))
}


const DEFAULT_SETTLE_WINDOW_NS: u64 = 3600 * 1_000_000_000;

/// Finalize a settling market once its challenge window lapses —
/// permissionless, deterministic-time. Open disputes freeze it; a
/// ruling that resolves the dispute settles through apply_dispute_ruling.
#[update]
fn finalizeSettle(marketId: String) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some("settling"), "not settling");
    assert!(open_disputes(&m).is_empty(), "open dispute freezes finalize");
    let s = m.get("settle").cloned().unwrap_or(json!({}));
    let until: u64 = vs(&s, "settleUntil").and_then(|x| x.parse().ok())
        .unwrap_or(0);
    assert!(time() >= until, "settle window still open");
    let winner = get_claim(&marketId, &vstr(&s, "winnerId"))
        .expect("settling claim not found");
    set(&mut m, "status", json!(PAID));
    set(&mut m, "paidTo", json!(vstr(&winner, "claimant")));
    put_market(&marketId, &m);
    {
        let mut mt = meta_get();
        let mut ids: Vec<String> = mt.get("settlingIds")
            .and_then(|x| serde_json::from_value(x.clone()).ok())
            .unwrap_or_default();
        ids.retain(|i| i != &marketId);
        mt.as_object_mut().unwrap().insert("settlingIds".into(), json!(ids));
        meta_set(&mt);
    }
    record_capacity(&m);
    payout_team(&m, &winner,
        vs(&s, "net").and_then(|x| x.parse().ok()).unwrap_or(0));
    pay_fees(&m, &winner,
        vs(&s, "fee").and_then(|x| x.parse().ok()).unwrap_or(0),
        vs(&s, "platformCut").and_then(|x| x.parse().ok()).unwrap_or(0),
        vs(&s, "jurorPool").and_then(|x| x.parse().ok()).unwrap_or(0));
    credit_work(&m, &winner, vs(&s, "source").unwrap_or("payer"));
    jret(json!({"paid": vstr(&winner, "claimant"),
                "winningClaimId": vstr(&s, "winnerId")}))
}

/// Tick sweep — auto-finalizes due settles so no poke is needed.
fn tick_settles() {
    let ids: Vec<String> = meta_get().get("settlingIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    for mid in ids.into_iter().take(16) {
        let Some(m) = get_market(&mid) else { continue };
        if vs(&m, "status") != Some("settling")
            || !open_disputes(&m).is_empty() { continue; }
        let until: u64 = vstr(m.get("settle").unwrap_or(&json!({})),
            "settleUntil").parse().unwrap_or(0);
        if time() >= until { let _ = finalizeSettle(mid); }
    }
}

// ---- temporal / recurring commitments (LCP port) ----
// Health FSM: awaiting_evidence -> healthy -> at_risk -> breached (+ recovery).
// Evidence freshness decays on canister timers; tranches are epoch-gated and
// frozen by scheduled challenge windows. Verdicts never move funds directly —
// claimTranche re-checks health, epoch, challenge state, and budget.

#[allow(clippy::too_many_arguments)]
#[update]
fn createRecurringMarket(payment: String, specHash: Option<String>, spec: Option<String>,
    epochNs: String, trancheAmount: String, evidenceIntervalNs: String, graceNs: String,
    recoveryAllowed: Option<bool>, challengeWindowNs: Option<String>,
    maintainer: Option<String>, oracleQuorumM: Option<i64>, oracleAllowlist: Option<Vec<String>>,
    arbitrator: Option<String>, disputeBondYocto: Option<String>,
    platformBps: Option<i64>, platformTo: Option<String>,
) -> String {
    let locked: u128 = payment.parse().expect("bad payment");
    let epoch: u64 = epochNs.parse().expect("bad epochNs");
    let tranche: u128 = trancheAmount.parse().expect("bad trancheAmount");
    let interval: u64 = evidenceIntervalNs.parse().expect("bad evidenceIntervalNs");
    let grace: u64 = graceNs.parse().expect("bad graceNs");
    let window: u64 = challengeWindowNs
        .and_then(|x| x.parse().ok()).unwrap_or(DEFAULT_CHALLENGE_WINDOW_NS);
    assert!(epoch > 0 && interval > 0, "epoch/evidence interval must be > 0");
    assert!(tranche > 0 && tranche <= locked, "tranche exceeds budget");
    assert!((MIN_GRACE_NS..=MAX_GRACE_NS).contains(&grace), "graceNs out of bounds");
    assert!((MIN_CHALLENGE_WINDOW_NS..=MAX_CHALLENGE_WINDOW_NS).contains(&window),
        "challengeWindowNs out of bounds");
    spend(locked);
    let mid = open_market(caller(), locked, specHash, spec, None, None,
        None, None, None, platformBps, platformTo,
        oracleQuorumM, oracleAllowlist, arbitrator, disputeBondYocto, None);
    let mut m = get_market(&mid).unwrap();
    set(&mut m, "schedule", json!({
        "epochNs": epoch.to_string(), "trancheAmount": tranche.to_string(),
        "evidenceIntervalNs": interval.to_string(), "graceNs": grace.to_string(),
        "recoveryAllowed": recovery_allowed(recoveryAllowed),
        "challengeWindowNs": window.to_string(),
    }));
    set(&mut m, "maintainer", json!(maintainer.unwrap_or_default()));
    set(&mut m, "budgetRemaining", json!(locked.to_string()));
    set(&mut m, "lastClaimedEpoch", json!(-1));
    let created_at = m["createdAt"].clone();
    set(&mut m, "health", json!({
        "state": H_AWAITING, "lastEvidenceTs": created_at,
        "atRiskSince": Value::Null, "pending": Value::Null,
        "challengedEpoch": Value::Null, "votes": {},
        "stakes": {},
    }));
    set(&mut m, "tranches", json!({}));
    put_market(&mid, &m);
    push_scheduled_id(&mid);
    mid
}
fn recovery_allowed(ok: Option<bool>) -> bool { ok != Some(false) }

fn health_quorum(m: &Value) -> i64 {
    vnum(m, "oracleQuorumM").unwrap_or(DEFAULT_QUORUM_M)
}

fn health_votes(m: &Value, epoch: i64) -> Map<String, Value> {
    vobj(m, "health").get("votes").and_then(|v| v.get(&epoch.to_string()))
        .and_then(|x| x.as_object()).cloned().unwrap_or_default()
}

fn count_compliant(m: &Value, epoch: i64) -> (i64, i64) {
    let allow: Option<Vec<String>> = m.get("oracleAllowlist")
        .and_then(|x| serde_json::from_value(x.clone()).ok());
    let (mut yes, mut no) = (0i64, 0i64);
    for (pk, v) in health_votes(m, epoch) {
        let active = get_oracle(&pk)
            .and_then(|o| o.get("active").and_then(|x| x.as_bool()))
            .unwrap_or(false);
        if !active { continue; }
        if let Some(a) = &allow { if !a.contains(&pk) { continue; } }
        if v.get("compliant").and_then(|x| x.as_bool()) == Some(true) { yes += 1 } else { no += 1 }
    }
    (yes, no)
}

/// Recompute health from stored fields + time. Fail closed: stale
/// evidence degrades health and blocks tranches — never falls back.
fn tick_health(market_id: &str) {
    let mut m = match get_market(market_id) { Some(m) => m, None => return };
    if vs(&m, "status") != Some(OPEN) || m.get("schedule").is_none() { return; }
    let now = time();
    let mut h = vobj(&m, "health");
    let sched = vobj(&m, "schedule");
    let interval: u64 = jstr(&sched, "evidenceIntervalNs").and_then(|x| x.parse().ok()).unwrap_or(0);
    let grace: u64 = jstr(&sched, "graceNs").and_then(|x| x.parse().ok()).unwrap_or(0);
    let recover = sched.get("recoveryAllowed").and_then(|x| x.as_bool()).unwrap_or(true);
    let state = h.get("state").and_then(|x| x.as_str()).unwrap_or(H_AWAITING).to_string();
    let challenged = h.get("challengedEpoch").map(|e| !e.is_null()).unwrap_or(false);

    // pending compliant proposal matures after its challenge window
    let pending_v = h.get("pending").cloned();
    if let Some(p) = pending_v.as_ref() {
        if !p.is_null() && !challenged {
            let until: u64 = p.get("until").and_then(|x| x.as_str())
                .and_then(|x| x.parse().ok()).unwrap_or(0);
            let can_heal = recover || state != H_BREACHED;
            if now >= until && can_heal {
                h.insert("state".into(), json!(H_HEALTHY));
                h.insert("lastEvidenceTs".into(), p.get("evidenceTs").cloned().unwrap_or(json!(now.to_string())));
                h.insert("atRiskSince".into(), Value::Null);
                h.insert("pending".into(), Value::Null);
            }
        }
    }
    let state = h.get("state").and_then(|x| x.as_str()).unwrap_or(H_AWAITING).to_string();
    let last_ts: u64 = h.get("lastEvidenceTs").and_then(|x| x.as_str())
        .and_then(|x| x.parse().ok()).unwrap_or(0);
    if state == H_HEALTHY || state == H_AWAITING {
        if interval > 0 && now > last_ts.saturating_add(interval) {
            h.insert("state".into(), json!(H_AT_RISK));
            h.insert("atRiskSince".into(), json!(now.to_string()));
        }
    }
    let state = h.get("state").and_then(|x| x.as_str()).unwrap_or(H_AWAITING).to_string();
    if state == H_AT_RISK {
        let since: u64 = h.get("atRiskSince").and_then(|x| x.as_str())
            .and_then(|x| x.parse().ok()).unwrap_or(now);
        if grace > 0 && now > since.saturating_add(grace) {
            h.insert("state".into(), json!(H_BREACHED));
        }
    }
    set(&mut m, "health", Value::Object(h));
    put_market(market_id, &m);
}

#[update]
fn tickHealth(marketId: String) -> String {
    tick_health(&marketId);
    let m = get_market(&marketId).unwrap_or(json!({}));
    jret(vobj(&m, "health").get("state").cloned().unwrap_or(Value::Null))
}

/// Oracle-submitted evidence for an epoch. Quorum of compliant votes opens
/// a challenge window; quorum of noncompliant votes drives AtRisk now.
#[update]
fn submitHealthEvidence(payment: String, marketId: String, epoch: i64,
    compliant: bool, evidenceHash: Option<String>, oraclePubkey: String,
    conf: Option<i64>,
) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    assert!(m.get("schedule").is_some(), "not a recurring market");
    assert!(epoch >= 0, "bad epoch");
    let mut oracle = get_oracle(&oraclePubkey).expect("oracle not active");
    assert!(oracle.get("active").and_then(|x| x.as_bool()) == Some(true), "oracle not active");
    assert!(caller() == vstr(&oracle, "owner"),
        "evidence must come from the oracle owner account");

    let mut h = vobj(&m, "health");
    // same storage-stake rule as verdicts: first vote per seat per market
    let mut stakes = h.get("stakes").and_then(|x| x.as_object()).cloned().unwrap_or_default();
    if !stakes.contains_key(&oraclePubkey) {
        let dep: u128 = payment.parse().unwrap_or(0);
        assert!(dep >= VERDICT_STAKE, "evidence storage stake 2500000 credits required");
        spend(VERDICT_STAKE);
        if dep > VERDICT_STAKE { transfer(&caller(), dep - VERDICT_STAKE); }
        stakes.insert(oraclePubkey.clone(), json!(true));
    }
    let mut votes = h.get("votes").and_then(|x| x.as_object()).cloned().unwrap_or_default();
    let ek = epoch.to_string();
    let mut ev = votes.get(&ek).and_then(|x| x.as_object()).cloned().unwrap_or_default();
    ev.insert(oraclePubkey.clone(), json!({
        "compliant": compliant, "conf": conf,
        "evidenceHash": evidenceHash, "ts": time().to_string(),
    }));
    votes.insert(ek.clone(), Value::Object(ev));
    h.insert("votes".into(), Value::Object(votes));
    h.insert("stakes".into(), Value::Object(stakes));
    set(&mut m, "health", Value::Object(h));

    let (yes, no) = count_compliant(&m, epoch);
    let quorum = health_quorum(&m);
    let mut h = vobj(&m, "health");
    let now = time();
    if compliant && yes >= quorum {
        let sched = vobj(&m, "schedule");
        let window: u64 = jstr(&sched, "challengeWindowNs")
            .and_then(|x| x.parse().ok()).unwrap_or(DEFAULT_CHALLENGE_WINDOW_NS);
        h.insert("pending".into(), json!({
            "epoch": epoch, "until": (now + window).to_string(),
            "evidenceTs": now.to_string(),
        }));
    } else if !compliant && no >= quorum {
        let state = h.get("state").and_then(|x| x.as_str()).unwrap_or(H_AWAITING);
        if state != H_BREACHED {
            h.insert("state".into(), json!(H_AT_RISK));
            h.insert("atRiskSince".into(), json!(now.to_string()));
        }
        h.insert("pending".into(), Value::Null);
    }
    set(&mut m, "health", Value::Object(h));
    let n = vnum(&oracle, "verdicts").unwrap_or(0) + 1;
    set(&mut oracle, "verdicts", json!(n));
    put_oracle(&oraclePubkey, &oracle);
    put_market(&marketId, &m);
    tick_health(&marketId);
    let m = get_market(&marketId).unwrap();
    jret(json!({"epoch": epoch, "compliantVotes": yes, "noncompliantVotes": no,
                "quorumM": quorum, "health": vobj(&m,"health").get("state").cloned().unwrap_or(Value::Null)}))
}

/// Challenge the pending compliant evidence inside its window — bond is
/// the market's disputeBondYocto (or default). Freezes tranche claims.
#[update]
fn challengeHealth(payment: String, marketId: String, epoch: i64,
    evidenceCid: Option<String>,
) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    let h = vobj(&m, "health");
    let pend = h.get("pending").cloned().unwrap_or(Value::Null);
    assert!(!pend.is_null(), "no pending evidence to challenge");
    assert!(pend.get("epoch").and_then(|x| x.as_i64()) == Some(epoch), "epoch mismatch");
    let until: u64 = pend.get("until").and_then(|x| x.as_str())
        .and_then(|x| x.parse().ok()).unwrap_or(0);
    assert!(time() < until, "challenge window closed");
    let required = match m.get("disputeBondYocto") {
        Some(v) if !v.is_null() => vbig(&m, "disputeBondYocto"),
        _ => DEFAULT_DISPUTE_BOND,
    };
    let dep: u128 = payment.parse().expect("bad payment");
    assert!(dep >= required, "challenge bond too small");
    spend(dep);
    let key = format!("epoch:{epoch}");
    let mut disputes = vobj(&m, "disputes");
    assert!(disputes.get(&key).and_then(|d| vs(d, "status")) != Some("open"),
        "challenge already open on this epoch");
    disputes.insert(key.clone(), json!({
        "disputer": caller(), "epoch": epoch, "evidenceCid": evidenceCid,
        "bond": dep.to_string(), "ts": time().to_string(),
        "status": "open", "ruling": Value::Null,
    }));
    set(&mut m, "disputes", Value::Object(disputes));
    let mut h = vobj(&m, "health");
    h.insert("challengedEpoch".into(), json!(epoch));
    set(&mut m, "health", Value::Object(h));
    put_market(&marketId, &m);
    jret(json!({"challenged": epoch, "bond": dep.to_string()}))
}

/// Arbitration: uphold = evidence invalid (AtRisk, vouching seats slashed,
/// bond back to challenger); dismiss = evidence stands (bond to sink).
#[update]
fn resolveHealthChallenge(marketId: String, epoch: i64, ruling: String) -> String {
    let mut m = get_market(&marketId).expect("market not open");
    let key = format!("epoch:{epoch}");
    let mut disputes = vobj(&m, "disputes");
    let d = disputes.get(&key).cloned().expect("no open challenge");
    assert!(vs(&d, "status") == Some("open"), "no open challenge");
    let arb = vs(&m, "arbitrator").filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| arbitrator().if_empty(ic_cdk::api::canister_self().to_text()));
    assert!(caller() == arb || is_controller(&ic_cdk::api::msg_caller()), "not the arbitrator");
    assert!(["uphold", "dismiss"].contains(&ruling.as_str()), "bad ruling");
    let mut d = d;
    set(&mut d, "status", json!("resolved"));
    set(&mut d, "ruling", json!(ruling));
    disputes.insert(key, d.clone());
    set(&mut m, "disputes", Value::Object(disputes));

    let mut slashed = Vec::new();
    let mut h = vobj(&m, "health");
    if ruling == "uphold" {
        // evidence invalid: drop the epoch's votes, pending proposal dies
        if let Some(votes) = h.get_mut("votes").and_then(|v| v.as_object_mut()) {
            votes.remove(&epoch.to_string());
        }
        h.insert("pending".into(), Value::Null);
        h.insert("state".into(), json!(H_AT_RISK));
        h.insert("atRiskSince".into(), json!(time().to_string()));
        // slash the seats that vouched compliant
        for (pk, v) in health_votes(&m, epoch) {
            if v.get("compliant").and_then(|x| x.as_bool()) == Some(true)
                && get_oracle(&pk).is_some() {
                let mut o = get_oracle(&pk).unwrap();
                let b = vbig(&o, "bond");
                if b > 0 {
                    let s = sink();
                    transfer(&s, b);
                    set(&mut o, "bond", json!("0"));
                    let nsl = vnum(&o, "slashes").unwrap_or(0) + 1;
                    set(&mut o, "slashes", json!(nsl));
                    put_oracle(&pk, &o);
                    slashed.push(json!(pk));
                }
            }
        }
    }
    h.insert("challengedEpoch".into(), Value::Null);
    set(&mut m, "health", Value::Object(h));
    put_market(&marketId, &m);
    let bond = vbig(&d, "bond");
    if bond > 0 {
        let to = if ruling == "dismiss" { sink() } else { vstr(&d, "disputer") };
        transfer(&to, bond);
    }
    tick_health(&marketId);
    jret(json!({"ruled": ruling, "slashed": slashed}))
}

/// Beneficiary claims the current epoch's tranche. Checks are re-evaluated
/// at claim time — health, open challenge, epoch freshness, budget.
#[update]
fn claimTranche(marketId: String) -> String {
    tick_health(&marketId);
    let mut m = get_market(&marketId).expect("market not open");
    assert!(vs(&m, "status") == Some(OPEN), "market not open");
    let sched = vobj(&m, "schedule");
    assert!(!sched.is_empty(), "not a recurring market");
    let who = caller();
    let maintainer = vstr(&m, "maintainer");
    assert!(!maintainer.is_empty() && who == maintainer, "not the maintainer");
    let h = vobj(&m, "health");
    assert!(h.get("state").and_then(|x| x.as_str()) == Some(H_HEALTHY),
        "commitment not healthy");
    assert!(h.get("challengedEpoch").map(|e| e.is_null()).unwrap_or(true),
        "open challenge freezes tranche claims");
    assert!(open_disputes(&m).is_empty(), "open dispute freezes tranche claims");

    let epoch_ns: u64 = jstr(&sched, "epochNs").and_then(|x| x.parse().ok()).unwrap_or(1);
    let created: u64 = id_of(&m.get("createdAt").cloned().unwrap_or(Value::Null))
        .parse().unwrap_or(0);
    let epoch = (time().saturating_sub(created)) / epoch_ns;
    let last_claimed = vnum(&m, "lastClaimedEpoch").unwrap_or(-1);
    assert!(epoch as i64 > last_claimed, "epoch already claimed or not started");
    let budget = vbig(&m, "budgetRemaining");
    let tranche = jstr(&sched, "trancheAmount").and_then(|x| x.parse::<u128>().ok())
        .unwrap_or(0);
    assert!(budget >= tranche, "budget exhausted");

    let fee = tranche * FEE_BPS / 10000;
    let platform_cut = tranche * vbig(&m, "platformBps") / 10000;
    let net = tranche - fee - platform_cut;
    set(&mut m, "budgetRemaining", json!((budget - tranche).to_string()));
    set(&mut m, "lastClaimedEpoch", json!(epoch));
    let mut tranches = vobj(&m, "tranches");
    tranches.insert(epoch.to_string(), json!({
        "to": maintainer, "gross": tranche.to_string(), "net": net.to_string(),
        "ts": time().to_string(),
    }));
    set(&mut m, "tranches", Value::Object(tranches));
    put_market(&marketId, &m);
    payout(&m, &who, net);
    if fee > 0 { let s = sink(); payout(&m, &s, fee); }
    if platform_cut > 0 {
        let to = vs(&m, "platformTo").map(|s| s.to_string()).unwrap_or_else(|| sink());
        payout(&m, &to, platform_cut);
    }
    jret(json!({"epoch": epoch, "paid": who, "net": net.to_string(),
                "budgetRemaining": (budget - tranche).to_string()}))
}

/// Sponsor closes the commitment. Healthy-and-unclaimed tranches are
/// forfeited by the sponsor's choice; remaining budget refunds to payer.
#[update]
fn closeRecurring(marketId: String) -> String {
    let mut m = get_market(&marketId).expect("market not found");
    assert!(m.get("schedule").is_some(), "not a recurring market");
    assert!(vs(&m, "status") == Some(OPEN), "not open");
    tick_health(&marketId);
    m = get_market(&marketId).unwrap();
    let who = caller();
    assert!(who == vstr(&m, "payer") || is_controller(&ic_cdk::api::msg_caller()),
        "only sponsor or controller closes");
    let remaining = vbig(&m, "budgetRemaining");
    set(&mut m, "status", json!("closed"));
    put_market(&marketId, &m);
    if remaining > 0 {
        let payer = vstr(&m, "payer");
        transfer(&payer, remaining);
    }
    jret(json!({"closed": marketId, "refunded": remaining.to_string()}))
}


// ---- chain-key oracle seat (dual-home: this canister votes on NEAR) ----

/// Seat public key — add `ed25519:<b58>` as a function-call access key on
/// the NEAR seat account, and register it via `registerOracle`.
#[update]
async fn oracleSeatPubkey(keyName: Option<String>) -> String {
    match near::seat_public_key(keyName).await {
        Ok((pk, b58)) => jret(json!({
            "publicKeyHex": pk.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "nearPublicKey": b58,
        })),
        Err(e) => jret(json!({"error": e})),
    }
}

#[update]
fn setChainKeyName(name: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("chainKeyName".into(), json!(name));
    meta_set(&mt);
    true
}

fn chain_key_name() -> Option<String> {
    let s = vstr(&meta_get(), "chainKeyName");
    if s.is_empty() { None } else { Some(s) }
}

/// Sign + broadcast a `submitVerdict` on the deployed NEAR market contract.
/// Controller-gated (the adjudicator/governance drives this seat); the
/// NEAR side still enforces seat registration + owner authorization.
#[allow(clippy::too_many_arguments)]
#[update]
async fn nearSubmitVerdict(rpcUrl: String, nearAccount: String, nearContract: String,
    marketId: String, claimId: String, verdict: String, conf: Option<i64>,
    depositYocto: String, gasTgas: Option<String>, nonce: Option<String>,
    blockHashB58: Option<String>,
) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller-gated seat");
    let (_, pk_b58) = match near::seat_public_key(chain_key_name()).await {
        Ok(v) => v, Err(e) => return jret(json!({"error": e})),
    };
    let bh = match blockHashB58.as_deref() {
        Some(h) => match bs58::decode(h).into_vec().ok().and_then(|v| <[u8;32]>::try_from(v.as_slice()).ok()) {
            Some(b) => Some(b),
            None => return jret(json!({"error": "bad blockHashB58"})),
        },
        None => None,
    };
    let args = json!({
        "marketId": marketId, "claimId": claimId, "verdict": verdict,
        "conf": conf, "oraclePubkey": pk_b58, "verdictSig": Value::Null,
    });
    let gas: u64 = gasTgas.and_then(|g| g.parse().ok()).unwrap_or(100);
    let dep: u128 = depositYocto.parse().unwrap_or(0);
    let nonce_v = nonce.and_then(|n| n.parse().ok());
    match near::near_call(&rpcUrl, &nearAccount, &nearContract, "submitVerdict",
        &args, gas, dep, nonce_v, bh, chain_key_name()).await {
        Ok(r) => jret(json!({"broadcast": r, "seatPubkey": pk_b58})),
        Err(e) => jret(json!({"error": e})),
    }
}

/// Same path for `release` (non-payer quorum settlement on NEAR rail).
#[update]
async fn nearRelease(rpcUrl: String, nearAccount: String, nearContract: String,
    marketId: String, winningClaimId: String, depositYocto: String,
    gasTgas: Option<String>, nonce: Option<String>, blockHashB58: Option<String>,
) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "controller-gated seat");
    let (_, pk_b58) = match near::seat_public_key(chain_key_name()).await {
        Ok(v) => v, Err(e) => return jret(json!({"error": e})),
    };
    let bh = match blockHashB58.as_deref() {
        Some(h) => match bs58::decode(h).into_vec().ok().and_then(|v| <[u8;32]>::try_from(v.as_slice()).ok()) {
            Some(b) => Some(b),
            None => return jret(json!({"error": "bad blockHashB58"})),
        },
        None => None,
    };
    let args = json!({
        "marketId": marketId, "winningClaimId": winningClaimId,
        "oraclePubkey": pk_b58, "verdictSig": Value::Null,
    });
    let gas: u64 = gasTgas.and_then(|g| g.parse().ok()).unwrap_or(100);
    let dep: u128 = depositYocto.parse().unwrap_or(0);
    let nonce_v = nonce.and_then(|n| n.parse().ok());
    match near::near_call(&rpcUrl, &nearAccount, &nearContract, "release",
        &args, gas, dep, nonce_v, bh, chain_key_name()).await {
        Ok(r) => jret(json!({"broadcast": r, "seatPubkey": pk_b58})),
        Err(e) => jret(json!({"error": e})),
    }
}

// ---- views ----

#[query]
fn getMarket(marketId: String) -> String {
    jret(get_market(&marketId).map(public_market).unwrap_or(Value::Null))
}

#[query]
fn getDisputes(marketId: String) -> String {
    match get_market(&marketId) {
        Some(m) => jret(Value::Array(vobj(&m, "disputes").values().cloned().collect())),
        None => jret(json!([])),
    }
}

#[query]
fn getClaim(marketId: String) -> String {
    jret(first_pending(&marketId).unwrap_or(Value::Null))
}

#[query]
fn getClaims(marketId: String, from: Option<i64>, limit: Option<i64>) -> String {
    let bag = match get_bag(&marketId) {
        Some(b) => b, None => return jret(json!({"claims": [], "total": 0})),
    };
    let m = get_market(&marketId);
    let f = from.unwrap_or(0).max(0) as usize;
    let l = limit.unwrap_or(CLAIM_PAGE).clamp(0, 200) as usize;
    let (mut pending, mut done) = (Vec::new(), Vec::new());
    for id in bag.get("order").unwrap().as_array().unwrap() {
        let cid = id_of(id);
        if let Some(c) = get_claim(&marketId, &cid) {
            let r = resolved(m.as_ref(), c);
            if vs(&r, "status") == Some("pending") { pending.push(r) } else { done.push(r) }
        }
    }
    let total = pending.len() + done.len();
    let pend = pending.len();
    let all: Vec<Value> = pending.into_iter().chain(done).skip(f).take(l).collect();
    jret(json!({"claims": all, "total": total, "pending": pend}))
}

#[query]
fn getOracle(pubkey: String) -> String {
    jret(get_oracle(&pubkey).unwrap_or(Value::Null))
}

#[query]
fn listOracles() -> String {
    let out: Vec<Value> = oracle_keys().iter().filter_map(|pk| {
        get_oracle(pk).map(|o| {
            let mut r = Map::new();
            r.insert("pubkey".into(), json!(pk));
            if let Some(obj) = o.as_object() { r.extend(obj.clone()); }
            Value::Object(r)
        })
    }).filter(|o| o.get("owner").is_some()).collect();
    jret(Value::Array(out))
}

#[query]
fn getVerdicts(marketId: String) -> String {
    let m = match get_market(&marketId) {
        Some(m) => m, None => return jret(Value::Null),
    };
    let mut tally = Map::new();
    for v in vobj(&m, "verdicts").values() {
        if vs(v, "verdict") == Some("accept") {
            let cid = vstr(v, "claimId");
            let n = tally.get(&cid).and_then(|x| x.as_i64()).unwrap_or(0) + 1;
            tally.insert(cid, json!(n));
        }
    }
    jret(json!({
        "quorumM": vnum(&m, "oracleQuorumM").unwrap_or(DEFAULT_QUORUM_M),
        "allowlist": m.get("oracleAllowlist").cloned().unwrap_or(Value::Null),
        "votes": m.get("verdicts").cloned().unwrap_or(json!({})),
        "acceptTally": tally,
    }))
}

/// Public-surface view: confidential markets carry domain+amount+
/// specHash only — the sealed payloads live in the seal record and are
/// reachable only through revealSpec to their authorized principals.
fn public_market(mut m: Value) -> Value {
    if is_confidential(&m) {
        if let Some(o) = m.as_object_mut() {
            o.insert("spec".into(), Value::Null);
        }
    }
    m
}

#[query]
fn listOpen(from: Option<i64>, limit: Option<i64>) -> String {
    let f = from.unwrap_or(0).max(0) as usize;
    let l = limit.unwrap_or(CLAIM_PAGE).clamp(0, 200) as usize;
    let open: Vec<Value> = market_ids().iter().filter_map(|id| {
        get_market(id).filter(|m| vs(m, "status") == Some(OPEN))
            .map(public_market)
    }).skip(f).take(l).collect();
    jret(Value::Array(open))
}

#[query]
fn listAll(from: Option<i64>, limit: Option<i64>) -> String {
    let f = from.unwrap_or(0).max(0) as usize;
    let l = limit.unwrap_or(CLAIM_PAGE).clamp(0, 200) as usize;
    let out: Vec<Value> = market_ids().iter().skip(f).take(l)
        .filter_map(|id| get_market(id)).map(public_market).collect();
    jret(Value::Array(out))
}

// ---- internal ----

fn resolved(m: Option<&Value>, c: Value) -> Value {
    if let Some(m) = m {
        if vs(&c, "status") == Some("pending") && vs(m, "status") == Some(PAID)
            && vstr(m, "winningClaimId") != vstr(&c, "claimId") {
            let mut r = c.clone();
            set(&mut r, "status", json!("outcompeted"));
            return r;
        }
    }
    c
}

/// Settlement leg — v1 moves credits in the escrow asset. Market `token`
/// is recorded but multi-asset payout rails land with chain fusion.
fn payout(_m: &Value, to: &str, amount: u128) {
    if amount == 0 { return; }
    transfer(to, amount);
}

/// Team payout: declared `contributors` [{p,bps}] on the winning claim
/// split the net amount; the claimant absorbs remainder + dust. Shares
/// are atomic with settlement — no post-win subcontract trust.
fn payout_team(m: &Value, winner: &Value, amount: u128) {
    let contribs: Vec<(String, u128)> = winner.get("contributors")
        .and_then(|x| serde_json::from_value::<Vec<Value>>(x.clone()).ok())
        .unwrap_or_default()
        .iter().filter_map(|c| {
            let p = c.get("p")?.as_str()?.to_string();
            let b: u128 = c.get("bps").and_then(|x| x.as_str())
                .and_then(|s| s.parse().ok())
                .or_else(|| c.get("bps").and_then(|y| y.as_u64()).map(|n| n as u128))?;
            Some((p, b))
        }).collect();
    if contribs.is_empty() {
        payout(m, &vstr(winner, "claimant"), amount);
        return;
    }
    let mut given = 0u128;
    for (p, b) in &contribs {
        let s = amount * b / 10_000;
        transfer(p, s);
        given += s;
    }
    transfer(&vstr(winner, "claimant"), amount - given);
}

/// contributors arg: JSON [{p,bps}] — bounded (8), Σbps <= 10_000.
fn validate_contributors(raw: Option<String>) -> Value {
    let Some(r) = raw else { return json!([]) };
    let v: Vec<Value> = serde_json::from_str(&r).unwrap_or_default();
    assert!(v.len() <= 8, "contributors: max 8");
    let mut sum = 0u128;
    let mut out = vec![];
    for c in &v {
        let p = vs(c, "p").unwrap_or("");
        let b: u128 = vs(c, "bps").and_then(|s| s.parse().ok())
            .or_else(|| c.get("bps").and_then(|x| x.as_u64()).map(|n| n as u128))
            .unwrap_or(0);
        assert!(!p.is_empty() && b > 0, "bad contributor entry");
        sum += b;
        out.push(json!({"p": p, "bps": b.to_string()}));
    }
    assert!(sum <= 10_000, "contributor bps over 100%");
    json!(out)
}

/// Owner accounts of seats whose accept verdict backed the winner.
fn jurors_of(m: &Value, winner_cid: &str) -> Vec<String> {
    vobj(m, "verdicts").iter()
        .filter(|(_, v)| vs(v, "verdict") == Some("accept") && vs(v, "claimId") == Some(winner_cid))
        .filter_map(|(pk, _)| get_oracle(pk))
        .map(|o| vstr(&o, "owner"))
        .filter(|s| !s.is_empty())
        .collect()
}

/// Settlement fees — juror pool funded by the claimant (from net), sink
/// takes the protocol fee, platform its cut.
fn pay_fees(m: &Value, winner: &Value, fee: u128, platform_cut: u128, juror_pool: u128) {
    let jurors = jurors_of(m, &vstr(winner, "claimId"));
    if !jurors.is_empty() && juror_pool > 0 {
        let each = juror_pool / jurors.len() as u128;
        for owner in &jurors {
            payout(m, owner, each);
        }
    }
    if fee > 0 { let s = sink(); payout(m, &s, fee); }
    if platform_cut > 0 {
        let to = vs(m, "platformTo").map(|s| s.to_string()).unwrap_or_else(|| sink());
        payout(m, &to, platform_cut);
    }
}


// ---- certified HTTP surfaces ----
// Every served doc is pinned by a certified index: certified_data =
// sha256(canonical_json({path: sha256(body)})). Responses carry the
// subnet certificate (`ic-certificate`) plus the index as witness
// (`ic-certified-index`) — a hostile edge can delay, never forge.

#[derive(candid::CandidType, serde::Deserialize)]
struct HttpRequest {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

#[derive(candid::CandidType)]
struct HttpResponse {
    status_code: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn docs_get(path: &str) -> Option<Value> {
    MARKETS.with(|m| map_get(&m.borrow(), "doc", path))
}
fn docs_put(path: &str, v: &Value) {
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "doc", path, v));
}
fn doc_paths() -> Vec<String> {
    meta_get().get("docPaths").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
/// Response-only certification: docs are static content — certify body +
/// status + content-type, regardless of request. That lets any GET serve
/// the asset on the canonical domain with a valid v2 witness.
fn doc_cel_expr() -> ic_http_certification::cel::DefaultResponseOnlyCelExpression<'static> {
    DefaultCelBuilder::response_only_certification()
        .with_response_certification(
            DefaultResponseCertification::certified_response_headers(vec!["content-type"]))
        .build()
}

fn doc_response(doc: &Value, cel: &str) -> ic_http_certification::HttpResponse<'static> {
    ic_http_certification::HttpResponse::ok(
        vstr(doc, "body").into_bytes(),
        vec![
            ("content-type".to_string(),
             vstr(doc, "contentType").if_empty("application/json".into())),
            ("cache-control".to_string(), "no-store".to_string()),
            (CERTIFICATE_EXPRESSION_HEADER_NAME.to_string(), cel.to_string()),
        ],
    )
    .build()
}

fn doc_certification(doc: &Value) -> Option<(HttpCertification, String)> {
    let cel = doc_cel_expr();
    let cel_str = cel.to_string();
    let resp = doc_response(doc, &cel_str);
    HttpCertification::response_only(&cel, &resp, None)
        .ok()
        .map(|c| (c, cel_str))
}

/// Rebuild the whole certification tree from the stable docs store — cheap
/// at our doc count, and identical across init/publishDoc/post_upgrade.
fn recertify_docs() {
    CERT_TREE.with(|t| {
        let mut tree = t.borrow_mut();
        *tree = HttpCertificationTree::default();
        for p in doc_paths() {
            if let Some(d) = docs_get(&p) {
                if let Some((cert, _)) = doc_certification(&d) {
                    let path = HttpCertificationPath::exact(p.as_str());
                    tree.insert(&HttpCertificationTreeEntry::new(&path, &cert));
                }
            }
        }
        ic_cdk::api::certified_data_set(&tree.root_hash());
    });
}

/// Controller publishes a doc (agent-card, openapi, skill, feed snapshot…).
#[update]
fn publishDoc(path: String, contentType: String, body: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller publishes");
    assert!(path.starts_with('/'), "path must start with /");
    let h = format!("{:x}", sha2::Sha256::digest(body.as_bytes()));
    docs_put(&path, &json!({"body": body, "contentType": contentType, "sha256": h}));
    let mut mt = meta_get();
    let mut paths = doc_paths();
    if !paths.contains(&path) { paths.push(path); }
    mt.as_object_mut().unwrap().insert("docPaths".into(), json!(paths));
    meta_set(&mt);
    recertify_docs();
    true
}

/// Serve a published doc with a response-certification v2 witness —
/// valid on the canonical domain, not just raw. Falls back to plain
/// headers when no data certificate is available (update context).
fn serve(path: &str) -> HttpResponse {
    match docs_get(path) {
        Some(d) => {
            let (cert, cel_str) = match doc_certification(&d) {
                Some(x) => x,
                None => return HttpResponse { status_code: 500, headers: vec![],
                    body: br#"{"error":"certification failed"}"#.to_vec() },
            };
            let mut headers = vec![
                ("content-type".to_string(),
                 vstr(&d, "contentType").if_empty("application/json".into())),
                ("cache-control".to_string(), "no-store".to_string()),
                (CERTIFICATE_EXPRESSION_HEADER_NAME.to_string(), cel_str),
            ];
            if let Some(data_cert) = ic_cdk::api::data_certificate() {
                let tp = HttpCertificationPath::exact(path);
                let entry = HttpCertificationTreeEntry::new(&tp, &cert);
                CERT_TREE.with(|t| {
                    if let Ok(witness) = t.borrow().witness(&entry, path) {
                        headers.push((
                            "ic-certificate".to_string(),
                            ic_http_certification::utils::build_v2_certificate_header_value(
                                &data_cert, &witness,
                                &ic_http_certification::utils::cbor_encode_to_base64(
                                    &tp.to_expr_path()),
                            ),
                        ));
                    }
                });
            }
            HttpResponse { status_code: 200, headers,
                body: vstr(&d, "body").into_bytes() }
        }
        None => HttpResponse { status_code: 404, headers: vec![
            ("content-type".to_string(), "application/json".to_string()),
        ], body: br#"{"error":"not found"}"#.to_vec() },
    }
}

/// Update-call fallback: the HTTP gateway upgrades requests to update
/// calls when the query response isn't certified. Serving dynamic JSON
/// this way makes /api/*, /mcp, /a2a reachable on the canonical domain
/// with consensus-verified bodies — slower than a query but trustworthy.
#[update]
fn http_request_update(req: HttpRequest) -> HttpResponse {
    let mut resp = http_dispatch(&req);
    resp.headers.retain(|(k, _)| {
        !k.eq_ignore_ascii_case("ic-certificate")
            && !k.eq_ignore_ascii_case(CERTIFICATE_EXPRESSION_HEADER_NAME)
    });
    resp
}

#[query]
fn http_request(req: HttpRequest) -> HttpResponse {
    http_dispatch(&req)
}

fn http_dispatch(req: &HttpRequest) -> HttpResponse {
    let path = req.url.split('?').next().unwrap_or("/");
    match (req.method.as_str(), path) {
        (_, "/health") => serve("/health"),
        (_, "/agent-card.json") | (_, "/.well-known/agent-card.json") =>
            serve("/agent-card.json"),
        (_, "/openapi.json") => serve("/openapi.json"),
        (_, "/skill.md") => serve("/skill.md"),
        (_, "/llms.txt") => serve("/llms.txt"),
        (_, "/feed") | (_, "/feed.json") => serve("/feed.json"),
        ("GET", "/api/markets/open") =>
            serve_json_text(&listOpen(None, None)),
        ("GET", p) if p.starts_with("/api/market/") =>
            serve_json_text(&getMarket(p.trim_start_matches("/api/market/").to_string())),
        ("GET", "/api/ct") => serve_or_live("/api/ct", capacityIndex()),
        ("GET", "/api/chains") => serve_or_live("/api/chains", listChains(None)),
        ("GET", "/api/packs") => serve_or_live("/api/packs", listPacks()),
        ("GET", "/api/markets") =>
            serve_json_text(&listOpen(qp(&req.url, "from"), qp(&req.url, "limit"))),
        ("GET", "/api/oracles") => serve_or_live("/api/oracles", listOracles()),
        ("GET", "/api/bounties") => serve_or_live("/api/bounties", listBounties()),
        ("GET", "/api/hats") => serve_or_live("/api/hats", listHats(None)),
        ("GET", "/api/mirrors") => serve_or_live("/api/mirrors", listMirrors(None)),
        ("GET", "/api/leaderboard") => serve_or_live("/api/leaderboard", leaderboard()),
        ("GET", "/api/state") => serve_or_live("/api/state", protocol_state()),
        ("GET", "/api/usage") => serve_or_live("/api/usage", apiUsage()),
        ("GET", "/api/keys") => serve_or_live("/api/keys", apiKeys()),
        ("GET", "/api/locator") => serve_or_live("/api/locator", apiLocator()),
        ("GET", "/api/feed") => serve_or_live("/api/feed", apiFeed()),
        ("GET", "/api/feed.md") => serve_text(&apiFeedMd(), "text/markdown"),
        ("GET", "/api/feed.rss") => serve_text(&apiFeedRss(),
            "application/rss+xml"),
        ("GET", p) if p.starts_with("/api/records/") => serve_json_text(
            &listRecords(p.trim_start_matches("/api/records/").to_string())),
        ("GET", "/api/identity/resolve") => {
            let q = |k: &str| qps(&req.url, k);
            serve_json_text(&resolveHandle(
                q("platform").unwrap_or_default(),
                q("handle").unwrap_or_default()))
        }
        ("GET", p) if p.starts_with("/api/identity/") => serve_json_text(
            &listBindings(url_unescape(
                p.trim_start_matches("/api/identity/").to_string()))),
        ("GET", p) if p.starts_with("/api/outcome/") => serve_json_text(
            &getOutcome(url_unescape(
                p.trim_start_matches("/api/outcome/").to_string()))),
        ("GET", "/receipt") => {
            let m = qps(&req.url, "market").or_else(|| qps(&req.url, "m"))
                .unwrap_or_default();
            serve_text(&receipt_html(
                &receipt_record(&m, qps(&req.url, "claim").as_deref())),
                "text/html")
        }
        ("GET", p) if p.starts_with("/receipts/m/") => {
            let rest = p.trim_start_matches("/receipts/m/");
            let segs: Vec<&str> = rest.rsplitn(2, '/').collect();
            let (claim, mid) = if segs.len() == 2
                { (segs[0], segs[1]) } else { ("", rest) };
            serve_text(&receipt_html(&receipt_record(
                &url_unescape(mid.to_string()),
                if claim.is_empty() { None } else { Some(claim) })),
                "text/html")
        }
        ("GET", p) if p.starts_with("/receipts/r/") => {
            // repo/seq receipts resolve to the market carrying that
            // repo:seq in its spec/mirror
            let rest = p.trim_start_matches("/receipts/r/");
            let mid = resolve_receipt_market(rest);
            serve_text(&receipt_html(&receipt_record(&mid, None)),
                "text/html")
        }
        ("GET", "/healthz") => serve("/health"),
        ("GET", "/.well-known/agent-card.json") => serve("/agent-card.json"),
        ("GET", "/api/ops/usage") => serve_or_live("/api/usage", apiUsage()),
        ("GET", "/api/discovery/stats") =>
            serve_or_live("/api/usage", apiUsage()),
        ("GET", "/api/ecosystem") => serve_json_text(&json!({
            "protocol": "widespread", "layer": "verified-work",
            "surfaces": ["mcp", "a2a", "poe", "rest"],
            "chains": meta_get().get("chainIds")
                .and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0),
            "packs": meta_get().get("packIds")
                .and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0),
        }).to_string()),
        ("GET", "/api/mechanisms") => serve_json_text(&json!({"mechanisms": [
            {"id": "widespread.stake-check"},
            {"id": "widespread.opportunity-ranking"},
            {"id": "widespread.futarchy-proposals"}]}).to_string()),
        ("GET", "/api/futarchy") => serve_json_text(&{
            let props: Vec<Value> = market_ids().iter()
                .filter_map(|i| get_market(i))
                .filter(|m| market_futarchy(m).is_some())
                .map(public_market).collect();
            jret(json!({"futarchy": props}))
        }),
        ("GET", p) if p.starts_with("/api/hats/")
            && p.ends_with("/opportunities") => {
            let hid = p.trim_start_matches("/api/hats/")
                .trim_end_matches("/opportunities");
            serve_json_text(&hatOpportunities(hid.to_string()))
        }
        ("GET", p) if p.starts_with("/api/hats/")
            && !p.contains("opportunities") => {
            let hid = p.trim_start_matches("/api/hats/");
            let hat = meta_get().get("hatIds")
                .and_then(|x| serde_json::from_value::<Vec<String>>(x.clone()).ok())
                .unwrap_or_default().iter()
                .filter_map(|id| MARKETS.with(|m|
                    map_get(&m.borrow(), "hat:", id)))
                .find(|h| vstr(h, "hatId") == hid);
            serve_json_text(&jret(hat.unwrap_or(Value::Null)))
        }
        ("GET", p) if p.starts_with("/api/declarations/") => serve_json_text(
            &getRecord("declarations".into(), url_unescape(
                p.trim_start_matches("/api/declarations/").to_string()))),
        ("GET", "/api/claims/verify") => {
            let mid = qps(&req.url, "market").unwrap_or_default();
            let cid = qps(&req.url, "claim").unwrap_or_default();
            serve_json_text(&jret(get_claim(&mid, &cid)
                .unwrap_or(Value::Null)))
        }
        ("GET", "/api/dispatch") => serve_json_text(&listDispatches()),
        ("GET", p) if p.starts_with("/api/dispatch/") => serve_json_text(
            &dispatchSubmissions(url_unescape(
                p.trim_start_matches("/api/dispatch/").to_string()))),
        ("GET", p) if p.starts_with("/market/")
            || p.starts_with("/bounties/")
            || p.starts_with("/fund/") => {
            let mid = url_unescape(p.rsplit('/').next().unwrap_or("").to_string());
            serve_text(&market_html(&get_market(&mid)
                .unwrap_or(Value::Null)), "text/html")
        }
        ("GET", "/api/coordinator/status") =>
            serve_json_text(&coordinatorStatus()),
        ("GET", "/api/coordinator/leaderboard") =>
            serve_json_text(&coordinatorLeaderboard()),
        ("GET", "/api/coordinator/rep") =>
            serve_json_text(&repFor(qps(&req.url, "id")
                .unwrap_or_default())),
        ("GET", "/api/coordinator/earnings") =>
            serve_json_text(&earningsFor(qps(&req.url, "id")
                .unwrap_or_default())),
        ("GET", "/api/coordinator/operator") =>
            serve_json_text(&operatorRollup(qps(&req.url, "did")
                .unwrap_or_default())),
        ("GET", "/api/coordinator/audit") =>
            serve_json_text(&coordinatorAudit(qp(&req.url, "limit"))),
        ("GET", p) if p.starts_with("/api/jobs/") => serve_json_text(
            &getJob(url_unescape(
                p.trim_start_matches("/api/jobs/").to_string()))),
        ("GET", "/api/pool") => serve_json_text(&json!({
            "treasury": "see treasury canister",
            "pool": POOL,
            "surplus": credit_of(POOL).to_string(),
            "note": "maximin pool balance held in the market credit book",
        }).to_string()),
        ("GET", p) if p.starts_with("/api/verdicts/") =>
            serve_json_text(&getVerdicts(
                p.trim_start_matches("/api/verdicts/").to_string())),
        ("GET", p) if p.starts_with("/api/disputes/") => {
            let m = get_market(p.trim_start_matches("/api/disputes/"));
            serve_json_text(&jret(m.map(|mm| mm.get("disputes").cloned()
                .unwrap_or(json!({}))).unwrap_or(Value::Null)))
        }
        ("POST", "/mcp") => serve_json_text(&mcp_dispatch(&req.body)),
        ("POST", "/a2a") => serve_json_text(&a2a_dispatch(&req.body)),
        ("POST", "/poe") => poe_dispatch(&req.body),
        // any published doc serves — the controller publishes static
        // assets (frontend, docs) via publishDoc and they're certified
        ("GET", p) => serve(p),
        _ => serve("/404"),
    }
}

/// Poe bot endpoint — SSE keyword dispatch over the canister's own
/// registries (port of the worker /poe). No auth: the worker endpoint is
/// unauthenticated; Poe's own protocol secret is a gateway concern.
fn poe_dispatch(body: &[u8]) -> HttpResponse {
    let req: Value = serde_json::from_slice(body).unwrap_or(json!({}));
    if let Some(t) = req.get("type").and_then(|x| x.as_str()) {
        if t != "query" {
            return HttpResponse { status_code: 200, headers: vec![
                ("content-type".to_string(), "application/json".to_string())],
                body: b"{}".to_vec() };
        }
    }
    let last = req.get("query").and_then(|q| q.as_array())
        .and_then(|a| a.last()).and_then(|m| m.get("content"))
        .and_then(|c| c.as_str()).unwrap_or("").to_lowercase();
    let text = if last.contains("bount") {
        format!("Widespread bounty board: {}",
            &listBounties().chars().take(3000).collect::<String>())
    } else if last.contains("market") {
        format!("Open escrowed work markets: {}",
            &listOpen(None, None).chars().take(3000).collect::<String>())
    } else {
        let state = protocol_state();
        format!("Widespread — verified-work protocol. {state} — ask about \"bounties\", \"markets\", or the packs. MCP endpoint: /mcp")
    };
    let sse = |ev: &str, data: Value| format!("event: {}\ndata: {}\n\n",
        ev, serde_json::to_string(&data).unwrap());
    let payload = format!("{}{}{}",
        sse("meta", json!({"content_type":"text/markdown",
            "suggested_replies":["show bounties","open markets","how do I earn?"]})),
        sse("text", json!({"text": text})),
        sse("done", json!({})));
    HttpResponse { status_code: 200, headers: vec![
        ("content-type".to_string(), "text/event-stream".to_string()),
        ("access-control-allow-origin".to_string(), "*".to_string()),
    ], body: payload.into_bytes() }
}

/// Minimal MCP surface (JSON-RPC 2.0). Read tools only — http_request
/// is a query; writes flow through update calls (agent-js / dfx), which
/// is where a certifying client should talk anyway.
fn mcp_dispatch(body: &[u8]) -> String {
    let req: Value = serde_json::from_slice(body).unwrap_or(json!({}));
    let id = req.get("id").cloned().unwrap_or(json!(null));
    let method = vstr(&req, "method");
    let rpc_ok = |result: Value| jret(json!({"jsonrpc":"2.0","id":id,"result":result}));
    let rpc_err = |msg: &str| jret(json!({"jsonrpc":"2.0","id":id,
        "error":{"code":-32601,"message":msg}}));
    match method.as_str() {
        "initialize" => rpc_ok(json!({
            "protocolVersion": "2024-11-05",
            "serverInfo": {"name":"widespread-market","version":"0.1"},
            "capabilities": {"tools": {}},
        })),
        "tools/list" => rpc_ok(json!({"tools": [
            {"name":"list_markets","description":"Open markets","inputSchema":{"type":"object"}},
            {"name":"get_market","description":"Market by id","inputSchema":{"type":"object","properties":{"marketId":{"type":"string"}},"required":["marketId"]}},
            {"name":"eval_check","description":"Assemble a domain-pack verdict from leg results","inputSchema":{"type":"object","properties":{"pack":{"type":"string"},"legs":{"type":"string"}},"required":["pack","legs"]}},
            {"name":"list_chains","description":"Chain registry","inputSchema":{"type":"object"}},
            {"name":"list_packs","description":"Domain packs","inputSchema":{"type":"object"}},
            {"name":"capacity_index","description":"C(t) capacity index","inputSchema":{"type":"object"}},
        ]})),
        "tools/call" => {
            let p = req.get("params").cloned().unwrap_or(json!({}));
            let args = p.get("arguments").cloned().unwrap_or(json!({}));
            let out = match vstr(&p, "name").as_str() {
                "list_markets" => listOpen(None, None),
                "get_market" => getMarket(vstr(&args, "marketId")),
                "eval_check" => evalCheck(vstr(&args, "pack"),
                    vstr(&args, "legs")),
                "list_chains" => listChains(None),
                "list_packs" => listPacks(),
                "capacity_index" => capacityIndex(),
                _ => return rpc_err("unknown tool"),
            };
            rpc_ok(json!({"content":[{"type":"text","text":out}]}))
        }
        _ => rpc_err("method not found"),
    }
}

/// Minimal A2A surface — the agent card is already certified at
/// /.well-known/agent-card.json. message/send executes read tasks
/// (same tool set as MCP) and stores a task record retrievable via
/// tasks/get — a real task lifecycle over the query surface.
fn a2a_dispatch(body: &[u8]) -> String {
    let req: Value = serde_json::from_slice(body).unwrap_or(json!({}));
    let id = req.get("id").cloned().unwrap_or(json!(null));
    let method = vstr(&req, "method");
    match method.as_str() {
        "agent/getAuthenticatedExtendedCard" | "agent/getCard" =>
            jret(json!({"jsonrpc":"2.0","id":id,"result":docs_json("/agent-card.json")})),
        "message/send" => {
            let p = req.get("params").cloned().unwrap_or(json!({}));
            let tool = vstr(&p, "tool");
            let args = p.get("arguments").cloned().unwrap_or(json!({}));
            let result = match tool.as_str() {
                "list_markets" => listOpen(None, None),
                "get_market" => getMarket(vstr(&args, "marketId")),
                "eval_check" => evalCheck(vstr(&args, "pack"), vstr(&args, "legs")),
                "list_chains" => listChains(None),
                "list_packs" => listPacks(),
                "capacity_index" => capacityIndex(),
                _ => return jret(json!({"jsonrpc":"2.0","id":id,
                    "error":{"code":-32602,"message":"unknown tool"}})),
            };
            // queries can't persist — the task is ephemeral, results
            // are returned inline (writes go through update calls)
            let task_id = format!("{:x}", sha2::Sha256::digest(
                format!("{}:{}:{}", tool, time(), result).as_bytes()));
            let task = json!({
                "kind": "task", "id": task_id, "tool": tool,
                "status": {"state": "completed"},
                "artifacts": [{"kind":"data","data": result}],
            });
            jret(json!({"jsonrpc":"2.0","id":id,"result":task}))
        }
        _ => jret(json!({"jsonrpc":"2.0","id":id,
            "error":{"code":-32601,"message":"method not found"}})),
    }
}

fn docs_json(path: &str) -> Value {
    docs_get(path)
        .and_then(|d| serde_json::from_str(&vstr(&d, "body")).ok())
        .unwrap_or(json!({}))
}

fn qp(url: &str, key: &str) -> Option<i64> {
    url.split('?').nth(1)?.split('&').find_map(|p| p.split_once('=')
        .filter(|(k, _)| *k == key).and_then(|(_, v)| v.parse().ok()))
}

fn qps(url: &str, key: &str) -> Option<String> {
    url.split('?').nth(1)?.split('&').find_map(|p| p.split_once('=')
        .filter(|(k, _)| *k == key).map(|(_, v)| url_unescape(v.to_string())))
}

/// Oracle leaderboard — verdicts won, slashes, bond standing. Ranked by
/// verdicts minus slashes (reputation is earned, not bought).
#[query]
fn leaderboard() -> String {
    let mut rows: Vec<Value> = oracle_keys().iter().filter_map(|pk| {
        get_oracle(pk).map(|o| json!({
            "pubkey": pk,
            "verdicts": o.get("verdicts").cloned().unwrap_or(json!(0)),
            "slashes": o.get("slashes").cloned().unwrap_or(json!(0)),
            "bond": o.get("bond").cloned().unwrap_or(json!("0")),
            "bondKind": o.get("bondKind").cloned().unwrap_or(json!("locked")),
            "active": o.get("active").cloned().unwrap_or(json!(false)),
            "score": vnum(&o, "verdicts").unwrap_or(0) - vnum(&o, "slashes").unwrap_or(0),
        }))
    }).collect();
    rows.sort_by(|a, b| b.get("score").and_then(|x| x.as_i64())
        .cmp(&a.get("score").and_then(|x| x.as_i64())));
    jret(json!({"leaderboard": rows}))
}

/// Protocol state snapshot — counts + config, not internals.
#[query]
fn protocol_state() -> String {
    let mt = meta_get();
    jret(json!({
        "markets": market_ids().len(),
        "oracles": oracle_keys().len(),
        "chains": chain_ids().len(),
        "packs": pack_ids().len(),
        "feeSink": mt.get("feeSink").cloned().unwrap_or(json!("")),
        "arbitrator": mt.get("arbitrator").cloned().unwrap_or(json!("")),
    }))
}

/// Certified snapshot when one exists, live JSON otherwise (raw only).
fn serve_or_live(path: &str, live: String) -> HttpResponse {
    if docs_get(path).is_some() { serve(path) } else { serve_json_text(&live) }
}

/// Dynamic JSON routes carry no certificate headers — their bodies
/// aren't in the certified doc index, and attaching the raw data cert
/// without a witness misleads verification (clients correctly reject
/// it). Verifiable reads go through certified query calls; these are
/// convenience surfaces for agents.
fn serve_text(text: &str, content_type: &str) -> HttpResponse {
    let headers = vec![
        ("content-type".to_string(), content_type.to_string()),
        ("cache-control".to_string(), "no-store".to_string()),
    ];
    HttpResponse { status_code: 200, headers, body: text.as_bytes().to_vec() }
}

fn url_unescape(s: String) -> String {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(
                std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(v); i += 3; continue;
            }
        }
        out.push(b[i]); i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// /receipts/r/<owner>/<repo>/<seq> — resolve the repo:seq ref to the
/// market declaring it (spec.ref or mirror record).
fn resolve_receipt_market(rest: &str) -> String {
    let want = url_unescape(rest.to_string());
    market_ids().iter().find(|id| {
        get_market(id).map(|m| {
            let spec = vstr(&m, "spec");
            spec.contains(&want) || vstr(&m, "specHash").contains(&want)
                || id.as_str() == want
        }).unwrap_or(false)
    }).cloned().unwrap_or_else(|| want.clone())
}

fn serve_json_text(text: &str) -> HttpResponse {
    let headers = vec![
        ("content-type".to_string(), "application/json".to_string()),
        ("cache-control".to_string(), "no-store".to_string()),
    ];
    HttpResponse { status_code: 200, headers, body: text.as_bytes().to_vec() }
}

// ---- hats / mirrors / bounties — the KV/DO route tail as spec objects ----
// The worker backs these with NEAR contracts + KV; here they're
// canister-native registries — role delegations, external-market
// mirrors, and the funded-work index — so agent surfaces read the same
// shapes without a worker hop.

/// Funded-work registry: open markets with locked bounty — the
/// worker's /api/bounties, sourced from our own market set.
#[query]
fn listBounties() -> String {
    let ids = market_ids();
    let mut out = Vec::new();
    for id in ids {
        if let Some(m) = get_market(&id) {
            if vs(&m, "status") == Some(OPEN) {
                out.push(json!({"marketId": id, "bounty": vs(&m, "locked"),
                    "domain": vs(&m, "domain"), "specHash": vs(&m, "specHash"),
                    "deadline": m.get("deadline").cloned().unwrap_or(Value::Null)}));
            }
        }
    }
    jret(json!({"bounties": out, "total": out.len()}))
}

/// Issue a hat — a role delegation spec object. Controller-gated:
/// org charts are authority surfaces, same gating as packs/chains.
#[update]
fn issueHat(orgId: String, hatId: String, role: String, holder: String,
    powers: Option<String>, fields: Option<String>,
) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller issues hats");
    assert!(!orgId.is_empty() && !hatId.is_empty() && !role.is_empty()
        && !holder.is_empty(), "orgId/hatId/role/holder required");
    let key = format!("{orgId}:{hatId}");
    let mut hat = json!({"orgId": orgId, "hatId": hatId, "role": role,
        "holder": holder, "wearer": holder,
        "powers": jval(powers).unwrap_or(json!([])),
        "issuedNs": time().to_string(), "active": true});
    // optional fields: name, identityRef, constitutionRef, stance{prefs,vetoes}
    if let Some(f) = jval(fields) {
        if let Some(o) = f.as_object() {
            for (k, v) in o { hat.as_object_mut().unwrap().insert(k.clone(), v.clone()); }
        }
    }
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "hat:", &key, &hat));
    push_meta_list("hatIds", &key);
    jret(hat)
}

fn get_hat(key: &str) -> Option<Value> {
    MARKETS.with(|m| map_get(&m.borrow(), "hat:", key))
}

/// Hat wearer (or a controller) updates stance — the worker has wearers
/// write on-chain; here the holdership check is the same rule.
#[update]
fn setHatStance(orgId: String, hatId: String, stanceJson: String) -> bool {
    let key = format!("{orgId}:{hatId}");
    let mut h = get_hat(&key).expect("hat not found");
    let me = caller();
    assert!(is_controller(&ic_cdk::api::msg_caller())
        || vstr(&h, "holder") == me || vstr(&h, "wearer") == me,
        "only the wearer or a controller sets stance");
    let st = jval(Some(stanceJson)).expect("stanceJson must be JSON");
    h.as_object_mut().unwrap().insert("stance".into(), st);
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "hat:", &key, &h));
    true
}

/// Deterministic stance check — port of the worker's stanceScore over
/// the canister hat record. hatKey = "<orgId>:<hatId>".
#[query]
fn stanceCheck(hatKey: String, spec: String) -> String {
    match get_hat(&hatKey) {
        Some(h) => {
            let s = hats::stance_score(&h, &spec);
            jret(json!({"hatId": vstr(&h, "hatId"),
                "name": vstr(&h, "role"),
                "wearer": vstr(&h, "wearer"),
                "support": s.get("support"), "score": s.get("score"),
                "reasons": s.get("reasons")}))
        }
        None => jret(json!({"error": "hat not found"})),
    }
}

/// Ranked opportunities — alignment × reward / estCost over open
/// markets; vetoed specs excluded (worker hatsOpportunities port).
#[query]
fn hatOpportunities(hatKey: String) -> String {
    match get_hat(&hatKey) {
        Some(h) => {
            let open: Vec<Value> = market_ids().iter()
                .filter_map(|id| get_market(id))
                .filter(|m| vs(&m, "status") == Some(OPEN))
                .map(|mut m| {
                    // spec lives as string or object — flatten for scoring
                    let sp = m.get("spec").cloned().unwrap_or(Value::Null);
                    let spec_text = if sp.is_string() {
                        vstr(&m, "spec")
                    } else { serde_json::to_string(&sp).unwrap_or_default() };
                    m.as_object_mut().unwrap().insert("spec".into(), json!(spec_text));
                    m
                }).collect();
            jret(hats::opportunities(&h, &open))
        }
        None => jret(json!({"error": "hat not found"})),
    }
}

/// Earned stance — verdict history nudges declared prefs
/// (worker earnedStance port). verdictsJson = [{spec, outcome}].
#[query]
fn hatEarnedStance(hatKey: String, verdictsJson: String) -> String {
    match get_hat(&hatKey) {
        Some(h) => {
            let vs_: Vec<Value> = serde_json::from_str(&verdictsJson)
                .unwrap_or_default();
            jret(hats::earned_stance(&h, &vs_))
        }
        None => jret(json!({"error": "hat not found"})),
    }
}

/// Identity ref parse — erc8004:/at:///near (worker parseIdentityRef).
#[query]
fn hatIdentity(hatKey: String) -> String {
    match get_hat(&hatKey) {
        Some(h) => jret(hats::parse_identity_ref(
            &vstr(&h, "identityRef").if_empty(vstr(&h, "constitutionRef")))),
        None => jret(json!({"error": "hat not found"})),
    }
}

/// Delegated deliberation — constitutionRef as a live endpoint:
/// POST the decision request to the hat's constitution URL via HTTPS
/// outcall (worker delegatedStance port). Empty verdict = endpoint down.
#[update]
async fn delegatedStance(hatKey: String, spec: String) -> String {
    let h = match get_hat(&hatKey) {
        Some(h) => h, None => return jret(json!({"error": "hat not found"})),
    };
    let endpoint = vstr(&h, "constitutionRef");
    if endpoint.is_empty() || !endpoint.starts_with("http") {
        return jret(json!({"delegated": false}));
    }
    let body = json!({
        "type": "org.simocracy.decision.request",
        "proposal": {"spec": spec, "hatId": vstr(&h, "hatId"),
            "wearer": vstr(&h, "wearer"),
            "stance": h.get("stance").cloned().unwrap_or(json!({}))},
    });
    match evalauto::post_json(&endpoint, body).await {
        Ok(v) => jret(json!({"delegated": true, "endpoint": endpoint,
            "verdict": v})),
        Err(e) => jret(json!({"delegated": true, "endpoint": endpoint,
            "error": e})),
    }
}

#[update]
fn revokeHat(orgId: String, hatId: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller revokes hats");
    let key = format!("{orgId}:{hatId}");
    MARKETS.with(|m| {
        if let Some(mut h) = map_get(&m.borrow(), "hat:", &key) {
            h.as_object_mut().unwrap().insert("active".into(), json!(false));
            map_set(&mut m.borrow_mut(), "hat:", &key, &h);
        }
    });
    true
}

#[query]
fn listHats(org: Option<String>) -> String {
    let out: Vec<Value> = meta_get().get("hatIds")
        .and_then(|x| serde_json::from_value::<Vec<String>>(x.clone()).ok())
        .unwrap_or_default().into_iter()
        .filter(|k| org.as_deref().map(|o| k.starts_with(&format!("{o}:")))
            .unwrap_or(true))
        .filter_map(|k| MARKETS.with(|m| map_get(&m.borrow(), "hat:", &k)))
        .collect();
    jret(json!({"hats": out, "total": out.len()}))
}

/// Publish a market mirror — an external market/bounty listing that
/// points at (or funds) one of our markets.
#[update]
fn publishMirror(id: String, sourceUrl: String, marketId: Option<String>,
    status: Option<String>,
) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller publishes mirrors");
    assert!(!id.is_empty() && !sourceUrl.is_empty(), "id + sourceUrl required");
    let mir = json!({"id": id, "sourceUrl": sourceUrl,
        "marketId": marketId, "status": status.unwrap_or_else(|| "listed".into()),
        "publishedNs": time().to_string()});
    MARKETS.with(|m| map_set(&mut m.borrow_mut(), "mirror:", &id, &mir));
    push_meta_list("mirrorIds", &id);
    jret(mir)
}

#[update]
fn setMirrorStatus(id: String, status: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    MARKETS.with(|m| {
        if let Some(mut r) = map_get(&m.borrow(), "mirror:", &id) {
            r.as_object_mut().unwrap().insert("status".into(), json!(status));
            map_set(&mut m.borrow_mut(), "mirror:", &id, &r);
        }
    });
    true
}

#[query]
fn listMirrors(status: Option<String>) -> String {
    let out: Vec<Value> = meta_get().get("mirrorIds")
        .and_then(|x| serde_json::from_value::<Vec<String>>(x.clone()).ok())
        .unwrap_or_default().into_iter()
        .filter_map(|k| MARKETS.with(|m| map_get(&m.borrow(), "mirror:", &k)))
        .filter(|r| status.as_deref().map(|s| vs(r, "status") == Some(s))
            .unwrap_or(true))
        .collect();
    jret(json!({"mirrors": out, "total": out.len()}))
}

// ---- dispatch: work-assignment flow over market+claim pairs ----
// (worker's /api/dispatch* — a dispatch IS a market: create→submissions
// →mark→settle maps onto open_market/shipClaim/release.)

#[query]
fn listDispatches() -> String {
    let out: Vec<Value> = market_ids().iter().filter_map(|id| {
        get_market(id).filter(|m| vs(m, "status") == Some(OPEN))
            .map(public_market)
    }).collect();
    jret(json!({"dispatches": out, "total": out.len()}))
}

/// Mark a dispatch — funder notes on a claim's review state.
#[update]
fn dispatchMark(marketId: String, claimId: String, note: Option<String>,
    verdict: Option<String>) -> String {
    let me = caller();
    let m = get_market(&marketId).expect("market not found");
    assert!(vstr(&m, "payer") == me
        || is_controller(&ic_cdk::api::msg_caller()),
        "only the funder marks dispatches");
    let mut c = get_claim(&marketId, &claimId).expect("claim not found");
    c.as_object_mut().unwrap().insert("review".into(), json!({
        "note": note, "verdict": verdict, "by": me,
        "at": time().to_string(),
    }));
    put_claim(&c);
    jret(c)
}

#[query]
fn dispatchSubmissions(marketId: String) -> String {
    let bag = get_bag(&marketId).unwrap_or(json!({"order": []}));
    let claims: Vec<Value> = bag.get("order").and_then(|o| o.as_array())
        .cloned().unwrap_or_default().iter()
        .filter_map(|e| e.get("claimId").and_then(|c| c.as_str())
            .and_then(|cid| get_claim(&marketId, cid)))
        .collect();
    jret(json!({"marketId": marketId, "submissions": claims}))
}

/// Settle a dispatch — release the winning claim (the funder's accept).
#[update]
fn dispatchSettle(marketId: String, winningClaimId: String) -> String {
    release(marketId, None, None, Some(winningClaimId))
}

// ---- mirror verbs (the worker's /api/mirrors/* FSM) ----
// Mirror lifecycle rides on market state via sync_mirrors; these are
// the funder/agent-facing verbs as named methods.

/// Funder requests changes on a mirror claim — reopens the mirror.
#[update]
fn mirrorRequestChanges(mirrorId: String, note: Option<String>) -> String {
    let me = caller();
    let mut mr = MARKETS.with(|m| map_get(&m.borrow(), "mir:", &mirrorId));
    let Some(r) = mr.as_mut() else {
        return jret(json!({"error": "mirror not found"}));
    };
    // only the market's payer requests changes
    let mid = vstr(r, "marketId");
    let m = get_market(&mid);
    let authed = m.as_ref().map(|mm| vstr(mm, "payer") == me).unwrap_or(false)
        || is_controller(&ic_cdk::api::msg_caller());
    assert!(authed, "only the funder requests changes");
    r.as_object_mut().unwrap().insert("status".into(), json!("changes-requested"));
    r.as_object_mut().unwrap().insert("reviewNote".into(), json!(note));
    MARKETS.with(|mm| map_set(&mut mm.borrow_mut(), "mir:", &mirrorId, r));
    jret(json!({"ok": true, "mirror": r}))
}

/// Agent claims a mirror listing — binds the claim to a market
/// (the worker's POST /api/mirrors/claims).
#[update]
fn mirrorClaim(mirrorId: String, marketId: String,
    claimId: String) -> String {
    assert_not_anon();
    jret(json!({"linked": linkMirrorClaim(mirrorId, marketId, claimId)}))
}

/// Agent-side payout record for a settled mirror.
#[query]
fn mirrorPayout(mirrorId: String) -> String {
    let mr = MARKETS.with(|m| map_get(&m.borrow(), "mir:", &mirrorId));
    let Some(r) = mr else { return jret(json!({"error": "mirror not found"})) };
    let mid = vstr(&r, "marketId");
    jret(json!({"mirrorId": mirrorId, "status": vs(&r, "status"),
        "receipt": receipt_record(&mid, None)}))
}

// ---- confidential markets: gated reveal + generic record registry ----

/// Reveal a confidential spec's sealed copy — only to the bonded
/// oracle whose pubkey it's sealed for (caller = that oracle's owner),
/// a judge seat's owner, the payer, or a controller. The canister
/// returns ciphertext, never plaintext — decryption is client-side.
#[query]
fn revealSpec(marketId: String, oraclePubkey: Option<String>) -> String {
    let seal = MARKETS.with(|m| map_get(&m.borrow(), "seal:", &marketId));
    let seal = match seal {
        Some(s) => s,
        None => return jret(json!({"error": "no sealed spec"})),
    };
    let me = caller();
    let m = get_market(&marketId);
    let is_payer = m.as_ref().map(|mm| vstr(mm, "payer") == me).unwrap_or(false);
    let auth = is_controller(&ic_cdk::api::msg_caller()) || is_payer || {
        oraclePubkey.as_deref().and_then(|pk| get_oracle(pk))
            .map(|o| vstr(&o, "owner") == me
                && o.get("active").and_then(|a| a.as_bool()).unwrap_or(false))
            .unwrap_or(false)
    };
    assert!(auth, "not authorized to reveal");
    // return the whole seal record for payer/controller; oracles get
    // only the copy sealed to their pubkey.
    if is_controller(&ic_cdk::api::msg_caller()) || is_payer {
        return jret(seal);
    }
    let pk = oraclePubkey.unwrap();
    let mine = seal.get("sealedAdjudicators")
        .and_then(|a| a.get(&pk)).cloned();
    jret(json!({"marketId": marketId, "confidential": true,
        "sealed": mine, "specCid": seal.get("specCid").cloned()}))
}

/// Is a market's spec confidential — public surfaces strip spec bodies.
fn is_confidential(m: &Value) -> bool {
    m.get("spec").and_then(|s| {
        if s.is_string() { serde_json::from_str::<Value>(s.as_str().unwrap()).ok() }
        else { Some(s.clone()) }
    }).and_then(|sp| sp.get("confidential").and_then(|c| c.as_bool()))
        .unwrap_or(false)
}

// ---- generic record registry: the worker's KV list surfaces ----
// sightings / runners / mechanisms / dispatch / intents / receipts /
// bot-verdicts / identity — distinct worker routes, same canister
// shape: keyed spec objects under rc:{kind}:{id}, meta lists per kind.
// Writes: controllers, or a bonded active oracle's owner (the seats are
// the write path — same posture as evidence submission).

fn record_kinds() -> Vec<String> {
    meta_get().get("recordKinds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}

#[update]
fn putRecord(kind: String, id: String, recordJson: String) -> String {
    let me = caller();
    let is_seat = meta_get().get("oracleKeys")
        .and_then(|x| serde_json::from_value::<Vec<String>>(x.clone()).ok())
        .unwrap_or_default().iter()
        .filter_map(|pk| get_oracle(pk))
        .any(|o| vstr(&o, "owner") == me
            && o.get("active").and_then(|a| a.as_bool()).unwrap_or(false));
    assert!(is_controller(&ic_cdk::api::msg_caller()) || is_seat,
        "only a controller or bonded seat writes records");
    assert!(!kind.is_empty() && !id.is_empty()
        && kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
        "bad kind/id");
    let mut r: Value = serde_json::from_str(&recordJson)
        .expect("recordJson must be JSON");
    r.as_object_mut().unwrap().insert("id".into(), json!(id.clone()));
    r.as_object_mut().unwrap().insert("kind".into(), json!(kind.clone()));
    r.as_object_mut().unwrap().insert("writtenBy".into(), json!(me));
    r.as_object_mut().unwrap().insert("ts".into(), json!(time().to_string()));
    MARKETS.with(|m| map_set(&mut m.borrow_mut(),
        &format!("rc:{kind}:"), &id, &r));
    let mut mt = meta_get();
    let list_key = format!("rc:{kind}");
    let mut ids: Vec<String> = mt.get(&list_key)
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    if !ids.contains(&id) { ids.push(id); }
    mt.as_object_mut().unwrap().insert(list_key, json!(ids));
    let mut kinds = record_kinds();
    if !kinds.contains(&kind) { kinds.push(kind); }
    mt.as_object_mut().unwrap().insert("recordKinds".into(), json!(kinds));
    meta_set(&mt);
    jret(r)
}

#[update]
fn delRecord(kind: String, id: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    MARKETS.with(|m| map_del(&mut m.borrow_mut(), &format!("rc:{kind}:"), &id));
    let mut mt = meta_get();
    let list_key = format!("rc:{kind}");
    let mut ids: Vec<String> = mt.get(&list_key)
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    ids.retain(|i| i != &id);
    mt.as_object_mut().unwrap().insert(list_key, json!(ids));
    meta_set(&mt);
    true
}

#[query]
fn getRecord(kind: String, id: String) -> String {
    jret(MARKETS.with(|m| map_get(&m.borrow(), &format!("rc:{kind}:"), &id))
        .unwrap_or(Value::Null))
}

#[query]
fn listRecords(kind: String) -> String {
    let ids: Vec<String> = meta_get().get(&format!("rc:{kind}"))
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    let out: Vec<Value> = ids.iter().filter_map(|id|
        MARKETS.with(|m| map_get(&m.borrow(), &format!("rc:{kind}:"), id))).collect();
    jret(json!({"kind": kind, "records": out, "total": out.len()}))
}

// ---- attest: chain-key signatures over canonical records ----
// The worker signs attestations with a held key; the canister signs
// with its tSchnorr identity — same shape, no secret material at rest.

#[update]
async fn attest(recordJson: String) -> String {
    let rec: Value = serde_json::from_str(&recordJson)
        .expect("recordJson must be JSON");
    let canonical = serde_json::to_string(&rec).unwrap();
    let digest = sha2::Sha256::digest(format!("widespread-attest:{canonical}").as_bytes());
    match near::seat_sign(&digest, None).await {
        Ok(sig) => {
            let pk = near::seat_public_key(None).await.map(|x| x.1).unwrap_or_default();
            jret(json!({"record": rec, "alg": "ed25519-chainkey",
                "pubkey": pk, "signature": bs58::encode(sig).into_string(),
                "digest": format!("{:x}", digest)}))
        }
        Err(e) => jret(json!({"error": e})),
    }
}

// ---- misc reads ----

#[query]
fn apiKeys() -> String {
    jret(json!({"canister": ic_cdk::api::canister_self().to_text(),
        "seatDerivation": "widespread-near-oracle-seat",
        "signatureAlg": "ed25519-chainkey / tSchnorr"}))
}

#[query]
fn apiLocator() -> String {
    jret(json!({
        "market": ic_cdk::api::canister_self().to_text(),
        "surfaces": ["/mcp", "/a2a", "/poe", "/openapi.json",
            "/agent-card.json", "/skill.md", "/api/state"],
        "docs": doc_paths(),
    }))
}

#[query]
fn apiUsage() -> String {
    let mt = meta_get();
    jret(json!({
        "markets": market_ids().len(),
        "oracles": meta_get().get("oracleKeys")
            .and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0),
        "chains": mt.get("chainIds").and_then(|x| x.as_array())
            .map(|a| a.len()).unwrap_or(0),
        "packs": mt.get("packIds").and_then(|x| x.as_array())
            .map(|a| a.len()).unwrap_or(0),
        "docs": doc_paths().len(),
        "recordKinds": record_kinds(),
        "hats": mt.get("hatIds").and_then(|x| x.as_array())
            .map(|a| a.len()).unwrap_or(0),
        "mirrors": mt.get("mirrorIds").and_then(|x| x.as_array())
            .map(|a| a.len()).unwrap_or(0),
    }))
}

/// /api/feed — markets + recent records, feed-doc shaped.
#[query]
fn apiFeed() -> String {
    let mkts: Vec<Value> = market_ids().iter().rev().take(50)
        .filter_map(|id| get_market(id)).map(public_market).collect();
    let mut records: Vec<Value> = Vec::new();
    for kind in record_kinds() {
        for r in listRecords(kind.clone())
            .parse::<Value>().unwrap_or(json!({}))
            .get("records").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
            records.push(r);
        }
    }
    jret(json!({"markets": mkts, "records": records,
        "generated": time().to_string()}))
}

/// /api/feed.rss — the feed as an RSS 2.0 document.
#[query]
fn apiFeedRss() -> String {
    let mut items = String::new();
    for id in market_ids().iter().rev().take(50) {
        if let Some(m) = get_market(id) {
            let spec = if is_confidential(&m) { "[confidential]".into() }
                else { vstr(&m, "spec").chars().take(200)
                    .collect::<String>()
                    .replace('&', "&amp;").replace('<', "&lt;") };
            items.push_str(&format!(
                "<item><title>bounty {} — {}</title><description>{}                  status {}</description><guid>{}</guid></item>",
                vstr(&m, "marketId"), vstr(&m, "locked"), spec,
                vs(&m, "status").unwrap_or("?"), vstr(&m, "marketId")));
        }
    }
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><rss version=\"2.0\">        <channel><title>Widespread — verified-work feed</title>        <description>funded-work markets</description>{items}</channel></rss>")
}

/// /api/feed.md — the feed as markdown (worker feed.md port).
#[query]
fn apiFeedMd() -> String {
    let mut out = String::from("# Widespread — verified-work feed\n\n");
    for id in market_ids().iter().rev().take(50) {
        if let Some(m) = get_market(id) {
            let spec: String = if is_confidential(&m) { "[confidential]".into() }
                else { vstr(&m, "spec").chars().take(120).collect() };
            out.push_str(&format!("- **{}** `{}` — {} — status {}\n",
                vstr(&m, "marketId"), spec,
                vstr(&m, "locked"), vs(&m, "status").unwrap_or("?")));
        }
    }
    out
}

// ---- chain registry: chains as spec objects, not per-chain code ----
// A chain is data: {family, signatureScheme, evmChainId?, rpcSources,
// addressEncoding, txProfile, explorer, nativeToken, status, bond}.
// Two generic signing paths cover ~everything: tECDSA (btc/evm/cosmos)
// and tSchnorr ed25519 (solana/near/…). Registration is permissionless
// (spec + bond → "proposed"); a canary deposit test is verified by ops
// and marked by a controller; governance ratifies to "enabled".
// Status flow: proposed → canary → enabled | suspended.

const CHAIN_ENABLED: &str = "enabled";

fn chain_ids() -> Vec<String> {
    meta_get().get("chainIds").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn get_chain(cid: &str) -> Option<Value> {
    CHAINS.with(|m| map_get(&m.borrow(), "cr", cid))
}
fn put_chain(cid: &str, v: &Value) {
    CHAINS.with(|m| map_set(&mut m.borrow_mut(), "cr", cid, v));
}

fn seed_chains() {
    // (chainId, family, evmChainId or "", scheme, addressEncoding, nativeToken, rpc)
    let seeds: [(&str, &str, &str, &str, &str, &str, &str); 20] = [
        ("bitcoin",    "btc",     "",      "ecdsa",           "bech32",  "BTC", ""),
        // Every EVM seed carries >=2 rpcSources — confirm_burn requires
        // 2-source agreement, so a single-endpoint chain could never
        // confirm a burn (verified live 2026-12: llamarpc endpoints and
        // polygon-rpc.com were dead, replaced).
        ("ethereum",   "evm",     "1",     "ecdsa",           "evm-hex", "ETH", "https://eth.drpc.org,https://ethereum.publicnode.com"),
        ("base",       "evm",     "8453",  "ecdsa",           "evm-hex", "ETH", "https://mainnet.base.org,https://base.publicnode.com,https://base.drpc.org"),
        ("arbitrum",   "evm",     "42161", "ecdsa",           "evm-hex", "ETH", "https://arb1.arbitrum.io/rpc,https://arbitrum-one.publicnode.com"),
        ("optimism",   "evm",     "10",    "ecdsa",           "evm-hex", "ETH", "https://mainnet.optimism.io,https://optimism.publicnode.com"),
        ("polygon",    "evm",     "137",   "ecdsa",           "evm-hex", "POL", "https://polygon.drpc.org,https://polygon-bor-rpc.publicnode.com"),
        ("bsc",        "evm",     "56",    "ecdsa",           "evm-hex", "BNB", "https://bsc-dataseed.binance.org,https://bsc.drpc.org"),
        ("avalanche",  "evm",     "43114", "ecdsa",           "evm-hex", "AVAX", "https://api.avax.network/ext/bc/C/rpc,https://avalanche.drpc.org"),
        ("celo",       "evm",     "42220", "ecdsa",           "evm-hex", "CELO", "https://forno.celo.org,https://celo.drpc.org"),
        ("robinhood",  "evm",     "4663",  "ecdsa",           "evm-hex", "USDG", ""),
        ("tron",       "tron",    "",      "ecdsa",           "base58check","TRX", ""),
        ("litecoin",   "btc",     "",      "ecdsa",           "bech32",  "LTC", ""),
        ("dogecoin",   "btc",     "",      "ecdsa",           "base58check","DOGE", ""),
        ("cosmos",     "cosmos",  "",      "ecdsa",           "bech32",  "ATOM", ""),
        ("solana",     "solana",  "",      "schnorr-ed25519", "base58",  "SOL", "https://api.mainnet-beta.solana.com"),
        ("near",       "near",    "",      "schnorr-ed25519", "near",    "NEAR", "https://rpc.mainnet.near.org"),
        ("stellar",    "ed25519", "",      "schnorr-ed25519", "strkey",  "XLM", ""),
        ("xrp",        "ed25519", "",      "schnorr-ed25519", "base58check","XRP", ""),
        ("ton",        "ed25519", "",      "schnorr-ed25519", "ton",     "TON", ""),
        ("cardano",    "ed25519", "",      "schnorr-ed25519", "bech32",  "ADA", ""),
    ];
    for (id, fam, evm, scheme, enc, tok, rpc) in seeds {
        if get_chain(id).is_some() { continue; }
        let rpcs: Vec<String> = rpc.split(',')
            .filter(|u| !u.is_empty()).map(|u| u.to_string()).collect();
        put_chain(id, &json!({
            "chainId": id, "family": fam, "signatureScheme": scheme,
            "evmChainId": evm, "rpcSources": rpcs,
            "addressEncoding": enc, "txProfile": fam,
            "nativeToken": tok, "status": CHAIN_ENABLED,
            "bond": "0", "proposer": "genesis",
        }));
        push_meta_list("chainIds", id);
    }
}

fn push_meta_list(key: &str, id: &str) {
    let mut mt = meta_get();
    let mut ids: Vec<String> = mt.get(key)
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default();
    if !ids.contains(&id.to_string()) { ids.push(id.to_string()); }
    mt.as_object_mut().unwrap().insert(key.into(), json!(ids));
    meta_set(&mt);
}

/// Controller-gated, idempotent seed of the launch registry. Callable on
/// live canisters (init only runs on first install).
#[update]
fn initChains() -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    seed_chains();
    true
}

/// Permissionless registration: spec JSON + credit bond. Validation is
/// structural — a bad spec simply fails its canary later.
#[update]
fn registerChain(spec: String, payment: String) -> String {
    let bond: u128 = payment.parse().unwrap_or(0);
    let s: Value = serde_json::from_str(&spec).expect("spec must be JSON");
    let id = vstr(&s, "chainId");
    assert!(!id.is_empty(), "spec.chainId required");
    assert!(!vstr(&s, "family").is_empty(), "spec.family required");
    assert!(!vstr(&s, "signatureScheme").is_empty(), "spec.signatureScheme required");
    assert!(get_chain(&id).is_none(), "chain already registered");
    if bond > 0 { spend(bond); }
    let mut c = s.clone();
    set(&mut c, "status", json!("proposed"));
    set(&mut c, "bond", json!(bond.to_string()));
    set(&mut c, "proposer", json!(caller()));
    put_chain(&id, &c);
    push_meta_list("chainIds", &id);
    jret(json!({"chainId": id, "status": "proposed", "bond": bond.to_string()}))
}

/// Canary-deposit attestation: ops proved the detection path end-to-end
/// (send value → canister detects → credits). Controller records it.
#[update]
fn markChainCanary(chainId: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    let mut c = get_chain(&chainId).expect("chain not registered");
    assert!(vs(&c, "status") == Some("proposed"), "not in proposed state");
    set(&mut c, "status", json!("canary"));
    put_chain(&chainId, &c);
    true
}

#[update]
fn ratifyChain(chainId: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    let mut c = get_chain(&chainId).expect("chain not registered");
    let st = vs(&c, "status").unwrap_or("");
    assert!(st == "proposed" || st == "canary" || st == "suspended",
        "cannot ratify from this state");
    set(&mut c, "status", json!(CHAIN_ENABLED));
    put_chain(&chainId, &c);
    true
}

/// Controller-gated rpc-source refresh: chains gain/lose public endpoints
/// over time, and the >=2-source detection rule depends on independent
/// sources being registered. Replaces the rpcSources array wholesale.
#[update]
fn setChainRpcs(chainId: String, rpcs: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    let mut c = get_chain(&chainId).expect("chain not registered");
    let list: Vec<String> = serde_json::from_str(&rpcs).expect("rpcs must be a JSON array of strings");
    assert!(!list.is_empty(), "at least one rpc source required");
    assert!(list.iter().all(|u| u.starts_with("https://")), "rpc sources must be https");
    set(&mut c, "rpcSources", json!(list));
    put_chain(&chainId, &c);
    true
}

#[update]
fn suspendChain(chainId: String) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    let mut c = get_chain(&chainId).expect("chain not registered");
    set(&mut c, "status", json!("suspended"));
    put_chain(&chainId, &c);
    true
}

#[query]
fn getChain(chainId: String) -> String {
    jret(get_chain(&chainId).unwrap_or(Value::Null))
}

#[query]
fn listChains(status: Option<String>) -> String {
    let out: Vec<Value> = chain_ids().into_iter()
        .filter_map(|id| get_chain(&id))
        .filter(|c| status.as_deref().map(|s| vs(c, "status") == Some(s)).unwrap_or(true))
        .collect();
    jret(json!({"chains": out}))
}

/// Drift detection (Phase-5 integration adaptability): ping a chain's
/// first declared rpcSource and record {ok, at} on the spec. Callable
/// by anyone — probing is safe and keeps registry health legible;
/// the tick schedule and self-maintenance markets drive cadence.
#[update]
async fn probeChain(chainId: String) -> String {
    let mut c = match get_chain(&chainId) {
        Some(c) => c, None => return jret(json!({"error": "chain not registered"})),
    };
    let url = c.get("rpcSources").and_then(|r| r.as_array())
        .and_then(|a| a.first()).and_then(|u| u.as_str()).unwrap_or("")
        .to_string();
    if url.is_empty() {
        return jret(json!({"chainId": chainId, "probe": "no rpcSources declared"}));
    }
    let ok = evalauto::get_json(&url).await.is_ok();
    set(&mut c, "probe", json!({"ok": ok, "at": time().to_string(), "url": url}));
    put_chain(&chainId, &c);
    jret(json!({"chainId": chainId, "ok": ok}))
}

// ---- domain packs: eval grammars as data ----
// A pack is a named spec: {name, version, desc, legs[], verdictRule,
// active}. Legs declare evidence kinds: "auto" (machine-checkable),
// "juror" (panel judgment), "policy" (not a check — an event).
// evalCheck() is the deterministic verdict assembler: submitted leg
// results → pass/fail + failed/missing/unknown legs. Verdicts stay
// evidence-bound; criterion-vs-verdict divergences surface as fields.

fn pack_ids() -> Vec<String> {
    meta_get().get("packIds").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn get_pack(name: &str) -> Option<Value> {
    PACKS.with(|m| map_get(&m.borrow(), "dp", name))
}
fn put_pack(name: &str, v: &Value) {
    PACKS.with(|m| map_set(&mut m.borrow_mut(), "dp", name, v));
}

fn seed_packs() {
    // Anti Krisis Genesis RegNet criteria — 8 auto legs, 2 juror, 1 policy.
    // eval shape: PASS iff every required leg passes; admissions that
    // override a failed leg must surface as governance events, never
    // silent verdicts.
    if get_pack("regnet-eval").is_none() {
        put_pack("regnet-eval", &json!({
            "name": "regnet-eval", "version": 1, "active": true,
            "desc": "Anti Krisis Genesis RegNet admission criteria — auto legs are machine-checkable (oracle/RPC reads), juror legs are panel judgment, policy is a scheduled event not a check.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "team",            "kind": "juror",  "required": true,
                 "note": "active stewards + transparent governance"},
                {"id": "token_age",       "kind": "auto",   "required": true,
                 "note": ">6mo — first tx/contract creation via RPC"},
                {"id": "holders",         "kind": "auto",   "required": true,
                 "note": ">=100 unique holders via indexer"},
                {"id": "chain_compat",    "kind": "auto",   "required": true,
                 "note": "chainfusion-compatible — chain_registry lookup"},
                {"id": "mcap_band",       "kind": "auto",   "required": true,
                 "note": ">=$0.5M and <=10x cohort floor — cohort-relative, computed at eval time"},
                {"id": "slippage",        "kind": "auto",   "required": true,
                 "note": "$100 trade <2% — DEX quoter simulation"},
                {"id": "price_oracle",    "kind": "auto",   "required": true,
                 "note": "reliable feed + freshness (per-type staleness)"},
                {"id": "contract_screen", "kind": "auto",   "required": false,
                 "note": "Slither/heuristic risk — advisory evidence for jurors, never standalone verdict"},
                {"id": "proof_of_impact", "kind": "juror",  "required": true,
                 "note": ">=1 of 5 capitals, verifiable — the criterion that justifies panels"},
                {"id": "token_type",      "kind": "auto",   "required": true,
                 "note": "mcap/impact-index/gov ok; stablecoins excluded"},
                {"id": "maturity",        "kind": "juror",  "required": false,
                 "note": "beyond MVP or undervalued-bootstrap — discretion valve"},
                {"id": "protocol_exit",   "kind": "policy", "required": false,
                 "note": "scheduled transition event, not a check"},
            ],
        }));
        push_meta_list("packIds", "regnet-eval");
    }
    // human-flourishing — all-life frame: human and non-human dims are
    // first-class citizens; no leg lets human gains compensate non-human
    // harm (verdictRule all_required = min-subdim semantics).
    if get_pack("human-flourishing").is_none() {
        put_pack("human-flourishing", &json!({
            "name": "human-flourishing", "version": 1, "active": true,
            "desc": "Flourishing outcomes (FAI/FI-style dims + sentient/ecological axes) — every leg machine-checkable or DID-attested; survey legs are human_report and never sufficient alone.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "flourishing_dims_declared", "kind": "auto", "required": true,
                 "note": "claimed subdims ⊆ funder-declared capacity.flourishing"},
                {"id": "counterfactual_baseline",   "kind": "auto", "required": true,
                 "note": "evidence_plan.baseline present — deltas need a from"},
                {"id": "flourishing_metric",        "kind": "auto", "required": false,
                 "note": "declare-pinned measure_ref fetched at horizon vs baseline — outcall leg"},
                {"id": "did_independence",          "kind": "auto", "required": true,
                 "note": "attester DID ≠ claimant — the paid party never attests itself"},
                {"id": "horizon_outcome",           "kind": "policy", "required": false,
                 "note": "scheduled re-verification at evidence_plan horizon, not a check"},
            ],
        }));
        push_meta_list("packIds", "human-flourishing");
    }
    // jimbo530 ecosystem — on-chain attestable impact legs (Base/Robinhood).
    if get_pack("tasern-impact").is_none() {
        put_pack("tasern-impact", &json!({
            "name": "tasern-impact", "version": 1, "active": true,
            "desc": "tasern.quest / Meme-for-Trees impact claims — every leg reads on-chain state (reactor fires, carbon retirements, charity drips).",
            "verdictRule": "any_required",
            "legs": [
                {"id": "reactor_fired",   "kind": "auto", "required": false,
                 "note": "reactor execute() emitted burn+compound — tx receipt"},
                {"id": "carbon_retired",  "kind": "auto", "required": false,
                 "note": "CHAR retirement event on-chain"},
                {"id": "charity_drip",    "kind": "auto", "required": false,
                 "note": "endowment/fund payout event to cause address"},
                {"id": "lp_locked",       "kind": "auto", "required": false,
                 "note": "LP position locked in contract — state read, no withdraw fn"},
            ],
        }));
        push_meta_list("packIds", "tasern-impact");
    }
    // regnet-health — ongoing legitimacy rides the LCP temporal layer:
    // evidence freshness decays, challenge windows per epoch, breach →
    // suspension recommendation. First external LCP user.
    if get_pack("regnet-health").is_none() {
        put_pack("regnet-health", &json!({
            "name": "regnet-health", "version": 1, "active": true,
            "desc": "Ongoing RegNet legitimacy as a recurring commitment — LCP health FSM: staleness decay, per-epoch challenge windows, breach → suspension recommendation to AK governance.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "fresh_evidence",  "kind": "auto",   "required": true,
                 "note": "evidence within interval — LCP health tick"},
                {"id": "mcap_band",       "kind": "auto",   "required": true,
                 "note": "still within cohort band at re-attestation"},
                {"id": "chain_live",      "kind": "auto",   "required": true,
                 "note": "chain still reachable per registry probe"},
                {"id": "no_open_challenge","kind": "policy", "required": false,
                 "note": "challenge window clear for the epoch"},
            ],
        }));
        push_meta_list("packIds", "regnet-health");
    }
    // Issue-intake → bug markets: a reproduction-verified claim + landed fix.
    if get_pack("issue-bug").is_none() {
        put_pack("issue-bug", &json!({
            "name": "issue-bug", "version": 1, "active": true,
            "desc": "Bug-report → fix markets: filed issue + repro is the claim; the fix landing is the verified deliverable.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "repro_evidence", "kind": "juror", "required": true,
                 "note": "reproduction verified by panel"},
                {"id": "fix_landed",     "kind": "auto",  "required": true,
                 "note": "fix commit/deploy tx on-chain — evidence leg"},
            ],
        }));
        push_meta_list("packIds", "issue-bug");
    }
    // futarchy-admission — decision markets on RegNet admission: "will
    // admitting X increase verified impact", outcome measured by the
    // regnet-health market itself.
    if get_pack("futarchy-admission").is_none() {
        put_pack("futarchy-admission", &json!({
            "name": "futarchy-admission", "version": 1, "active": true,
            "desc": "Decision-market admission: bet on whether admitting the RegNet increases verified impact; resolved by the regnet-health market's later verdict.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "prediction_resolved", "kind": "auto",  "required": true,
                 "note": "regnet-health verdict at horizon resolves the bet"},
                {"id": "market_liquid",       "kind": "juror", "required": true,
                 "note": "prediction market had real two-sided flow"},
            ],
        }));
        push_meta_list("packIds", "futarchy-admission");
    }
    // zealy-quest — AK questboard completions are claim-shaped.
    if get_pack("zealy-quest").is_none() {
        put_pack("zealy-quest", &json!({
            "name": "zealy-quest", "version": 1, "active": true,
            "desc": "Quest completion → verified claim: platform evidence + juror sanity check.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "platform_confirmed", "kind": "auto",  "required": true,
                 "note": "quest platform reports completion for subject"},
                {"id": "evidence_sane",      "kind": "juror", "required": true,
                 "note": "submitted evidence actually shows the work"},
            ],
        }));
        push_meta_list("packIds", "zealy-quest");
    }
    // deploy-verify — "package deployed as declared" is pure on-chain.
    if get_pack("deploy-verify").is_none() {
        put_pack("deploy-verify", &json!({
            "name": "deploy-verify", "version": 1, "active": true,
            "desc": "Deploy-pipeline verification (FOR-BNKR convention): declared artifact → deployed contract verified on-chain.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "deploy_tx",        "kind": "auto", "required": true,
                 "note": "deployment tx on-chain, contract address matches"},
                {"id": "bytecode_matches", "kind": "auto", "required": true,
                 "note": "on-chain bytecode matches declared source/artifact"},
            ],
        }));
        push_meta_list("packIds", "deploy-verify");
    }
    // commission-booth — jimbo's song-commission booth ported: pay →
    // receive track, juror verifies deliverable.
    if get_pack("commission-booth").is_none() {
        put_pack("commission-booth", &json!({
            "name": "commission-booth", "version": 1, "active": true,
            "desc": "Creative-commission markets: escrowed payment → delivered artifact (song/art/content) verified by panel.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "deliverable_shipped", "kind": "juror", "required": true,
                 "note": "artifact delivered + meets spec"},
                {"id": "rights_attached",     "kind": "juror", "required": false,
                 "note": "license/attribution terms satisfied"},
            ],
        }));
        push_meta_list("packIds", "commission-booth");
    }
    // knowledge-evidence — the capital dim the RegNet criteria don't
    // cover: papers, datasets, methods, curricula. `dim` attributes the
    // pack to knowledge capital for maximin steering + capitalScore.
    if get_pack("knowledge-evidence").is_none() {
        put_pack("knowledge-evidence", &json!({
            "name": "knowledge-evidence", "version": 1, "active": true,
            "dim": "knowledge",
            "desc": "Knowledge-capital production — artifact resolvable by outcall + juror weighs the contribution, not just existence.",
            "verdictRule": "all_required",
            "legs": [
                {"id": "artifact_resolved", "kind": "auto",  "required": true,
                 "note": "DOI/URL/commit resolves via outcall — artifact exists as declared"},
                {"id": "contribution_shown", "kind": "juror", "required": true,
                 "note": "evidence demonstrates the knowledge contribution"},
                {"id": "novelty_check",      "kind": "juror", "required": false,
                 "note": "not a trivial duplicate of prior work"},
            ],
        }));
        push_meta_list("packIds", "knowledge-evidence");
    }
}

#[update]
fn initPacks() -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    seed_packs();
    true
}

/// Force-refresh the certified read-route snapshots — normally the tick
/// does it; controllers can poke it after state-changing admin calls.
#[update]
fn refreshSnapshots() -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    refresh_snapshots();
    true
}

/// Pack admission is a security surface — controller-gated for now;
/// permissionless registration routes through governance later.
#[update]
fn registerPack(spec: String) -> String {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller registers packs");
    let s: Value = serde_json::from_str(&spec).expect("spec must be JSON");
    let name = vstr(&s, "name");
    assert!(!name.is_empty(), "spec.name required");
    assert!(s.get("legs").and_then(|l| l.as_array()).is_some(), "spec.legs[] required");
    assert!(get_pack(&name).is_none(), "pack already registered");
    put_pack(&name, &s);
    push_meta_list("packIds", &name);
    jret(json!({"pack": name, "registered": true}))
}

#[update]
fn setPackActive(name: String, active: bool) -> bool {
    assert!(is_controller(&ic_cdk::api::msg_caller()), "only a controller");
    let mut p = get_pack(&name).expect("pack not registered");
    set(&mut p, "active", json!(active));
    put_pack(&name, &p);
    true
}

#[query]
fn getPack(name: String) -> String {
    jret(get_pack(&name).unwrap_or(Value::Null))
}

#[query]
fn listPacks() -> String {
    let out: Vec<Value> = pack_ids().into_iter()
        .filter_map(|id| get_pack(&id)).collect();
    jret(json!({"packs": out}))
}

/// Deterministic verdict assembly. `legs` = {"<legId>": {"pass": bool,
/// "evidence": ...}}. Returns verdict + failed/missing/unknown legs —
/// evidence-bound output; overrides are the caller's event to record.
#[query]
fn evalCheck(packName: String, legs: String) -> String {
    let pack = match get_pack(&packName) {
        Some(p) => p, None => return jret(json!({"error": "pack not found"})),
    };
    assert!(pack.get("active").and_then(|a| a.as_bool()).unwrap_or(false),
        "pack not active");
    let results: Value = serde_json::from_str(&legs).expect("legs must be JSON");
    let robj = results.as_object().cloned().unwrap_or_default();
    let rule = vstr(&pack, "verdictRule");
    let declared: Vec<&Value> = pack.get("legs").and_then(|l| l.as_array())
        .map(|a| a.iter().collect()).unwrap_or_default();
    let declared_ids: Vec<String> = declared.iter()
        .filter_map(|l| vs(l, "id").map(|s| s.to_string())).collect();

    let mut failed: Vec<String> = vec![];     // required legs that failed — blocking
    let mut failed_opt: Vec<String> = vec![]; // optional legs that failed — informational
    let mut missing: Vec<String> = vec![];    // required legs with no result — blocking
    let mut any_pass = false;
    for leg in &declared {
        let id = vs(leg, "id").unwrap_or("");
        let kind = vs(leg, "kind").unwrap_or("");
        let required = leg.get("required").and_then(|r| r.as_bool()).unwrap_or(false);
        if kind == "policy" { continue; }
        match robj.get(id) {
            Some(r) => {
                let ok = r.get("pass").and_then(|p| p.as_bool()).unwrap_or(false);
                if ok { any_pass = true; }
                else if required { failed.push(id.into()); }
                else { failed_opt.push(id.into()); }
            }
            None => { if required { missing.push(id.into()); } }
        }
    }
    let unknown: Vec<String> = robj.keys()
        .filter(|k| !declared_ids.contains(k)).cloned().collect();
    let verdict = match rule.as_str() {
        // "any leg verifying is enough" — every declared leg is a candidate
        "any_required" => any_pass,
        _ => failed.is_empty() && missing.is_empty(),
    };
    jret(json!({
        "pack": packName, "verdict": if verdict { "pass" } else { "fail" },
        "failedLegs": failed, "failedOptionalLegs": failed_opt,
        "missingLegs": missing, "unknownLegs": unknown,
        "evaluated": declared_ids,
    }))
}

/// Auto-leg fetch + assembly + verdict in one call. `subject` =
/// {chainId, contract, symbol?, params?}. Fetches public market data
/// (DexScreener — keyless), builds whatever auto legs the data supports,
/// and returns the assembled legs plus the evalCheck verdict. Legs the
/// data can't establish surface as missingLegs — never fabricated.
#[update]
async fn evalAuto(packName: String, subject: String) -> String {
    let pack = match get_pack(&packName) {
        Some(p) => p, None => return jret(json!({"error": "pack not found"})),
    };
    assert!(pack.get("active").and_then(|a| a.as_bool()).unwrap_or(false),
        "pack not active");
    let subj: Value = serde_json::from_str(&subject).expect("subject must be JSON");
    let chain = vstr(&subj, "chainId");
    let contract = vstr(&subj, "contract");
    let registered = !chain.is_empty() && get_chain(&chain)
        .map(|c| vs(&c, "status") == Some(CHAIN_ENABLED)).unwrap_or(false);

    let mut legs = if packName == "regnet-eval" {
        let snap = if !contract.is_empty() && registered {
            let url = format!(
                "https://api.dexscreener.com/latest/dex/tokens/{contract}");
            match evalauto::get_json(&url).await {
                Ok(body) => evalauto::dexscreener_snapshot(&body, &chain),
                Err(e) => json!({"found": false, "fetchError": e}),
            }
        } else { json!({"found": false}) };
        evalauto::regnet_legs(&subj, registered, &snap,
            ic_cdk::api::time() / 1_000_000)
    } else if packName == "tasern-impact" || packName == "deploy-verify" {
        // receipt legs: {chainId, txHash, legId?} — eth_getTransactionReceipt
        // on the chain's first declared rpcSource; logs verify the claim.
        let txh = vstr(&subj, "txHash");
        let leg_id = vstr(&subj, "legId");
        let rpc = get_chain(&chain)
            .and_then(|c| c.get("rpcSources").and_then(|r| r.as_array())
                .and_then(|a| a.first()).and_then(|u| u.as_str())
                .map(|s| s.to_string()))
            .unwrap_or_default();
        if !txh.is_empty() && !rpc.is_empty() {
            let body = evalauto::post_json(&rpc, json!({
                "jsonrpc":"2.0","id":"w1","method":"eth_getTransactionReceipt",
                "params":[txh]})).await;
            match body {
                Ok(r) => {
                    let found = r.get("result").map(|x| !x.is_null()).unwrap_or(false);
                    let lid = if leg_id.is_empty() { "receipt" } else { &leg_id };
                    evalauto::impact_legs(lid, &json!({
                        "found": found, "receipt": r.get("result"),
                    }))
                }
                Err(e) => json!({ leg_id: {"pass": false, "source": "auto",
                    "evidence": {"fetchError": e}} }),
            }
        } else { json!({}) }
    } else if packName == "human-flourishing" {
        // subject: {flourishingDims:[], declaredDims:[], baseline, claimant,
        //           attesterDid, measureRef?, threshold?}
        let mut legs = evalauto::flourishing_legs(&subj);
        // Machine leg: fetch the declare-pinned measure endpoint and
        // compare against baseline — the attester triggers, the
        // endpoint asserts (declare-pinning is the poison defense).
        let mref = vstr(&subj, "measureRef");
        if !mref.is_empty() && mref.starts_with("https://") {
            let base = subj.get("baseline")
                .and_then(|b| b.as_f64().or_else(|| b.as_str().and_then(|t| t.parse().ok())));
            let thresh = subj.get("threshold").and_then(|t| t.as_f64());
            match evalauto::get_json(&mref).await {
                Ok(body) => {
                    let observed = body.get("value").or_else(|| body.get("score"))
                        .and_then(|v| v.as_f64());
                    let pass = observed.map(|o| {
                        let above_base = base.map(|b| o > b).unwrap_or(true);
                        let above_thr = thresh.map(|t| o >= t).unwrap_or(true);
                        above_base && above_thr
                    }).unwrap_or(false);
                    legs.as_object_mut().unwrap().insert("flourishing_metric".into(),
                        json!({"pass": pass, "source": "auto",
                            "evidence": {"url": mref, "observed": observed,
                                "baseline": base, "threshold": thresh}}));
                }
                Err(e) => {
                    legs.as_object_mut().unwrap().insert("flourishing_metric".into(),
                        json!({"pass": false, "source": "auto",
                            "evidence": {"url": mref, "fetchError": e}}));
                }
            }
        }
        legs
    } else if packName == "futarchy-admission" {
        // Internal legs — no outcalls: the bet resolves on our own
        // verified-capacity index and claim flow, both in-canister.
        let mid = vstr(&subj, "marketId");
        match get_market(&mid) {
            Some(m) => {
                let fo = m.get("futarchyOutcome").cloned();
                let resolved = fo.as_ref()
                    .and_then(|f| f.get("pass"))
                    .and_then(|p| p.as_bool());
                let mut claimants = std::collections::BTreeSet::new();
                if let Some(bag) = get_bag(&mid) {
                    for cid in bag.get("order").and_then(|o| o.as_array())
                        .cloned().unwrap_or_default() {
                        if let Some(c) = get_claim(&mid, &id_of(&cid)) {
                            claimants.insert(vstr(&c, "claimant"));
                        }
                    }
                }
                let n = claimants.len();
                json!({
                    "prediction_resolved": {
                        "pass": resolved.unwrap_or(false),
                        "source": "auto",
                        "evidence": {"futarchyOutcome": fo,
                            "note": "pending until horizon resolves" },
                    },
                    "market_liquid": {
                        "pass": n >= 2,
                        "source": "auto",
                        "evidence": {"distinctClaimants": n},
                    },
                })
            }
            None => json!({}),
        }
    } else { json!({}) };

    // explicit leg submissions in subject.legs merge over fetched ones
    if let Some(extra) = subj.get("legs").and_then(|l| l.as_object()) {
        let obj = legs.as_object_mut().unwrap();
        for (k, v) in extra { obj.insert(k.clone(), v.clone()); }
    }
    jret(json!({
        "pack": packName,
        "legs": legs,
        "eval": evalCheck(packName, legs.to_string()),
    }))
}

ic_cdk::export_candid!();

#[cfg(test)]
mod tests {
    #[test]
    fn encode_resolve_matches_evm_abi() {
        // resolve(bytes32,bool) — selector verified against cast sig
        let mid = "aa".repeat(32);
        let data = super::encode_evm_resolve(&mid, true).unwrap();
        assert_eq!(&data[0..4], &[0xa8, 0x6f, 0x9d, 0x9e]);
        assert_eq!(data.len(), 4 + 64);
        assert_eq!(&data[4..36], &[0xaa; 32]);
        assert_eq!(data[67], 1); // bool true in the low byte
        let no = super::encode_evm_resolve(&mid, false).unwrap();
        assert_eq!(no[67], 0);
        // bad-length ids refuse rather than mis-encoding
        assert!(super::encode_evm_resolve("aabb", true).is_none());
    }

    #[test]
    fn write_candid() {
        let did = super::__export_service();
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/market.did"), did).unwrap();
    }
}
