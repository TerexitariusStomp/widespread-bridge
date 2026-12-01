// Multi-canister e2e: market (electorate source) + governance
// (bonded-oracle vote → timelock → cross-canister exec) + events chain.
use candid::{decode_one, encode_args, encode_one, Principal};
use pocket_ic::{CanisterSettings, PocketIc};
use serde_json::Value;

fn wasm(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../target/wasm32-unknown-unknown/release/{}.wasm",
        env!("CARGO_MANIFEST_DIR"), name);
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

fn ctrl() -> Principal { Principal::self_authenticating([1u8]) }
fn oracle_owner() -> Principal { Principal::from_slice(&[3]) }

fn call(pic: &PocketIc, cid: Principal, sender: Principal, m: &str, args: Vec<u8>) -> String {
    match pic.update_call(cid, sender, m, args) {
        Ok(b) => decode_one::<String>(&b)
            .or_else(|_| decode_one::<bool>(&b).map(|x| x.to_string())).unwrap_or_default(),
        Err(r) => panic!("{m} rejected: {r:?}"),
    }
}
fn call_json(pic: &PocketIc, cid: Principal, sender: Principal, m: &str, args: Vec<u8>) -> Value {
    let s = call(pic, cid, sender, m, args);
    serde_json::from_str(&s).unwrap_or(Value::String(s))
}
fn view(pic: &PocketIc, cid: Principal, m: &str, args: Vec<u8>) -> Value {
    let b = pic.query_call(cid, Principal::anonymous(), m, args).unwrap();
    let s: String = decode_one(&b).unwrap();
    serde_json::from_str(&s).unwrap_or(Value::String(s))
}

#[test]
fn governance_electorate_vote_timelock_execute() {
    let pic = PocketIc::new();
    // governance first so market can list it as controller
    let gov = pic.create_canister_with_settings(Some(ctrl()), None);
    pic.add_cycles(gov, 2_000_000_000_000_000);
    pic.install_canister(gov, wasm("widespread_governance"),
        encode_one(None::<String>).unwrap(), Some(ctrl()));

    let settings = CanisterSettings {
        controllers: Some(vec![ctrl(), gov]),
        ..Default::default()
    };
    let market = pic.create_canister_with_settings(Some(ctrl()), Some(settings));
    pic.add_cycles(market, 2_000_000_000_000_000);
    pic.install_canister(market, wasm("widespread_market"),
        encode_args((None::<String>, None::<String>, None::<String>)).unwrap(),
        Some(ctrl()));

    call(&pic, gov, ctrl(), "setElectorateSource",
        encode_one(market.to_text()).unwrap());
    // short voting+timelock for the test
    call(&pic, gov, ctrl(), "setTiming",
        encode_args((Some("1000000000".to_string()), Some("1000000000".to_string()))).unwrap());
    // a bonded oracle seat — its owner is the elector
    call(&pic, market, ctrl(), "importCredit",
        encode_args((oracle_owner().to_text(), "100000000".to_string())).unwrap());
    call(&pic, market, oracle_owner(), "registerOracle",
        encode_args(("5000000".to_string(), "pk1".to_string())).unwrap());

    // proposal: market.setFeeSink("sink-test")
    let args_hex = encode_one("sink-test".to_string()).unwrap().iter()
        .map(|b| format!("{b:02x}")).collect::<String>();
    let p = call_json(&pic, gov, oracle_owner(), "propose", encode_args((
        "set fee sink".to_string(), market.to_text(),
        "setFeeSink".to_string(), args_hex,
    )).unwrap());
    let pid = p["proposal"].as_u64().unwrap();
    call(&pic, gov, oracle_owner(), "vote",
        encode_args((pid, "yes".to_string())).unwrap());
    pic.advance_time(std::time::Duration::from_secs(2));
    let r = call_json(&pic, gov, oracle_owner(), "resolve", encode_one(pid).unwrap());
    assert_eq!(r["state"], "timelock", "{r}");
    pic.advance_time(std::time::Duration::from_secs(2));
    let x = call_json(&pic, gov, oracle_owner(), "execute", encode_one(pid).unwrap());
    assert_eq!(x["state"], "executed", "{x}");
    // the governed call actually landed
    let cfg = view(&pic, market, "getConfig", Vec::new());
    assert_eq!(cfg["feeSink"], "sink-test");
}

#[test]
fn events_chain_links_and_verifies() {
    let pic = PocketIc::new();
    let ev = pic.create_canister_with_settings(Some(ctrl()), None);
    pic.add_cycles(ev, 2_000_000_000_000_000);
    pic.install_canister(ev, wasm("widespread_events"),
        encode_one(None::<Vec<String>>).unwrap(), Some(ctrl()));

    let r1 = call_json(&pic, ev, ctrl(), "append", encode_args((
        "market.open".to_string(), "{\"id\":\"1\"}".to_string())).unwrap());
    let r2 = call_json(&pic, ev, ctrl(), "append", encode_args((
        "claim.ship".to_string(), "{\"id\":\"1\",\"claim\":\"1\"}".to_string())).unwrap());
    assert_eq!(r1["id"], 1);
    assert_eq!(r2["id"], 2);
    assert_eq!(r1["hash"].as_str().unwrap().len(), 64);
    let b2 = view(&pic, ev, "getBlock", encode_one(2u64).unwrap());
    assert_eq!(b2["phash"], r1["hash"]);
    let v = view(&pic, ev, "verifyRange",
        encode_args((None::<u64>, None::<u64>)).unwrap());
    assert_eq!(v["ok"], true);
    // unauthorized writer rejected
    assert!(pic.update_call(ev, oracle_owner(), "append",
        encode_args(("x".to_string(), "{}".to_string())).unwrap()).is_err());
}

#[test]
fn events_txtypes_schema_validation() {
    let pic = PocketIc::new();
    let ev = pic.create_canister_with_settings(Some(ctrl()), None);
    pic.add_cycles(ev, 2_000_000_000_000_000);
    pic.install_canister(ev, wasm("widespread_events"),
        encode_one(None::<Vec<String>>).unwrap(), Some(ctrl()));

    // canonical verbs seeded at init
    let tt = view(&pic, ev, "txTypes", Vec::new());
    let kinds: Vec<&str> = tt["txTypes"].as_array().unwrap().iter()
        .filter_map(|t| t["kind"].as_str()).collect();
    for want in ["verdict", "regnet_attest", "capacity_delta", "burn"] {
        assert!(kinds.contains(&want), "missing verb {want}");
    }

    // registered kind missing required fields → rejected
    assert!(pic.update_call(ev, ctrl(), "append",
        encode_args(("verdict".to_string(),
            "{\"marketId\":\"m1\"}".to_string())).unwrap()).is_err());

    // well-formed typed tx appends + certifies
    let r = call_json(&pic, ev, ctrl(), "append",
        encode_args(("verdict".to_string(),
            "{\"marketId\":\"m1\",\"claimId\":\"c1\",\"verdict\":\"accept\"}"
            .to_string())).unwrap());
    assert_eq!(r["id"], serde_json::json!(1));
    let tip = view(&pic, ev, "tip", Vec::new());
    assert_eq!(tip["id"], serde_json::json!(1));
    assert_eq!(tip["hash"], r["hash"]);

    // unregistered kind appends freely (open namespace)
    let r2 = call_json(&pic, ev, ctrl(), "append",
        encode_args(("custom_event".to_string(),
            "{\"anything\":true}".to_string())).unwrap());
    assert_eq!(r2["id"], serde_json::json!(2));
}
