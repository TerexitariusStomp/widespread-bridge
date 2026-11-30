// widespread governance — bonded-oracle electorate.
//
// Franchise is gated on work+stake, not token balance (2605.18990 proves
// no wallet-balance-derived franchise is Sybil-safe). At proposal time we
// snapshot the market canister's oracle registry: each active seat's
// owner votes with weight = bonded amount. Weight is non-transferable
// and tied to adjudication history — instant power can't be bought.
//
// Proposals carry raw candid-encoded args for a target canister; passing
// starts a timelock; anyone can execute after it. Governance is a
// controller of the protocol canisters — deployment hands control here,
// no deployer key remains.

#![allow(non_snake_case)]

use candid::Principal;
use ic_cdk::api::{is_controller, msg_caller, time};
use ic_cdk::{init, query, update};
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager, VirtualMemory};
use ic_stable_structures::{DefaultMemoryImpl, StableBTreeMap, StableCell};
use serde_json::{json, Map, Value};
use std::cell::RefCell;

type Mem = VirtualMemory<DefaultMemoryImpl>;
type Map_ = StableBTreeMap<Vec<u8>, Vec<u8>, Mem>;

thread_local! {
    static MM: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));
    static PROPS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(0)))));
    static META: RefCell<StableCell<Vec<u8>, Mem>> =
        RefCell::new(StableCell::init(
            MM.with(|m| m.borrow().get(MemoryId::new(1))), Vec::new()));
}

const DEFAULT_VOTING_NS: u64 = 3 * 24 * 3600 * 1_000_000_000; // 3 d
const DEFAULT_TIMELOCK_NS: u64 = 24 * 3600 * 1_000_000_000;   // 24 h
const QUORUM_BPS: i64 = 1000;
const MATURITY_NS: u64 = 30 * 24 * 3600 * 1_000_000_000; // 10% of elector weight must vote yes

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
fn mkey(p: &str, k: &str) -> Vec<u8> { format!("{p}{k}").into_bytes() }
fn vs<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}
fn vstr(v: &Value, k: &str) -> String {
    vs(v, k).unwrap_or_default().to_string()
}
fn vbig(v: &Value, k: &str) -> u128 {
    match v.get(k) {
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Number(n)) => n.as_u64().map(|x| x as u128).unwrap_or(0),
        _ => 0,
    }
}
fn vnum(v: &Value, k: &str) -> Option<i64> { v.get(k).and_then(|x| x.as_i64()) }
fn set(v: &mut Value, k: &str, val: Value) {
    v.as_object_mut().unwrap().insert(k.into(), val);
}
fn jret(v: Value) -> String { serde_json::to_string(&v).unwrap() }
fn fmt_hex(b: Vec<u8>) -> String {
    format!("0x{}", b.iter().map(|y| format!("{y:02x}")).collect::<String>())
}
fn get_prop(id: u64) -> Option<Value> {
    PROPS.with(|m| m.borrow().get(&mkey("pr", &id.to_string())))
        .and_then(|b| serde_json::from_slice(&b).ok())
}
fn put_prop(id: u64, v: &Value) {
    PROPS.with(|m| m.borrow_mut().insert(mkey("pr", &id.to_string()),
        serde_json::to_vec(v).unwrap()));
}
fn electorate_source() -> Option<Principal> {
    let s = vstr(&meta_get(), "electorateSource");
    if s.is_empty() { None } else { Principal::from_text(&s).ok() }
}

#[init]
fn init(electorateSource: Option<String>) {
    meta_set(&json!({
        "electorateSource": electorateSource.unwrap_or_default(),
        "nextProposal": 1,
        "votingPeriodNs": DEFAULT_VOTING_NS.to_string(),
        "timelockNs": DEFAULT_TIMELOCK_NS.to_string(),
        "quorumBps": QUORUM_BPS,
    }));
}

#[update]
fn setElectorateSource(canister: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller");
    Principal::from_text(&canister).expect("bad principal");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap()
        .insert("electorateSource".into(), json!(canister));
    meta_set(&mt);
    true
}

#[update]
fn setTiming(votingPeriodNs: Option<String>, timelockNs: Option<String>) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller");
    let mut mt = meta_get();
    if let Some(v) = votingPeriodNs {
        mt.as_object_mut().unwrap().insert("votingPeriodNs".into(), json!(v));
    }
    if let Some(t) = timelockNs {
        mt.as_object_mut().unwrap().insert("timelockNs".into(), json!(t));
    }
    meta_set(&mt);
    true
}

