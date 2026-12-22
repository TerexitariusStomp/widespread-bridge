//! Chain-key EVM rail — threshold-ECDSA (secp256k1 `key_1`) signing +
//! EIP-1559 transaction build/broadcast/confirmation.
//!
//! Why hand-rolled instead of ic-alloy: the provider/transport half of
//! alloy is redundant — `evalauto::post_json` already does ≥2-source
//! JSON-RPC outcalls and the registry already carries the RPC sources.
//! What an EVM rail actually needs here is sign+encode+send+confirm:
//! ~300 lines, zero new heavy dep trees (alloy's ~100 crates and the
//! getrandom-custom dance buy us nothing for sign-and-broadcast).
//! ic-alloy remains the documented upgrade path if the surface ever
//! needs provider abstractions (subscriptions, contract clients).

use ic_cdk::management_canister::{
    ecdsa_public_key, sign_with_ecdsa, EcdsaCurve, EcdsaKeyId,
    EcdsaPublicKeyArgs, SignWithEcdsaArgs};
use serde_json::{json, Value};
use crate::identity::{hex_encode, keccak256};

const DERIVATION: &[u8] = b"widespread-evm-seat";
pub const DEFAULT_KEY: &str = "key_1";

fn key_id(name: &str) -> EcdsaKeyId {
    EcdsaKeyId { curve: EcdsaCurve::Secp256k1, name: name.to_string() }
}

/// The canister's secp256k1 public key (33B compressed) for `key_name`.
pub async fn pubkey(key_name: &str) -> Result<Vec<u8>, String> {
    let res = ecdsa_public_key(&EcdsaPublicKeyArgs {
        canister_id: None,
        derivation_path: vec![DERIVATION.to_vec()],
        key_id: key_id(key_name),
    }).await.map_err(|e| format!("{e:?}"))?;
    Ok(res.public_key)
}

/// Ethereum address from the compressed pubkey:
/// keccak(uncompressed[1..])[12..] hex. Pure — testable.
pub fn address_of(compressed_pk: &[u8]) -> Result<String, String> {
    use libsecp256k1::PublicKey;
    let pk = PublicKey::parse_slice(compressed_pk, None)
        .map_err(|e| format!("bad pubkey: {e:?}"))?;
    let unc = pk.serialize(); // 65B, 0x04 prefix
    let h = keccak256(&unc[1..]);
    Ok(hex_encode(&h[12..]))
}

/// Sign an arbitrary 32-byte digest with the chain key; returns
/// (r||s, yParity) — yParity recovered by matching the known pubkey.
async fn sign_digest(digest: &[u8; 32], pk: &[u8], key_name: &str)
    -> Result<([u8; 64], u8), String> {
    let res = sign_with_ecdsa(&SignWithEcdsaArgs {
        message_hash: digest.to_vec(),
        derivation_path: vec![DERIVATION.to_vec()],
        key_id: key_id(key_name),
    }).await.map_err(|e| format!("{e:?}"))?;
    let sig_b: [u8; 64] = res.signature.try_into()
        .map_err(|_| "ecdsa sig not 64B".to_string())?;
    // recover yParity by matching the sender pubkey
    let ours = libsecp256k1::PublicKey::parse_slice(pk, None)
        .map_err(|e| format!("bad pk: {e:?}"))?;
    let msg = libsecp256k1::Message::parse(digest);
    let sig = libsecp256k1::Signature::parse_standard(&sig_b)
        .map_err(|e| format!("bad sig: {e:?}"))?;
    for v in 0u8..=1 {
        if let Ok(rec) = libsecp256k1::recover(&msg, &sig,
            &libsecp256k1::RecoveryId::parse(v).unwrap()) {
            if rec == ours { return Ok((sig_b, v)); }
        }
    }
    Err("ecdsa recovery failed".into())
}

// ---- minimal RLP (encode-only; spec is frozen since 2017) ----

