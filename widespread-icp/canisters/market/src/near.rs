// NEAR rail driver — the dual-home oracle seat.
//
// The canister's tSchnorr ed25519 chain key is added as a function-call
// access key on a NEAR account (one-time, account-side op). From then on
// this canister builds + signs + broadcasts real NEAR transactions:
// submitVerdict/release on the deployed market contract. No operator
// holds the key — subnet consensus does.
//
// borsh layout handwritten per near-primitives:
//   Transaction{signer_id:str, public_key:enum{0=ed25519,32B},
//               nonce:u64, receiver_id:str, block_hash:32B,
//               actions:vec<Action{2=FunctionCall{method:str,args:bytes,gas:u64,deposit:u128}}>}
//   SignedTransaction{transaction, signature:enum{0=ed25519,64B}}
//   sig = ed25519(sha256(tx_borsh))

use ic_cdk::management_canister::{
    http_request, schnorr_public_key, sign_with_schnorr, HttpHeader, HttpMethod,
    HttpRequestArgs, SchnorrAlgorithm, SchnorrKeyId, SchnorrPublicKeyArgs,
    SignWithSchnorrArgs,
};
use serde_json::{json, Value};

pub const DEFAULT_KEY: &str = "key_1";
const DERIVATION: &[u8] = b"widespread-near-oracle-seat";

fn key_id(name: &str) -> SchnorrKeyId {
    SchnorrKeyId { algorithm: SchnorrAlgorithm::Ed25519, name: name.to_string() }
}

/// The seat's ed25519 public key, hex + NEAR "ed25519:<b58>" form.
pub async fn seat_public_key(key_name: Option<String>) -> Result<(Vec<u8>, String), String> {
    let res = schnorr_public_key(&SchnorrPublicKeyArgs {
        canister_id: None,
        derivation_path: vec![DERIVATION.to_vec()],
        key_id: key_id(&key_name.unwrap_or_else(|| DEFAULT_KEY.to_string())),
    }).await.map_err(|e| format!("{e:?}"))?;
    let pk = res.public_key;
    let b58 = format!("ed25519:{}", bs58::encode(&pk).into_string());
    Ok((pk, b58))
}

/// Generic ed25519 chain-key signature over arbitrary bytes.
pub async fn seat_sign(message: &[u8], key_name: Option<String>) -> Result<Vec<u8>, String> {
    let res = sign_with_schnorr(&SignWithSchnorrArgs {
        message: message.to_vec(),
        derivation_path: vec![DERIVATION.to_vec()],
        key_id: key_id(&key_name.unwrap_or_else(|| DEFAULT_KEY.to_string())),
        aux: None,
    }).await.map_err(|e| format!("{e:?}"))?;
    Ok(res.signature)
}

// ---- minimal borsh ----

fn b_str(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}
fn b_bytes(b: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
}

/// borsh-serialized NEAR transaction.
fn tx_borsh(signer: &str, pubkey: &[u8; 32], nonce: u64, receiver: &str,
    block_hash: &[u8; 32], method: &str, args: &[u8], gas: u64, deposit: u128,
) -> Vec<u8> {
    let mut o = Vec::new();
    b_str(signer, &mut o);
    o.push(0u8); // KeyType::ED25519
    o.extend_from_slice(pubkey);
    o.extend_from_slice(&nonce.to_le_bytes());
    b_str(receiver, &mut o);
    o.extend_from_slice(block_hash);
    o.extend_from_slice(&1u32.to_le_bytes()); // one action
    o.extend_from_slice(&2u8.to_le_bytes());  // Action::FunctionCall
    b_str(method, &mut o);
    b_bytes(args, &mut o);
    o.extend_from_slice(&gas.to_le_bytes());
    o.extend_from_slice(&deposit.to_le_bytes());
    o
}

fn signed_tx_borsh(tx: &[u8], signature: &[u8; 64]) -> Vec<u8> {
    let mut o = tx.to_vec();
    o.push(0u8); // Signature::ED25519
    o.extend_from_slice(signature);
    o
}

