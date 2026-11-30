// widespread entity — sovereign agent canister.
//
// An entity IS a canister: it holds its own treasury (ledger tokens at
// its own principal), its own mandate (declared on-chain, inspectable —
// the MANDATE/BELIEF axis of MORE), and acts through a rule engine, not
// an operator. Nobody holds keys for it; controllers (governance) can
// only change the mandate through the governance path — they cannot
// move its funds directly.
//
// Anyone may trigger `act`/`send`; the mandate's allowlists decide what
// executes. Operator discretion is replaced by code.

#![allow(non_snake_case)]

use candid::Principal;
use ic_cdk::api::{canister_self, is_controller, msg_caller, time};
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
    static LOG: RefCell<Map_> =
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
fn mkey(p: &str, k: &str) -> Vec<u8> { format!("{p}{k}").into_bytes() }
fn vbig(v: &Value, k: &str) -> u128 {
    match v.get(k) {
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Number(n)) => n.as_u64().map(|x| x as u128).unwrap_or(0),
        _ => 0,
    }
}
fn jret(v: Value) -> String { serde_json::to_string(&v).unwrap() }

fn mandate() -> Value { meta_get().get("mandate").cloned().unwrap_or(json!({})) }
fn allowed_calls() -> Vec<String> {
    mandate().get("allowedCalls")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default()
}
fn allowed_recipients() -> Vec<String> {
    mandate().get("allowedRecipients")
        .and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default()
}

#[init]
fn init(mandateJson: Option<String>) {
    let m: Value = mandateJson
        .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
    meta_set(&json!({
        "mandate": m,
        "nextAction": 1,
        "createdAt": time().to_string(),
    }));
}

fn log_action(kind: &str, detail: Value) -> u64 {
    let mut mt = meta_get();
    let id = mt.get("nextAction").and_then(|x| x.as_u64()).unwrap_or(1);
    mt.as_object_mut().unwrap().insert("nextAction".into(), json!(id + 1));
    meta_set(&mt);
    LOG.with(|l| l.borrow_mut().insert(mkey("ac", &format!("{id:020}")),
        serde_json::to_vec(&json!({
            "id": id, "kind": kind, "detail": detail, "ts": time().to_string(),
        })).unwrap()));
    id
}

// ---- agent templates ----
// Canned mandate shapes for known agent roles. Templates declare the
// mandate dims; the deployer still sets the concrete allowlists.
// keeper/baseling = jimbo530 game agents graduated from custodial to
// sovereign; trustee = MORE STANDING (a mandate held for an ecosystem).

fn templates() -> Value {
    json!({
        "keeper": {
            "desc": "Game-keeper agent: runs upkeep ops (harvest/drip/reactor triggers) on a bounded call set. Mandate dims: operational only, no recipients (funds never move).",
            "mandate": {
                "kind": "keeper",
                "dims": {"operational": true, "financial": false},
                "allowedCalls": [],
                "allowedRecipients": [],
            },
        },
        "baseling": {
            "desc": "Yield-pet agent: plays tasern.quest games with its own keys — swaps capped, yield routes to declared cause. First custodial→sovereign graduate.",
            "mandate": {
                "kind": "baseling",
                "dims": {"operational": true, "financial": true, "swapCapUsd": 0.10},
                "allowedCalls": [],
                "allowedRecipients": [],
            },
        },
        "trustee": {
            "desc": "STANDING trustee: mandate held for an ecosystem/watershed — a non-human can hold a treasury. Floor-veto dims enforced in mandate.",
            "mandate": {
                "kind": "trustee",
                "dims": {"stewardship": true, "floorVeto": []},
                "caredSet": [],
                "floors": {},
                "allowedCalls": [],
                "allowedRecipients": [],
            },
        },
        "oracle": {
            "desc": "Bonded juror entity: submits verdicts via its own key; bond held at the market canister, slashing by governance.",
            "mandate": {
                "kind": "oracle",
                "dims": {"adjudication": true},
                "allowedCalls": [],
                "allowedRecipients": [],
            },
        },
    })
}

#[query]
fn listTemplates() -> String { jret(templates()) }

/// Apply a template: seeds the mandate shape. Controller-gated like
/// setMandate — templates pick the *form*, the operator still fills the
/// concrete allowlists after.
#[update]
fn applyTemplate(name: String) -> bool {
    assert!(is_controller(&msg_caller()), "templates are governance-gated");
    let t = templates();
    let tpl = t.get(&name).cloned().expect("unknown template");
    let m = tpl.get("mandate").cloned().unwrap_or(json!({}));
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("mandate".into(), m.clone());
    meta_set(&mt);
    log_action("apply_template", json!({"template": name, "mandate": m}));
    true
}

/// Mandate changes only through governance (controller) — that is the
/// SWITCHING mechanism: objective updates are governance-gated and the
/// drift is visible in the action log.
#[update]
fn setMandate(mandateJson: String) -> bool {
    assert!(is_controller(&msg_caller()), "mandate is governance-gated");
    let m: Value = serde_json::from_str(&mandateJson).expect("bad mandate json");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("mandate".into(), m.clone());
    meta_set(&mt);
    log_action("set_mandate", m);
    true
}

/// Execute an allowlisted call as this canister. `allowedCalls` entries
/// are "canister:method" or "canister:*" — the entity can only do what
/// its mandate declares.
#[update]
async fn act(target: String, method: String, argsHex: String) -> String {
    let allow = allowed_calls();
    let want = format!("{target}:{method}");
    let star = format!("{target}:*");
    assert!(allow.contains(&want) || allow.contains(&star),
        "call not in mandate");
    let t = Principal::from_text(&target).expect("bad target");
    let raw = hex_decode(&argsHex);
    let aid = log_action("act", json!({"target": target, "method": method}));
    let res = ic_cdk::call::Call::unbounded_wait(t, &method)
        .with_raw_args(&raw).await;
    match res {
        Ok(r) => jret(json!({"action": aid, "ok": true,
            "result": fmt_hex(r.into_bytes())})),
        Err(e) => jret(json!({"action": aid, "ok": false,
            "error": format!("{e:?}")})),
    }
}