/// Snapshot the electorate from the market canister's oracle registry:
/// owner principal -> bond weight. Proposer must be an elector (or
/// controller for bootstrap).
#[update]
async fn propose(title: String, target: String, method: String,
    argsHex: String,
) -> String {
    let src = electorate_source().expect("no electorate source");
    let (oracles_json,): (String,) =
        ic_cdk::call::Call::unbounded_wait(src, "listOracles")
            .with_arg(())
            .await.expect("listOracles failed").candid_tuple().unwrap();
    let oracles: Vec<Value> = serde_json::from_str(
        oracles_json.trim_matches('"')).unwrap_or_default();
    let mut electors: Map<String, Value> = Map::new();
    let mut total: u128 = 0;
    for o in oracles {
        if o.get("active").and_then(|x| x.as_bool()) != Some(true) { continue; }
        let owner = vstr(&o, "owner");
        if owner.is_empty() { continue; }
        let bond = vbig(&o, "bond");
        // time-maturing franchise: weight ramps 25%→100% of bond over
        // MATURITY_NS (~30d) — fresh bonds can't swing a vote
        // immediately; conviction compounds (bond-voting, not
        // 1-token-1-vote). Missing bondedAt = legacy seat → full weight.
        let bonded_at: u64 = o.get("bondedAt")
            .and_then(|x| x.as_str()).and_then(|s| s.parse().ok()).unwrap_or(0);
        let age = time().saturating_sub(bonded_at);
        let w = if bonded_at == 0 { bond } else {
            let bps = 2500u128 + 7500u128 * (age.min(MATURITY_NS) as u128)
                / MATURITY_NS as u128;
            bond * bps / 10_000
        };
        let prev = electors.get(&owner).map(|x| vbig(x, "w")).unwrap_or(0);
        electors.insert(owner, json!({"w": (prev + w).to_string(),
            "vote": Value::Null}));
        total += bond;
    }
    assert!(total > 0, "no bonded electorate");
    let who = msg_caller().to_text();
    assert!(electors.contains_key(&who) || is_controller(&msg_caller()),
        "proposer must be an elector");
    Principal::from_text(&target).expect("bad target");
    hex_decode(&argsHex); // validates encoding

    let mut mt = meta_get();
    let id = mt.get("nextProposal").and_then(|x| x.as_u64()).unwrap_or(1);
    mt.as_object_mut().unwrap().insert("nextProposal".into(), json!(id + 1));
    let voting: u64 = vstr(&mt, "votingPeriodNs").parse().unwrap_or(DEFAULT_VOTING_NS);
    let timelock: u64 = vstr(&mt, "timelockNs").parse().unwrap_or(DEFAULT_TIMELOCK_NS);
    meta_set(&mt);

    put_prop(id, &json!({
        "id": id, "title": title, "proposer": who,
        "target": target, "method": method, "argsHex": argsHex,
        "electors": Value::Object(electors),
        "totalWeight": total.to_string(),
        "yes": "0", "no": "0",
        "state": "voting",
        "endsAt": (time() + voting).to_string(),
        "timelockUntil": Value::Null,
        "timelockNs": timelock.to_string(),
        "createdAt": time().to_string(),
    }));
    jret(json!({"proposal": id, "electors": total.to_string()}))
}

#[update]
fn vote(proposalId: u64, support: String) -> String {
    let mut p = get_prop(proposalId).expect("no proposal");
    assert!(vs(&p, "state") == Some("voting"), "not voting");
    assert!(time() < vstr(&p, "endsAt").parse().unwrap_or(0), "voting ended");
    assert!(["yes", "no"].contains(&support.as_str()), "bad vote");
    let who = msg_caller().to_text();
    let mut electors = p.get("electors").and_then(|x| x.as_object()).cloned()
        .unwrap_or_default();
    let e = electors.get(&who).cloned().expect("not an elector");
    let w = vbig(&e, "w");
    let prev = vs(&e, "vote").map(|s| s.to_string());
    // moving an existing vote reweights both sides
    let mut yes = vbig(&p, "yes");
    let mut no = vbig(&p, "no");
    match prev.as_deref() {
        Some("yes") => yes -= w,
        Some("no") => no -= w,
        _ => {}
    }
    if support == "yes" { yes += w } else { no += w }
    let mut e2 = e.clone();
    set(&mut e2, "vote", json!(support));
    electors.insert(who, e2);
    set(&mut p, "electors", Value::Object(electors));
    set(&mut p, "yes", json!(yes.to_string()));
    set(&mut p, "no", json!(no.to_string()));
    put_prop(proposalId, &p);
    jret(json!({"yes": yes.to_string(), "no": no.to_string()}))
}

