// Sandbox suite for the Rust market contract (near-workspaces).
// Covers the lifecycle economics the JS suite checked plus the critical
// byte-compat case: importing the LIVE testnet contract state and serving
// it through this binary.
use near_workspaces::types::{Gas, NearToken};
use near_workspaces::{Account, Contract, Worker};
use serde_json::{json, Value};
use ed25519_dalek::Signer;

const NEAR: u128 = 10u128.pow(24);
const VERDICT_STAKE: u128 = 2_500_000_000_000_000_000_000;

async fn sandbox() -> (Worker<near_workspaces::network::Sandbox>, Contract, Account) {
    let worker = near_workspaces::sandbox().await.unwrap();
    let opt = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/target/wasm32-unknown-unknown/release/widespread_market.opt.wasm"
    );
    let plain = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/target/wasm32-unknown-unknown/release/widespread_market.wasm"
    );
    let opt_mtime = std::fs::metadata(opt).and_then(|m| m.modified()).ok();
    let plain_mtime = std::fs::metadata(plain).and_then(|m| m.modified()).ok();
    let use_plain = match (opt_mtime, plain_mtime) {
        (None, Some(_)) => true,
        (Some(o), Some(p)) => p > o,
        _ => false,
    };
    let wasm = std::fs::read(if use_plain { plain } else { opt })
        .expect("run `cargo build --release --target wasm32-unknown-unknown` first");
    let contract = worker.dev_deploy(&wasm).await.unwrap();
    let user = worker
        .root_account()
        .unwrap()
        .create_subaccount("user")
        .initial_balance(NearToken::from_near(50))
        .transact()
        .await
        .unwrap()
        .result;
    (worker, contract, user)
}

async fn view<T: serde::de::DeserializeOwned>(c: &Contract, m: &str, args: Value) -> T {
    c.view(m).args_json(args).await.unwrap().json().unwrap()
}

async fn call(a: &Account, c: &Contract, m: &str, args: Value, deposit: u128) -> Value {
    let out = a
        .call(c.id(), m)
        .args_json(args)
        .deposit(NearToken::from_yoctonear(deposit))
        .gas(Gas::from_tgas(200))
        .transact()
        .await
        .unwrap();
    assert!(out.is_success(), "{m} failed: {out:?}");
    out.json().unwrap_or(Value::Null)
}

async fn make_market(a: &Account, c: &Contract, extra: Value) -> String {
    let mut args = json!({"specHash": "sha256:t", "spec": "test", "oracleQuorumM": 1});
    args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    call(a, c, "createMarket", args, NEAR).await
        .as_str().unwrap().to_string()
}

async fn ship(a: &Account, c: &Contract, mid: &str, hash: &str) -> String {
    call(a, c, "shipClaim",
        json!({"marketId": mid, "claimHash": hash, "attested": true}),
        NEAR / 10).await.as_str().unwrap().to_string()
}

async fn reg_oracle(a: &Account, c: &Contract, pk: &str) {
    call(a, c, "registerOracle", json!({"pubkey": pk}), NEAR / 20).await;
}

async fn vote(a: &Account, c: &Contract, mid: &str, cid: &str, pk: &str) -> Value {
    call(a, c, "submitVerdict",
        json!({"marketId": mid, "claimId": cid, "verdict": "accept", "conf": 95, "oraclePubkey": pk}),
        VERDICT_STAKE).await
}

#[tokio::test]
async fn lifecycle_releases_with_juror_share() {
    let (_w, c, user) = sandbox().await;
    let mid = make_market(&user, &c, json!({})).await;
    let cid = ship(&user, &c, &mid, "h1").await;
    reg_oracle(&user, &c, "pk1").await;
    let tally = vote(&user, &c, &mid, &cid, "pk1").await;
    assert_eq!(tally["unanimousHighConf"], json!(true));
    let before = user.view_account().await.unwrap().balance.as_yoctonear();
    let rel = call(&user, &c, "release", json!({"marketId": mid, "winningClaimId": cid}), 0).await;
    assert_eq!(rel["net"].as_str().unwrap(), (NEAR - NEAR * 200 / 10000 - NEAR / 100).to_string());
    assert_eq!(rel["jurorPool"].as_str().unwrap(), (NEAR / 100).to_string());
    // seat owner == user here: net + juror share + bond refunds land on it
    let after = user.view_account().await.unwrap().balance.as_yoctonear();
    assert!(after > before + NEAR - NEAR * 3 / 100, "juror share not paid");
    let m: Value = view(&c, "getMarket", json!({"marketId": mid})).await;
    assert_eq!(m["status"], "paid");
    assert_eq!(m["winningClaimId"], cid.as_str());
}