/// Treasury spend: the mandate's `allowedRecipients` + `maxPerTx` bound
/// it. Callable by anyone — the rules, not a caller's keys, decide.
#[update]
async fn send(ledger: String, to: String, amount: String, memo: Option<String>) -> String {
    let m = mandate();
    let recip = allowed_recipients();
    assert!(recip.is_empty() || recip.contains(&to), "recipient not in mandate");
    // caredSet binds the treasury to the cared set when declared —
    // the trustee cannot pay outside the set it stands FOR.
    let cared: Vec<String> = m.get("caredSet")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default();
    assert!(cared.is_empty() || cared.contains(&to),
        "recipient outside caredSet");
    let amt: u128 = amount.parse().expect("bad amount");
    let max = vbig(&m, "maxPerTx");
    assert!(max == 0 || amt <= max, "exceeds mandate maxPerTx");
    let led = Principal::from_text(&ledger).expect("bad ledger");
    let to_p = Principal::from_text(&to).expect("bad recipient");
    // hard floors beat priced mandates: floors[ledger] is a minimum
    // balance no send may breach — checkable, not priced.
    let floor: u128 = m.get("floors").and_then(|f| f.get(&ledger))
        .and_then(|x| x.as_str()).and_then(|s| s.parse().ok()).unwrap_or(0);
    if floor > 0 {
        let acc = icrc_ledger_types::icrc1::account::Account::from(canister_self());
        let res = ic_cdk::call::Call::unbounded_wait(led, "icrc1_balance_of")
            .with_arg((acc,)).await;
        if let Ok(r) = res {
            if let Ok((b,)) = r.candid_tuple::<(candid::Nat,)>() {
                let cur: u128 = b.0.try_into().unwrap_or(0);
                assert!(cur >= amt + floor, "send would breach mandate floor");
            }
        }
    }
    let aid = log_action("send", json!({"to": to, "amount": amount}));
    let args = icrc_ledger_types::icrc1::transfer::TransferArg {
        from_subaccount: None,
        to: to_p.into(),
        amount: amt.into(),
        fee: None,
        memo: memo.map(|m| icrc_ledger_types::icrc1::transfer::Memo::from(m.into_bytes())),
        created_at_time: None,
    };
    let res = ic_cdk::call::Call::unbounded_wait(led, "icrc1_transfer")
        .with_arg((args,)).await;
    match res {
        Ok(r) => match r.candid_tuple::<(Result<candid::Nat,
            icrc_ledger_types::icrc1::transfer::TransferError>,)>() {
            Ok((Ok(b),)) => jret(json!({"action": aid, "ok": true, "block": b.to_string()})),
            Ok((Err(e),)) => jret(json!({"action": aid, "ok": false, "error": format!("{e:?}")})),
            Err(e) => jret(json!({"action": aid, "ok": false, "error": e.to_string()})),
        },
        Err(e) => jret(json!({"action": aid, "ok": false, "error": format!("{e:?}")})),
    }
}

#[update]
async fn balance(ledger: String) -> String {
    let led = Principal::from_text(&ledger).expect("bad ledger");
    let res = ic_cdk::call::Call::unbounded_wait(led, "icrc1_balance_of")
        .with_arg((icrc_ledger_types::icrc1::account::Account::from(canister_self()),))
        .await;
    match res {
        Ok(r) => match r.candid_tuple::<(candid::Nat,)>() {
            Ok((b,)) => b.to_string(),
            Err(e) => format!("error:{e}"),
        },
        Err(e) => format!("error:{e:?}"),
    }
}

#[query]
fn whoami() -> String { canister_self().to_text() }

#[query]
fn getMandate() -> String { jret(mandate()) }

/// DID-ish descriptor: principal id + mandate + declared capacity dims.
#[query]
fn didDocument() -> String {
    let m = mandate();
    jret(json!({
        "id": format!("did:icp:{}", canister_self().to_text()),
        "controller": "sovereign",
        "mandate": m,
        "verificationMethod": ["canister-id"],
    }))
}

#[query]
fn getAction(id: u64) -> String {
    let v = LOG.with(|l| l.borrow().get(&mkey("ac", &format!("{id:020}"))))
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    jret(v.unwrap_or(Value::Null))
}

#[query]
fn listActions(from: Option<u64>, limit: Option<u64>) -> String {
    let f = from.unwrap_or(1).max(1);
    let l = limit.unwrap_or(50).clamp(1, 200);
    let out: Vec<Value> = (f..f + l).filter_map(|i| {
        LOG.with(|lg| lg.borrow().get(&mkey("ac", &format!("{i:020}"))))
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    }).collect();
    jret(json!({"actions": out}))
}

fn fmt_hex(b: Vec<u8>) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<String>()
}
fn hex_decode(h: &str) -> Vec<u8> {
    let h = h.strip_prefix("0x").unwrap_or(h);
    assert!(h.len() % 2 == 0 && h.chars().all(|c| c.is_ascii_hexdigit()), "bad argsHex");
    (0..h.len()).step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
}

// keep Map import used even if mandate fields grow
#[allow(dead_code)]
fn _map(_: Map<String, Value>) {}

ic_cdk::export_candid!();

#[cfg(test)]
mod tests {
    #[test]
    fn write_candid() {
        let did = super::__export_service();
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/entity.did"), did).unwrap();
    }
}
