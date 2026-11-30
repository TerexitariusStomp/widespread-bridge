// widespread treasury canister — the protocol's money surface.
//
//   - Fee sink: set as `feeSink` on market canisters; accumulates credits
//     there and `sweep` pulls them into real ledger tokens via
//     market.withdraw (caller == this canister's principal).
//   - Bounded payout adapter (LCP `bounded-payout-adapter` port): named
//     policies {spender allowlist, epoch cap, recipient pin} — authorized
//     canisters spend bounded amounts, never the treasury balance.
//   - Maximin pool: fee income tagged by capacity dim; `allocateDim`
//     reports the least-funded dim; spending routes through bounded
//     policies — the MORE allocation function, token-free.
//   - Ops-pool auto-escrow: `fundMarket` approves + deposits into a
//     market canister so rule-based mirrors need no operator signature.
//   - Self-fueling: `topUpCycles` sends ICP to the CMC top-up account and
//     notifies — treasury feeds canisters' cycles without an operator.

#![allow(non_snake_case)]

use candid::Principal;
use ic_cdk::api::{canister_self, is_controller, msg_caller, time};
use ic_cdk::{init, query, update};
use ic_cdk_timers::set_timer_interval;
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager, VirtualMemory};
use ic_stable_structures::{DefaultMemoryImpl, StableBTreeMap, StableCell};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::time::Duration;

type Mem = VirtualMemory<DefaultMemoryImpl>;
type Map_ = StableBTreeMap<Vec<u8>, Vec<u8>, Mem>;

