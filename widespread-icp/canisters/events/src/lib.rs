// widespread events canister — the chain-signed event log.
//
// ICRC-3-shaped blocks: {id, phash, ts, kind, tx}. Hash chain makes the
// log tamper-evident; appenders are an authorized-canister allowlist
// (market/treasury/governance) set by controllers — replay rebuilds all
// derived state, matching the bridge's "KV is a DERIVED artifact" model.
// Replicated to Nostr by watchers for off-ICP data availability.

#![allow(non_snake_case)]

use candid::Principal;
use ic_cdk::api::{is_controller, msg_caller, time};
use ic_cdk::{init, post_upgrade, query, update};
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager, VirtualMemory};
use ic_stable_structures::{DefaultMemoryImpl, StableBTreeMap, StableCell};
use serde_json::{json, Value};
use sha2::Digest;
use std::cell::RefCell;

type Mem = VirtualMemory<DefaultMemoryImpl>;
type Map_ = StableBTreeMap<Vec<u8>, Vec<u8>, Mem>;

thread_local! {
    static MM: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));
    static BLOCKS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(0)))));
    static META: RefCell<StableCell<Vec<u8>, Mem>> =
        RefCell::new(StableCell::init(
            MM.with(|m| m.borrow().get(MemoryId::new(1))), Vec::new()));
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
fn jret(v: Value) -> String { serde_json::to_string(&v).unwrap() }

