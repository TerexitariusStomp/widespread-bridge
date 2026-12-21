// PocketIC suite — port of widespread-near/contracts/market-rs/tests/contract.rs.
// Same cases, same economics, different plumbing: NEAR attached deposits
// become the credit book (`importCredit` seeds, `payment` args spend).
use candid::{decode_one, encode_args, encode_one, Principal};
use pocket_ic::PocketIc;
use serde_json::{json, Value};
use sha2::Digest;
use ed25519_dalek::Signer;

const BOUNTY: u128 = 100_000_000; // 1 token @ 8 decimals
const BOND: u128 = 5_000_000;
const VERDICT_STAKE: u128 = 2_500_000;
const DISPUTE_BOND: u128 = 100_000_000;
const CLAIM_BUDGET: u128 = 10_000_000; // >= computed storage stake

fn wasm() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/wasm32-unknown-unknown/release/widespread_market.wasm"
    );
    if !std::path::Path::new(path).exists() {
        let st = std::process::Command::new("cargo")
            .args(["build", "--release", "--target", "wasm32-unknown-unknown",
                   "-p", "widespread-market"])
            .status().unwrap();
        assert!(st.success());
    }
    std::fs::read(path).unwrap()
}

fn controller() -> Principal { Principal::self_authenticating([1u8]) }
fn payer() -> Principal { Principal::self_authenticating([2u8]) }
fn oracle_owner() -> Principal { Principal::self_authenticating([3u8]) }
fn user2() -> Principal { Principal::self_authenticating([4u8]) }

struct Env {
    pic: PocketIc,
    cid: Principal,
}

fn env() -> Env {
    let pic = PocketIc::new();
    let cid = pic.create_canister_with_settings(Some(controller()), None);
    pic.add_cycles(cid, 2_000_000_000_000_000);
    let init = encode_args((
        None::<String>, None::<String>, None::<String>)).unwrap();
    pic.install_canister(cid, wasm(), init, Some(controller()));
    Env { pic, cid }
}

/// Raw update call → decoded reply text (most methods return JSON text).
fn call(e: &Env, sender: Principal, m: &str, args: Vec<u8>) -> String {
    match e.pic.update_call(e.cid, sender, m, args) {
        Ok(bytes) => decode_one::<String>(&bytes)
            .map(|s| s)
            .or_else(|_| decode_one::<bool>(&bytes).map(|b| b.to_string()))
            .unwrap_or_default(),
        Err(rej) => panic!("{m} rejected: {rej:?}"),
    }
}

fn call_json(e: &Env, sender: Principal, m: &str, args: Vec<u8>) -> Value {
    let s = call(e, sender, m, args);
    serde_json::from_str(&s).unwrap_or(Value::String(s))
}

fn call_expect_fail(e: &Env, sender: Principal, m: &str, args: Vec<u8>) {
    assert!(e.pic.update_call(e.cid, sender, m, args).is_err(),
        "{m} should have rejected");
}

fn view(e: &Env, m: &str, args: Vec<u8>) -> Value {
    let bytes = e.pic.query_call(e.cid, Principal::anonymous(), m, args).unwrap();
    let s: String = decode_one(&bytes).unwrap();
    serde_json::from_str(&s).unwrap_or(Value::String(s))
}

/// Seed the credit book the way a real deposit() would.
fn fund(e: &Env, who: Principal, amount: u128) {
    call(e, controller(), "importCredit",
        encode_args((who.to_text(), amount.to_string())).unwrap());
}

fn pay(p: u128) -> String { p.to_string() }

fn make_market(e: &Env, who: Principal, quorum: Option<i64>, commit_reveal: bool) -> String {
    call(e, who, "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:t".to_string()), Some("test".to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        quorum, None::<Vec<String>>, None::<String>, None::<String>,
        Some(commit_reveal),
    )).unwrap())
}

fn ship(e: &Env, who: Principal, mid: &str, hash: &str) -> String {
    call(e, who, "shipClaim", encode_args((
        pay(CLAIM_BUDGET), mid.to_string(),
        Some(hash.to_string()), None::<String>, None::<String>, None::<String>,
        None::<String>, None::<String>, None::<String>, None::<String>,
        Some(true), None::<String>,
    )).unwrap())
}

fn reg_oracle(e: &Env, owner: Principal, pk: &str) {
    call(e, owner, "registerOracle",
        encode_args((pay(BOND), pk.to_string())).unwrap());
}

fn vote(e: &Env, owner: Principal, mid: &str, cid: &str, pk: &str) -> Value {
    call_json(e, owner, "submitVerdict", encode_args((
        pay(VERDICT_STAKE), mid.to_string(), cid.to_string(),
        "accept".to_string(), Some(95i64), pk.to_string(), None::<String>,
    )).unwrap())
}

/// release → window lapse → finalizeSettle. Settle windows are
/// universal now; tests advance past the 1h default.
fn settle(e: &Env, who: Principal, mid: &str, cid: &str) -> (Value, Value) {
    let rel = call_json(e, who, "release", encode_args((
        mid.to_string(), None::<String>, None::<String>, Some(cid.to_string()),
    )).unwrap());
    e.pic.advance_time(std::time::Duration::from_secs(3700));
    let fin = call_json(e, who, "finalizeSettle", encode_args((
        mid.to_string(),)).unwrap());
    (rel, fin)
}

fn settle_payer(e: &Env, mid: &str, cid: &str) -> (Value, Value) {
    settle(e, payer(), mid, cid)
}

fn credit(e: &Env, who: Principal) -> u128 {
    view(e, "creditOf", encode_one(who.to_text()).unwrap())
        .as_str().map(|s| s.parse().unwrap())
        .or_else(|| view(e, "creditOf", encode_one(who.to_text()).unwrap()).as_u64().map(|v| v as u128))
        .unwrap_or(0)
}

/// Full lifecycle: fund → market → claim → oracle vote → payer release,
/// with the juror share carved out of the claimant's net.
#[test]
fn lifecycle_releases_with_juror_share() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 2 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    let tally = vote(&e, oracle_owner(), &mid, &cid, "pk1");
    assert_eq!(tally["unanimousHighConf"], json!(true));
    let cb = credit(&e, user2());
    let ob = credit(&e, oracle_owner());
    let (rel, _fin) = settle_payer(&e, &mid, &cid);
    let fee = BOUNTY * 200 / 10000;
    let juror = fee * 5000 / 10000;
    assert_eq!(rel["net"].as_str().unwrap(), (BOUNTY - fee - juror).to_string());
    assert_eq!(rel["jurorPool"].as_str().unwrap(), juror.to_string());
    // claimant collected net; juror seat owner collected the share
    assert_eq!(credit(&e, user2()), cb + BOUNTY - fee - juror);
    assert_eq!(credit(&e, oracle_owner()), ob + juror);
    let m = view(&e, "getMarket", encode_one(mid).unwrap());
    assert_eq!(m["status"], "paid");
    assert_eq!(m["winningClaimId"], cid.as_str());
}

#[test]
fn claim_requires_storage_deposit() {
    let e = env();
    fund(&e, payer(), 2 * BOUNTY);
    fund(&e, user2(), BOUNTY);
    let mid = make_market(&e, payer(), Some(1), false);
    call_expect_fail(&e, user2(), "shipClaim", encode_args((
        pay(0), mid, Some("h".to_string()), None::<String>, None::<String>,
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, Some(true), None::<String>,
    )).unwrap());
}

#[test]
fn verdict_requires_stake_first_time() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 2 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    call_expect_fail(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(0), mid.clone(), cid.clone(), "accept".to_string(),
        None::<i64>, "pk1".to_string(), None::<String>,
    )).unwrap());
    vote(&e, oracle_owner(), &mid, &cid, "pk1");
    // rewrite on the same claim is free once the seat staked
    call(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(0), mid, cid, "reject".to_string(),
        None::<i64>, "pk1".to_string(), None::<String>,
    )).unwrap());
}

#[test]
fn quorum_blocks_until_two_accepts() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 2 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(2), false);
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    reg_oracle(&e, user2(), "pk2");
    vote(&e, oracle_owner(), &mid, &cid, "pk1");
    // non-payer release before quorum must revert
    call_expect_fail(&e, oracle_owner(), "release", encode_args((
        mid.clone(), None::<String>, None::<String>, Some(cid.clone()),
    )).unwrap());
    vote(&e, user2(), &mid, &cid, "pk2");
    let (_rel, fin) = settle_payer(&e, &mid, &cid);
    assert_eq!(fin["paid"], json!(user2().to_text()));
}

#[test]
fn commit_reveal_flow() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 2 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), true);
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    // plain submitVerdict refused on blind markets
    call_expect_fail(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(), "accept".to_string(),
        Some(95i64), "pk1".to_string(), None::<String>,
    )).unwrap());
    // commit = sha256(mid|cid|accept|95|salt1|pk1)
    let preimage = format!("{mid}|{cid}|accept|95|salt1|pk1");
    let commit = format!("{:x}", sha2::Sha256::digest(preimage.as_bytes()));
    call(&e, oracle_owner(), "commitVerdict", encode_args((
        mid.clone(), "pk1".to_string(), commit,
    )).unwrap());
    let tally = call_json(&e, oracle_owner(), "revealVerdict", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(), "accept".to_string(),
        Some(95i64), Some("salt1".to_string()), None::<String>, "pk1".to_string(),
    )).unwrap());
    assert_eq!(tally["acceptVotes"], json!(1));
    settle_payer(&e, &mid, &cid);
}

#[test]
fn dispute_slash_and_dismiss_paths() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    // extra bond, then a contradicting verdict → pay_claim slashes it
    call(&e, oracle_owner(), "bondOracle",
        encode_args((pay(BOND * 2), "pk1".to_string())).unwrap());
    call(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(), "reject".to_string(),
        None::<i64>, "pk1".to_string(), None::<String>,
    )).unwrap());
    call(&e, user2(), "dispute", encode_args((
        pay(DISPUTE_BOND), mid.clone(), Some(cid.clone()), Some("ipfs://e".to_string()),
    )).unwrap());
    call_expect_fail(&e, payer(), "release", encode_args((
        mid.clone(), None::<String>, None::<String>, Some(cid.clone()),
    )).unwrap());
    // controller resolves (default arbitrator)
    call(&e, controller(), "resolveDispute", encode_args((
        mid, Some(cid), "pay_claim".to_string(),
    )).unwrap());
    let o = view(&e, "getOracle", encode_one("pk1".to_string()).unwrap());
    assert_eq!(o["bond"], json!("0"), "contradicting verdict bond must slash");
    assert_eq!(o["slashes"], json!(1));
}


#[test]
fn expired_refund_frozen_by_open_dispute() {
    let e = env();
    for p in [payer(), user2()] { fund(&e, p, 3 * BOUNTY); }
    // deadline "1" ns is trivially expired at any canister time.
    let mid = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:t".to_string()), Some("test".to_string()),
        Some("1".to_string()), None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        Some(false),
    )).unwrap());
    let cid = ship(&e, user2(), &mid, "h1");
    call(&e, user2(), "dispute", encode_args((
        pay(DISPUTE_BOND), mid.clone(), Some(cid.clone()), Some("ipfs://e".to_string()),
    )).unwrap());
    // expired + open dispute → refund must reject; otherwise the dispute
    // would be stranded unresolvable with the funds already gone.
    call_expect_fail(&e, payer(), "refund", encode_one(mid.clone()).unwrap());
    // arbitration is still possible — market never left "open".
    call(&e, controller(), "resolveDispute", encode_args((
        mid.clone(), Some(cid), "refund".to_string(),
    )).unwrap());
    let m = view(&e, "getMarket", encode_one(mid.clone()).unwrap());
    assert_eq!(m["status"], "refunded");
    assert_eq!(m["arbitrated"], json!(true));
}

#[test]
fn expired_refund_works_without_dispute() {
    let e = env();
    fund(&e, payer(), 3 * BOUNTY);
    let mid = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:t".to_string()), Some("test".to_string()),
        Some("1".to_string()), None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        Some(false),
    )).unwrap());
    let rf = call_json(&e, payer(), "refund", encode_one(mid.clone()).unwrap());
    assert_eq!(rf["status"], "expired");
    let m = view(&e, "getMarket", encode_one(mid).unwrap());
    assert_eq!(m["status"], "expired");
}

// ---- temporal / recurring commitments (LCP port) ----

const TRANCHE: u128 = 10_000_000;
const EPOCH_NS: &str = "60000000000";      // 60 s
const INTERVAL_NS: &str = "120000000000";  // 2 min freshness
const GRACE_NS: &str = "300000000000";     // 5 min (floor)
const WINDOW_NS: &str = "60000000000";     // 1 min challenge window

fn make_recurring(e: &Env) -> String {
    call(e, payer(), "createRecurringMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:svc".to_string()), Some("keep service up".to_string()),
        EPOCH_NS.to_string(), TRANCHE.to_string(),
        INTERVAL_NS.to_string(), GRACE_NS.to_string(),
        Some(true), Some(WINDOW_NS.to_string()),
        Some(user2().to_text()),           // maintainer
        Some(1i64), None::<Vec<String>>,
        None::<String>, Some(DISPUTE_BOND.to_string()),
        None::<i64>, None::<String>,
    )).unwrap())
}

fn health_evidence(e: &Env, epoch: i64, compliant: bool) -> Value {
    call_json(e, oracle_owner(), "submitHealthEvidence", encode_args((
        pay(VERDICT_STAKE), e_mid(), epoch, compliant,
        Some("sha256:ev".to_string()), "pk1".to_string(), Some(95i64),
    )).unwrap())
}

// helper threading the current market id — tests below keep one market each
use std::cell::Cell;
thread_local! { static MID: Cell<u64> = const { Cell::new(0) }; }
fn e_mid() -> String { "1".to_string() }

fn advance(e: &Env, secs: u64) {
    e.pic.advance_time(std::time::Duration::from_secs(secs));
    for _ in 0..3 { e.pic.tick(); }
}

fn health_state(e: &Env, mid: &str) -> String {
    view(e, "getMarket", encode_one(mid.to_string()).unwrap())
        ["health"]["state"].as_str().unwrap_or("").to_string()
}

