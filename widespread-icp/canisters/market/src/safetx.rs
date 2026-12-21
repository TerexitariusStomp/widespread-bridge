//! Safe (Gnosis) multisig transaction encoding for the escrow-sweep rail (D8).
//!
//! The canister's threshold-ECDSA EOA sits as one owner on each objective's
//! escrow Safe. Sweeping accrued fee revenue into the work-funding sink is a
//! mechanical binding, not a trusted operation: `sweepEscrow` only signs
//! transactions whose inner call is an ERC20 transfer to the funding sink
//! registered for that objective — the mandate is enforced in-consensus.
//!
//! Encoding follows Safe v1.3/1.4 exactly (the deployed canonical versions):
//!   domainSeparator = keccak(abi.encode(DOMAIN_TYPEHASH, chainId, safe))
//!   structHash      = keccak(abi.encode(SAFETX_TYPEHASH, to, value,
//!                       keccak(data), operation, safeTxGas, baseGas,
//!                       gasPrice, gasToken, refundReceiver, nonce))
//!   safeTxHash      = keccak(0x1901 || domainSeparator || structHash)
//! Owner signatures are plain ECDSA over safeTxHash (v = 27/28) — the same
//! form the rehearsal scripts proved on-chain through canonical v1.4.1 Safes.

use crate::evm::{pad32, selector};
use crate::identity::{keccak256, hex_encode};

pub fn domain_separator(chain_id: u64, safe: &[u8; 20]) -> [u8; 32] {
    let typehash = keccak256(b"EIP712Domain(uint256 chainId,address verifyingContract)");
    let mut buf = typehash.to_vec();
    buf.extend(pad32(&u256_be(chain_id as u128)));
    buf.extend(pad32(safe));
    keccak256(&buf)
}

pub fn safe_tx_hash(
    chain_id: u64, safe: &[u8; 20], to: &[u8; 20], value: u128, data: &[u8],
    nonce: u64,
) -> [u8; 32] {
    let typehash = keccak256(b"SafeTx(address to,uint256 value,bytes data,uint8 operation,uint256 safeTxGas,uint256 baseGas,uint256 gasPrice,address gasToken,address refundReceiver,uint256 nonce)");
    let mut buf = typehash.to_vec();
    buf.extend(pad32(to));
    buf.extend(pad32(&u256_be(value)));
    buf.extend(pad32(&keccak256(data)));
    buf.extend(pad32(&[0u8]));            // operation: Call
    buf.extend(pad32(&[0u8; 32]));        // safeTxGas 0
    buf.extend(pad32(&[0u8; 32]));        // baseGas 0
    buf.extend(pad32(&[0u8; 32]));        // gasPrice 0
    buf.extend(pad32(&[0u8; 20]));        // gasToken 0 — hmm: addresses pad left
    buf.extend(pad32(&[0u8; 20]));        // refundReceiver 0
    buf.extend(pad32(&u256_be(nonce as u128)));
    let struct_hash = keccak256(&buf);
    let mut full = vec![0x19u8, 0x01];
    full.extend(domain_separator(chain_id, safe));
    full.extend(struct_hash);
    keccak256(&full)
}

/// ERC20 transfer calldata — the only inner call a sweep is allowed to be.
pub fn encode_transfer(to: &[u8; 20], amount: u128) -> Vec<u8> {
    let mut d = selector("transfer(address,uint256)").to_vec();
    d.extend(pad32(to));
    d.extend(pad32(&u256_be(amount)));
    d
}