/// Resolve a proposal once voting ends. Pass = yes > no AND
/// yes*10000 >= quorumBps*totalWeight. Passing starts the timelock.
#[update]
fn resolve(proposalId: u64) -> String {
    let mut p = get_prop(proposalId).expect("no proposal");
    assert!(vs(&p, "state") == Some("voting"), "already resolved");
    assert!(time() >= vstr(&p, "endsAt").parse().unwrap_or(0), "still voting");
    let yes = vbig(&p, "yes");
    let no = vbig(&p, "no");
    let total = vbig(&p, "totalWeight");
    let quorum = vnum(&meta_get(), "quorumBps").unwrap_or(QUORUM_BPS) as u128;
    let passed = yes > no && yes.saturating_mul(10000) >= quorum.saturating_mul(total);
    if passed {
        let tl: u64 = vstr(&p, "timelockNs").parse().unwrap_or(DEFAULT_TIMELOCK_NS);
        set(&mut p, "state", json!("timelock"));
        set(&mut p, "timelockUntil", json!((time() + tl).to_string()));
    } else {
        set(&mut p, "state", json!("rejected"));
    }
    put_prop(proposalId, &p);
    jret(json!({"state": vs(&p, "state"), "yes": vstr(&p, "yes"), "no": vstr(&p, "no")}))
}

/// Execute after timelock. The call runs with this canister as caller —
/// it is a controller of the target.
#[update]
async fn execute(proposalId: u64) -> String {
    let mut p = get_prop(proposalId).expect("no proposal");
    assert!(vs(&p, "state") == Some("timelock"), "not in timelock");
    assert!(time() >= vstr(&p, "timelockUntil").parse().unwrap_or(0), "timelock pending");
    let target = Principal::from_text(&vstr(&p, "target")).expect("bad target");
    let method = vstr(&p, "method");
    let raw = hex_decode(&vstr(&p, "argsHex"));
    set(&mut p, "state", json!("executing"));
    put_prop(proposalId, &p);
    let res = ic_cdk::call::Call::unbounded_wait(target, &method)
        .with_raw_args(&raw).await;
    let mut p = get_prop(proposalId).unwrap();
    match res {
        Ok(r) => {
            set(&mut p, "state", json!("executed"));
            set(&mut p, "result", json!(fmt_hex(r.into_bytes())));
        }
        Err(e) => {
            set(&mut p, "state", json!("exec_failed"));
            set(&mut p, "result", json!(format!("{e:?}")));
        }
    }
    put_prop(proposalId, &p);
    jret(json!({"state": vs(&p, "state"), "result": p.get("result").cloned().unwrap_or(Value::Null)}))
}

fn hex_decode(h: &str) -> Vec<u8> {
    let h = h.strip_prefix("0x").unwrap_or(h);
    assert!(h.len() % 2 == 0 && h.chars().all(|c| c.is_ascii_hexdigit()), "bad argsHex");
    (0..h.len()).step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
}

#[query]
fn getProposal(id: u64) -> String {
    jret(get_prop(id).unwrap_or(Value::Null))
}
#[query]
fn getConfig() -> String {
    let mt = meta_get();
    jret(json!({
        "electorateSource": vstr(&mt, "electorateSource"),
        "votingPeriodNs": vstr(&mt, "votingPeriodNs"),
        "timelockNs": vstr(&mt, "timelockNs"),
        "quorumBps": vnum(&mt, "quorumBps").unwrap_or(QUORUM_BPS),
        "nextProposal": mt.get("nextProposal").cloned().unwrap_or(json!(1)),
    }))
}

ic_cdk::export_candid!();

#[cfg(test)]
mod tests {
    #[test]
    fn write_candid() {
        let did = super::__export_service();
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/governance.did"), did).unwrap();
    }
}