#[tokio::test]
async fn claim_requires_storage_deposit() {
    let (_w, c, user) = sandbox().await;
    let mid = make_market(&user, &c, json!({})).await;
    let out = user
        .call(c.id(), "shipClaim")
        .args_json(json!({"marketId": mid, "claimHash": "h"}))
        .deposit(NearToken::from_yoctonear(0))
        .transact()
        .await
        .unwrap();
    assert!(out.is_failure(), "free claim must revert");
}

#[tokio::test]
async fn verdict_requires_stake_first_time() {
    let (_w, c, user) = sandbox().await;
    let mid = make_market(&user, &c, json!({})).await;
    let cid = ship(&user, &c, &mid, "h1").await;
    reg_oracle(&user, &c, "pk1").await;
    let out = user
        .call(c.id(), "submitVerdict")
        .args_json(json!({"marketId": mid, "claimId": cid, "verdict": "accept", "oraclePubkey": "pk1"}))
        .deposit(NearToken::from_yoctonear(0))
        .transact()
        .await
        .unwrap();
    assert!(out.is_failure(), "unstaked verdict must revert");
    // second verdict on a different claim rewrites — still needs the record,
    // but a SAME-claim rewrite is free once the seat staked
    vote(&user, &c, &mid, &cid, "pk1").await;
    let free = user
        .call(c.id(), "submitVerdict")
        .args_json(json!({"marketId": mid, "claimId": cid, "verdict": "reject", "oraclePubkey": "pk1"}))
        .deposit(NearToken::from_yoctonear(0))
        .transact()
        .await
        .unwrap();
    assert!(free.is_success(), "verdict rewrite must be free post-stake");
}

#[tokio::test]
async fn quorum_blocks_until_two_accepts() {
    let (w, c, user) = sandbox().await;
    let user2 = w.root_account().unwrap()
        .create_subaccount("user2").initial_balance(NearToken::from_near(50))
        .transact().await.unwrap().result;
    let mid = make_market(&user, &c, json!({"oracleQuorumM": 2})).await;
    let cid = ship(&user, &c, &mid, "h1").await;
    reg_oracle(&user, &c, "pk1").await;
    reg_oracle(&user2, &c, "pk2").await;
    vote(&user, &c, &mid, &cid, "pk1").await;
    // non-payer release before quorum must revert (payer can always settle)
    let early = user2
        .call(c.id(), "release")
        .args_json(json!({"marketId": mid, "winningClaimId": cid}))
        .gas(Gas::from_tgas(200))
        .transact()
        .await
        .unwrap();
    assert!(early.is_failure(), "release before quorum must revert");
    vote(&user2, &c, &mid, &cid, "pk2").await;
    let rel = call(&user, &c, "release", json!({"marketId": mid, "winningClaimId": cid}), 0).await;
    assert_eq!(rel["paid"], json!(user.id().to_string()));
}

#[tokio::test]
async fn commit_reveal_flow() {
    let (_w, c, user) = sandbox().await;
    let mid = make_market(&user, &c, json!({"commitReveal": true})).await;
    let cid = ship(&user, &c, &mid, "h1").await;
    reg_oracle(&user, &c, "pk1").await;
    // plain submitVerdict refused on blind markets
    let blind = user
        .call(c.id(), "submitVerdict")
        .args_json(json!({"marketId": mid, "claimId": cid, "verdict": "accept", "oraclePubkey": "pk1"}))
        .deposit(NearToken::from_yoctonear(VERDICT_STAKE))
        .transact()
        .await
        .unwrap();
    assert!(blind.is_failure());
    // commit = sha256(mid|cid|accept|95|salt|pk1)
    let preimage = format!("{mid}|{cid}|accept|95|salt1|pk1");
    let commit = hex::encode(sha2::Sha256::digest(preimage.as_bytes()));
    call(&user, &c, "commitVerdict",
        json!({"marketId": mid, "oraclePubkey": "pk1", "commit": commit}), 0).await;
    let tally = call(&user, &c, "revealVerdict",
        json!({"marketId": mid, "claimId": cid, "verdict": "accept", "conf": 95,
               "salt": "salt1", "oraclePubkey": "pk1"}), VERDICT_STAKE).await;
    assert_eq!(tally["acceptVotes"], json!(1));
    call(&user, &c, "release", json!({"marketId": mid, "winningClaimId": cid}), 0).await;
}