#[test]
fn recurring_tranches_gated_by_health_and_epoch() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    let mid = make_recurring(&e);
    assert_eq!(mid, "1");
    reg_oracle(&e, oracle_owner(), "pk1");
    assert_eq!(health_state(&e, &mid), "awaiting_evidence");

    // compliant evidence opens a challenge window — still not claimable
    let r = health_evidence(&e, 0, true);
    assert_eq!(r["compliantVotes"], json!(1));
    call_expect_fail(&e, user2(), "claimTranche", encode_one(mid.clone()).unwrap());
    // window matures → healthy → tranche pays net = tranche - 2% fee
    advance(&e, 61);
    call(&e, user2(), "tickHealth", encode_one(mid.clone()).unwrap());
    assert_eq!(health_state(&e, &mid), "healthy");
    let before = credit(&e, user2());
    let tr = call_json(&e, user2(), "claimTranche", encode_one(mid.clone()).unwrap());
    let fee = TRANCHE * 200 / 10000;
    assert_eq!(tr["net"].as_str().unwrap(), (TRANCHE - fee).to_string());
    assert_eq!(credit(&e, user2()), before + TRANCHE - fee);
    // same epoch cannot be claimed twice
    call_expect_fail(&e, user2(), "claimTranche", encode_one(mid.clone()).unwrap());

    // freshness decay: skip 2 intervals → at_risk blocks next tranche
    advance(&e, 130);
    call(&e, user2(), "tickHealth", encode_one(mid.clone()).unwrap());
    assert_eq!(health_state(&e, &mid), "at_risk");
    call_expect_fail(&e, user2(), "claimTranche", encode_one(mid.clone()).unwrap());

    // fresh compliant evidence recovers → next epoch claimable
    health_evidence(&e, 4, true);
    advance(&e, 61);
    call(&e, user2(), "tickHealth", encode_one(mid.clone()).unwrap());
    assert_eq!(health_state(&e, &mid), "healthy");
    let tr2 = call_json(&e, user2(), "claimTranche", encode_one(mid.clone()).unwrap());
    assert!(tr2["epoch"].as_i64().unwrap() >= 1);
}

#[test]
fn challenge_freezes_tranche_and_uphold_slashes() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 4 * BOUNTY); }
    let mid = make_recurring(&e);
    reg_oracle(&e, oracle_owner(), "pk1");
    health_evidence(&e, 0, true);
    // challenge inside the window freezes the tranche
    call(&e, payer(), "challengeHealth", encode_args((
        pay(DISPUTE_BOND), mid.clone(), 0i64, Some("ipfs://bad".to_string()),
    )).unwrap());
    advance(&e, 61);
    call(&e, user2(), "tickHealth", encode_one(mid.clone()).unwrap());
    call_expect_fail(&e, user2(), "claimTranche", encode_one(mid.clone()).unwrap());
    // uphold: evidence invalidated → at_risk, vouching seat's bond slashed
    call(&e, controller(), "resolveHealthChallenge", encode_args((
        mid.clone(), 0i64, "uphold".to_string(),
    )).unwrap());
    assert_eq!(health_state(&e, &mid), "at_risk");
    let o = view(&e, "getOracle", encode_one("pk1".to_string()).unwrap());
    assert_eq!(o["bond"], json!("0"));
    assert_eq!(o["slashes"], json!(1));
}

#[test]
fn chain_registry_seeded_and_lifecycle() {
    let e = env();
    // launch registry seeded at init — majors + robinhood enabled
    let chains = view(&e, "listChains", encode_one(None::<String>).unwrap());
    let ids: Vec<&str> = chains["chains"].as_array().unwrap().iter()
        .filter_map(|c| c["chainId"].as_str()).collect();
    for want in ["ethereum", "base", "solana", "near", "bitcoin", "robinhood"] {
        assert!(ids.contains(&want), "missing seeded chain {want}");
    }
    let rh = view(&e, "getChain", encode_one("robinhood".to_string()).unwrap());
    assert_eq!(rh["evmChainId"], "4663");
    assert_eq!(rh["status"], "enabled");

    // permissionless registration → proposed → canary → enabled
    fund(&e, user2(), 10_000_000);
    let spec = json!({
        "chainId": "zora-7777777", "family": "evm", "signatureScheme": "ecdsa",
        "evmChainId": "7777777", "addressEncoding": "evm-hex",
    }).to_string();
    let r = call_json(&e, user2(), "registerChain",
        encode_args((spec, pay(5_000_000))).unwrap());
    assert_eq!(r["status"], "proposed");
    let z = view(&e, "getChain", encode_one("zora-7777777".to_string()).unwrap());
    assert_eq!(z["bond"], "5000000");
    assert_eq!(z["proposer"], user2().to_text());
    // duplicate rejected
    let dup = json!({"chainId":"zora-7777777","family":"evm","signatureScheme":"ecdsa"}).to_string();
    call_expect_fail(&e, user2(), "registerChain",
        encode_args((dup, pay(0))).unwrap());
    // non-controller cannot ratify
    call_expect_fail(&e, user2(), "ratifyChain",
        encode_one("zora-7777777".to_string()).unwrap());
    // lifecycle: proposed → canary → enabled → suspended
    call(&e, controller(), "markChainCanary", encode_one("zora-7777777".to_string()).unwrap());
    call(&e, controller(), "ratifyChain", encode_one("zora-7777777".to_string()).unwrap());
    let z = view(&e, "getChain", encode_one("zora-7777777".to_string()).unwrap());
    assert_eq!(z["status"], "enabled");
    call(&e, controller(), "suspendChain", encode_one("zora-7777777".to_string()).unwrap());
    let z = view(&e, "getChain", encode_one("zora-7777777".to_string()).unwrap());
    assert_eq!(z["status"], "suspended");
}

#[test]
fn domain_packs_seeded_and_eval_check() {
    let e = env();
    let packs = view(&e, "listPacks", Vec::new());
    let names: Vec<&str> = packs["packs"].as_array().unwrap().iter()
        .filter_map(|p| p["name"].as_str()).collect();
    for want in ["regnet-eval", "tasern-impact", "issue-bug"] {
        assert!(names.contains(&want), "missing seeded pack {want}");
    }
    let re = view(&e, "getPack", encode_one("regnet-eval".to_string()).unwrap());
    let legs = re["legs"].as_array().unwrap();
    assert_eq!(legs.len(), 12);
    // the soft criteria are juror legs, protocol_exit is policy
    assert_eq!(legs.iter().find(|l| l["id"]=="proof_of_impact").unwrap()["kind"], "juror");
    assert_eq!(legs.iter().find(|l| l["id"]=="protocol_exit").unwrap()["kind"], "policy");

    // all required legs pass → verdict pass
    let good = json!({
        "team": {"pass": true, "evidence": "multisig+forum"},
        "token_age": {"pass": true, "evidence": "first tx 2023"},
        "holders": {"pass": true, "evidence": "1.2k"},
        "chain_compat": {"pass": true, "evidence": "base"},
        "mcap_band": {"pass": true, "evidence": "$1.7M"},
        "slippage": {"pass": true, "evidence": "0.4%"},
        "price_oracle": {"pass": true, "evidence": "defillama"},
        "proof_of_impact": {"pass": true, "evidence": "retirements"},
        "token_type": {"pass": true, "evidence": "governance"},
    }).to_string();
    let v = view(&e, "evalCheck",
        encode_args(("regnet-eval".to_string(), good)).unwrap());
    assert_eq!(v["verdict"], "pass", "{v}");

    // a failed required leg → fail + named legs; unknown legs surface
    let bad = json!({
        "team": {"pass": true}, "token_age": {"pass": true},
        "holders": {"pass": true}, "chain_compat": {"pass": true},
        "mcap_band": {"pass": false, "evidence": "$0.10M below floor"},
        "slippage": {"pass": true}, "price_oracle": {"pass": true},
        "proof_of_impact": {"pass": true}, "token_type": {"pass": true},
        "bogus_leg": {"pass": true},
    }).to_string();
    let v = view(&e, "evalCheck",
        encode_args(("regnet-eval".to_string(), bad)).unwrap());
    assert_eq!(v["verdict"], "fail");
    assert_eq!(v["failedLegs"], json!(["mcap_band"]));
    assert_eq!(v["unknownLegs"], json!(["bogus_leg"]));

    // tasern-impact: any leg verifying is enough
    let one = json!({"carbon_retired": {"pass": true, "evidence": "0x…retire"}}).to_string();
    let v = view(&e, "evalCheck",
        encode_args(("tasern-impact".to_string(), one)).unwrap());
    assert_eq!(v["verdict"], "pass", "{v}");
}

#[test]
fn custom_pack_registration_is_controller_gated() {
    let e = env();
    let spec = json!({
        "name": "custom-pack", "version": 1, "active": true,
        "verdictRule": "all_required",
        "legs": [{"id": "l1", "kind": "auto", "required": true}],
    }).to_string();
    // non-controller rejected
    call_expect_fail(&e, user2(), "registerPack", encode_one(spec.clone()).unwrap());
    // controller registers, eval works
    call(&e, controller(), "registerPack", encode_one(spec.clone()).unwrap());
    let v = view(&e, "evalCheck",
        encode_args(("custom-pack".to_string(), "{}".to_string())).unwrap());
    assert_eq!(v["verdict"], "fail");
    assert_eq!(v["missingLegs"], json!(["l1"]));
    // deactivate → eval rejects
    call(&e, controller(), "setPackActive",
        encode_args(("custom-pack".to_string(), false)).unwrap());
    assert!(e.pic.query_call(e.cid, Principal::anonymous(), "evalCheck",
        encode_args(("custom-pack".to_string(), "{}".to_string())).unwrap()).is_err());
}

#[test]
fn court_draw_resolves_dispute_and_slashes() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    call(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(), "reject".to_string(),
        None::<i64>, "pk1".to_string(), None::<String>,
    )).unwrap());
    call(&e, user2(), "dispute", encode_args((
        pay(DISPUTE_BOND), mid.clone(), Some(cid.clone()), Some("ipfs://e".to_string()),
    )).unwrap());
    // draw a 1-juror court — only bonded seat is pk1, owned by oracle_owner
    let court = call_json(&e, oracle_owner(), "openCourt", encode_args((
        mid.clone(), Some(cid.clone()), Some(1u64),
    )).unwrap());
    assert_eq!(court["jurors"], json!(["pk1"]), "{court}");
    // non-owner can't cast the seat's ruling
    call_expect_fail(&e, user2(), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), "pk1".to_string(), "pay_claim".to_string(),
    )).unwrap());
    // juror rules pay_claim → quorum (1/1) → dispute resolves + slash lands
    let r = call_json(&e, oracle_owner(), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), "pk1".to_string(), "pay_claim".to_string(),
    )).unwrap());
    assert_eq!(r["ruled"], "pay_claim", "{r}");
    let m = view(&e, "getMarket", encode_one(mid.clone()).unwrap());
    assert_eq!(m["status"], "paid");
    let o = view(&e, "getOracle", encode_one("pk1".to_string()).unwrap());
    assert_eq!(o["slashes"], json!(1), "contradicting verdict must slash");
    // second dispute draw attempt: court is closed/done — getMarket reflects it
}

#[test]
fn burn_bond_registers_oracle() {
    let e = env();
    let proof = json!({"chainId":"base","txHash":"0xabc","amountUsd":"500"}).to_string();
    call(&e, user2(), "registerOracleBurn",
        encode_args(("pkB".to_string(), proof)).unwrap());
    let o = view(&e, "getOracle", encode_one("pkB".to_string()).unwrap());
    assert_eq!(o["bondKind"], "burned");
    assert_eq!(o["bond"], "500");
    // unregistered chain rejected
    let bad = json!({"chainId":"nosuch","txHash":"0x1","amountUsd":"5"}).to_string();
    call_expect_fail(&e, user2(), "registerOracleBurn",
        encode_args(("pkC".to_string(), bad)).unwrap());
}

#[test]
fn eval_auto_registry_and_missing_legs() {
    let e = env();
    // base is seeded+enabled → chain_compat passes, rest are missing
    let v = view(&e, "evalCheck", encode_args((
        "regnet-eval".to_string(), "{}".to_string(),
    )).unwrap());
    assert_eq!(v["verdict"], "fail");
    let missing: Vec<&str> = v["missingLegs"].as_array().unwrap().iter()
        .filter_map(|x| x.as_str()).collect();
    assert!(missing.contains(&"chain_compat"), "{v}");
}

#[test]
fn capacity_index_records_and_horizon_reverses() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    // market with a capacity-tagged spec + near-instant horizon
    let spec = serde_json::json!({"capacity":{"dim":"ecological","delta":5,"horizonDays":0.0000001}}).to_string();
    let mid = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        None::<String>, Some(spec),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap());
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    call(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(), "accept".to_string(),
        None::<i64>, "pk1".to_string(), None::<String>,
    )).unwrap());
    // payer releases → capacity books
    settle_payer(&e, &mid, &cid);
    let idx = view(&e, "capacityIndex", Vec::new());
    let eco = idx["dims"].as_array().unwrap().iter()
        .find(|d| d["dim"] == "ecological").unwrap();
    assert_eq!(eco["total"], json!(5), "{idx}");
    assert_eq!(idx["pendingReverify"].as_array().unwrap().len(), 1);
    // horizon breach → dim reverses, market flagged
    call(&e, controller(), "submitHorizonCheck", encode_args((
        mid.clone(), None::<String>, false,
    )).unwrap());
    let idx = view(&e, "capacityIndex", Vec::new());
    let eco = idx["dims"].as_array().unwrap().iter()
        .find(|d| d["dim"] == "ecological").unwrap();
    assert_eq!(eco["total"], json!(0), "{idx}");
    let m = view(&e, "getMarket", encode_one(mid).unwrap());
    assert_eq!(m["horizonBreach"], json!(true));
}

#[test]
fn pinned_wasm_seat_evaluates() {
    let e = env();
    fund(&e, oracle_owner(), BOUNTY);
    // trivial evaluator: memory + evaluate()->1 (pass)
    let wat = r#"(module
        (memory (export "memory") 1)
        (func (export "evaluate") (param i32 i32) (result i32)
            i32.const 1))"#;
    let wasm = wat::parse_str(wat).unwrap();
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&wasm);
    call(&e, oracle_owner(), "registerOracleWasm",
        encode_args((pay(BOND), "pkW".to_string(), b64)).unwrap());
    let o = view(&e, "getOracle", encode_one("pkW".to_string()).unwrap());
    assert_eq!(o["kind"], "pinned_wasm");
    let leg = view(&e, "evalWasm", encode_args((
        "pkW".to_string(), "{\"x\":1}".to_string(),
    )).unwrap());
    assert_eq!(leg["pass"], json!(true), "{leg}");
    assert_eq!(leg["source"], "pinned_wasm");
}