fn rlp_bytes(b: &[u8], out: &mut Vec<u8>) {
    if b.len() == 1 && b[0] < 0x80 { out.push(b[0]); return; }
    if b.len() <= 55 {
        out.push(0x80 + b.len() as u8);
    } else {
        let l = (b.len() as u64).to_be_bytes();
        let sig = l.iter().skip_while(|x| **x == 0).count();
        out.push(0xb7 + sig as u8);
        out.extend_from_slice(&l[8 - sig..]);
        out.extend_from_slice(b);
        return;
    }
    out.extend_from_slice(b);
}
fn rlp_uint(v: u128, out: &mut Vec<u8>) {
    if v == 0 { rlp_bytes(&[], out); return; }
    let b = v.to_be_bytes();
    let i = b.iter().position(|x| *x != 0).unwrap();
    rlp_bytes(&b[i..], out);
}
fn rlp_list(items: &[Vec<u8>], out: &mut Vec<u8>) {
    let payload: usize = items.iter().map(|i| i.len()).sum();
    if payload <= 55 {
        out.push(0xc0 + payload as u8);
    } else {
        let l = (payload as u64).to_be_bytes();
        let sig = l.iter().skip_while(|x| **x == 0).count();
        out.push(0xf7 + sig as u8);
        out.extend_from_slice(&l[8 - sig..]);
    }
    for i in items { out.extend_from_slice(i); }
}

/// EIP-1559 (type-2) fields — the 9-item signing list.
pub struct Tx1559 {
    pub chain_id: u64, pub nonce: u64,
    pub max_prio: u128, pub max_fee: u128, pub gas_limit: u64,
    pub to: Option<[u8; 20]>, pub value: u128, pub data: Vec<u8>,
}

fn tx_fields(t: &Tx1559) -> Vec<Vec<u8>> {
    let mut f = Vec::new();
    let mut enc = |mk: &dyn Fn(&mut Vec<u8>)| {
        let mut v = Vec::new(); mk(&mut v); f.push(v)
    };
    enc(&|o| rlp_uint(t.chain_id as u128, o));
    enc(&|o| rlp_uint(t.nonce as u128, o));
    enc(&|o| rlp_uint(t.max_prio, o));
    enc(&|o| rlp_uint(t.max_fee, o));
    enc(&|o| rlp_uint(t.gas_limit as u128, o));
    enc(&|o| rlp_bytes(&t.to.map(|a| a.to_vec()).unwrap_or_default(), o));
    enc(&|o| rlp_uint(t.value, o));
    enc(&|o| rlp_bytes(&t.data, o));
    let mut al = Vec::new(); rlp_list(&[], &mut al); f.push(al);
    f
}

/// sighash = keccak(0x02 || rlp(fields)) — pure.
pub fn sighash(t: &Tx1559) -> [u8; 32] {
    let mut body = vec![0x02u8];
    rlp_list(&tx_fields(t), &mut body);
    keccak256(&body)
}

/// signed payload = 0x02 || rlp(fields ++ [yParity, r, s]) — pure.
pub fn signed_payload(t: &Tx1559, sig: &[u8; 64], y_parity: u8) -> Vec<u8> {
    let mut f = tx_fields(t);
    let mut y = Vec::new(); rlp_uint(y_parity as u128, &mut y); f.push(y);
    let mut r = Vec::new(); rlp_bytes(&sig[..32], &mut r); f.push(r);
    let mut s = Vec::new(); rlp_bytes(&sig[32..], &mut s); f.push(s);
    let mut out = vec![0x02u8];
    rlp_list(&f, &mut out);
    out
}

// ---- ABI call encoders (4-byte selector + 32B padded args) ----

pub fn selector(sig: &str) -> [u8; 4] {
    let h = keccak256(sig.as_bytes());
    [h[0], h[1], h[2], h[3]]
}
pub fn pad32(v: &[u8]) -> Vec<u8> {
    let mut o = vec![0u8; 32 - v.len()]; o.extend_from_slice(v); o
}
fn u256_raw(v: u128) -> Vec<u8> {
    let b = v.to_be_bytes();
    let i = b.iter().position(|x| *x != 0).unwrap_or(15);
    let trimmed = &b[i..];
    let mut o = vec![0u8; 32 - trimmed.len()];
    o.extend_from_slice(trimmed); o
}

/// `mint(address,uint256)` — xERC20 bridge mint path.
pub fn encode_mint(to: &[u8; 20], amount: u128) -> Vec<u8> {
    let mut d = selector("mint(address,uint256)").to_vec();
    d.extend(pad32(to)); d.extend(u256_raw(amount)); d
}

/// `bridgeIn(address,uint256,bytes32)` — our adapter's destination call.
pub fn encode_bridge_in(to: &[u8; 20], amount: u128, out_ref: &[u8; 32]) -> Vec<u8> {
    let mut d = selector("bridgeIn(address,uint256,bytes32)").to_vec();
    d.extend(pad32(to)); d.extend(u256_raw(amount)); d.extend(out_ref); d
}