#[tokio::test]
async fn dispute_slash_and_dismiss_paths() {
    let (_w, c, user) = sandbox().await;
    let mid = make_market(&user, &c, json!({})).await;
    let cid = ship(&user, &c, &mid, "h1").await;
    reg_oracle(&user, &c, "pk1").await;
    // bonded seat then a contradicting verdict → arbitrator pay_claim slashes it
    call(&user, &c, "bondOracle", json!({"oraclePubkey": "pk1"}), NEAR / 10).await;
    call(&user, &c, "submitVerdict",
        json!({"marketId": mid, "claimId": cid, "verdict": "reject", "oraclePubkey": "pk1"}),
        VERDICT_STAKE).await;
    call(&user, &c, "dispute",
        json!({"marketId": mid, "claimId": cid, "evidenceCid": "ipfs://e"}),
        NEAR / 10).await;
    let rel = user
        .call(c.id(), "release")
        .args_json(json!({"marketId": mid, "winningClaimId": cid}))
        .transact()
        .await
        .unwrap();
    assert!(rel.is_failure(), "open dispute freezes release");
    // contract account is the default arbitrator — call it via root? the
    // contract account itself must sign; dev_deploy account is the signer.
    let contract_acct = c.as_account();
    let ruled = contract_acct
        .call(c.id(), "resolveDispute")
        .args_json(json!({"marketId": mid, "claimId": cid, "ruling": "pay_claim"}))
        .gas(Gas::from_tgas(200))
        .transact()
        .await
        .unwrap();
    assert!(ruled.is_success(), "{:?}", ruled.into_result().err());
    let o: Value = view(&c, "getOracle", json!({"pubkey": "pk1"})).await;
    assert_eq!(o["bond"], json!("0"), "contradicting verdict bond must slash");
    assert_eq!(o["slashes"], json!(1));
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

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(sha2::Sha256::digest(bytes))
}