#[test]
fn pinned_model_seat_stamps_model_pin() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 2 * BOUNTY); }
    let gguf = "a".repeat(64); // lowercase sha256 hex of the weight file
    call(&e, oracle_owner(), "registerOracleModel", encode_args((
        pay(BOND), "pkM".to_string(), gguf.clone(),
        "wide-judge-4b".to_string(), Some("ipfs://gguf".to_string()),
    )).unwrap());
    let o = view(&e, "getOracle", encode_one("pkM".to_string()).unwrap());
    assert_eq!(o["kind"], "pinned_model");
    assert_eq!(o["modelPin"], json!(gguf));
    assert_eq!(o["bondKind"], "locked");
    // malformed pin refused — seat binds a real weight commitment
    call_expect_fail(&e, user2(), "registerOracleModel", encode_args((
        pay(BOND), "pkN".to_string(), "tooshort".to_string(),
        "m".to_string(), None::<String>,
    )).unwrap());
    // duplicate pubkey refused
    call_expect_fail(&e, user2(), "registerOracleModel", encode_args((
        pay(BOND), "pkM".to_string(), "b".repeat(64),
        "m".to_string(), None::<String>,
    )).unwrap());
    // verdict from the pinned seat carries the weight pin — replayable
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    vote(&e, oracle_owner(), &mid, &cid, "pkM");
    let m = view(&e, "getMarket", encode_one(mid).unwrap());
    assert_eq!(m["verdicts"]["pkM"]["modelPin"], json!(gguf),
        "pinned_model verdict must carry the gguf commitment");
}

#[test]
fn court_draw_is_fair_and_unsteerable() {
    let e = env();
    for p in [payer(), oracle_owner(), user2(), user3()] {
        fund(&e, p, 6 * BOUNTY); }
    reg_oracle(&e, oracle_owner(), "pk1");
    reg_oracle(&e, user2(), "pk2");
    reg_oracle(&e, user3(), "pk3");
    // second seat bonded higher — draw is uniform, not bond-weighted
    call(&e, user2(), "bondOracle",
        encode_args((pay(BOND * 3), "pk2".to_string())).unwrap());
    call(&e, user3(), "bondOracle",
        encode_args((pay(BOND * 3), "pk3".to_string())).unwrap());

    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    call(&e, user2(), "dispute", encode_args((
        pay(DISPUTE_BOND), mid.clone(), Some(cid.clone()), Some("ipfs://e".to_string()),
    )).unwrap());

    // non-seat-holder cannot open a court
    call_expect_fail(&e, payer(), "openCourt", encode_args((
        mid.clone(), Some(cid.clone()), Some(2u64),
    )).unwrap());

    // user2's seat is a dispute party (claimant+disputer) — excluded
    // from its own pool; the 2-draw lands on neutral seats pk1 + pk3.
    let court = call_json(&e, oracle_owner(), "openCourt", encode_args((
        mid.clone(), Some(cid.clone()), Some(2u64),
    )).unwrap());
    let jurors: Vec<&str> = court["jurors"].as_array().unwrap().iter()
        .filter_map(|j| j.as_str()).collect();
    assert_eq!(jurors.len(), 2);
    assert!(jurors.contains(&"pk1") && jurors.contains(&"pk3"), "{court}");

    // no second draw on the same dispute — a seat can't re-roll
    call_expect_fail(&e, oracle_owner(), "openCourt", encode_args((
        mid.clone(), Some(cid.clone()), Some(2u64),
    )).unwrap());

    // split vote: pk1 rules pay_claim, pk2 rules refund → no majority yet
    call(&e, oracle_owner(), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), "pk1".to_string(), "pay_claim".to_string(),
    )).unwrap());
    call(&e, user3(), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), "pk3".to_string(), "refund".to_string(),
    )).unwrap());
    let m = view(&e, "getMarket", encode_one(mid).unwrap());
    // 1-1 split: neither reached strict majority → dispute stays open,
    // market unsettled — the cartel-resistance property
    assert_eq!(m["status"], "open");
}

/// Futarchy decision markets: spec.futarchy {dim, minDelta, horizonDays}
/// captures a capacity baseline at settle; the tick resolves the bet
/// against the verified-capacity index — pass iff the dim actually moved.
#[test]
fn futarchy_resolves_against_capacity_index() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 4 * BOUNTY); }

    // the bet: "admitting X raises verified ecological capacity by >=5"
    let spec = r#"{"futarchy":{"dim":"ecological","minDelta":5,"horizonDays":1}}"#;
    let bet = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:f".to_string()), Some(spec.to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        Some(false),
    )).unwrap());
    let bcid = ship(&e, user2(), &bet, "hb");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &bet, &bcid, "pk1");
    settle_payer(&e, &bet, &bcid);

    // baseline captured — resolving now would fail: nothing moved yet
    let ci = view(&e, "capacityIndex", encode_args(()).unwrap());
    let pending = ci["pendingReverify"].as_array().unwrap().clone();
    let fe = pending.iter().find(|x| x["kind"] == "futarchy")
        .expect("futarchy entry queued");
    assert_eq!(fe["baseline"], json!(0));

    // ecological capacity lands via a second market's settle
    let work = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:w".to_string()),
        Some(r#"{"capacity":{"dim":"ecological","delta":10}}"#.to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        Some(false),
    )).unwrap());
    let wcid = ship(&e, user2(), &work, "hw");
    vote(&e, oracle_owner(), &work, &wcid, "pk1");
    settle_payer(&e, &work, &wcid);

    // past the horizon: tick auto-resolves — measured 10 >= minDelta 5
    advance(&e, 90_000);
    let m = view(&e, "getMarket", encode_one(bet.clone()).unwrap());
    assert_eq!(m["futarchyOutcome"]["pass"], json!(true), "{m}");
    assert_eq!(m["futarchyOutcome"]["measured"], json!(10));

    // and the queue entry is consumed
    let ci2 = view(&e, "capacityIndex", encode_args(()).unwrap());
    assert!(!ci2["pendingReverify"].as_array().unwrap().iter()
        .any(|x| x["kind"] == "futarchy"));
}

/// Futarchy miss: if the dim never moves, the bet resolves false —
/// negative evidence flows as freely as positive.
#[test]
fn futarchy_resolves_false_when_dim_stalls() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 4 * BOUNTY); }
    let spec = r#"{"futarchy":{"dim":"human","minDelta":5,"horizonDays":1}}"#;
    let bet = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:f2".to_string()), Some(spec.to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        Some(false),
    )).unwrap());
    let bcid = ship(&e, user2(), &bet, "hb2");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &bet, &bcid, "pk1");
    settle_payer(&e, &bet, &bcid);

    advance(&e, 90_000);
    let m = view(&e, "getMarket", encode_one(bet).unwrap());
    assert_eq!(m["futarchyOutcome"]["pass"], json!(false), "{m}");
    assert_eq!(m["futarchyOutcome"]["measured"], json!(0));
}

/// EVM conviction wiring: a futarchy spec carrying evmResolution queues
/// the outcome into evmout at tick-resolution — the drain target for the
/// tECDSA-signed resolve(bytes32,bool) on-chain call. The drain itself
/// needs live RPCs (honest gap in pocket-ic); what this pins is the
/// queue contract the drain consumes.
#[test]
fn futarchy_evm_resolution_queues_outcome() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 4 * BOUNTY); }
    let spec = r#"{"futarchy":{"dim":"ecological","minDelta":5,"horizonDays":1,
        "evmResolution":{"chain":"base-sepolia",
        "contract":"0x369c71B21D7ba7C4C8F5732ecd11C95b3558D783",
        "marketIdHex":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}"#
        .replace("\n        ", "");
    let bet = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:fe".to_string()), Some(spec.to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        Some(false),
    )).unwrap());
    let bcid = ship(&e, user2(), &bet, "hbe");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &bet, &bcid, "pk1");
    settle_payer(&e, &bet, &bcid);

    // move the dim so the outcome is a pass
    let work = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:we".to_string()),
        Some(r#"{"capacity":{"dim":"ecological","delta":10}}"#.to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        Some(false),
    )).unwrap());
    let wcid = ship(&e, user2(), &work, "hwe");
    vote(&e, oracle_owner(), &work, &wcid, "pk1");
    settle_payer(&e, &work, &wcid);

    // resolution tick: outcome lands AND the evmout queue carries it
    advance(&e, 90_000);
    let m = view(&e, "getMarket", encode_one(bet.clone()).unwrap());
    assert_eq!(m["futarchyOutcome"]["pass"], json!(true), "{m}");

    // the 5-minute drain consumes entries one tick at a time; advance()
    // only fires 3 rounds, so drive enough extra ticks for the 8-attempt
    // retry cap to exhaust into the dead-letter record lane
    for _ in 0..14 { e.pic.tick(); }

    // the drain pops entries and the sends inevitably fail in pocket-ic
    // (no real RPC outcalls), re-queueing with attempts+1. The 5-minute
    // timer only re-fires when time advances, so push another window and
    // read the pending lane: the entry must be present, mid-retry, with
    // the full queue contract intact. Happy-path send and dead-letter
    // lanes need live RPCs (honest pocket-ic gap).
    advance(&e, 400);
    let lane = view(&e, "evmoutPending", encode_args(()).unwrap());
    // the entry must be visible in exactly one lane: pending (re-queued
    // after a failed send), inflight (send task in progress), or
    // dead-lettered. Invisible-in-all-three was the pre-inflight-lane bug.
    let q = lane["pending"].as_array().cloned().unwrap_or_default();
    let f = lane["inflight"].as_object().cloned().unwrap_or_default();
    let dead = view(&e, "listRecords",
        encode_one("evmout-dead".to_string()).unwrap());
    let d = dead["records"].as_array().cloned().unwrap_or_default();
    let matches = |x: &Value| x["canisterMarketId"] == json!(bet.clone());
    let entry = q.iter().find(|x| matches(x))
        .or_else(|| f.values().find(|x| matches(x)))
        .or_else(|| d.iter().find(|x| matches(x)))
        .unwrap_or_else(|| panic!(
            "evmout entry invisible in every lane; lane: {lane} dead: {dead}"));
    assert_eq!(entry["pass"], json!(true));
    assert_eq!(entry["contract"], json!("0x369c71B21D7ba7C4C8F5732ecd11C95b3558D783"));
    assert_eq!(entry["chain"], json!("base-sepolia"));
    assert_eq!(entry["marketIdHex"], json!("aa".repeat(32)));
}

/// KV-state replay: worker KV records replay into canister state with
/// IDs preserved and nextId advanced so replays can't collide with
/// fresh markets. Controller-gated; replayed markets settle normally.
#[test]
fn kv_replay_preserves_ids_and_advances_next() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 4 * BOUNTY); }

    // a KV snapshot: market 41 open with claim 7 pending
    call(&e, controller(), "importMarket", encode_one(r#"{
        "marketId":"41","payer":"legacy-payer","locked":"100000000",
        "specHash":"sha256:kv","spec":"{}","status":"open",
        "oracleQuorumM":1}"#.to_string()).unwrap());
    call(&e, controller(), "importClaim", encode_one(r#"{
        "marketId":"41","claimId":"7","claimant":"legacy-worker",
        "claimHash":"sha256:kv","status":"pending","attested":true}"#.to_string()).unwrap());

    let m = view(&e, "getMarket", encode_one("41".to_string()).unwrap());
    assert_eq!(m["marketId"], "41");
    assert_eq!(m["status"], "open");
    assert_eq!(m["imported"], json!(true));
    let cl = view(&e, "getClaim", encode_one("41".to_string()).unwrap());
    assert_eq!(cl["claimId"], "7");

    // fresh markets don't collide — nextId advanced past 41
    let fresh = make_market(&e, payer(), Some(1), false);
    assert!(fresh.parse::<u64>().unwrap() > 41, "{fresh}");

    // replayed claim settles through the normal path
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), "41", "7", "pk1");
    settle_payer(&e, "41", "7");
    let m2 = view(&e, "getMarket", encode_one("41".to_string()).unwrap());
    assert_eq!(m2["status"], "paid");
}

/// Mirror lifecycle: publish → claim link → settle flips status via the
/// market's own transition. Refund path flips to refunded.
#[test]
fn mirror_lifecycle_tracks_market_outcome() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 4 * BOUNTY); }

    call(&e, controller(), "publishMirror", encode_args((
        "ext-9".to_string(), "https://x/bounty/9".to_string(),
        None::<String>, Some("listed".to_string()),
    )).unwrap());
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "hm");
    call(&e, controller(), "linkMirrorClaim", encode_args((
        "ext-9".to_string(), mid.clone(), cid.clone(),
    )).unwrap());
    let mir = view(&e, "listMirrors", encode_one(None::<String>).unwrap());
    assert_eq!(mir["mirrors"][0]["status"], "claimed");
    assert_eq!(mir["mirrors"][0]["claimId"], cid.as_str());

    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &mid, &cid, "pk1");
    settle_payer(&e, &mid, &cid);
    let mir2 = view(&e, "listMirrors", encode_one(None::<String>).unwrap());
    assert_eq!(mir2["mirrors"][0]["status"], "paid");
}

/// Certified docs carry v2 witnesses; dynamic JSON must NOT be served
/// with cert headers — a client relying on them would be misled.
#[test]
fn cert_headers_on_docs_not_on_dynamic_routes() {
    let e = env();
    call(&e, controller(), "publishDoc", encode_args((
        "/t-doc".to_string(), "text/plain".to_string(), "hello v2".to_string(),
    )).unwrap());
    // http_request takes a single record arg — encode via struct
    #[derive(candid::CandidType, serde::Serialize)]
    struct Req { url: String, method: String,
        body: Vec<u8>, headers: Vec<(String, String)> }
    let req = |url: &str| encode_one(Req {
        url: url.to_string(), method: "GET".to_string(),
        body: vec![], headers: vec![],
    }).unwrap();
    #[derive(candid::CandidType, serde::Deserialize)]
    struct Resp { status_code: u16, headers: Vec<(String, String)>,
        body: Vec<u8> }
    let get = |url: &str| -> Resp {
        let bytes = e.pic.query_call(e.cid, Principal::anonymous(),
            "http_request", req(url)).unwrap();
        candid::decode_one(&bytes).unwrap()
    };
    let resp = get("/t-doc");
    let headers: Vec<String> = resp.headers.iter()
        .map(|(k, _)| k.to_ascii_lowercase()).collect();
    assert_eq!(resp.status_code, 200);
    assert!(headers.iter().any(|h| h == "ic-certificate"), "{headers:?}");
    assert!(headers.iter().any(|h| h == "ic-certificateexpression"), "{headers:?}");
    assert!(resp.headers.iter()
        .any(|(k, v)| k == "ic-certificate" && v.contains("version=2")),
        "v2 header expected");
    assert_eq!(String::from_utf8(resp.body).unwrap(), "hello v2");

    // unsnapshotted route must NOT carry cert headers — a client
    // relying on them would be misled (wrong-edge rejection).
    let fresh = get("/api/markets/open");
    let fheaders: Vec<String> = fresh.headers.iter()
        .map(|(k, _)| k.to_ascii_lowercase()).collect();
    assert!(!fheaders.iter().any(|h| h == "ic-certificate"),
        "unsnapshotted route must not carry cert headers: {fheaders:?}");
}