fn writers() -> Vec<String> {
    meta_get().get("writers").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn tip_id() -> u64 {
    meta_get().get("tip").and_then(|x| x.as_u64()).unwrap_or(0)
}
fn tip_hash() -> String {
    meta_get().get("tipHash").and_then(|x| x.as_str()).unwrap_or("").to_string()
}
fn block_key(id: u64) -> Vec<u8> { format!("bk{id:020}").into_bytes() }
fn get_block(id: u64) -> Option<Value> {
    BLOCKS.with(|m| m.borrow().get(&block_key(id)))
        .and_then(|b| serde_json::from_slice(&b).ok())
}

fn canonical(block: &Value) -> String {
    // ICRC-3-shaped: {id, phash, ts, kind, tx} — hash over the canonical
    // serialization minus the hash field itself.
    let mut b = block.clone();
    b.as_object_mut().unwrap().remove("hash");
    serde_json::to_string(&b).unwrap()
}
fn block_hash(block: &Value) -> String {
    format!("{:x}", sha2::Sha256::digest(canonical(block).as_bytes()))
}

/// The chain tip is certified on every append — any client can verify
/// {tip, tipHash} against the subnet signature via the query
/// certificate, and then walk the hash chain. Light-client surface.
fn certify_tip(tip: u64, hash: &str) {
    let root = sha2::Sha256::digest(format!("widespread-events:{tip}:{hash}").as_bytes());
    ic_cdk::api::certified_data_set(&root);
}

#[init]
fn init(writersArg: Option<Vec<String>>) {
    meta_set(&json!({
        "tip": 0, "tipHash": "",
        "writers": writersArg.unwrap_or_default(),
    }));
    seed_txtypes();
}

#[update]
fn addWriter(canister: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller adds writers");
    Principal::from_text(&canister).expect("bad principal");
    let mut mt = meta_get();
    let mut ws = writers();
    if !ws.contains(&canister) { ws.push(canister); }
    mt.as_object_mut().unwrap().insert("writers".into(), json!(ws));
    meta_set(&mt);
    true
}

#[update]
fn removeWriter(canister: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller removes writers");
    let mut mt = meta_get();
    let ws: Vec<String> = writers().into_iter().filter(|w| w != &canister).collect();
    mt.as_object_mut().unwrap().insert("writers".into(), json!(ws));
    meta_set(&mt);
    true
}

// ---- tx-type registry (AKK-chain layer 2: impact verbs) ----
// The chain's native language is verified-impact verbs. A registered
// tx type declares required fields; append() validates payloads for
// registered kinds so every block in that namespace is well-formed.
// Unknown kinds still append (namespace is open, registry declares
// the canonical verbs).

fn txtypes() -> Vec<String> {
    meta_get().get("txTypes").and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn txtype_schema(kind: &str) -> Option<Vec<String>> {
    meta_get().get(&format!("txType:{kind}")).and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
}

/// Seed the canonical impact-verb tx types. Called at init; also
/// reachable via initTxTypes for upgrades on live canisters.
fn seed_txtypes() {
    let verbs: [(&str, &[&str]); 16] = [
        ("declare_market", &["marketId", "specHash"]),
        ("claim",          &["marketId", "claimId"]),
        ("submit_evidence",&["marketId", "claimId", "evidenceHash"]),
        ("verdict",        &["marketId", "claimId", "verdict"]),
        ("regnet_attest",  &["chainId", "subject", "verdict"]),
        ("regnet_health",  &["subject", "state"]),
        ("burn",           &["chainId", "txHash", "amount"]),
        ("emit",           &["round", "recipient", "amount", "txHash"]),
        ("bridge_out",     &["outId", "srcChain", "destChain", "user", "amount", "burnTxHash"]),
        ("bridge_in",      &["outRef", "destChain", "recipient", "amount", "inTxHash"]),
        ("capacity_delta", &["marketId", "dim", "delta"]),
        ("work_credit",   &["epoch", "claimant", "marketId", "points"]),
        ("scout_flag",    &["outId", "by"]),
        ("attest",        &["marketId", "claimId", "pack", "by"]),
        ("withdraw",      &["owner", "amount", "txHash"]),
        ("seed",          &["marketId", "dims", "locked"]),
    ];
    let mut mt = meta_get();
    let mut names: Vec<String> = mt.get("txTypes").and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        .unwrap_or_default();
    for (name, fields) in verbs {
        let key = format!("txType:{name}");
        if mt.get(&key).is_none() {
            mt.as_object_mut().unwrap().insert(key,
                json!(fields.iter().map(|f| f.to_string()).collect::<Vec<_>>()));
        }
        if !names.contains(&name.to_string()) { names.push(name.to_string()); }
    }
    mt.as_object_mut().unwrap().insert("txTypes".into(), json!(names));
    meta_set(&mt);
}

#[update]
fn initTxTypes() -> bool {
    assert!(is_controller(&msg_caller()), "only a controller");
    seed_txtypes();
    true
}

/// Register a new impact-verb tx type. Controller-gated: canonical
/// verbs are a governance surface; unknown kinds stay appendable anyway.
#[update]
fn registerTxType(kind: String, requiredFields: Vec<String>) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller");
    assert!(!kind.is_empty() && !kind.contains(':'), "bad kind");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap()
        .insert(format!("txType:{kind}"), json!(requiredFields));
    let mut names = txtypes();
    if !names.contains(&kind) { names.push(kind); }
    mt.as_object_mut().unwrap().insert("txTypes".into(), json!(names));
    meta_set(&mt);
    true
}

#[query]
fn txTypes() -> String {
    let out: Vec<Value> = txtypes().into_iter()
        .map(|k| json!({"kind": k, "requiredFields":
            txtype_schema(&k).unwrap_or_default()}))
        .collect();
    jret(json!({"txTypes": out}))
}

/// Append a block. `tx` is a JSON value — the event payload
/// (market/claim/verdict/dispute/tranche/treasury actions).
#[update]
fn append(kind: String, tx: String) -> String {
    let who = msg_caller().to_text();
    assert!(writers().contains(&who) || is_controller(&msg_caller()),
        "not an authorized writer");
    let txv: Value = serde_json::from_str(&tx).unwrap_or(Value::String(tx));
    // registered tx types carry a schema — malformed payloads rejected
    if let Some(required) = txtype_schema(&kind) {
        let obj = txv.as_object().cloned().unwrap_or_default();
        let missing: Vec<&String> = required.iter()
            .filter(|f| obj.get(f.as_str()).is_none()).collect();
        assert!(missing.is_empty(),
            "tx type {kind} missing fields: {missing:?}");
    }
    let id = tip_id() + 1;
    let mut block = json!({
        "id": id,
        "phash": tip_hash(),
        "ts": time().to_string(),
        "kind": kind,
        "tx": txv,
        "writer": who,
    });
    let h = block_hash(&block);
    block.as_object_mut().unwrap().insert("hash".into(), json!(h));
    BLOCKS.with(|m| m.borrow_mut().insert(block_key(id),
        serde_json::to_vec(&block).unwrap()));
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("tip".into(), json!(id));
    mt.as_object_mut().unwrap()
        .insert("tipHash".into(), block.get("hash").unwrap().clone());
    meta_set(&mt);
    certify_tip(id, &h);
    jret(json!({"id": id, "hash": block["hash"]}))
}

#[query]
fn tip() -> String {
    jret(json!({"id": tip_id(), "hash": tip_hash()}))
}

#[query]
fn getBlock(id: u64) -> String {
    jret(get_block(id).unwrap_or(Value::Null))
}

#[query]
fn getBlocks(from: Option<u64>, limit: Option<u64>) -> String {
    let f = from.unwrap_or(1).max(1);
    let l = limit.unwrap_or(50).clamp(1, 200);
    let tip = tip_id();
    let out: Vec<Value> = (f..f.saturating_add(l))
        .take_while(|i| *i <= tip)
        .filter_map(get_block).collect();
    jret(json!({"blocks": out, "tip": tip}))
}

/// Verify the chain from genesis to `upto` — replay check. O(n); callers
/// page with verifyRange for long chains.
#[query]
fn verifyRange(from: Option<u64>, limit: Option<u64>) -> String {
    let f = from.unwrap_or(1).max(1);
    let l = limit.unwrap_or(200).clamp(1, 500);
    let tip = tip_id();
    let end = (f + l - 1).min(tip);
    if end < f { return jret(json!({"ok": true, "checked": 0, "upto": tip})); }
    let mut prev = if f > 1 {
        get_block(f - 1).and_then(|b| b.get("hash").and_then(|x| x.as_str())
            .map(|s| s.to_string())).unwrap_or_default()
    } else { String::new() };
    let mut checked = 0u64;
    for i in f..=end {
        let b = match get_block(i) {
            Some(b) => b,
            None => return jret(json!({"ok": false, "missing": i})),
        };
        let ph = b.get("phash").and_then(|x| x.as_str()).unwrap_or("");
        if ph != prev {
            return jret(json!({"ok": false, "badLink": i}));
        }
        if b.get("hash").and_then(|x| x.as_str()) != Some(block_hash(&b).as_str()) {
            return jret(json!({"ok": false, "badHash": i}));
        }
        prev = b.get("hash").and_then(|x| x.as_str()).unwrap_or("").to_string();
        checked += 1;
    }
    jret(json!({"ok": true, "checked": checked, "upto": end}))
}

// ---- HTTP surface ----
// The event log serves its own read routes — the block log IS a public
// document. Dynamic JSON is served uncertified (responses change every
// block; verification = certified tip() + verifyRange, not HTTP cert).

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

fn json_res(text: String) -> HttpResponse {
    HttpResponse {
        status_code: 200,
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("cache-control".into(), "no-store".into()),
        ],
        body: text.into_bytes(),
    }
}