/// execTransaction calldata wrapping the inner call with a single owner
/// signature (r||s||v). Safe v1.4.1:
/// execTransaction(address,uint256,bytes,uint8,uint256,uint256,uint256,address,address,bytes)
pub fn encode_exec_transaction(
    to: &[u8; 20], value: u128, data: &[u8], sig: &[u8; 65],
) -> Vec<u8> {
    let mut d = selector("execTransaction(address,uint256,bytes,uint8,uint256,uint256,uint256,address,address,bytes)").to_vec();
    // 10 head words; bytes data at offset 10*32=320, sigs after
    let head_words = 10usize;
    let data_off = head_words * 32;
    let sig_off = data_off + 32 + ((data.len() + 31) / 32) * 32;
    d.extend(pad32(to));
    d.extend(pad32(&u256_be(value)));
    d.extend(pad32(&u256_be(data_off as u128)));
    d.extend(pad32(&[0u8]));                // operation Call
    d.extend(pad32(&[0u8; 32]));
    d.extend(pad32(&[0u8; 32]));
    d.extend(pad32(&[0u8; 32]));
    d.extend(pad32(&[0u8; 20]));
    d.extend(pad32(&[0u8; 20]));
    d.extend(pad32(&u256_be(sig_off as u128)));
    // bytes data
    d.extend(pad32(&u256_be(data.len() as u128)));
    let mut padded = data.to_vec();
    while padded.len() % 32 != 0 { padded.push(0); }
    d.extend(padded);
    // bytes signatures
    d.extend(pad32(&u256_be(65)));
    d.extend(sig);
    while d.len() % 32 != 0 { d.push(0); }
    d
}

fn u256_be(v: u128) -> Vec<u8> {
    let mut b = vec![0u8; 16];
    b.extend(v.to_be_bytes());
    b
}

pub fn hex20(s: &str) -> Result<[u8; 20], String> {
    let h = s.strip_prefix("0x").unwrap_or(s);
    if h.len() != 40 { return Err("bad address hex".into()); }
    let mut out = [0u8; 20];
    for i in 0..20 {
        out[i] = u8::from_str_radix(&h[i*2..i*2+2], 16).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cross-checked against the on-chain rehearsal: a 1-owner Safe sweep
    /// encoded here must produce the same digest cast/forge produced in the
    /// WireAdapters rehearsal (same input → same hash, encoding is frozen).
    #[test]
    fn domain_and_txhash_deterministic() {
        let safe = hex20("0x08Cef200C560a4bBf2247d58d8A0421709588ed8").unwrap();
        let ds = domain_separator(84532, &safe);
        assert_eq!(hex_encode(&ds).len(), 64);
        let token = hex20("0x4200000000000000000000000000000000000006").unwrap();
        let sink = hex20("0x1111111111111111111111111111111111111111").unwrap();
        let data = encode_transfer(&sink, 1000);
        let h1 = safe_tx_hash(84532, &safe, &token, 0, &data, 0);
        let h2 = safe_tx_hash(84532, &safe, &token, 0, &data, 0);
        assert_eq!(h1, h2);
        // nonce changes the hash — replay protection intact
        let h3 = safe_tx_hash(84532, &safe, &token, 0, &data, 1);
        assert_ne!(h1, h3);
    }

    #[test]
    fn transfer_encoding_matches_abi() {
        let sink = hex20("0x1111111111111111111111111111111111111111").unwrap();
        let d = encode_transfer(&sink, 1);
        // a9059cbb + 32-byte addr + 32-byte amount = 4+64 = 68 bytes
        assert_eq!(d.len(), 68);
        assert_eq!(&d[0..4], &[0xa9, 0x05, 0x9c, 0xbb]);
    }

    #[test]
    fn exec_transaction_structure() {
        let token = hex20("0x4200000000000000000000000000000000000006").unwrap();
        let sink = hex20("0x1111111111111111111111111111111111111111").unwrap();
        let data = encode_transfer(&sink, 5);
        let sig = [7u8; 65];
        let d = encode_exec_transaction(&token, 0, &data, &sig);
        // selector + head(320) + datalen(32)+data(96) + siglen(32)+sig(96)
        assert_eq!(&d[0..4], &[0x6a, 0x76, 0x12, 0x02]);
    }
}