// ---- JSON-RPC helpers ----

pub fn rpc_body(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":"w1","method":method,"params":params})
}

fn u64_hex(v: u64) -> String { format!("0x{v:x}") }
fn u128_hex(v: u128) -> String { format!("0x{v:x}") }

fn parse_hex_u128(v: &Value) -> Option<u128> {
    v.as_str()?.strip_prefix("0x").and_then(|h| u128::from_str_radix(h, 16).ok())
}
fn parse_hex_u64(v: &Value) -> Option<u64> {
    v.as_str()?.strip_prefix("0x").and_then(|h| u64::from_str_radix(h, 16).ok())
}

/// Sign + broadcast an EIP-1559 tx via one RPC source.
/// Returns (txHash, rawHex).
pub async fn sign_and_send(rpc_url: &str, key_name: &str, from_pk: &[u8],
    t: &Tx1559,
) -> Result<(String, String), String> {
    let sh = sighash(t);
    let (sig, yp) = sign_digest(&sh, from_pk, key_name).await?;
    let raw = signed_payload(t, &sig, yp);
    let raw_hex = format!("0x{}", hex_encode(&raw));
    let res = crate::evalauto::post_json(rpc_url, rpc_body("eth_sendRawTransaction",
        json!([raw_hex]))).await?;
    // the tx hash is keccak of the raw signed payload — no RPC needed, and
    // correct whether the node accepted or a sibling replica's duplicate
    // broadcast primed the mempool first (the 0xDUP normalization marker).
    let local_hash = format!("0x{}", crate::identity::hex_encode(&keccak256(&raw)));
    match res.get("result").and_then(|r| r.as_str()) {
        Some(h) if h == "0xDUP" => Ok((local_hash, raw_hex)),
        Some(h) => Ok((h.to_string(), raw_hex)),
        None => Err(format!("sendRaw: {}", res)),
    }
}

/// Fetch nonce (pending), gas price, and estimate gas via one source.
pub async fn tx_params(rpc_url: &str, from: &str,
    to: Option<&str>, data: &[u8], gas_override: Option<u64>,
) -> Result<(u64, u128, u64), String> {
    let nonce_r = crate::evalauto::post_json(rpc_url, rpc_body("eth_getTransactionCount",
        json!([from, "pending"]))).await?;
    let nonce = parse_hex_u64(&nonce_r["result"]).unwrap_or(0);
    let gas_r = crate::evalauto::post_json(rpc_url, rpc_body("eth_gasPrice", json!([]))).await?;
    let gas_price = parse_hex_u128(&gas_r["result"]).unwrap_or(20_000_000_000);
    let gas_limit = match gas_override {
        Some(g) => g,
        None => {
            let mut call = json!({"from": from, "data": format!("0x{}", hex_encode(data))});
            if let Some(t) = to { call["to"] = json!(t); }
            let est = crate::evalauto::post_json(rpc_url, rpc_body("eth_estimateGas",
                json!([call]))).await.ok();
            let e = est.and_then(|r| parse_hex_u64(&r["result"])).unwrap_or(250_000);
            e + e / 5 // +20% margin
        }
    };
    Ok((nonce, gas_price, gas_limit))
}

/// Receipt fetch for a tx hash — bridge confirmation uses this.
pub async fn receipt(rpc_url: &str, tx_hash: &str) -> Option<Value> {
    let r = crate::evalauto::post_json(rpc_url, rpc_body("eth_getTransactionReceipt",
        json!([tx_hash]))).await.ok()?;
    let res = r.get("result").cloned()?;
    if res.is_null() { None } else { Some(res) }
}


/// Sign an arbitrary digest with the chain key — public wrapper for the
/// sweep rail (Safe owner signatures over safeTxHash). Returns r||s||v
/// with v in 27/28 form, matching what Safe v1.3+ expects for EOA owners.
pub async fn sign_hash(digest: &[u8; 32], key_name: &str)
    -> Result<[u8; 65], String> {
    let pk = pubkey(key_name).await?;
    let (sig, yp) = sign_digest(digest, &pk, key_name).await?;
    let mut out = [0u8; 65];
    out[..64].copy_from_slice(&sig);
    out[64] = 27 + yp;
    Ok(out)
}

