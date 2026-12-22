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

// ---------- gasless rail ----------

// keccak256 duplicated in-test (self-contained, no new deps) — the algorithm
// is byte-verified against cast in the canister's own unit tests
fn keccak256_test(data: &[u8]) -> [u8; 32] {
    // minimal keccak-256 implementation
    const RC: [u64; 24] = [
        0x0000000000000001, 0x0000000000008082, 0x800000000000808a, 0x8000000080008000,
        0x000000000000808b, 0x0000000080000001, 0x8000000080008081, 0x8000000000008009,
        0x000000000000008a, 0x0000000000000088, 0x0000000080008009, 0x000000008000000a,
        0x000000008000808b, 0x800000000000008b, 0x8000000000008089, 0x8000000000008003,
        0x8000000000008002, 0x8000000000000080, 0x000000000000800a, 0x800000008000000a,
        0x8000000080008081, 0x8000000000008080, 0x0000000080000001, 0x8000000080008008,
    ];
    const ROT: [u32; 25] = [
        0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43, 25, 39, 41, 45, 15, 21, 8, 18, 2, 61, 56, 14,
    ];
    let mut st = [0u64; 25];
    let rate = 136;
    let mut block = data.to_vec();
    block.push(0x01);
    while block.len() % rate != rate - 1 { block.push(0); }
    block.push(0x80);
    for chunk in block.chunks(rate) {
        for i in 0..rate / 8 {
            let mut w = [0u8; 8];
            w.copy_from_slice(&chunk[i * 8..i * 8 + 8]);
            st[i] ^= u64::from_le_bytes(w);
        }
        // keccak-f[1600]
        for round in 0..24 {
            let mut c = [0u64; 5];
            for x in 0..5 { c[x] = st[x] ^ st[x + 5] ^ st[x + 10] ^ st[x + 15] ^ st[x + 20]; }
            for x in 0..5 {
                let d = c[(x + 1) % 5].rotate_left(1) ^ c[(x + 4) % 5];
                for y in 0..5 { st[x + 5 * y] ^= d; }
            }
            let mut b = [0u64; 25];
            for x in 0..5 {
                for y in 0..5 {
                    b[y + 5 * ((2 * x + 3 * y) % 5)] = st[x + 5 * y].rotate_left(ROT[x + 5 * y]);
                }
            }
            for x in 0..5 {
                for y in 0..5 {
                    st[x + 5 * y] = b[x + 5 * y] ^ ((!b[(x + 1) % 5 + 5 * y]) & b[(x + 2) % 5 + 5 * y]);
                }
            }
            st[0] ^= RC[round];
        }
    }
    let mut out = [0u8; 32];
    for i in 0..4 { out[i * 8..i * 8 + 8].copy_from_slice(&st[i].to_le_bytes()); }
    out
}

fn test_quote_digest(chain_id: u64, paymaster: &[u8; 20], token: &[u8; 20],
    valid_after: u64, valid_until: u64, rate: u128) -> [u8; 32] {
    let w32 = |v: u128| -> [u8; 32] { let mut w = [0u8; 32]; w[16..].copy_from_slice(&v.to_be_bytes()); w };
    let wa = |a: &[u8; 20]| -> [u8; 32] { let mut w = [0u8; 32]; w[12..].copy_from_slice(a); w };
    let dth = keccak256_test(b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)");
    let nh = keccak256_test(b"ContribPaymaster");
    let vh = keccak256_test(b"1");
    let mut enc = Vec::new();
    enc.extend_from_slice(&dth); enc.extend_from_slice(&nh); enc.extend_from_slice(&vh);
    enc.extend_from_slice(&w32(chain_id as u128)); enc.extend_from_slice(&wa(paymaster));
    let dom = keccak256_test(&enc);
    let tpt = keccak256_test(b"TokenPrice(address token,uint48 validAfter,uint48 validUntil,uint256 tokenPerNative)");
    let mut enc2 = Vec::new();
    enc2.extend_from_slice(&tpt); enc2.extend_from_slice(&wa(token));
    enc2.extend_from_slice(&w32(valid_after as u128)); enc2.extend_from_slice(&w32(valid_until as u128));
    enc2.extend_from_slice(&w32(rate));
    let sh = keccak256_test(&enc2);
    let mut msg = vec![0x19u8, 0x01];
    msg.extend_from_slice(&dom); msg.extend_from_slice(&sh);
    keccak256_test(&msg)
}