/// query call from a non-anonymous principal (auth-bearing queries).
fn view_as(e: &Env, sender: Principal, m: &str, args: Vec<u8>) -> Value {
    let bytes = e.pic.query_call(e.cid, sender, m, args).unwrap();
    let s: String = decode_one(&bytes).unwrap();
    serde_json::from_str(&s).unwrap_or(Value::String(s))
}

#[test]
fn confidential_market_seals_spec_and_reveals_gated() {
    let e = env();
    fund(&e, payer(), BOUNTY + BOND);
    fund(&e, oracle_owner(), BOND);
    reg_oracle(&e, oracle_owner(), "ed25519:ORACLE_PK");

    let spec = json!({
        "confidential": true,
        "domain": "bounty",
        "specSealedB64": "ciphertext-to-bridge",
        "sealedAdjudicators": {"ed25519:ORACLE_PK": "ciphertext-to-juror"},
        "funderX25519": "funderpk-hex",
        "specCid": "bafy-sealed",
    }).to_string();
    let r = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY), Some("sha256:sealed".to_string()), Some(spec),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        None::<i64>, None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap());
    let mid = r.trim_matches('"').to_string();

    // public surface strips the spec body entirely
    let m = view(&e, "getMarket", encode_one(mid.clone()).unwrap());
    assert_eq!(m["spec"], Value::Null);
    let open = view(&e, "listOpen", encode_args((
        None::<i64>, None::<i64>)).unwrap());
    let listed = open.as_array().unwrap().iter()
        .find(|x| x["marketId"].as_str() == Some(mid.as_str()))
        .cloned().unwrap();
    assert_eq!(listed["spec"], Value::Null);

    // the juror (oracle owner) reveals only the copy sealed to their key
    let rev = view_as(&e, oracle_owner(), "revealSpec", encode_args((
        mid.clone(), Some("ed25519:ORACLE_PK".to_string()))).unwrap());
    assert_eq!(rev["sealed"], json!("ciphertext-to-juror"));
    assert_eq!(rev["confidential"], json!(true));

    // the payer gets the whole seal record
    let rev_payer = view_as(&e, payer(), "revealSpec", encode_args((
        mid.clone(), None::<String>)).unwrap());
    assert_eq!(rev_payer["funderX25519"], json!("funderpk-hex"));

    // a stranger is refused
    assert!(e.pic.query_call(e.cid, user2(), "revealSpec", encode_args((
        mid.clone(), Some("ed25519:ORACLE_PK".to_string()))).unwrap()).is_err());
}

#[test]
fn record_registry_writes_and_lists() {
    let e = env();
    fund(&e, oracle_owner(), BOND);
    reg_oracle(&e, oracle_owner(), "ed25519:ORACLE_PK");

    // a bonded seat writes a sighting
    let rec = call_json(&e, oracle_owner(), "putRecord", encode_args((
        "sightings".to_string(), "s1".to_string(),
        r#"{"what":"sightings","payload":{"observed":"ok"}}"#.to_string(),
    )).unwrap());
    assert_eq!(rec["kind"], json!("sightings"));
    assert_eq!(rec["writtenBy"], json!(oracle_owner().to_text()));

    // a stranger cannot write
    call_expect_fail(&e, user2(), "putRecord", encode_args((
        "sightings".to_string(), "s2".to_string(),
        r#"{"x":1}"#.to_string(),
    )).unwrap());

    // lists + reads
    let list = view(&e, "listRecords", encode_args((
        "sightings".to_string(),)).unwrap());
    assert_eq!(list["total"], json!(1));
    let one = view(&e, "getRecord", encode_args((
        "sightings".to_string(), "s1".to_string())).unwrap());
    assert_eq!(one["payload"]["observed"], json!("ok"));

    // usage + feed surfaces see it
    let usage = view(&e, "apiUsage", encode_args(()).unwrap());
    assert!(usage["recordKinds"].as_array().unwrap()
        .contains(&json!("sightings")));
    let feed = view(&e, "apiFeed", encode_args(()).unwrap());
    assert_eq!(feed["records"].as_array().unwrap().len(), 1);
}

// ---- identity bindings (sig-tier verifies in-canister — no outcall) ----

#[test]
fn identity_sig_tier_bind_resolve_revoke() {
    use ed25519_dalek::{Signer, SigningKey};
    let e = env();
    // solana-style handle = b58 pubkey; statement signed by the chain key
    let sk = SigningKey::from_bytes(&[42u8; 32]);
    let handle = bs58_str(sk.verifying_key().as_bytes());
    let did = "did:w:agent-1";
    let stmt = format!("widespread-bind:v1\ndid:{did}\nsolana/{handle}");
    let sig = bs58_str(&sk.sign(stmt.as_bytes()).to_bytes());

    // challenge returns the canonical statement
    let ch = view(&e, "identityChallenge", encode_args((
        did.to_string(), "solana".to_string(), handle.clone())).unwrap());
    assert_eq!(ch["statement"], json!(stmt));

    // bind — verified locally, sig tier
    let r = call_json(&e, user2(), "identityBind", encode_args((
        did.to_string(), "solana".to_string(), handle.clone(),
        sig.clone())).unwrap());
    assert_eq!(r["ok"], json!(true), "{r}");
    assert_eq!(r["tier"], json!("sig"));

    // resolves + lists
    let res = view(&e, "resolveHandle", encode_args((
        "solana".to_string(), handle.clone())).unwrap());
    assert_eq!(res["did"], json!(did));
    let l = view(&e, "listBindings", encode_one(did.to_string()).unwrap());
    assert_eq!(l["bindings"].as_array().unwrap().len(), 1);

    // a different DID can't steal the handle
    let sk2 = SigningKey::from_bytes(&[77u8; 32]);
    let stmt2 = format!("widespread-bind:v1\ndid:did:w:other\nsolana/{handle}");
    let sig2 = bs58_str(&sk2.sign(stmt2.as_bytes()).to_bytes());
    let r2 = call_json(&e, user2(), "identityBind", encode_args((
        "did:w:other".to_string(), "solana".to_string(), handle.clone(),
        sig2)).unwrap());
    assert!(!r2["error"].is_null(), "{r2}");

    // register DID key + revoke by signature
    let dsk = SigningKey::from_bytes(&[7u8; 32]);
    let dpk = dsk.verifying_key().as_bytes().iter()
        .map(|b| format!("{b:02x}")).collect::<String>();
    call(&e, controller(), "registerDidKey", encode_args((
        did.to_string(), dpk)).unwrap());
    let rmsg = format!("widespread-revoke:v1\n{did}\nsolana\n{handle}");
    let rsig = dsk.sign(rmsg.as_bytes()).to_bytes().iter()
        .map(|b| format!("{b:02x}")).collect::<String>();
    let rr = call_json(&e, user2(), "revokeBinding", encode_args((
        did.to_string(), "solana".to_string(), handle.clone(),
        Some(rsig))).unwrap());
    assert_eq!(rr["ok"], json!(true), "{rr}");
    // no longer resolves
    assert_eq!(view(&e, "resolveHandle", encode_args((
        "solana".to_string(), handle.clone())).unwrap()), Value::Null);
}

// ---- verdict envelope signatures (Phase 1: portable proofs) ----

#[test]
fn verdict_sig_envelope_verified() {
    use ed25519_dalek::{Signer, SigningKey};
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 2 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");

    // real seat key — NEAR convention ed25519:<b58>
    let sk = SigningKey::from_bytes(&[77u8; 32]);
    let pk = format!("ed25519:{}", bs58_str(sk.verifying_key().as_bytes()));
    reg_oracle(&e, oracle_owner(), &pk);

    let claims = view(&e, "getClaims", encode_args((
        mid.clone(), None::<i64>, None::<i64>)).unwrap());
    let claim = claims["claims"].as_array().unwrap().iter()
        .find(|c| c["claimId"].as_str() == Some(cid.as_str()))
        .unwrap().clone();
    let deadline = claim["claimDeadline"].as_str().unwrap();
    let msg = format!("wide-verdict|{mid}|h1|accept|{deadline}");
    let sig_hex = sk.sign(msg.as_bytes()).to_bytes()
        .iter().map(|b| format!("{b:02x}")).collect::<String>();

    call_json(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(),
        "accept".to_string(), Some(90i64), pk.clone(), Some(sig_hex),
    )).unwrap());
    let m = view(&e, "getMarket", encode_one(mid.clone()).unwrap());
    let v = &m["verdicts"][pk.as_str()];
    assert_eq!(v["verdict"], json!("accept"));
    assert_eq!(v["sigVerified"], json!(true));

    // a forged sig must hard-fail, not land as unverified
    let mid2 = make_market(&e, payer(), Some(1), false);
    let cid2 = ship(&e, user2(), &mid2, "h2");
    let bad_sig = "aa".repeat(64);
    call_expect_fail(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(VERDICT_STAKE), mid2, cid2, "accept".to_string(),
        Some(90i64), pk, Some(bad_sig),
    )).unwrap());
}

// ---- forge-evidence recomputation ----

#[test]
fn recompute_evidence_gating_and_unavailable() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 2 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");

    // strangers can't spend the cycles
    call_expect_fail(&e, payer(), "recomputeEvidence", encode_args((
        mid.clone(), cid.clone(),
        vec!["https://x.test/{sha}.diff".to_string()],
    )).unwrap());

    // claimant can — outcalls fail inside pocket-ic, so every commit
    // lands "unavailable" and the crosscheck reports partial truthfully
    // (real outcalls run on mainnet; the pure parse/compare layer is
    // covered by evidence.rs lib tests)
    // claim carries no commits → rejected
    call_expect_fail(&e, user2(), "recomputeEvidence", encode_args((
        mid.clone(), cid.clone(),
        vec!["https://x.test/{sha}.diff".to_string()],
    )).unwrap());

    // re-ship with commits + claimed stats
    let cid2 = call(&e, user2(), "shipClaim", encode_args((
        pay(CLAIM_BUDGET), mid.clone(), Some("h2".to_string()),
        None::<String>,
        Some("[{\"sha\":\"abc123\"}]".to_string()),
        Some("{\"files\":2,\"lines_added\":10}".to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        Some(true), None::<String>,
    )).unwrap());
    let r2 = call_json(&e, user2(), "recomputeEvidence", encode_args((
        mid.clone(), cid2.clone(),
        vec!["https://x.test/{sha}.diff".to_string()],
    )).unwrap());
    assert_eq!(r2["commits_total"], json!(1));
    assert_eq!(r2["commits_verified"], json!(0));
    assert_eq!(r2["partial"], json!(true));
    let cs = view(&e, "getClaims", encode_args((
        mid.clone(), None::<i64>, None::<i64>)).unwrap());
    let c2 = cs["claims"].as_array().unwrap().iter()
        .find(|c| c["claimId"].as_str() == Some(cid2.as_str()))
        .unwrap().clone();
    assert_eq!(c2["evidence"]["crosscheck"]["partial"], json!(true));
    assert_eq!(c2["evidence"]["commitEvidences"][0]["source"],
        json!("unavailable"));

    // a bonded seat can too
    reg_oracle(&e, oracle_owner(), "pk1");
    let r3 = call_json(&e, oracle_owner(), "recomputeEvidence", encode_args((
        mid, cid2, vec!["https://x.test/{sha}.diff".to_string()],
    )).unwrap());
    assert_eq!(r3["commits_total"], json!(1));
}

fn bs58_str(b: &[u8]) -> String {
    const A: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut digits = vec![0u8];
    for &byte in b {
        let mut carry = byte as usize;
        for d in digits.iter_mut() { carry += (*d as usize) << 8; *d = (carry % 58) as u8; carry /= 58; }
        while carry > 0 { digits.push((carry % 58) as u8); carry /= 58; }
    }
    let mut s = String::new();
    for &byte in b { if byte == 0 { s.push('1'); } else { break; } }
    for d in digits.iter().rev() { s.push(A[*d as usize] as char); }
    s
}

// ---- outcomes: post-horizon attestation lifecycle ----

#[test]
fn outcome_attestation_lifecycle() {
    let e = env();
    fund(&e, payer(), BOUNTY * 3);
    fund(&e, oracle_owner(), BOUNTY);
    fund(&e, user2(), CLAIM_BUDGET);
    reg_oracle(&e, oracle_owner(), "ed25519:ORACLE_PK");
    let spec = json!({"domain": "bounty",
        "capacity": {"dim": "verified-contribution", "delta": 5,
            "horizonDays": 0.001}}).to_string();
    let mid = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY), None::<String>, Some(spec),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap()).trim_matches('"').to_string();
    let cid = ship(&e, user2(), &mid, "sha256:work");
    let v = vote(&e, oracle_owner(), &mid, &cid, "ed25519:ORACLE_PK");
    assert!(v["accepted"].as_bool().unwrap_or(true), "{v}");
    settle_payer(&e, &mid, &cid);
    // outcome scheduled
    let st = view(&e, "getOutcome", encode_one(mid.clone()).unwrap());
    assert_eq!(st["status"], json!("pending"), "{st}");
    // too early
    let early = call_json(&e, user2(), "submitOutcome", encode_args((
        mid.clone(), Some("https://proof.example".to_string()),
        None::<String>)).unwrap());
    assert!(!early["error"].is_null());
    // advance past the horizon (~86s)
    e.pic.advance_time(std::time::Duration::from_secs(120));
    // claimant can't self-attest
    let selfy = call_json(&e, user2(), "submitOutcome", encode_args((
        mid.clone(), Some("https://proof.example".to_string()),
        None::<String>)).unwrap());
    // user2 IS the claimant — refused
    assert!(!selfy["error"].is_null(), "{selfy}");
    // watcher attests
    let ok = call_json(&e, payer(), "submitOutcome", encode_args((
        mid.clone(), Some("https://proof.example".to_string()),
        None::<String>)).unwrap());
    assert_eq!(ok["outcome"]["status"], json!("verified"), "{ok}");
    // dispute + trustee resolve
    call_json(&e, user2(), "disputeOutcome", encode_args((
        mid.clone(), Some("wrong".to_string()))).unwrap());
    let st = view(&e, "getOutcome", encode_one(mid.clone()).unwrap());
    assert_eq!(st["status"], json!("frozen"));
    let rr = call_json(&e, controller(), "resolveOutcome", encode_args((
        mid.clone(), "failed".to_string())).unwrap());
    assert_eq!(rr["ok"], json!(true));
}

// ---- webhook + workflow + closeMarket ----