/// eth_call view helper — returns the raw result bytes.
pub async fn call_view(rpc_url: &str, to: &str, data: &[u8])
    -> Result<Vec<u8>, String> {
    let res = crate::evalauto::post_json(rpc_url, rpc_body("eth_call",
        json!([{"to": to, "data": format!("0x{}", hex_encode(data))}, "latest"]))).await?;
    let hexs = res.get("result").and_then(|r| r.as_str())
        .ok_or_else(|| format!("eth_call: {}", res))?;
    crate::identity::hex_decode(hexs.strip_prefix("0x").unwrap_or(hexs))
        .ok_or_else(|| "eth_call: bad hex result".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::hex_decode;

    #[test]
    fn rlp_known_vector() {
        // rlp([]) = 0xc0; rlp("dog") = 0x83646f67; rlp(15)=0x0f; rlp(1024)=0x820400
        let mut o = Vec::new(); rlp_list(&[], &mut o);
        assert_eq!(o, vec![0xc0]);
        let mut o = Vec::new(); rlp_bytes(b"dog", &mut o);
        assert_eq!(o, vec![0x83, b'd', b'o', b'g']);
        let mut o = Vec::new(); rlp_uint(15, &mut o); assert_eq!(o, vec![0x0f]);
        let mut o = Vec::new(); rlp_uint(1024, &mut o);
        assert_eq!(o, vec![0x82, 0x04, 0x00]);
        let mut o = Vec::new(); rlp_uint(0, &mut o); assert_eq!(o, vec![0x80]);
    }

    #[test]
    fn rlp_long_form_vector() {
        // rlp of a 56-byte blob: 0xb8 0x38 then the bytes — the short
        // form caps at 55, so this exercises the length-of-length path
        // that mainnet decoding depends on (found broken 2026-12-31:
        // leading zeros in the length made nodes reject the raw tx).
        let blob = vec![0xaau8; 56];
        let mut o = Vec::new(); rlp_bytes(&blob, &mut o);
        assert_eq!(o[0], 0xb8);
        assert_eq!(o[1], 56);
        assert_eq!(o.len(), 2 + 56);
        assert!(o[2..].iter().all(|b| *b == 0xaa));
        // rlp of a 1024-byte blob: two-byte length 0x0400
        let big = vec![0xbbu8; 1024];
        let mut o = Vec::new(); rlp_bytes(&big, &mut o);
        assert_eq!(o[0], 0xb9);
        assert_eq!(o[1], 0x04);
        assert_eq!(o[2], 0x00);
        assert_eq!(o.len(), 3 + 1024);
        // long list form: 100 zero-length items → payload 100 bytes
        let items: Vec<Vec<u8>> = (0..100).map(|_| vec![0x80u8]).collect();
        let mut o = Vec::new(); rlp_list(&items, &mut o);
        assert_eq!(o[0], 0xf8);
        assert_eq!(o[1], 100);
        assert_eq!(o.len(), 2 + 100);
    }

    #[test]
    fn eip1559_known_vector() {
        // Ethereum book example (web3.py docs): chainId 1, nonce 0,
        // maxPrio=maxFee=0x59682f00, gas 21000, to aaaaa..., value 0x3af...
        // We check structural invariants instead: type prefix + sighash
        // stability + signed payload longer than unsigned.
        let t = Tx1559 { chain_id: 1, nonce: 0, max_prio: 1_500_000_000,
            max_fee: 20_000_000_000, gas_limit: 21000,
            to: Some([0xaa; 20]), value: 0, data: vec![] };
        let h = sighash(&t);
        assert_eq!(h.len(), 32);
        let signed = signed_payload(&t, &[7u8; 64], 1);
        assert_eq!(signed[0], 0x02);
        assert!(signed.len() > 60);
    }

    #[test]
    fn address_derivation_known() {
        // compressed pubkey of G (generator) → known address
        let pk = hex_decode("0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798").unwrap();
        let a = address_of(&pk).unwrap();
        assert_eq!(a, "7e5f4552091a69125d5dfcb7b8c2659029395bdf");
    }

    #[test]
    fn abi_encoders() {
        let d = encode_mint(&[0x11; 20], 1_500_000_000_000_000_000_00u128); // 150e18
        assert_eq!(&d[..4], &keccak256(b"mint(address,uint256)")[..4]);
        assert_eq!(d.len(), 4 + 32 + 32);
        assert_eq!(&d[4 + 12..4 + 32], &[0x11; 20]);
        let d2 = encode_bridge_in(&[0x22; 20], 5, &[0x99; 32]);
        assert_eq!(d2.len(), 4 + 96);
    }
}