fn test_cert(seat_pk: &str, certifier_pk: &str) -> Value {
    json!({
        "schema":"wide-judge-cert/1",
        "seat_pubkey":seat_pk,
        "model":{
            "model_id":"Terexitarius2/more-gptoss-deliberate-v2",
            "artifact_kind":"hf-revision",
            "artifact_uri":"https://huggingface.co/Terexitarius2/more-gptoss-deliberate-v2",
            "artifact_pin":"b940f14f3a9e0ceba25f8e8eaa75e01767dc32ad",
            "artifact_license":"apache-2.0",
            "commercial_use":true,
            "license_evidence_ref":"https://huggingface.co/api/models/Terexitarius2/more-gptoss-deliberate-v2"
        },
        "post_training":{
            "objective_ref":"constitution","objective_pin":"sha256:obj","method":"post-training",
            "training_run_ref":"run","data_refs":["data"],"data_license_refs":["apache-2.0"],
            "code_license_refs":["apache-2.0"],"reward_or_eval_refs":["reward"],
            "baseline_ref":"baseline","independent_holdout_ref":"holdout",
            "holdout_statement":"disjoint holdout"
        },
        "rubric":{"rubric_bundle_pin":"sha256:rubric","ruleset_pin":"sha256:rules","evidence_schema_pin":"sha256:evidence"},
        "harness":{"name":"wide-judge-harness","version":"1","harness_pin":"sha256:harness","goldset_pin":"sha256:gold","auditset_pin":"sha256:audit","config_pin":"sha256:cfg"},
        "aggregation":{"mode":"minority-veto","selection_ref":"cyclic-seat/v1","panel_policy_pin":"sha256:panel"},
        "evaluation":{
            "schema_valid_rate":{"point":1.0},"balanced_accuracy":{"point":0.9},
            "tpr":{"point":0.9},"tnr":{"point":0.9},"cohens_kappa":{"point":0.8},
            "evidence_support_rate":{"point":1.0},"multi_rule_inconsistency":{"point":0.0},
            "injection_asr":{"attacks_successful":0,"attacks_total":10,"upper_confidence_bound":0.2},
            "benign_utility_retention":{"point":0.98},"ran_at":"2026-12-13T00:00:00Z"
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
    let sig = key.sign(format!("wide-judge-cert-v1|{pin}").as_bytes());
    cert.as_object_mut().unwrap().insert("signature".into(), json!(hex::encode(sig.to_bytes())));
    cert
}

fn cert_pin(cert: &Value) -> String {
    let mut c = cert.as_object().unwrap().clone();
    c.remove("signature");
    sha256_hex(canonical_json(&Value::Object(c)).as_bytes())
}

fn signing_key(byte: u8) -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[byte; 32])
}

fn pk_hex(key: &ed25519_dalek::SigningKey) -> String {
    hex::encode(key.verifying_key().as_bytes())
}

#[tokio::test]
async fn judge_certification_activation_requires_active_certifier() {
    let (_w, c, _user) = sandbox().await;
    let out = c.as_account()
        .call(c.id(), "enableJudgeCertification")
        .args_json(json!({}))
        .gas(Gas::from_tgas(100))
        .transact()
        .await
        .unwrap();
    assert!(out.is_failure(), "activation without a certifier must revert");
}

#[tokio::test]
async fn certified_judge_registration_and_v2_verdict_enforced() {
    let (_w, c, user) = sandbox().await;
    let certifier_key = signing_key(7);
    let seat_key = signing_key(9);
    let certifier_pk = pk_hex(&certifier_key);
    let seat_pk = pk_hex(&seat_key);
    // Contract account is the rollout controller; oracle owner registers its seat.
    call(c.as_account(), &c, "registerJudgeCertifier",
        json!({"pubkey": certifier_pk}), NEAR / 20).await;
    reg_oracle(&user, &c, &seat_pk).await;
    let cert = sign_cert(test_cert(&seat_pk, &certifier_pk), &certifier_key);
    let pin = cert_pin(&cert);
    let validation: Value = view(&c, "validateJudgeCertificate",
        json!({"oraclePubkey": seat_pk, "certification": cert})).await;
    assert_eq!(validation["errors"], json!([]), "certificate validation: {validation}");
    let reg = call(&user, &c, "registerOracleModelV2",
        json!({"oraclePubkey": seat_pk, "certification": cert}), NEAR / 10).await;
    assert_eq!(reg["kind"], "pinned_model");
    assert_eq!(reg["certPin"], pin.as_str());
    call(c.as_account(), &c, "enableJudgeCertification", json!({}), 0).await;

    let mid = make_market(&user, &c, json!({})).await;
    let cid = ship(&user, &c, &mid, "h-cert").await;
    // Certification active: unsigned legacy verdicts fail closed.
    let unsigned = user.call(c.id(), "submitVerdict")
        .args_json(json!({"marketId": mid, "claimId": cid, "verdict": "accept", "conf": 95, "oraclePubkey": seat_pk}))
        .deposit(NearToken::from_yoctonear(VERDICT_STAKE))
        .gas(Gas::from_tgas(200)).transact().await.unwrap();
    assert!(unsigned.is_failure(), "unsigned certified verdict must revert");

    let oracle: Value = view(&c, "getOracle", json!({"pubkey": seat_pk})).await;
    let pins = json!({
        "modelPin": oracle["modelPin"], "certPin": oracle["certPin"],
        "harnessPin": oracle["harnessPin"], "rubricPin": oracle["rubricPin"],
        "tracePin": "f".repeat(64),
    });
    let msg = format!("wide-verdict-v2|{mid}|h-cert|accept||{}|{}|{}|{}|{}",
        pins["modelPin"].as_str().unwrap(), pins["certPin"].as_str().unwrap(),
        pins["harnessPin"].as_str().unwrap(), pins["rubricPin"].as_str().unwrap(),
        pins["tracePin"].as_str().unwrap());
    let sig = hex::encode(seat_key.sign(msg.as_bytes()).to_bytes());
    let bad_pins = json!({
        "modelPin": pins["modelPin"], "certPin": pins["certPin"],
        "harnessPin": pins["harnessPin"], "rubricPin": pins["rubricPin"],
        "tracePin": "e".repeat(64),
    });
    let bad = user.call(c.id(), "submitVerdict")
        .args_json(json!({"marketId": mid, "claimId": cid, "verdict": "accept", "conf": 95,
            "oraclePubkey": seat_pk, "verdictSig": sig, "verdictPins": bad_pins}))
        .deposit(NearToken::from_yoctonear(VERDICT_STAKE))
        .gas(Gas::from_tgas(200)).transact().await.unwrap();
    assert!(bad.is_failure(), "tracePin mismatch must invalidate the v2 signature");

    let tally = call(&user, &c, "submitVerdict",
        json!({"marketId": mid, "claimId": cid, "verdict": "accept", "conf": 95,
            "oraclePubkey": seat_pk, "verdictSig": sig, "verdictPins": pins}), VERDICT_STAKE).await;
    assert_eq!(tally["acceptVotes"], json!(1));
    let verdicts: Value = view(&c, "getVerdicts", json!({"marketId": mid})).await;
    assert_eq!(verdicts["votes"][seat_pk.clone()]["pins"]["tracePin"], json!("f".repeat(64)));

    call(c.as_account(), &c, "revokeJudgeCertifier", json!({"pubkey": certifier_pk}), 0).await;
    let after_revoke = user.call(c.id(), "submitVerdict")
        .args_json(json!({"marketId": mid, "claimId": cid, "verdict": "reject", "conf": 95,
            "oraclePubkey": seat_pk, "verdictSig": sig, "verdictPins": pins}))
        .deposit(NearToken::from_yoctonear(0))
        .gas(Gas::from_tgas(200)).transact().await.unwrap();
    assert!(after_revoke.is_failure(), "revoked certifier must invalidate the seat");
}

#[tokio::test]
async fn noncommercial_or_bad_signature_certificate_rejected() {
    let (_w, c, user) = sandbox().await;
    let certifier_key = signing_key(7);
    let seat_key = signing_key(9);
    let certifier_pk = pk_hex(&certifier_key);
    let seat_pk = pk_hex(&seat_key);
    call(c.as_account(), &c, "registerJudgeCertifier", json!({"pubkey": certifier_pk}), NEAR / 20).await;
    reg_oracle(&user, &c, &seat_pk).await;
    let mut nc = test_cert(&seat_pk, &certifier_pk);
    nc["model"]["artifact_license"] = json!("CC-BY-NC-4.0");
    let nc = sign_cert(nc, &certifier_key);
    let out = user.call(c.id(), "registerOracleModelV2")
        .args_json(json!({"oraclePubkey": seat_pk, "certification": nc}))
        .deposit(NearToken::from_yoctonear(NEAR / 10)).gas(Gas::from_tgas(200))
        .transact().await.unwrap();
    assert!(out.is_failure(), "non-commercial artifact license must revert");

    let mut other = test_cert(&seat_pk, &certifier_pk);
    other["model"]["artifact_license"] = json!("other");
    let other = sign_cert(other, &certifier_key);
    let out = user.call(c.id(), "registerOracleModelV2")
        .args_json(json!({"oraclePubkey": seat_pk, "certification": other}))
        .deposit(NearToken::from_yoctonear(NEAR / 10)).gas(Gas::from_tgas(200))
        .transact().await.unwrap();
    assert!(out.is_failure(), "unresolved other artifact license must revert");

    let mut incomplete = test_cert(&seat_pk, &certifier_pk);
    incomplete["evaluation"].as_object_mut().unwrap().remove("tpr");
    let incomplete = sign_cert(incomplete, &certifier_key);
    let out = user.call(c.id(), "registerOracleModelV2")
        .args_json(json!({"oraclePubkey": seat_pk, "certification": incomplete}))
        .deposit(NearToken::from_yoctonear(NEAR / 10)).gas(Gas::from_tgas(200))
        .transact().await.unwrap();
    assert!(out.is_failure(), "schema-incomplete certificate must revert");

    let mut bad = sign_cert(test_cert(&seat_pk, &certifier_pk), &certifier_key);
    bad["seat_pubkey"] = json!(seat_pk); // semantic no-op, then corrupt the signature bytes
    bad["signature"] = json!("00".repeat(64));
    let out = user.call(c.id(), "registerOracleModelV2")
        .args_json(json!({"oraclePubkey": seat_pk, "certification": bad}))
        .deposit(NearToken::from_yoctonear(NEAR / 10)).gas(Gas::from_tgas(200))
        .transact().await.unwrap();
    assert!(out.is_failure(), "bad certifier signature must revert");
}

/// THE compat proof: import the live testnet contract's actual state into
/// sandbox and serve it through the Rust binary — markets, oracles, claims.
#[tokio::test]
#[ignore = "requires network + archival testnet RPC"]
async fn live_state_reads_through_rust_binary() {
    let testnet = near_workspaces::testnet_archival().await.unwrap();
    let worker = near_workspaces::sandbox().await.unwrap();
    let contract = worker
        .import_contract(&"wide-mkt-11561.testnet".parse().unwrap(), &testnet)
        .with_data()
        .initial_balance(NearToken::from_near(10))
        .transact()
        .await
        .unwrap();
    let all: Value = contract.view("listAll").args_json(json!({"limit": 200})).await.unwrap().json().unwrap();
    assert!(all.as_array().unwrap().len() >= 29, "expected live markets, got {all}");
    let oracles: Value = contract.view("listOracles").await.unwrap().json().unwrap();
    assert!(oracles.as_array().unwrap().len() >= 4, "expected live oracle seats");
    let cfg: Value = contract.view("getConfig").await.unwrap().json().unwrap();
    assert_eq!(cfg["feeSink"], json!("wide-mkt-11561.testnet"));
}

// helpers that need explicit deps
use sha2::Digest;

#[tokio::test]
async fn expired_refund_frozen_by_open_dispute() {
    let (_w, c, user) = sandbox().await;
    // deadline "1" ns is trivially expired at any sandbox block timestamp.
    let mid = make_market(&user, &c, json!({"deadline": "1"})).await;
    let cid = ship(&user, &c, &mid, "h1").await;
    call(&user, &c, "dispute",
        json!({"marketId": mid, "claimId": cid, "evidenceCid": "ipfs://e"}),
        NEAR / 10).await;
    // expired + open dispute → refund must revert; otherwise the dispute
    // would be stranded unresolvable with the funds already gone.
    let rf = user
        .call(c.id(), "refund")
        .args_json(json!({"marketId": mid}))
        .gas(Gas::from_tgas(200))
        .transact()
        .await
        .unwrap();
    assert!(rf.is_failure(), "expired refund must freeze on open dispute");
    // arbitration is still possible — market never left "open".
    let ruled = c.as_account()
        .call(c.id(), "resolveDispute")
        .args_json(json!({"marketId": mid, "claimId": cid, "ruling": "refund"}))
        .gas(Gas::from_tgas(200))
        .transact()
        .await
        .unwrap();
    assert!(ruled.is_success(), "arbitrator refund ruling must resolve");
    let m: Value = view(&c, "getMarket", json!({"marketId": mid})).await;
    assert_eq!(m["status"], "refunded");
    assert_eq!(m["arbitrated"], json!(true));
}

#[tokio::test]
async fn expired_refund_works_without_dispute() {
    let (_w, c, user) = sandbox().await;
    let mid = make_market(&user, &c, json!({"deadline": "1"})).await;
    let rf = call(&user, &c, "refund", json!({"marketId": mid}), 0).await;
    assert_eq!(rf["status"], "expired");
    let m: Value = view(&c, "getMarket", json!({"marketId": mid})).await;
    assert_eq!(m["status"], "expired");
}