#[query]
fn http_request(req: HttpRequest) -> HttpResponse {
    let path = req.url.split('?').next().unwrap_or("/");
    let q = req.url.split('?').nth(1).unwrap_or("");
    let qp = |k: &str| -> Option<u64> {
        q.split('&').find_map(|p| p.split_once('=')
            .filter(|(kk, _)| *kk == k).and_then(|(_, v)| v.parse().ok()))
    };
    match (req.method.as_str(), path) {
        ("GET", "/health") => json_res("{\"ok\":true}".into()),
        ("GET", "/api/events/head") => json_res(tip()),
        ("GET", "/api/events") =>
            json_res(getBlocks(qp("from"), qp("limit"))),
        ("GET", "/api/events/verify") =>
            json_res(verifyRange(qp("from"), qp("limit"))),
        ("GET", p) if p.starts_with("/api/events/block/") =>
            json_res(getBlock(
                p.trim_start_matches("/api/events/block/").parse().unwrap_or(0))),
        ("GET", "/api/events/types") => json_res(txTypes()),
        _ => HttpResponse { status_code: 404,
            headers: vec![("content-type".into(), "application/json".into())],
            body: br#"{"error":"not found"}"#.to_vec() },
    }
}

ic_cdk::export_candid!();

#[cfg(test)]
mod tests {
    #[test]
    fn write_candid() {
        let did = super::__export_service();
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/events.did"), did).unwrap();
    }
}

#[post_upgrade]
fn post_upgrade() {
    seed_txtypes();
}