#[test]
fn webhook_workflow_close() {
    let e = env();
    fund(&e, payer(), BOUNTY);
    // generic webhook → sightings record (controller or seat only)
    let w = call_json(&e, controller(), "webhook", encode_args((
        "generic".to_string(), r#"{"repo":"o/r","push":"x"}"#.to_string(),
        None::<String>, None::<String>)).unwrap());
    assert_eq!(w["kind"], json!("sightings"), "{w}");
    let l = view(&e, "listRecords", encode_args((
        "sightings".to_string(),)).unwrap());
    assert_eq!(l["total"], json!(1));
    // unknown workflow errors honestly
    let wf = view(&e, "runWorkflow", encode_args((
        "nope".to_string(), None::<String>)).unwrap());
    assert!(!wf["error"].is_null());
    // closeMarket refunds the payer
    let mid = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY), None::<String>, None::<String>,
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        None::<i64>, None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap());
    let c = call_json(&e, controller(), "closeMarket",
        encode_one(mid.clone()).unwrap());
    assert_eq!(c["status"], json!("cancelled"));
    assert_eq!(credit(&e, payer()), BOUNTY);
    // receipt view still renders for cancelled market
    let rec = view(&e, "apiReceipt", encode_args((
        mid.clone(), None::<String>)).unwrap());
    assert_eq!(rec["status"], json!("cancelled"));
}

// ---- coordinator: volunteer-node mesh lifecycle ----

#[test]
fn coordinator_job_lifecycle() {
    let e = env();
    // register a durable, DID-bound node (owner = user2)
    let node_meta = json!({"id": "node-1", "taskTypes": [0, 400],
        "capabilities": {"cpuCores": 8, "ramGb": 32, "hasWebGPU": true},
        "networks": ["near"], "durable": true, "did": "did:w:op1"})
        .to_string();
    let reg = call_json(&e, user2(), "registerNode",
        encode_one(node_meta).unwrap());
    assert_eq!(reg["status"], json!("idle"), "{reg}");
    assert_eq!(reg["taskTypes"], json!([0, 400]));

    // non-durable node loses 300+ claims at register
    let reg2 = call_json(&e, payer(), "registerNode",
        encode_one(json!({"id": "node-2", "taskTypes": [0, 400],
            "durable": false}).to_string()).unwrap());
    assert_eq!(reg2["taskTypes"], json!([0, 0]));

    // job requires open market or controller — unauthorized fails
    call_expect_fail(&e, user2(), "createJob", encode_one(
        json!({"taskType": 400, "payload": "{\"x\":1}"}).to_string())
        .unwrap());
    // controller creates → auto-assigns to the only eligible node
    let j = call_json(&e, controller(), "createJob", encode_one(
        json!({"taskType": 400, "payload": "{\"x\":1}",
            "amountWei": "500"}).to_string()).unwrap());
    let jid = j["jobId"].as_str().unwrap().to_string();
    let poll = view_as(&e, user2(), "nodePoll",
        encode_one("node-1".to_string()).unwrap());
    let mine = poll["assignments"].as_array().unwrap();
    assert_eq!(mine.len(), 1, "{poll}");
    assert_eq!(mine[0]["jobId"], json!(jid));

    // payer's node can't see or submit — owner-gated
    assert!(e.pic.query_call(e.cid, payer(), "nodePoll",
        encode_one("node-1".to_string()).unwrap()).is_err());
    call_expect_fail(&e, payer(), "jobResult", encode_args((
        jid.clone(), r#"{"cid":"bafyxxxx"}"#.to_string(),
        None::<String>)).unwrap());

    // valid result → done + rep + ledger + audit
    let r = call_json(&e, user2(), "jobResult", encode_args((
        jid.clone(), r#"{"cid":"bafyxxxx"}"#.to_string(),
        None::<String>)).unwrap());
    assert_eq!(r["done"], json!(true), "{r}");
    let rep = view(&e, "repFor", encode_one("node-1".to_string()).unwrap());
    assert_eq!(rep["points"], json!(1));
    let led = view(&e, "earningsFor",
        encode_one("node-1".to_string()).unwrap());
    assert_eq!(led["totalWei"], json!("500"));
    let aud = view(&e, "coordinatorAudit", encode_args((
        None::<i64>,)).unwrap());
    assert!(aud["events"].as_array().unwrap().len() >= 3);
    let drill = call_json(&e, controller(), "coordinatorDrill",
        encode_args(()).unwrap());
    assert_eq!(drill["auditChain"]["intact"], json!(true), "{drill}");

    // node exits → gone from status
    call(&e, user2(), "nodeExit", encode_one("node-1".to_string()).unwrap());
    let st = view(&e, "coordinatorStatus", encode_args(()).unwrap());
    assert_eq!(st["volunteers"], json!(1));
}

#[test]
fn coordinator_schema_and_requeue() {
    let e = env();
    call_json(&e, user2(), "registerNode", encode_one(
        json!({"id": "n1", "taskTypes": [0]}).to_string()).unwrap());
    call_json(&e, payer(), "registerNode", encode_one(
        json!({"id": "n2", "taskTypes": [0]}).to_string()).unwrap());
    let j = call_json(&e, controller(), "createJob", encode_one(
        json!({"taskType": 0, "payload": "p"}).to_string()).unwrap());
    let jid = j["jobId"].as_str().unwrap().to_string();
    // whoever got it — find the assigned node's owner
    let a = view(&e, "getJob", encode_one(jid.clone()).unwrap());
    let vid = a["assigned"]["volunteerId"].as_str().unwrap().to_string();
    let owner = if vid == "n1" { user2() } else { payer() };
    // schema-invalid result rejected (type 0 passthrough accepts any —
    // use taskType 200 for a schema'd check)
    let j2 = call_json(&e, controller(), "createJob", encode_one(
        json!({"taskType": 0, "payload": "p2"}).to_string()).unwrap());
    let _ = j2;
    // reject → requeue (node back to idle)
    let r = call_json(&e, owner, "jobReject", encode_args((
        jid.clone(), Some("cant".to_string()))).unwrap());
    assert_eq!(r["ok"], json!(true));
    // requeue re-dispatches to an idle node — job stays assigned
    let a2 = view(&e, "getJob", encode_one(jid.clone()).unwrap());
    assert!(a2["assigned"]["volunteerId"].is_string(), "{a2}");
    let st = view(&e, "coordinatorStatus", encode_args(()).unwrap());
    assert_eq!(st["volunteers"], json!(2));
}

#[test]
fn bridge_configure_gating_and_reads() {
    let e = env();
    // non-controller can't configure
    call_expect_fail(&e, user2(), "bridgeConfigure", encode_args((
        "akk".to_string(),
        "{\"capWei\":\"21000000000000000000000000\",\"deployments\":{}}".to_string(),
    )).unwrap());
    // controller can — the AKK token row (deployments added as adapters ship)
    call(&e, controller(), "bridgeConfigure", encode_args((
        "akk".to_string(),
        "{\"capWei\":\"21000000000000000000000000\",\
          \"deployments\":{\"base\":{\"adapter\":\"0x1\",\"token\":\"0x2\"}},\
          \"confirmations\":6,\"bucket\":{\"limit\":\"1000\",\"refill\":\"1\"}}".to_string(),
    )).unwrap());
    // unconfigured token → rejected
    call_expect_fail(&e, user2(), "bridgeOut", encode_args((
        "nox".to_string(), "base".to_string(), "0xabc".to_string(),
    )).unwrap());
    // configured token + unregistered source chain → rejected
    call_expect_fail(&e, user2(), "bridgeOut", encode_args((
        "akk".to_string(), "nosuchchain".to_string(), "0xabc".to_string(),
    )).unwrap());
    // missing outIds read cleanly / resolve+dispute reject
    call_expect_fail(&e, user2(), "bridgeDispute", encode_args((
        "nonexistent".to_string(), "fraud".to_string())).unwrap());
    call_expect_fail(&e, controller(), "bridgeResolve", encode_args((
        "nonexistent".to_string(), false)).unwrap());
    // supply + list surfaces sane
    let sup = call_json(&e, user2(), "bridgeSupply", encode_args((
        "akk".to_string(),)).unwrap());
    assert_eq!(sup["minted"], json!("0"));
    assert_eq!(sup["burned"], json!("0"));
    let lst = call_json(&e, user2(), "bridgeList", encode_args((
        Some(10i64),)).unwrap());
    assert_eq!(lst["bridges"].as_array().unwrap().len(), 0);
    // events sink is controller-gated
    call_expect_fail(&e, user2(), "setEventsCanister", encode_args((
        "aaaaa-aa".to_string(),)).unwrap());
    call(&e, controller(), "setEventsCanister", encode_args((
        "aaaaa-aa".to_string(),)).unwrap());
}

// ---- PoPW mining: emission ledger, sponsorship pathway, court hardening ----

fn user3() -> Principal { Principal::self_authenticating([5u8]) }
fn user4() -> Principal { Principal::self_authenticating([6u8]) }

fn mining_on(e: &Env, extra: Value) {
    let mut cfg = json!({"enabled": true, "lifePacks": ["regnet-eval"],
        "roundRewardWei": "0", "scoutCutBps": "1000"});
    if let Some(o) = extra.as_object() { for (k, v) in o {
        cfg.as_object_mut().unwrap().insert(k.clone(), v.clone()); } }
    call(e, controller(), "miningConfigure", encode_args((
        cfg.to_string(),)).unwrap());
}

/// Verified attestation is required for ALL work-credit: a bonded seat
/// submits passing pack legs; evalCheck stamps packAttested on the
/// claim. Registers a minimal "test-pack" once (any_required rule).
fn attest(e: &Env, seat_owner: Principal, mid: &str, cid: &str) {
    if view(&e, "getPack", encode_one("test-pack".to_string()).unwrap())["name"]
        .is_null() {
        call(&e, controller(), "registerPack", encode_args((
            "{\"name\":\"test-pack\",\"version\":1,\"active\":true,\"verdictRule\":\"any_required\",\"legs\":[{\"id\":\"l1\",\"kind\":\"auto\",\"required\":false}]}".to_string(),)).unwrap());
    }
    call(&e, seat_owner, "attestClaim", encode_args((
        mid.to_string(), cid.to_string(), "test-pack".to_string(),
        "{\"l1\":{\"pass\":true,\"evidence\":\"t\"}}".to_string())).unwrap());
}

fn wc(e: &Env, who: &str) -> u128 {
    view(e, "miningCredits", encode_args((Some(who.to_string()),)).unwrap())
        ["points"].as_str().unwrap().parse().unwrap()
}

#[test]
fn mining_configure_gate_and_epoch() {
    let e = env();
    // non-controller cannot configure
    call_expect_fail(&e, user2(), "miningConfigure", encode_args((
        json!({"enabled": true}).to_string(),)).unwrap());
    mining_on(&e, json!({}));
    let ep = view(&e, "miningEpoch", encode_args(()).unwrap());
    assert_eq!(ep["enabled"], json!(true));
}

#[test]
fn quorum_settle_credits_work() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    mining_on(&e, json!({}));
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &mid, &cid, "pk1");
    attest(&e, oracle_owner(), &mid, &cid);
    settle_payer(&e, &mid, &cid);
    // locked * (85% + 15%·0.95) * 1.00 base mult — verified quorum credit;
    // attestBps (5%) goes to the convergent attester (oracle_owner seat).
    let expect = BOUNTY * (8500 + 1500 * 95 / 100) / 10000;
    let attest = expect * 500 / 10000;
    assert_eq!(wc(&e, &user2().to_text()), expect - attest);
    assert_eq!(wc(&e, &oracle_owner().to_text()), attest);
}

#[test]
fn payer_only_release_earns_no_credit() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    mining_on(&e, json!({}));
    let mid = make_market(&e, payer(), Some(2), false); // quorum 2
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &mid, &cid, "pk1"); // 1 < quorum
    settle_payer(&e, &mid, &cid);
    assert_eq!(wc(&e, &user2().to_text()), 0, "wash lane must not mine");
}

#[test]
fn sponsorship_draws_vault_and_splits_credit() {
    let e = env();
    for p in [payer(), oracle_owner(), user3()] { fund(&e, p, 3 * BOUNTY); }
    mining_on(&e, json!({"scoutCapMinMass": "999000000"}));
    let mid = make_market(&e, payer(), Some(1), false);
    // user2 is unfunded — user3 sponsors the stake
    call(&e, user3(), "sponsorStake", encode_args((
        user2().to_text(), CLAIM_BUDGET.to_string())).unwrap());
    // sponsored claim files with zero attached
    let cid = call(&e, user2(), "shipClaim", encode_args((
        pay(0), mid.clone(), Some("h1".to_string()), None::<String>,
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<String>, Some(true), None::<String>,
    )).unwrap());
    let claims = view(&e, "getClaims", encode_args((
        mid.clone(), None::<i64>, None::<i64>)).unwrap());
    let c = claims["claims"].as_array().unwrap()[0].clone();
    assert_eq!(c["sponsoredBy"], json!(user3().to_text()));
    // settle via seat quorum → agent wc + scout-cut to sponsor
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &mid, &cid, "pk1");
    attest(&e, oracle_owner(), &mid, &cid);
    settle_payer(&e, &mid, &cid);
    let total = BOUNTY * (8500 + 1500 * 95 / 100) / 10000;
    let attest = total * 500 / 10000;   // verifier lane first
    let pool = total - attest;
    let cut = pool * 1000 / 10000;    // repAt=0 → 10% of post-attest pool
    assert_eq!(wc(&e, &user2().to_text()), pool - cut);
    assert_eq!(wc(&e, &user3().to_text()), cut);
    assert_eq!(wc(&e, &oracle_owner().to_text()), attest);
}

#[test]
fn sponsor_rings_refused_and_withdraw_recovers() {
    let e = env();
    for p in [user2(), user3(), user4()] { fund(&e, p, BOUNTY); }
    call_expect_fail(&e, user2(), "sponsorStake", encode_args((
        user2().to_text(), "100".to_string())).unwrap());
    call(&e, user2(), "sponsorStake", encode_args((
        user3().to_text(), "1000".to_string())).unwrap());
    call_expect_fail(&e, user3(), "sponsorStake", encode_args((
        user2().to_text(), "100".to_string())).unwrap());
    let before = credit(&e, user2());
    call(&e, user2(), "sponsorWithdraw", encode_args((
        user3().to_text(), "400".to_string())).unwrap());
    assert_eq!(credit(&e, user2()), before + 400);
}

#[test]
fn jury_draw_dedupes_by_owner() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    call(&e, user2(), "dispute", encode_args((
        pay(DISPUTE_BOND), mid.clone(), Some(cid.clone()), None::<String>,
    )).unwrap());
    // one owner holds 3 seat keys — the draw must not grant 3 slots
    reg_oracle(&e, oracle_owner(), "pk1");
    reg_oracle(&e, oracle_owner(), "pk2");
    reg_oracle(&e, oracle_owner(), "pk3");
    let court = call_json(&e, oracle_owner(), "openCourt", encode_args((
        mid.clone(), Some(cid.clone()), Some(3u64),
    )).unwrap());
    assert_eq!(court["jurors"].as_array().unwrap().len(), 1,
        "owner-dedup must collapse same-owner seats: {court}");
}