#[test]
fn gasless_quote_signature_recovers_to_canister_seat() {
    let pic = pocket_ic::PocketIcBuilder::new()
        .with_test_threshold_keys_subnet()
        .build();
    let market = pic.create_canister_with_settings(Some(ctrl()), None);
    pic.add_cycles(market, 2_000_000_000_000_000);
    pic.install_canister(market, wasm("widespread_market"),
        encode_args((None::<String>, None::<String>, None::<String>)).unwrap(),
        Some(ctrl()));
    let hx = |s: &str| -> Vec<u8> {
        let s = s.strip_prefix("0x").unwrap_or(s);
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap()).collect()
    };
    // configure WETH on base at 40% margin — controller governance act
    let r = call(&pic, market, ctrl(), "gaslessConfigure",
        encode_args(("base".to_string(),
            "0x4200000000000000000000000000000000000006".to_string(), 4000u64)).unwrap());
    assert!(r.contains("configured"), "configure failed: {r}");
    // unconfigured token refuses
    let r2 = call(&pic, market, ctrl(), "gaslessQuote",
        encode_args(("base".to_string(),
            "0x1111111111111111111111111111111111111111".to_string(),
            "0xdead000000000000000000000000000000000000".to_string(),
            1_900_000_000u64, true, None::<String>)).unwrap());
    assert!(r2.contains("not configured"), "unlisted token must refuse: {r2}");
    // the quote
    let valid_until = 1_900_000_000u64;
    let q = call_json(&pic, market, ctrl(), "gaslessQuote",
        encode_args(("base".to_string(),
            "0x1111111111111111111111111111111111111111".to_string(),
            "0x4200000000000000000000000000000000000006".to_string(),
            valid_until, true, Some("test_key_1".to_string()))).unwrap());
    assert!(q.get("signature").is_some(), "quote failed: {q}");
    // rate is exactly 1.4e18 — the 40% margin embedded
    assert_eq!(q["tokenPerNative"].as_str().unwrap(), "1400000000000000000");
    // THE PROOF: the signature over the independently recomputed digest
    // recovers to the canister's own chain-key EVM address — the oracle seat
    // is the canister consensus, no human key anywhere in the loop
    let seat = call_json(&pic, market, ctrl(), "evmAddress", encode_one(Some("test_key_1".to_string())).unwrap());
    let seat_bytes: [u8; 20] = hx(seat["address"].as_str().expect("evmAddress json")).try_into().unwrap();
    let pm: [u8; 20] = hx("0x1111111111111111111111111111111111111111").try_into().unwrap();
    let tk: [u8; 20] = hx("0x4200000000000000000000000000000000000006").try_into().unwrap();
    let digest = test_quote_digest(8453, &pm, &tk, 0, valid_until, 1_400_000_000_000_000_000);
    let sig = hx(q["signature"].as_str().unwrap());
    assert_eq!(sig.len(), 65);
    let mut sig64 = [0u8; 64];
    sig64.copy_from_slice(&sig[..64]);
    let v = sig[64];
    assert!(v == 27 || v == 28, "v must be 27/28 form");
    let s = libsecp256k1::Signature::parse_standard(&sig64).unwrap();
    let m = libsecp256k1::Message::parse(&digest);
    let rec = libsecp256k1::recover(&m, &s,
        &libsecp256k1::RecoveryId::parse(v - 27).unwrap()).unwrap();
    let unc = rec.serialize();
    let h = keccak256_test(&unc[1..]);
    assert_eq!(&h[12..], &seat_bytes[..],
        "quote signature must recover to the canister chain-key seat");
}