// ---- NEAR JSON-RPC via HTTPS outcalls ----

async fn rpc(rpc_url: &str, body: Value) -> Result<Value, String> {
    let args = HttpRequestArgs {
        url: rpc_url.to_string(),
        max_response_bytes: Some(16 * 1024),
        method: HttpMethod::POST,
        headers: vec![HttpHeader {
            name: "content-type".into(), value: "application/json".into() }],
        body: Some(serde_json::to_vec(&body).unwrap()),
        transform: Some(ic_cdk::management_canister::transform_context_from_query("transformOutcall".into(), vec![])),
    };
    let res = http_request(&args).await.map_err(|e| format!("{e:?}"))?;
    serde_json::from_slice(&res.body).map_err(|e| format!("bad rpc json: {e}"))
}

pub async fn access_key_nonce(rpc_url: &str, account: &str, pubkey_b58: &str)
    -> Result<u64, String>
{
    let r = rpc(rpc_url, json!({
        "jsonrpc": "2.0", "id": "w1", "method": "query",
        "params": {"request_type": "view_access_key", "finality": "final",
                   "account_id": account, "public_key": pubkey_b58}})).await?;
    r.pointer("/result/nonce").and_then(|x| x.as_u64())
        .ok_or_else(|| format!("no nonce: {r}"))
}

pub async fn final_block_hash(rpc_url: &str) -> Result<[u8; 32], String> {
    let r = rpc(rpc_url, json!({
        "jsonrpc": "2.0", "id": "w1", "method": "block",
        "params": {"finality": "final"}})).await?;
    let h = r.pointer("/result/header/hash").and_then(|x| x.as_str())
        .ok_or_else(|| format!("no block hash: {r}"))?;
    let b = bs58::decode(h).into_vec().map_err(|e| format!("bad b58: {e}"))?;
    b.try_into().map_err(|_| "block hash not 32 bytes".to_string())
}

pub async fn broadcast(rpc_url: &str, signed_tx: &[u8]) -> Result<Value, String> {
    let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, signed_tx);
    rpc(rpc_url, json!({
        "jsonrpc": "2.0", "id": "w1", "method": "broadcast_tx_commit",
        "params": [b64]})).await
}

/// Full flow: fetch nonce+blockhash (if not supplied), build, sign,
/// broadcast a FunctionCall to the deployed NEAR market contract.
#[allow(clippy::too_many_arguments)]
pub async fn near_call(
    rpc_url: &str, signer_account: &str, contract: &str,
    method: &str, args_json: &Value,
    gas_tgas: u64, deposit_yocto: u128,
    nonce: Option<u64>, block_hash: Option<[u8; 32]>, key_name: Option<String>,
) -> Result<Value, String> {
    let (pk, pk_b58) = seat_public_key(key_name.clone()).await?;
    let nonce = match nonce {
        Some(n) => n + 1,
        None => access_key_nonce(rpc_url, signer_account, &pk_b58).await? + 1,
    };
    let bh = match block_hash {
        Some(b) => b,
        None => final_block_hash(rpc_url).await?,
    };
    let mut pk32 = [0u8; 32];
    if pk.len() != 32 { return Err(format!("ed25519 key {} bytes", pk.len())); }
    pk32.copy_from_slice(&pk);
    let args = serde_json::to_vec(args_json).unwrap();
    let tx = tx_borsh(signer_account, &pk32, nonce, contract, &bh,
        method, &args, gas_tgas * 1_000_000_000_000, deposit_yocto);
    let h: [u8; 32] = sha2::Sha256::digest(&tx).into();
    let sig = seat_sign(&h, key_name).await?;
    let mut sig64 = [0u8; 64];
    if sig.len() != 64 { return Err(format!("sig {} bytes", sig.len())); }
    sig64.copy_from_slice(&sig);
    let signed = signed_tx_borsh(&tx, &sig64);
    broadcast(rpc_url, &signed).await
}

use sha2::Digest;