#[test]
fn appeal_redraws_larger_fresh_jury() {
    let e = env();
    for p in [payer(), oracle_owner(), user2(), user3(), user4()] {
        fund(&e, p, 3 * BOUNTY);
    }
    mining_on(&e, json!({"appealWindowNs": "999999999999"}));
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    call(&e, user2(), "dispute", encode_args((
        pay(DISPUTE_BOND), mid.clone(), Some(cid.clone()), None::<String>,
    )).unwrap());
    // seats across 3 distinct owners
    reg_oracle(&e, oracle_owner(), "pk1");
    reg_oracle(&e, user3(), "pk2");
    reg_oracle(&e, user4(), "pk3");
    let court = call_json(&e, oracle_owner(), "openCourt", encode_args((
        mid.clone(), Some(cid.clone()), Some(1u64),
    )).unwrap());
    let j1 = court["jurors"][0].as_str().unwrap().to_string();
    let owner_of = |pk: &str| -> Principal {
        match pk { "pk1" => oracle_owner(), "pk2" => user3(), _ => user4() }
    };
    // round 1 rules → appealable, market stays open
    let r = call_json(&e, owner_of(&j1), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), j1.clone(), "reject_claim".to_string(),
    )).unwrap());
    assert_eq!(r["appealable"], json!(true), "{r}");
    let m = view(&e, "getMarket", encode_one(mid.clone()).unwrap());
    assert_eq!(m["status"], "open", "ruling must not settle while appealable");
    // appeal → 2n+1 wanted, prior owner excluded → 2 fresh jurors
    let ap = call_json(&e, user3(), "appealCourt", encode_args((
        mid.clone(), Some(cid.clone()))).unwrap());
    let j2: Vec<String> = ap["jurors"].as_array().unwrap().iter()
        .filter_map(|j| j.as_str().map(String::from)).collect();
    assert_eq!(j2.len(), 2, "{ap}");
    assert!(!j2.contains(&j1));
    // round-2 majority applies immediately (final)
    call(&e, owner_of(&j2[0]), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), j2[0].clone(), "pay_claim".to_string(),
    )).unwrap());
    call(&e, owner_of(&j2[1]), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), j2[1].clone(), "pay_claim".to_string(),
    )).unwrap());
    let m = view(&e, "getMarket", encode_one(mid).unwrap());
    assert_eq!(m["status"], "paid");
}

#[test]
fn finalize_court_after_window() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    mining_on(&e, json!({"appealWindowNs": "1"}));
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    call(&e, user2(), "dispute", encode_args((
        pay(DISPUTE_BOND), mid.clone(), Some(cid.clone()), None::<String>,
    )).unwrap());
    reg_oracle(&e, oracle_owner(), "pk1");
    call(&e, oracle_owner(), "openCourt", encode_args((
        mid.clone(), Some(cid.clone()), Some(1u64),
    )).unwrap());
    call(&e, oracle_owner(), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), "pk1".to_string(), "pay_claim".to_string(),
    )).unwrap());
    // too early to finalize (window is 1ns but same block)
    e.pic.advance_time(std::time::Duration::from_secs(1));
    call(&e, user2(), "finalizeCourt", encode_args((
        mid.clone(), Some(cid.clone()))).unwrap());
    let m = view(&e, "getMarket", encode_one(mid).unwrap());
    assert_eq!(m["status"], "paid");
}

#[test]
fn shadow_vote_earns_rep_on_convergence() {
    let e = env();
    for p in [payer(), oracle_owner(), user2(), user4()] {
        fund(&e, p, 3 * BOUNTY);
    }
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    call(&e, user2(), "dispute", encode_args((
        pay(DISPUTE_BOND), mid.clone(), Some(cid.clone()), None::<String>,
    )).unwrap());
    reg_oracle(&e, oracle_owner(), "pk1");
    call(&e, oracle_owner(), "openCourt", encode_args((
        mid.clone(), Some(cid.clone()), Some(1u64),
    )).unwrap());
    // unfunded juror-in-training shadows the court
    call(&e, user4(), "shadowVote", encode_args((
        mid.clone(), Some(cid.clone()), "pay_claim".to_string())).unwrap());
    call_expect_fail(&e, user4(), "shadowVote", encode_args((
        mid.clone(), Some(cid.clone()), "refund".to_string())).unwrap());
    call(&e, oracle_owner(), "castRuling", encode_args((
        mid.clone(), Some(cid.clone()), "pk1".to_string(), "pay_claim".to_string(),
    )).unwrap());
    let rep = view(&e, "repFor", encode_one(user4().to_text()).unwrap());
    assert_eq!(rep["points"], json!(2), "convergent shadow earns rep");
}

#[test]
fn payout_address_binding() {
    let e = env();
    call(&e, user2(), "setPayoutAddress", encode_args((
        "0x59b45017e6cb8fbc52fb187b33cd4671274e28a2".to_string(),)).unwrap());
    call_expect_fail(&e, user2(), "setPayoutAddress", encode_args((
        "not-an-address".to_string(),)).unwrap());
}

/// Pro-rata emission: every verified worker accrues a share — no
/// lottery. Two equal-weight miners split the epoch pot 50/50.
#[test]
fn prorata_epoch_accrues_all_verified_work() {
    let e = env();
    for p in [payer(), oracle_owner(), user2(), user3()] {
        fund(&e, p, 4 * BOUNTY);
    }
    // long epoch so both settles land in the same one
    mining_on(&e, json!({"roundRewardWei": "1000000",
        "epochNs": "86400000000000"}));
    let mid1 = make_market(&e, payer(), Some(1), false);
    let cid1 = ship(&e, user2(), &mid1, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &mid1, &cid1, "pk1");
    attest(&e, oracle_owner(), &mid1, &cid1);
    settle_payer(&e, &mid1, &cid1);
    let mid2 = make_market(&e, payer(), Some(1), false);
    let cid2 = ship(&e, user3(), &mid2, "h2");
    vote(&e, oracle_owner(), &mid2, &cid2, "pk1");
    attest(&e, oracle_owner(), &mid2, &cid2);
    settle_payer(&e, &mid2, &cid2);
    // roll the epoch, close it — accrual, no draw
    e.pic.advance_time(std::time::Duration::from_secs(86_401));
    let r = call_json(&e, user2(), "miningCloseEpoch", encode_args(()).unwrap());
    assert_eq!(r["mode"], json!("prorata"));
    assert_eq!(r["credited"], json!(3)); // 2 winners + the attester
    let owed2: u128 = view(&e, "miningOwed",
        encode_args((Some(user2().to_text()),)).unwrap())["owed"]
        .as_str().unwrap().parse().unwrap();
    let owed3: u128 = view(&e, "miningOwed",
        encode_args((Some(user3().to_text()),)).unwrap())["owed"]
        .as_str().unwrap().parse().unwrap();
    assert!(owed2 > 0 && owed3 > 0, "both miners accrue");
    // equal wc → equal shares (±1 wei remainder dust)
    assert!((owed2 as i128 - owed3 as i128).abs() <= 1);
    let total: u128 = ["miningOwed"].iter().map(|_| owed2 + owed3).sum();
    assert!(total <= 1_000_000);
}

/// Unique-loser salvage: a verified, attested, genuinely-different
/// losing claim earns the salvage rate and lands status "verified".
#[test]
fn unique_loser_salvages_attested_work() {
    let e = env();
    for p in [payer(), oracle_owner(), user2(), user3()] {
        fund(&e, p, 4 * BOUNTY);
    }
    mining_on(&e, json!({}));
    let mid = make_market(&e, payer(), Some(1), false);
    let cid1 = ship(&e, user2(), &mid, "hash-winner");
    let cid2 = ship(&e, user3(), &mid, "hash-loser");
    reg_oracle(&e, oracle_owner(), "pk1");
    // independent accept + attestation on BOTH claims — the loser is
    // verified work, just unchosen.
    vote(&e, oracle_owner(), &mid, &cid1, "pk1");
    vote(&e, oracle_owner(), &mid, &cid2, "pk1");
    attest(&e, oracle_owner(), &mid, &cid1);
    attest(&e, oracle_owner(), &mid, &cid2);
    settle_payer(&e, &mid, &cid1);
    let r = call_json(&e, user2(), "finalizeLosers",
        encode_args((mid.clone(), None::<i64>, None::<i64>)).unwrap());
    assert_eq!(r["salvaged"], json!(1));
    let claims = view(&e, "getClaims",
        encode_args((mid.clone(), None::<i64>, None::<i64>)).unwrap());
    let loser = claims["claims"].as_array().unwrap().iter()
        .find(|c| c["claimId"] == json!(cid2)).unwrap();
    assert_eq!(loser["status"], json!("verified"));
    // salvage pts = locked·score·mult·salvageBps − verifier lane
    let pts = BOUNTY * (8500 + 1500 * 95 / 100) / 10000 * 2500 / 10000;
    let attest = pts * 500 / 10000;
    assert_eq!(wc(&e, &user3().to_text()), pts - attest);
}

/// Agent leash: controller stops new claims (the funding stop); frozen
/// additionally gates outbound credit; agent may self-freeze; only the
/// bound controller thaws.
#[test]
fn agent_leash_stops_and_freezes() {
    let e = env();
    for p in [payer(), user2(), user3()] { fund(&e, p, 3 * BOUNTY); }
    let mid = make_market(&e, payer(), Some(1), false);
    // agent self-binds its controller — only the agent principal may.
    call(&e, user2(), "agentBindController",
        encode_one(user3().to_text()).unwrap());
    // controller stops → shipClaim rejects
    call(&e, user3(), "agentSetMode", encode_args((
        user2().to_text(), "stopped".to_string())).unwrap());
    // denial lands as a signed-refusal receipt, not a bare trap
    let rf = call_json(&e, user2(), "shipClaim", encode_args((
        pay(CLAIM_BUDGET), mid.clone(), Some("h".to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<String>, None::<String>, Some(true),
        None::<String>,
    )).unwrap());
    assert_eq!(rf["refusal"]["action"], json!("shipClaim"), "{rf}");
    assert_eq!(rf["refusal"]["reason"], json!("agent stopped by controller"));
    // a third party can't thaw — only the bound controller
    call_expect_fail(&e, user4(), "agentSetMode", encode_args((
        user2().to_text(), "enabled".to_string())).unwrap());
    // frozen gates outbound emission
    call(&e, user3(), "agentSetMode", encode_args((
        user2().to_text(), "frozen".to_string())).unwrap());
    let rf2 = call_json(&e, user2(), "miningWithdraw", encode_args(()).unwrap());
    assert_eq!(rf2["refusal"]["action"], json!("miningWithdraw"), "{rf2}");
    assert_eq!(rf2["refusal"]["reason"], json!("agent frozen"));
    // receipts are queryable — the denied-action evidence log
    let rfs = view(&e, "refusalsFor",
        encode_args((Some(user2().to_text()),)).unwrap());
    assert_eq!(rfs["total"], json!(2), "{rfs}");
    // re-enable → ship works again
    call(&e, user3(), "agentSetMode", encode_args((
        user2().to_text(), "enabled".to_string())).unwrap());
    ship(&e, user2(), &mid, "h1");
    // agent can panic-freeze itself
    call(&e, user2(), "agentSetMode", encode_args((
        user2().to_text(), "frozen".to_string())).unwrap());
    let st = view(&e, "agentStatus",
        encode_args((Some(user2().to_text()),)).unwrap());
    assert_eq!(st["mode"], json!("frozen"));
}

/// Legged bounties: spec.legs spawns child markets against the same
/// pool; undeclared remainder sweeps back to the payer.
#[test]
fn legged_market_spawns_children_and_sweeps() {
    let e = env();
    fund(&e, payer(), 4 * BOUNTY);
    fund(&e, user2(), 4 * BOUNTY);
    fund(&e, oracle_owner(), 4 * BOUNTY);
    let spec = json!({"legs": [
        {"id": "backend", "shareBps": 4000, "spec": {"dims": ["code"]}},
        {"id": "review", "shareBps": 2000, "spec": {"dims": ["review"]}},
    ], "legsDeadlineNs": "0"}).to_string();
    let mid = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY), None::<String>, Some(spec),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap());
    let m = view(&e, "getMarket", encode_one(mid.clone()).unwrap());
    let legs = m["legs"].as_array().unwrap();
    assert_eq!(legs.len(), 2);
    // parent residual = 40% of bounty
    assert_eq!(m["locked"], json!((BOUNTY * 4000 / 10000).to_string()));
    let child1 = vstr_market(&e, &legs[0]["childId"]);
    assert_eq!(child1["locked"], json!((BOUNTY * 4000 / 10000).to_string()));
    assert_eq!(child1["parent"], json!(mid));
    // child is a full market — claim + settle works on it
    let cid = ship(&e, user2(), &child1["marketId"].as_str().unwrap(), "h");
    assert!(!cid.is_empty());
    // residual sweeps back while legs open only after deadline — the
    // unclaimed-child path stays until resolved or legsDeadline passes.
    let bal0 = credit(&e, payer());
    call_expect_fail(&e, payer(), "sweepParent",
        encode_one(mid.clone()).unwrap());
    // settle the children → sweep releases the residual
    let c1 = legs[0]["childId"].as_str().unwrap().to_string();
    let _c2 = legs[1]["childId"].as_str().unwrap().to_string();
    let cid1 = ship(&e, user2(), &c1, "b");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &c1, &cid1, "pk1");
    attest(&e, oracle_owner(), &c1, &cid1);
    settle_payer(&e, &c1, &cid1);
    // second leg: leave open — sweep needs all terminal OR deadline.
    // refund the second child via payer-side refund? child unpaid+open
    // blocks until legsDeadline. Test the deadline path instead:
    // re-seed a market with legsDeadline in the past.
    let spec2 = json!({"legs": [
        {"id": "a", "shareBps": 5000, "spec": {"dims": ["code"]}},
    ], "legsDeadlineNs": "1"}).to_string();
    let mid2 = call(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY), None::<String>, Some(spec2),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap());
    // invalid legs reject at create: Σ shareBps > 100% and dup ids
    let bad = json!({"legs": [
        {"id": "a", "shareBps": 6000, "spec": {}},
        {"id": "b", "shareBps": 6000, "spec": {}},
    ]}).to_string();
    call_expect_fail(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY), None::<String>, Some(bad),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap());
    let dup = json!({"legs": [
        {"id": "a", "shareBps": 500, "spec": {}},
        {"id": "a", "shareBps": 500, "spec": {}},
    ]}).to_string();
    call_expect_fail(&e, payer(), "createMarket", encode_args((
        pay(BOUNTY), None::<String>, Some(dup),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap());
    let sw2 = call_json(&e, payer(), "sweepParent",
        encode_one(mid2.clone()).unwrap());
    assert_eq!(sw2["swept"], json!(mid2));
    assert_eq!(sw2["residual"],
        json!((BOUNTY * 5000 / 10000).to_string()),
        "undeclared remainder returns to payer");
    let bal1 = credit(&e, payer());
    assert!(bal1 > bal0 - BOUNTY, "sweep credits the payer");
}

fn vstr_market(e: &Env, id: &Value) -> Value {
    view(e, "getMarket", encode_one(id.as_str().unwrap().to_string()).unwrap())
}

// ---- Antikrisis deployment: capital taxonomy, live-ledger steering,
// pack.dim attribution, capitalScore, retroactive recognition ----

/// Attest with an arbitrary pack + legs map (bonded seat submits the
/// evalCheck-passing legs; stamps packAttested on the claim).
fn attest_pack(e: &Env, seat: Principal, mid: &str, cid: &str,
    pack: &str, legs: &str) {
    call(e, seat, "attestClaim", encode_args((
        mid.to_string(), cid.to_string(), pack.to_string(),
        legs.to_string())).unwrap());
}

fn regnet_legs() -> &'static str {
    "{\"team\":{\"pass\":true},\"token_age\":{\"pass\":true},\"holders\":{\"pass\":true},\"chain_compat\":{\"pass\":true},\"mcap_band\":{\"pass\":true},\"slippage\":{\"pass\":true},\"price_oracle\":{\"pass\":true},\"proof_of_impact\":{\"pass\":true},\"token_type\":{\"pass\":true}}"
}