thread_local! {
    static MM: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));
    static POLICIES: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(0)))));
    static DIMS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(1)))));
    static RECEIPTS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(2)))));
    static META: RefCell<StableCell<Vec<u8>, Mem>> =
        RefCell::new(StableCell::init(
            MM.with(|m| m.borrow().get(MemoryId::new(3))), Vec::new()));
    static VAULTS: RefCell<Map_> =
        RefCell::new(Map_::init(MM.with(|m| m.borrow().get(MemoryId::new(4)))));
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
fn vs<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}
fn vstr(v: &Value, k: &str) -> String { vs(v, k).unwrap_or_default().to_string() }
fn vbig(v: &Value, k: &str) -> u128 {
    match v.get(k) {
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Number(n)) => n.as_u64().map(|x| x as u128).unwrap_or(0),
        _ => 0,
    }
}
fn set(v: &mut Value, k: &str, val: Value) {
    v.as_object_mut().unwrap().insert(k.into(), val);
}
fn jret(v: Value) -> String { serde_json::to_string(&v).unwrap() }
fn fmt_hex(b: Vec<u8>) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<String>()
}
fn get_policy(id: &str) -> Option<Value> {
    POLICIES.with(|m| m.borrow().get(&mkey("po", id)))
        .and_then(|b| serde_json::from_slice(&b).ok())
}
fn put_policy(id: &str, v: &Value) {
    POLICIES.with(|m| m.borrow_mut().insert(mkey("po", id), serde_json::to_vec(v).unwrap()));
}
fn dim_get(d: &str) -> u128 {
    DIMS.with(|m| m.borrow().get(&mkey("dm", d)))
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|v| vbig(&v, "total")).unwrap_or(0)
}
fn dim_add(d: &str, amt: u128) {
    DIMS.with(|m| m.borrow_mut().insert(mkey("dm", d),
        serde_json::to_vec(&json!({"total": (dim_get(d)+amt).to_string()})).unwrap()));
}
fn markets() -> Vec<String> {
    meta_get().get("markets").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn spenders() -> Vec<String> {
    meta_get().get("spenders").and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}

fn arm_timers() {
    set_timer_interval(Duration::from_secs(3600), || {
        ic_cdk::futures::spawn_017_compat(async {
            for m in markets() {
                let _ = sweep(m).await;
            }
            refuel_all().await;
        });
    });
}

#[init]
fn init(defaultLedger: Option<String>, sweepMarkets: Option<Vec<String>>) {
    meta_set(&json!({
        "defaultLedger": defaultLedger.unwrap_or_default(),
        "markets": sweepMarkets.unwrap_or_default(),
        "spenders": [],
        "nextReceipt": 1,
    }));
    arm_timers();
}

#[ic_cdk::post_upgrade]
fn post_upgrade() {
    arm_timers();
}

// ---- self-fueling cycles (Phase 5 autonomy) ----
// The treasury holds the protocol's cycle reserve. Watched canisters
// get topped up from this canister's balance whenever they drop below
// their floor — zero activity can't starve the protocol. Deposit-only:
// the treasury pushes cycles, never pulls from siblings.

fn watched() -> Vec<Value> {
    meta_get().get("watch").and_then(|x| x.as_array()).cloned()
        .unwrap_or_default()
}

/// Register a sibling canister for cycle top-ups. {canister, floor,
/// refill} — all cycle counts in raw units.
#[update]
fn watchCanister(spec: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller");
    let s: Value = serde_json::from_str(&spec).expect("spec must be JSON");
    Principal::from_text(vstr(&s, "canister")).expect("bad canister id");
    let mut mt = meta_get();
    let mut ws = watched();
    let cid = vstr(&s, "canister");
    ws.retain(|w| vs(w, "canister") != Some(cid.as_str()));
    ws.push(json!({
        "canister": cid,
        "floor": vs(&s, "floor").and_then(|f| f.parse::<u128>().ok()).unwrap_or(0),
        "refill": vs(&s, "refill").and_then(|f| f.parse::<u128>().ok()).unwrap_or(0),
    }));
    mt.as_object_mut().unwrap().insert("watch".into(), json!(ws));
    meta_set(&mt);
    true
}

#[query]
fn listWatched() -> String { jret(json!({"watch": watched()})) }

async fn refuel_all() {
    for w in watched() {
        let cid = match Principal::from_text(vs(&w, "canister").unwrap_or("")) {
            Ok(p) => p, Err(_) => continue };
        let floor = vs(&w, "floor").and_then(|f| f.parse::<u128>().ok()).unwrap_or(0);
        let refill = vs(&w, "refill").and_then(|f| f.parse::<u128>().ok()).unwrap_or(0);
        if refill == 0 { continue; }
        let bal = match canister_status(&CanisterStatusArgs { canister_id: cid })
            .await { Ok(s) => s.cycles.clone(), Err(_) => continue };
        if bal < floor {
            let _ = deposit_cycles(&DepositCyclesArgs { canister_id: cid },
                refill.min(ic_cdk::api::canister_cycle_balance())).await;
            let mut mt = meta_get();
            mt.as_object_mut().unwrap().insert(format!("refuel:{cid}"),
                json!({"at": time().to_string(), "amount": refill.to_string()}));
            meta_set(&mt);
        }
    }
}

use ic_cdk::management_canister::{
    canister_status, deposit_cycles, CanisterStatusArgs, DepositCyclesArgs,
};

// ---- admin ----

#[update]
fn setPolicy(policyId: String, policy: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller sets policies");
    let mut p: Value = serde_json::from_str(&policy).expect("bad policy json");
    assert!(vbig(&p, "capPerEpoch") > 0, "cap required");
    assert!(vbig(&p, "epochNs") > 0, "epochNs required");
    if p.get("epochStart").is_none() { set(&mut p, "epochStart", json!("0")); }
    if p.get("spentThisEpoch").is_none() { set(&mut p, "spentThisEpoch", json!("0")); }
    put_policy(&policyId, &p);
    true
}

#[update]
fn addMarket(canister: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller adds markets");
    let mut mt = meta_get();
    let mut ms = markets();
    if !ms.contains(&canister) { ms.push(canister); }
    mt.as_object_mut().unwrap().insert("markets".into(), json!(ms));
    meta_set(&mt);
    true
}

#[update]
fn addSpender(canister: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller adds spenders");
    let mut mt = meta_get();
    let mut ss = spenders();
    if !ss.contains(&canister) { ss.push(canister); }
    mt.as_object_mut().unwrap().insert("spenders".into(), json!(ss));
    meta_set(&mt);
    true
}

#[update]
fn setDefaultLedger(canister: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller sets the ledger");
    Principal::from_text(&canister).expect("bad principal");
    let mut mt = meta_get();
    mt.as_object_mut().unwrap().insert("defaultLedger".into(), json!(canister));
    meta_set(&mt);
    true
}

// ---- fee sweep: pull accumulated credits out of a market canister ----

#[update]
async fn sweep(market: String) -> String {
    let mc = Principal::from_text(&market).expect("bad market principal");
    let me = canister_self().to_text();
    let (bal_s,): (String,) = ic_cdk::call::Call::unbounded_wait(mc, "creditOf")
        .with_arg((me,)).await
        .expect("creditOf failed").candid_tuple().unwrap();
    let bal: u128 = bal_s.trim_matches('"').parse().unwrap_or(0);
    if bal == 0 { return jret(json!({"swept": "0"})); }
    let (res,): (String,) = ic_cdk::call::Call::unbounded_wait(mc, "withdraw")
        .with_arg((bal.to_string(),)).await
        .expect("withdraw failed").candid_tuple().unwrap();
    jret(json!({"swept": bal.to_string(), "withdrawResult": res}))
}

// ---- bounded payout adapter (LCP port) ----
// A policy is a pool-managed bound: spender canister + epoch cap +
// optional recipient pin. Spends never exceed capPerEpoch per epochNs.

#[update]
async fn executePayout(policyId: String, ledger: Option<String>, to: String,
    amount: String, memo: Option<String>,
) -> String {
    let caller = msg_caller().to_text();
    assert!(spenders().contains(&caller) || is_controller(&msg_caller()),
        "caller not an authorized spender");
    let mut p = get_policy(&policyId).expect("no such policy");
    let amt: u128 = amount.parse().expect("bad amount");
    assert!(amt > 0, "zero payout");
    if let Some(pin) = p.get("recipientPin") {
        if !pin.is_null() {
            assert!(vs(&p, "recipientPin") == Some(to.as_str()), "recipient not pinned");
        }
    }
    let epoch_ns = vbig(&p, "epochNs") as u64;
    let epoch = time() / epoch_ns;
    if vbig(&p, "epochStart") as u64 != epoch {
        set(&mut p, "epochStart", json!(epoch.to_string()));
        set(&mut p, "spentThisEpoch", json!("0"));
    }
    let spent = vbig(&p, "spentThisEpoch");
    assert!(spent + amt <= vbig(&p, "capPerEpoch"), "epoch cap exceeded");

    // Receipt-pending BEFORE the call (LCP: unresolved ≠ paid)
    let mut mt = meta_get();
    let rid = mt.get("nextReceipt").and_then(|x| x.as_u64()).unwrap_or(1);
    mt.as_object_mut().unwrap().insert("nextReceipt".into(), json!(rid + 1));
    meta_set(&mt);
    RECEIPTS.with(|r| r.borrow_mut().insert(mkey("rc", &rid.to_string()),
        serde_json::to_vec(&json!({
            "policy": policyId, "to": to, "amount": amt.to_string(),
            "ts": time().to_string(), "status": "pending",
        })).unwrap()));

    let led = ledger.or_else(|| {
        let d = vstr(&meta_get(), "defaultLedger");
        if d.is_empty() { None } else { Some(d) }
    }).expect("no ledger");
    let led = Principal::from_text(&led).expect("bad ledger");
    let to_p = Principal::from_text(&to).expect("bad recipient");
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
    let (status, block) = match res {
        Ok(r) => match r.candid_tuple::<(Result<candid::Nat,
            icrc_ledger_types::icrc1::transfer::TransferError>,)>() {
            Ok((Ok(b),)) => ("settled", b.to_string()),
            Ok((Err(e),)) => ("failed", format!("{e:?}")),
            Err(e) => ("unknown", e.to_string()),
        },
        Err(e) => ("unknown", format!("{e:?}")),
    };
    RECEIPTS.with(|r| {
        let k = mkey("rc", &rid.to_string());
        if let Some(b) = r.borrow().get(&k) {
            if let Ok(mut rec) = serde_json::from_slice::<Value>(&b) {
                set(&mut rec, "status", json!(status));
                set(&mut rec, "result", json!(block));
                r.borrow_mut().insert(k, serde_json::to_vec(&rec).unwrap());
            }
        }
    });
    if status == "settled" {
        set(&mut p, "spentThisEpoch", json!((spent + amt).to_string()));
        put_policy(&policyId, &p);
    }
    jret(json!({"receipt": rid, "status": status, "result": block}))
}

/// Retries are safe: pending/unknown receipts can be re-driven by a
/// controller after checking the ledger directly (claim-right preserved).
#[update]
fn markReceipt(receiptId: String, status: String) -> bool {
    assert!(is_controller(&msg_caller()), "only a controller reconciles");
    assert!(["settled", "failed", "void"].contains(&status.as_str()), "bad status");
    RECEIPTS.with(|r| {
        let k = mkey("rc", &receiptId);
        let b = r.borrow().get(&k).expect("no receipt");
        let mut rec: Value = serde_json::from_slice(&b).unwrap();
        set(&mut rec, "status", json!(status));
        set(&mut rec, "reconciledTs", json!(time().to_string()));
        r.borrow_mut().insert(k, serde_json::to_vec(&rec).unwrap());
    });
    true
}

// ---- maximin pool (MORE allocation function) ----

/// Tag fee income to a capacity dim. Callers: market canisters or
/// controller. Dims: Ce, Ch, Ck, Cinst, Cm (unverifiable contributions
/// accumulate under "untagged" and never win allocation).
#[update]
fn recordIncome(dim: String, amount: String) -> bool {
    let caller = msg_caller().to_text();
    assert!(spenders().contains(&caller) || is_controller(&msg_caller()),
        "not authorized");
    let amt: u128 = amount.parse().expect("bad amount");
    dim_add(&dim, amt);
    true
}

#[query]
fn allocateDim() -> String {
    let dims = ["Ce", "Ch", "Ck", "Cinst", "Cm"];
    let mut best = dims[0]; let mut min = u128::MAX;
    for d in dims { let t = dim_get(d); if t < min { min = t; best = d; } }
    jret(json!({"dim": best, "funded": min.to_string()}))
}

#[query]
fn dimTotals() -> String {
    let dims = ["Ce", "Ch", "Ck", "Cinst", "Cm", "untagged"];
    let o: Map<String, Value> = dims.iter()
        .map(|d| (d.to_string(), json!(dim_get(d).to_string()))).collect();
    jret(Value::Object(o))
}

// ---- ops-pool auto-escrow ----

/// Approve a market canister then pull-deposit — rule-based escrow with
/// no operator key (the treasury's own principal is the source).
#[update]
async fn fundMarket(market: String, ledger: String, amount: String) -> String {
    let caller = msg_caller();
    assert!(spenders().contains(&caller.to_text()) || is_controller(&caller),
        "not authorized");
    let amt: u128 = amount.parse().expect("bad amount");
    let led = Principal::from_text(&ledger).expect("bad ledger");
    let mc = Principal::from_text(&market).expect("bad market");
    let ap = icrc_ledger_types::icrc2::approve::ApproveArgs {
        from_subaccount: None,
        spender: mc.into(),
        amount: candid::Nat::from(amt),
        expected_allowance: None,
        expires_at: None,
        fee: None,
        memo: None,
        created_at_time: None,
    };
    let (ares,): (Result<candid::Nat, icrc_ledger_types::icrc2::approve::ApproveError>,) =
        ic_cdk::call::Call::unbounded_wait(led, "icrc2_approve")
            .with_arg((ap,)).await
            .expect("approve call failed").candid_tuple().unwrap();
    ares.expect("approve refused");
    let (dres,): (String,) = ic_cdk::call::Call::unbounded_wait(mc, "deposit")
        .with_arg((amt.to_string(),)).await
        .expect("deposit call failed").candid_tuple().unwrap();
    jret(json!({"market": market, "deposited": amt.to_string(), "result": dres}))
}

// ---- productive escrow: parked principal + yield attribution ----
// Escrowed market funds can opt into a yield-bearing counterparty
// (spec.productiveEscrow{vaultId} on the market). The vault itself is
// external (e.g. jimbo's 1:1-redeemable charity vaults); the treasury
// holds the registry + attribution so a real counterparty is a config
// change, not a code change. park records bind market→vault→principal;
// recall attributes observed yield to the vault's declared splits
// (cause / burn / maximin pool). Negative yield flows honestly too.

fn vaults() -> Vec<String> {
    meta_get().get("vaultIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn get_vault(id: &str) -> Option<Value> {
    VAULTS.with(|m| m.borrow().get(&mkey("v:", id))
        .and_then(|b| serde_json::from_slice(&b).ok()))
}
fn put_vault(id: &str, v: &Value) {
    VAULTS.with(|m| m.borrow_mut().insert(
        mkey("v:", id), serde_json::to_vec(v).unwrap()));
}
fn parks() -> Vec<String> {
    meta_get().get("parkIds")
        .and_then(|x| serde_json::from_value(x.clone()).ok())
        .unwrap_or_default()
}
fn get_park(id: &str) -> Option<Value> {
    VAULTS.with(|m| m.borrow().get(&mkey("p:", id))
        .and_then(|b| serde_json::from_slice(&b).ok()))
}
fn put_park(id: &str, v: &Value) {
    VAULTS.with(|m| m.borrow_mut().insert(
        mkey("p:", id), serde_json::to_vec(v).unwrap()));
}

/// Register a yield-vault counterparty. splits = basis-point shares of
/// observed yield: {causeBps, burnBps, poolBps}, sum <= 10000
/// (remainder = principal-strength, stays with the escrow).
#[update]
fn registerVault(vaultId: String, canister: String,
    splits: Option<String>,
) -> String {
    assert!(is_controller(&msg_caller()), "only a controller registers vaults");
    assert!(!vaultId.is_empty(), "vaultId required");
    Principal::from_text(&canister).expect("canister must be a principal");
    let sp: Value = splits.as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(json!({}));
    let cb = vbig(&sp, "causeBps");
    let bb = vbig(&sp, "burnBps");
    let pb = vbig(&sp, "poolBps");
    assert!(cb + bb + pb <= 10_000, "splits exceed 10000 bps");
    let v = json!({"vaultId": vaultId, "canister": canister,
        "splits": {"causeBps": cb.to_string(), "burnBps": bb.to_string(),
            "poolBps": pb.to_string()},
        "registeredNs": ic_cdk::api::time().to_string()});
    put_vault(&vaultId, &v);
    let mut mt = meta_get();
    let mut ids = vaults();
    if !ids.contains(&vaultId) { ids.push(vaultId); }
    mt.as_object_mut().unwrap().insert("vaultIds".into(), json!(ids));
    meta_set(&mt);
    jret(v)
}

#[query]
fn listVaults() -> String {
    let out: Vec<Value> = vaults().iter()
        .filter_map(|id| get_vault(id)).collect();
    jret(json!({"vaults": out}))
}

/// Record escrowed principal parked in a vault — the ICRC-2 movement
/// itself is the caller's op; this binds the attribution.
#[update]
fn parkEscrow(vaultId: String, marketId: String, amount: String) -> String {
    let caller = msg_caller();
    assert!(spenders().contains(&caller.to_text())
        || is_controller(&caller), "not authorized");
    get_vault(&vaultId).expect("vault not registered");
    let amt: u128 = amount.parse().expect("bad amount");
    assert!(amt > 0, "amount must be > 0");
    let pid = format!("{}:{}", marketId, parks().len() + 1);
    let p = json!({"parkId": pid, "vaultId": vaultId,
        "marketId": marketId, "principal": amt.to_string(),
        "parkedNs": ic_cdk::api::time().to_string(), "active": true});
    put_park(&pid, &p);
    let mut mt = meta_get();
    let mut ids = parks();
    ids.push(pid);
    mt.as_object_mut().unwrap().insert("parkIds".into(), json!(ids));
    meta_set(&mt);
    jret(p)
}

/// Recall a park: principal returns (caller's op), observed yield is
/// attributed across the vault's splits. yieldObserved is the delta
/// measured against parked principal — negative reports claw back the
/// attribution honestly.
#[update]
fn recallEscrow(parkId: String, yieldObserved: String) -> String {
    let caller = msg_caller();
    assert!(spenders().contains(&caller.to_text())
        || is_controller(&caller), "not authorized");
    let mut p = get_park(&parkId).expect("park not found");
    assert!(p.get("active").and_then(|a| a.as_bool()).unwrap_or(false),
        "park already recalled");
    let y: i128 = yieldObserved.parse().expect("bad yieldObserved");
    let v = get_vault(&vstr(&p, "vaultId")).expect("vault gone");
    let sp = v.get("splits").cloned().unwrap_or(json!({}));
    let mut mt = meta_get();
    let mut attrib = json!({});
    for (k, key) in [("causeBps", "yield:cause"), ("burnBps", "yield:burn"),
        ("poolBps", "yield:pool")] {
        let bps = vbig(&sp, k) as i128;
        let share = y * bps / 10_000;
        attrib.as_object_mut().unwrap()
            .insert(k.trim_end_matches("Bps").into(), json!(share.to_string()));
        let cur: i128 = mt.get(key).and_then(|x| x.as_str())
            .and_then(|s| s.parse().ok()).unwrap_or(0);
        mt.as_object_mut().unwrap().insert(key.into(), json!((cur + share).to_string()));
    }
    p.as_object_mut().unwrap().insert("active".into(), json!(false));
    p.as_object_mut().unwrap().insert("recalledNs".into(),
        json!(ic_cdk::api::time().to_string()));
    p.as_object_mut().unwrap().insert("yieldObserved".into(),
        json!(y.to_string()));
    p.as_object_mut().unwrap().insert("attribution".into(), attrib.clone());
    put_park(&parkId, &p);
    meta_set(&mt);
    jret(json!({"parkId": parkId, "yieldObserved": y.to_string(),
        "attribution": attrib}))
}

/// Public escrow-vault view — registered counterparties, parks, and
/// the attributed yield ledger.
#[query]
fn escrowVaults() -> String {
    let mt = meta_get();
    let parks_: Vec<Value> = parks().iter()
        .filter_map(|id| get_park(id)).collect();
    jret(json!({
        "vaults": vaults().iter().filter_map(|id| get_vault(id))
            .collect::<Vec<_>>(),
        "parks": parks_,
        "yield": {"cause": mt.get("yield:cause").cloned().unwrap_or(json!("0")),
                  "burn":  mt.get("yield:burn").cloned().unwrap_or(json!("0")),
                  "pool":  mt.get("yield:pool").cloned().unwrap_or(json!("0"))},
    }))
}

// ---- self-fueling: ICP -> CMC -> cycles ----

/// CMC top-up account convention: subaccount = 0x0c | "top-up" | principal.
fn cmc_subaccount(target: Principal) -> [u8; 32] {
    let p = target.as_slice();
    let mut s = [0u8; 32];
    s[0] = 0x0c;
    s[1..7].copy_from_slice(b"top-up");
    s[7] = p.len() as u8;
    s[8..8 + p.len()].copy_from_slice(p);
    s
}

#[update]
async fn topUpCycles(icpLedger: String, cmc: String, targetCanister: String,
    amountE8s: String,
) -> String {
    let caller = msg_caller();
    assert!(spenders().contains(&caller.to_text()) || is_controller(&caller),
        "not authorized");
    let amt: u128 = amountE8s.parse().expect("bad amount");
    let led = Principal::from_text(&icpLedger).expect("bad ledger");
    let cmc_p = Principal::from_text(&cmc).expect("bad cmc");
    let target = Principal::from_text(&targetCanister).expect("bad target");
    let args = icrc_ledger_types::icrc1::transfer::TransferArg {
        from_subaccount: None,
        to: icrc_ledger_types::icrc1::account::Account {
            owner: cmc_p,
            subaccount: Some(cmc_subaccount(target)),
        },
        amount: amt.into(),
        fee: None,
        memo: Some(icrc_ledger_types::icrc1::transfer::Memo::from(b"TPUP".to_vec())),
        created_at_time: None,
    };
    let (tres,): (Result<candid::Nat, icrc_ledger_types::icrc1::transfer::TransferError>,) =
        ic_cdk::call::Call::unbounded_wait(led, "icrc1_transfer")
            .with_arg((args,)).await
            .expect("icp transfer failed").candid_tuple().unwrap();
    let block = tres.expect("icp transfer refused");
    #[derive(candid::CandidType, serde::Deserialize)]
    struct NotifyArgs { block_index: candid::Nat, canister_id: Principal }
    let notify = ic_cdk::call::Call::unbounded_wait(cmc_p, "notify_top_up")
        .with_arg((NotifyArgs { block_index: block, canister_id: target },))
        .await;
    match notify {
        Ok(r) => jret(json!({"topUp": "ok", "result": fmt_hex(r.into_bytes())})),
        Err(e) => jret(json!({"topUp": "notify_failed", "error": format!("{e:?}")})),
    }
}

// ---- views ----

#[query]
fn getPolicy(policyId: String) -> String {
    jret(get_policy(&policyId).unwrap_or(Value::Null))
}
#[query]
fn getReceipt(receiptId: String) -> String {
    let v = RECEIPTS.with(|r| r.borrow().get(&mkey("rc", &receiptId)))
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    jret(v.unwrap_or(Value::Null))
}
#[query]
fn getConfig() -> String {
    let mt = meta_get();
    jret(json!({
        "defaultLedger": vstr(&mt, "defaultLedger"),
        "markets": markets(),
        "spenders": spenders(),
        "canister": canister_self().to_text(),
    }))
}

ic_cdk::export_candid!();

#[cfg(test)]
mod tests {
    #[test]
    fn write_candid() {
        let did = super::__export_service();
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/treasury.did"), did).unwrap();
    }
}