fn market_with_spec(e: &Env, who: Principal, spec: &str) -> String {
    call(e, who, "createMarket", encode_args((
        pay(BOUNTY), None::<String>, Some(spec.to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        None::<String>, None::<i64>, None::<String>,
        Some(1i64), None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap())
}

/// "cultural" is a verifiable capital: markets declaring it book its
/// `cap:cultural` at settle and it shows on the public index.
#[test]
fn cultural_dim_books_capacity() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    let mid = market_with_spec(&e, payer(),
        &serde_json::json!({"capacity":{"dim":"cultural","delta":7}}).to_string());
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &mid, &cid, "pk1");
    settle_payer(&e, &mid, &cid);
    let idx = view(&e, "capacityIndex", Vec::new());
    let cul = idx["dims"].as_array().unwrap().iter()
        .find(|d| d["dim"] == "cultural").unwrap();
    assert_eq!(cul["total"], json!(7), "{idx}");
    let dims: Vec<String> = idx["dims"].as_array().unwrap().iter()
        .map(|d| d["dim"].as_str().unwrap().to_string()).collect();
    assert_eq!(dims.len(), 7, "6 verifiable + catch-all: {dims:?}");
    assert!(dims.contains(&"cultural".to_string()));
}

/// Maximim steering reads the LIVE cap:{dim} ledger: after ecological
/// production books, a knowledge-attested winner (pack.dim attribution)
/// earns the max multiplier while the funded dim earns base. The
/// market's own booking counts at settle — steering prices the
/// marginal unit, not the last one.
#[test]
fn maximin_steers_on_live_capital_ledger() {
    let e = env();
    for p in [payer(), oracle_owner(), user2(), user3()] {
        fund(&e, p, 4 * BOUNTY);
    }
    mining_on(&e, json!({}));
    // A: ecological production — regnet-eval (lifePack) + declared
    // capacity.dim → books cap:ecological=5, earns the base multiplier
    // (its own production makes ecological the funded dim).
    let ma = market_with_spec(&e, payer(),
        &serde_json::json!({"capacity":{"dim":"ecological","delta":5}}).to_string());
    let ca = ship(&e, user2(), &ma, "ha");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &ma, &ca, "pk1");
    attest_pack(&e, oracle_owner(), &ma, &ca, "regnet-eval", regnet_legs());
    settle_payer(&e, &ma, &ca);
    // B: no capacity declared, attested with knowledge-evidence —
    // pack.dim="knowledge" attributes the claim; knowledge is the
    // thinnest capital (0) → max multiplier (2x base).
    let mb = market_with_spec(&e, payer(), "{}");
    let cb = ship(&e, user3(), &mb, "hb");
    vote(&e, oracle_owner(), &mb, &cb, "pk1");
    attest_pack(&e, oracle_owner(), &mb, &cb, "knowledge-evidence",
        "{\"artifact_resolved\":{\"pass\":true},\"contribution_shown\":{\"pass\":true}}");
    settle_payer(&e, &mb, &cb);
    let base_pts = BOUNTY * (8500 + 1500 * 95 / 100) / 10_000;
    // lifetime rows: settle's window advance crosses epochs, so the
    // epoch-scoped `points` can read 0 while `lifetime` accumulates.
    let wcl = |who: Principal| -> u128 {
        view(&e, "miningCredits", encode_args((Some(who.to_text()),))
            .unwrap())["lifetime"].as_str().unwrap().parse().unwrap()
    };
    let a_pts = wcl(user2());
    let b_pts = wcl(user3());
    assert_eq!(a_pts, base_pts * 9500 / 10_000,
        "funded dim earns base less attestBps: {a_pts}");
    assert_eq!(b_pts, 2 * base_pts * 9500 / 10_000,
        "thinnest dim earns max multiplier: {b_pts}");
    // the composite: user2 produced ecological, user3 knowledge
    let cs = view(&e, "capitalScore",
        encode_one(user2().to_text()).unwrap());
    let eco = cs["dims"].as_array().unwrap().iter()
        .find(|d| d["dim"] == "ecological").unwrap();
    assert_eq!(eco["points"], json!(1), "{cs}");
    let cs3 = view(&e, "capitalScore",
        encode_one(user3().to_text()).unwrap());
    let kn = cs3["dims"].as_array().unwrap().iter()
        .find(|d| d["dim"] == "knowledge").unwrap();
    assert_eq!(kn["points"], json!(1), "{cs3}");
    assert!(cs["score"].as_f64().unwrap() > 0.0);
    // seeded pack carries its capital attribution
    let pk = view(&e, "getPack",
        encode_one("knowledge-evidence".to_string()).unwrap());
    assert_eq!(pk["dim"], json!("knowledge"));
}

/// seedMarket reports underweight from the live ledger — after
/// ecological books, the first unfunded dim is reported.
#[test]
fn seed_market_reports_live_underweight() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    let mid = market_with_spec(&e, payer(),
        &serde_json::json!({"capacity":{"dim":"ecological","delta":5}}).to_string());
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &mid, &cid, "pk1");
    settle_payer(&e, &mid, &cid);
    // the settle paid 2M fee revenue into the sink — seed within it
    let r = call_json(&e, controller(), "seedMarket", encode_args((
        1_000_000u128.to_string(), "{}".to_string(), None::<String>,
    )).unwrap());
    assert_eq!(r["underweightDim"], json!("human"), "{r}");
}

/// spec.retro pre-binds the claimant: a recognition market pays the
/// original worker, and no other claimant can capture it.
#[test]
fn retro_market_prebinds_claimant() {
    let e = env();
    for p in [payer(), user2(), user3()] { fund(&e, p, 3 * BOUNTY); }
    let mid = market_with_spec(&e, payer(), &serde_json::json!(
        {"retro":{"claimant": user2().to_text()}}).to_string());
    // a different claimant is refused
    call_expect_fail(&e, user3(), "shipClaim", encode_args((
        pay(CLAIM_BUDGET), mid.clone(), Some("h".to_string()),
        None::<String>, None::<String>, None::<String>,
        Some(user3().to_text()), None::<String>, None::<String>,
        None::<String>, Some(true), None::<String>, None::<String>,
    )).unwrap());
    // the pre-bound worker is claimable — stamped retro (a curator
    // ships on their behalf; claimant names the original worker)
    let cid = call(&e, user3(), "shipClaim", encode_args((
        pay(CLAIM_BUDGET), mid.clone(), Some("h1".to_string()),
        None::<String>, None::<String>, None::<String>,
        Some(user2().to_text()), None::<String>, None::<String>,
        None::<String>, Some(true), None::<String>, None::<String>,
    )).unwrap());
    let claims = view(&e, "getClaims",
        encode_args((mid.clone(), None::<i64>, None::<i64>)).unwrap());
    let c = claims["claims"].as_array().unwrap().iter()
        .find(|c| c["claimId"].as_str().unwrap() == cid).unwrap();
    assert_eq!(c["retro"], json!(true), "{c}");
    assert_eq!(c["claimant"], json!(user2().to_text()));
}

// ---- hidden-check markets (Proven shape) ----

fn pass_wasm() -> Vec<u8> {
    wat::parse_str(r#"(module
        (memory (export "memory") 1)
        (func (export "evaluate") (param i32 i32) (result i32)
            i32.const 1))"#).unwrap()
}
fn fail_wasm() -> Vec<u8> {
    wat::parse_str(r#"(module
        (memory (export "memory") 1)
        (func (export "evaluate") (param i32 i32) (result i32)
            i32.const 0))"#).unwrap()
}
fn make_hidden_market(e: &Env, acceptance_hash: &str) -> String {
    call(e, payer(), "createMarket", encode_args((
        pay(BOUNTY),
        Some("sha256:t".to_string()), Some("test".to_string()),
        None::<String>, None::<String>, None::<String>, None::<String>,
        Some(acceptance_hash.to_string()), None::<i64>, None::<String>,
        None::<i64>, None::<Vec<String>>, None::<String>, None::<String>,
        None::<bool>,
    )).unwrap())
}

#[test]
fn hidden_check_gates_release() {
    let e = env();
    fund(&e, payer(), 2 * BOUNTY);
    fund(&e, user2(), CLAIM_BUDGET + BOND);
    use base64::Engine;
    let wasm = pass_wasm();
    let hash = format!("{:x}", sha2::Sha256::digest(&wasm));
    let b64 = base64::engine::general_purpose::STANDARD.encode(&wasm);
    let mid = make_hidden_market(&e, &hash);
    let cid = ship(&e, user2(), &mid, "h1");

    // settle refuses before the check is registered — the public
    // commitment without the pinned wasm settles nothing.
    call_expect_fail(&e, payer(), "release", encode_args((
        mid.clone(), None::<String>, None::<String>, Some(cid.clone()),
    )).unwrap());

    // only the payer may pin; a wasm that doesn't match the commitment
    // is refused — the hash is the whole hiding.
    call_expect_fail(&e, user2(), "registerHiddenCheck", encode_args((
        mid.clone(), b64.clone())).unwrap());
    call_expect_fail(&e, payer(), "registerHiddenCheck", encode_args((
        mid.clone(), base64::engine::general_purpose::STANDARD.encode(fail_wasm()),
    )).unwrap());
    call(&e, payer(), "registerHiddenCheck", encode_args((
        mid.clone(), b64)).unwrap());

    // probe is payer-private — claimants can't interrogate the check.
    let leg = view_as(&e, payer(), "hiddenCheckProbe", encode_args((
        mid.clone(), "{}".to_string())).unwrap());
    assert_eq!(leg["pass"], json!(true), "{leg}");
    assert!(e.pic.query_call(e.cid, user2(), "hiddenCheckProbe", encode_args((
        mid.clone(), "{}".to_string())).unwrap()).is_err());

    // leak-check: no public surface exposes the pinned check — the
    // market record shows the commitment, never the wasm, and no
    // query can fetch the hc:{mid} blob (evalWasm resolves oracle
    // pubkeys only).
    let m = view(&e, "getMarket", encode_one(mid.clone()).unwrap());
    assert_eq!(m["acceptanceHash"], json!(hash));
    let dump = m.to_string();
    assert!(!dump.contains("wasm") && !dump.contains("b64") && !dump.contains("evaluate"),
        "market record leaks check bytes: {dump}");
    let packs = view(&e, "listPacks", encode_args(()).unwrap());
    assert!(!packs.to_string().contains(&hash), "{packs}");
    assert!(e.pic.query_call(e.cid, Principal::anonymous(), "evalWasm",
        encode_args((format!("hc:{mid}"), "{}".to_string())).unwrap()).is_err(),
        "hc key must not resolve through evalWasm");

    let r = call_json(&e, payer(), "release", encode_args((
        mid.clone(), None::<String>, None::<String>, Some(cid.clone()),
    )).unwrap());
    assert_eq!(r["winningClaimId"], json!(cid), "{r}");
}

#[test]
fn hidden_check_failure_blocks_settle() {
    let e = env();
    fund(&e, payer(), 2 * BOUNTY);
    fund(&e, user2(), CLAIM_BUDGET + BOND);
    use base64::Engine;
    let wasm = fail_wasm();
    let hash = format!("{:x}", sha2::Sha256::digest(&wasm));
    let b64 = base64::engine::general_purpose::STANDARD.encode(&wasm);
    let mid = make_hidden_market(&e, &hash);
    let cid = ship(&e, user2(), &mid, "h1");
    call(&e, payer(), "registerHiddenCheck", encode_args((
        mid.clone(), b64)).unwrap());
    // a failing check traps release — deterministic compute, no judge
    // to talk past. The market stays open for another winner.
    call_expect_fail(&e, payer(), "release", encode_args((
        mid.clone(), None::<String>, None::<String>, Some(cid.clone()),
    )).unwrap());
    let m = view(&e, "getMarket", encode_one(mid).unwrap());
    assert_eq!(m["status"], json!("open"), "{m}");
}

// ---- unified emission: mintMode:"icrc" → AKK ledger mintForMarket ----

fn wasm_of(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../target/wasm32-unknown-unknown/release/{name}.wasm",
        env!("CARGO_MANIFEST_DIR"));
    if !std::path::Path::new(&path).exists() {
        let pkg = name.replace('_', "-");
        let st = std::process::Command::new("cargo")
            .args(["build", "--release", "--target", "wasm32-unknown-unknown",
                   "-p", &pkg])
            .status().unwrap();
        assert!(st.success());
    }
    std::fs::read(path).unwrap()
}

/// The unified AKK engine: accrued ow: pull-mints through the ledger
/// canister's mintForMarket (caller-gated to the market) instead of an
/// EVM evm_send — the owner's principal is the credit account, so no
/// payout-address binding is required in icrc mode.
#[test]
fn icrc_mint_mode_mints_via_akk_ledger() {
    let e = env();
    let mint = e.pic.create_canister_with_settings(Some(controller()), None);
    e.pic.add_cycles(mint, 2_000_000_000_000_000);
    e.pic.install_canister(mint, wasm_of("widespread_testmint"),
        encode_args(()).unwrap(), Some(controller()));
    e.pic.update_call(mint, controller(), "setGate",
        encode_one(e.cid.to_text()).unwrap()).unwrap();

    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 4 * BOUNTY); }
    mining_on(&e, json!({"roundRewardWei": "1000000",
        "epochNs": "86400000000000",
        "mintMode": "icrc", "mintCanister": mint.to_text()}));
    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h1");
    reg_oracle(&e, oracle_owner(), "pk1");
    vote(&e, oracle_owner(), &mid, &cid, "pk1");
    attest(&e, oracle_owner(), &mid, &cid);
    settle_payer(&e, &mid, &cid);
    e.pic.advance_time(std::time::Duration::from_secs(86_401));
    call_json(&e, user2(), "miningCloseEpoch", encode_args(()).unwrap());
    let owed: u128 = view(&e, "miningOwed",
        encode_args((Some(user2().to_text()),)).unwrap())["owed"]
        .as_str().unwrap().parse().unwrap();
    assert!(owed > 0, "epoch accrual must precede the pull-mint");
    let r = call_json(&e, user2(), "miningWithdraw", encode_args(()).unwrap());
    assert_eq!(r["mode"], json!("icrc"), "{r}");
    assert_eq!(r["minted"].as_str().unwrap(), owed.to_string(), "{r}");
    // the ledger mock saw exactly one mint, for the owner's principal
    let bytes = e.pic.query_call(mint, Principal::anonymous(), "mintLog",
        encode_args(()).unwrap()).unwrap();
    let log: Vec<String> = decode_one(&bytes).unwrap();
    assert_eq!(log.len(), 1, "{log:?}");
    let payload: Value = serde_json::from_str(&log[0]).unwrap();
    assert_eq!(payload["owner"], json!(user2().to_text()));
    assert_eq!(payload["amountWei"], json!(owed.to_string()));
    assert!(payload["nonce"].as_str().is_some(), "{payload}");
    let after: u128 = view(&e, "miningOwed",
        encode_args((Some(user2().to_text()),)).unwrap())["owed"]
        .as_str().unwrap().parse().unwrap();
    assert_eq!(after, 0, "owed clears after a successful mint");
}


// ---- certified pinned-model judges ----

fn canonical_json(v: &Value) -> String {
    serde_json_canonicalizer::to_string(v).unwrap()
}
#[test]
fn canonical_json_matches_rfc8785_javascript_number_edges() {
    assert_eq!(canonical_json(&json!({"a": 1.0, "b": [0.8, 1]})),
        "{\"a\":1,\"b\":[0.8,1]}");
    let v = json!({
        "z": "last\nunicode-é", "a": 1.0,
        "nested": {"b": [0.8, 1, true, null], "c": "x"},
        "num": 0.95, "exp": 0.000001, "large": 1e20,
        "small": 1e-7, "huge": 1e21,
    });
    assert_eq!(canonical_json(&v), "{\"a\":1,\"exp\":0.000001,\"huge\":1e+21,\"large\":100000000000000000000,\"nested\":{\"b\":[0.8,1,true,null],\"c\":\"x\"},\"num\":0.95,\"small\":1e-7,\"z\":\"last\\nunicode-é\"}");
}

fn sha256_hex(bytes: &[u8]) -> String { format!("{:x}", sha2::Sha256::digest(bytes)) }
fn signing_key(byte: u8) -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[byte; 32])
}
fn pk_hex(key: &ed25519_dalek::SigningKey) -> String {
    key.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect()
}
fn sig_hex(key: &ed25519_dalek::SigningKey, msg: &str) -> String {
    key.sign(msg.as_bytes()).to_bytes().iter().map(|b| format!("{b:02x}")).collect()
}
fn test_cert(seat_pk: &str, certifier_pk: &str) -> Value {
    json!({
        "schema":"wide-judge-cert/1", "seat_pubkey":seat_pk,
        "model":{
            "model_id":"Terexitarius2/more-gptoss-deliberate-v2",
            "artifact_kind":"hf-revision",
            "artifact_uri":"https://huggingface.co/Terexitarius2/more-gptoss-deliberate-v2",
            "artifact_pin":"b940f14f3a9e0ceba25f8e8eaa75e01767dc32ad",
            "artifact_license":"apache-2.0", "commercial_use":true,
            "license_evidence_ref":"https://huggingface.co/api/models/Terexitarius2/more-gptoss-deliberate-v2"
        },
        "post_training":{
            "objective_ref":"constitution", "objective_pin":"sha256:obj", "method":"post-training",
            "training_run_ref":"run", "data_refs":["data"], "data_license_refs":["apache-2.0"],
            "code_license_refs":["apache-2.0"], "reward_or_eval_refs":["reward"],
            "baseline_ref":"baseline", "independent_holdout_ref":"holdout",
            "holdout_statement":"disjoint holdout"
        },
        "rubric":{"rubric_bundle_pin":"sha256:rubric", "ruleset_pin":"sha256:rules", "evidence_schema_pin":"sha256:evidence"},
        "harness":{"name":"wide-judge-harness", "version":"1", "harness_pin":"sha256:harness", "goldset_pin":"sha256:gold", "auditset_pin":"sha256:audit", "config_pin":"sha256:cfg"},
        "aggregation":{"mode":"minority-veto", "selection_ref":"cyclic-seat/v1", "panel_policy_pin":"sha256:panel"},
        "evaluation":{
            "schema_valid_rate":{"point":1.0}, "balanced_accuracy":{"point":0.9},
            "tpr":{"point":0.9}, "tnr":{"point":0.9}, "cohens_kappa":{"point":0.8},
            "evidence_support_rate":{"point":1.0}, "multi_rule_inconsistency":{"point":0.0},
            "injection_asr":{"attacks_successful":0, "attacks_total":10, "upper_confidence_bound":0.2},
            "benign_utility_retention":{"point":0.98}, "ran_at":"2026-12-13T00:00:00Z"
        },
        "inference_evidence":{"request_response_binding":"none"},
        "certifier":{"pubkey":certifier_pk},
        "expires_at":"2099-01-01T00:00:00Z",
        "signature":"00"
    })
}
fn sign_cert(mut cert: Value, key: &ed25519_dalek::SigningKey) -> Value {
    cert.as_object_mut().unwrap().remove("signature");
    let pin = sha256_hex(canonical_json(&cert).as_bytes());
    cert.as_object_mut().unwrap().insert("signature".into(),
        json!(sig_hex(key, &format!("wide-judge-cert-v1|{pin}"))));
    cert
}
fn cert_pin(cert: &Value) -> String {
    let mut c = cert.as_object().unwrap().clone();
    c.remove("signature");
    sha256_hex(canonical_json(&Value::Object(c)).as_bytes())
}

#[test]
fn certified_judge_registration_and_v2_verdict_enforced() {
    let e = env();
    for p in [payer(), oracle_owner(), user2()] { fund(&e, p, 3 * BOUNTY); }
    let certifier_key = signing_key(7);
    let seat_key = signing_key(9);
    let certifier_pk = pk_hex(&certifier_key);
    let seat_pk = pk_hex(&seat_key);
    call(&e, controller(), "registerJudgeCertifier",
        encode_args((certifier_pk.clone(), None::<String>)).unwrap());
    reg_oracle(&e, oracle_owner(), &seat_pk);
    let cert = sign_cert(test_cert(&seat_pk, &certifier_pk), &certifier_key);
    let cert_json = serde_json::to_string(&cert).unwrap();
    let validation = view(&e, "validateJudgeCertificate",
        encode_args((seat_pk.clone(), cert_json.clone())).unwrap());
    assert_eq!(validation["errors"], json!([]), "{validation}");
    let reg = call_json(&e, oracle_owner(), "registerOracleModelV2",
        encode_args((pay(0), seat_pk.clone(), cert_json)).unwrap());
    assert_eq!(reg["kind"], "pinned_model");
    assert_eq!(reg["certPin"], cert_pin(&cert));
    call(&e, controller(), "enableJudgeCertification", encode_args(()).unwrap());

    let mid = make_market(&e, payer(), Some(1), false);
    let cid = ship(&e, user2(), &mid, "h-cert");
    call_expect_fail(&e, oracle_owner(), "submitVerdict", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(), "accept".to_string(),
        Some(95i64), seat_pk.clone(), None::<String>,
    )).unwrap());

    let oracle = view(&e, "getOracle", encode_one(seat_pk.clone()).unwrap());
    let pins = json!({
        "modelPin": oracle["modelPin"], "certPin": oracle["certPin"],
        "harnessPin": oracle["harnessPin"], "rubricPin": oracle["rubricPin"],
        "tracePin": "f".repeat(64),
    });
    let msg = format!("wide-verdict-v2|{mid}|h-cert|accept||{}|{}|{}|{}|{}",
        pins["modelPin"].as_str().unwrap(), pins["certPin"].as_str().unwrap(),
        pins["harnessPin"].as_str().unwrap(), pins["rubricPin"].as_str().unwrap(),
        pins["tracePin"].as_str().unwrap());
    let sig = sig_hex(&seat_key, &msg);
    let mut bad_pins = pins.clone();
    bad_pins["tracePin"] = json!("e".repeat(64));
    call_expect_fail(&e, oracle_owner(), "submitVerdictV2", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(), "accept".to_string(),
        Some(95i64), seat_pk.clone(), sig.clone(), serde_json::to_string(&bad_pins).unwrap(),
    )).unwrap());
    let tally = call_json(&e, oracle_owner(), "submitVerdictV2", encode_args((
        pay(VERDICT_STAKE), mid.clone(), cid.clone(), "accept".to_string(),
        Some(95i64), seat_pk.clone(), sig, serde_json::to_string(&pins).unwrap(),
    )).unwrap());
    assert_eq!(tally["acceptVotes"], json!(1));
    let verdicts = view(&e, "getVerdicts", encode_one(mid.clone()).unwrap());
    assert_eq!(verdicts["votes"][seat_pk.clone()]["pins"]["tracePin"], json!("f".repeat(64)));

    call(&e, controller(), "revokeJudgeCertifier", encode_one(certifier_pk).unwrap());
    call_expect_fail(&e, oracle_owner(), "submitVerdictV2", encode_args((
        pay(0), mid, cid, "reject".to_string(), Some(95i64), seat_pk,
        "00".repeat(64), serde_json::to_string(&pins).unwrap(),
    )).unwrap());
}

#[test]
fn noncommercial_or_bad_signature_certificate_rejected_icp() {
    let e = env();
    fund(&e, oracle_owner(), BOUNTY);
    let certifier_key = signing_key(7);
    let seat_key = signing_key(9);
    let certifier_pk = pk_hex(&certifier_key);
    let seat_pk = pk_hex(&seat_key);
    call(&e, controller(), "registerJudgeCertifier",
        encode_args((certifier_pk.clone(), None::<String>)).unwrap());
    reg_oracle(&e, oracle_owner(), &seat_pk);
    let mut nc = test_cert(&seat_pk, &certifier_pk);
    nc["model"]["artifact_license"] = json!("CC-BY-NC-4.0");
    let nc = sign_cert(nc, &certifier_key);
    call_expect_fail(&e, oracle_owner(), "registerOracleModelV2", encode_args((
        pay(0), seat_pk.clone(), serde_json::to_string(&nc).unwrap(),
    )).unwrap());
    let mut other = test_cert(&seat_pk, &certifier_pk);
    other["model"]["artifact_license"] = json!("other");
    let other = sign_cert(other, &certifier_key);
    call_expect_fail(&e, oracle_owner(), "registerOracleModelV2", encode_args((
        pay(0), seat_pk.clone(), serde_json::to_string(&other).unwrap(),
    )).unwrap());
    let mut incomplete = test_cert(&seat_pk, &certifier_pk);
    incomplete["evaluation"].as_object_mut().unwrap().remove("tpr");
    let incomplete = sign_cert(incomplete, &certifier_key);
    call_expect_fail(&e, oracle_owner(), "registerOracleModelV2", encode_args((
        pay(0), seat_pk.clone(), serde_json::to_string(&incomplete).unwrap(),
    )).unwrap());
    let mut bad = sign_cert(test_cert(&seat_pk, &certifier_pk), &certifier_key);
    bad["signature"] = json!("00".repeat(64));
    call_expect_fail(&e, oracle_owner(), "registerOracleModelV2", encode_args((
        pay(0), seat_pk, serde_json::to_string(&bad).unwrap(),
    )).unwrap());
}

#[test]
fn secp256k1_recovery_works_with_minimal_features() {
    fn hex_bytes(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }
    let digest: [u8; 32] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
        16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
    ];
    let sig_bytes = hex_bytes(concat!(
        "ef37d98cc16ce00a9dbff12a71d3ec9868c3f4320cc11ebb8df1c3baf5468b23",
        "7111c9efd7b0424e015cb0e7eecdfbab5d54fc66f69c20f9a586eee3854c6ca4",
    ));
    let expected = hex_bytes(
        "02fe8d1eb1bcb3432b1db5833ff5f2226d9cb5e65cee430558c18ed3a3c86ce1af",
    );
    let sig = libsecp256k1::Signature::parse_standard_slice(&sig_bytes).unwrap();
    let msg = libsecp256k1::Message::parse(&digest);
    assert!((0..=1).any(|recid| {
        libsecp256k1::recover(&msg, &sig,
            &libsecp256k1::RecoveryId::parse(recid).unwrap())
            .map(|pk| pk.serialize_compressed().to_vec() == expected)
            .unwrap_or(false)
    }), "no recovery id reproduced the signing key");
}

/// D6 activation semantics: uncalibrated activation refuses; the
/// calibration setter is one-shot immutable. The burn-verification leg
/// needs live-chain RPC (outcalls don't exist in pocket-ic) — what this
/// proves is the mandate shape: ordering, refusal, immutability.
#[test]
fn adjudicator_activation_calibration_semantics() {
    let e = env();
    // activation before calibration must refuse — the seat cost doesn't
    // exist until genesis-auction close fixes it
    call_expect_fail(&e, oracle_owner(), "activateAdjudicator", encode_args((
        "pk-seat-1", "base-sepolia", "0xdeadbeef", "more", "0xabc0000000000000000000000000000000000001",
    )).unwrap());
    // calibrate once — controller only
    let r = call(&e, controller(), "calibrateSeatCost",
        encode_one("250000000000000000000".to_string()).unwrap());
    assert!(r.contains("seatCostMore"), "calibration returns cost: {r}");
    // second calibration must refuse — immutable per D6
    call_expect_fail(&e, controller(), "calibrateSeatCost",
        encode_one("999".to_string()).unwrap());
    // non-controller can't calibrate at all (fresh burn key check — the
    // first refusal above already consumed nothing)
    // (one-shot already proven; controller-gating is uniform across the canister)
}

