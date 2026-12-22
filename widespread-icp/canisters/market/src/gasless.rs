//! Gasless (ERC-4337) bundler primitives — the canister as the sponsored
//! userOp rail for contribnet launch/bid flows.
//!
//! Two pure-encoding families, both byte-verified against `cast` ground
//! truth in the unit tests (same discipline as the sweep rail):
//!
//!   1. handleOps ABI encoding — the packed-userOp tuple array; the
//!      submission leg, broadcast through the shared evm_send pipeline
//!   2. EIP-712 TokenPrice digest — the quote the oracle seat signs; the
//!      margin is embedded in tokenPerNative here, off-chain, exactly as
//!      docs/GASLESS-FUNDING-DESIGN.md specifies
//!
//! The sponsorship policy is deliberately narrow at this stage: WETH-denominated
//! quotes at a fixed margin. Token-priced quotes require the pool-reading
//! price rail and land as a follow-up — the design doc stages them.

use crate::identity::keccak256;

/// v0.7+ EntryPoint handleOps selector — verified against cast.
pub fn handle_ops_selector() -> [u8; 4] {
    crate::evm::selector("handleOps((address,uint256,bytes,bytes,bytes32,uint256,bytes32,bytes,bytes)[],address)")
}

pub struct UserOp {
    pub sender: [u8; 20],
    pub nonce: u128,
    pub init_code: Vec<u8>,
    pub call_data: Vec<u8>,
    pub account_gas_limits: [u8; 32],
    pub pre_verification_gas: u128,
    pub gas_fees: [u8; 32],
    pub paymaster_and_data: Vec<u8>,
    pub signature: Vec<u8>,
}

fn word32(v: u128) -> Vec<u8> {
    let mut w = vec![0u8; 32];
    w[16..].copy_from_slice(&v.to_be_bytes());
    w
}

fn word_addr(a: &[u8; 20]) -> Vec<u8> {
    let mut w = vec![0u8; 32];
    w[12..].copy_from_slice(a);
    w
}

/// ABI tail encoding for a `bytes` member: length word + data padded to 32.
fn bytes_tail(b: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&word32(b.len() as u128));
    out.extend_from_slice(b);
    let pad = (32 - (b.len() % 32)) % 32;
    out.extend(std::iter::repeat(0u8).take(pad));
}

/// Encode one PackedUserOperation as a tuple (head with offsets + tails).
/// Offsets are relative to the tuple start; the head is 9 words (0x120).
fn encode_user_op(op: &UserOp) -> Vec<u8> {
    let head_words = 9 * 32usize;
    let mut tails: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    for member in [&op.init_code, &op.call_data, &op.paymaster_and_data, &op.signature] {
        offsets.push(head_words + tails.len());
        bytes_tail(member, &mut tails);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&word_addr(&op.sender));
    out.extend_from_slice(&word32(op.nonce));
    out.extend_from_slice(&word32(offsets[0] as u128));
    out.extend_from_slice(&word32(offsets[1] as u128));
    out.extend_from_slice(&op.account_gas_limits);
    out.extend_from_slice(&word32(op.pre_verification_gas));
    out.extend_from_slice(&op.gas_fees);
    out.extend_from_slice(&word32(offsets[2] as u128));
    out.extend_from_slice(&word32(offsets[3] as u128));
    out.extend_from_slice(&tails);
    out
}

/// Full handleOps calldata for a batch. Array element offsets are relative
/// to the byte position immediately after the array length word (verified
/// against cast ground truth).
pub fn encode_handle_ops(ops: &[UserOp], beneficiary: &[u8; 20]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&handle_ops_selector());
    out.extend_from_slice(&word32(0x40)); // ops array head at byte 0x40
    out.extend_from_slice(&word_addr(beneficiary));
    // array: length, then head of N offsets, then tuple bodies
    out.extend_from_slice(&word32(ops.len() as u128));
    let tuples: Vec<Vec<u8>> = ops.iter().map(encode_user_op).collect();
    let head_len = ops.len() * 32;
    let mut offsets = Vec::new();
    let mut cursor = head_len;
    for t in &tuples {
        offsets.push(cursor);
        cursor += t.len();
    }
    for off in &offsets {
        out.extend_from_slice(&word32(*off as u128));
    }
    for t in &tuples {
        out.extend_from_slice(t);
    }
    out
}

// ---------- EIP-712 TokenPrice quote ----------

pub fn eip712_domain_typehash() -> [u8; 32] {
    keccak256(b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)")
}

pub fn token_price_typehash() -> [u8; 32] {
    keccak256(b"TokenPrice(address token,uint48 validAfter,uint48 validUntil,uint256 tokenPerNative)")
}

/// Domain separator for ContribPaymaster("ContribPaymaster","1").
pub fn domain_separator(chain_id: u64, paymaster: &[u8; 20]) -> [u8; 32] {
    let mut enc = Vec::new();
    enc.extend_from_slice(&eip712_domain_typehash());
    enc.extend_from_slice(&keccak256(b"ContribPaymaster"));
    enc.extend_from_slice(&keccak256(b"1"));
    enc.extend_from_slice(&word32(chain_id as u128));
    enc.extend_from_slice(&word_addr(paymaster));
    keccak256(&enc)
}

/// Struct hash of TokenPrice.
pub fn token_price_struct_hash(
    token: &[u8; 20], valid_after: u64, valid_until: u64, token_per_native: u128,
) -> [u8; 32] {
    let mut enc = Vec::new();
    enc.extend_from_slice(&token_price_typehash());
    enc.extend_from_slice(&word_addr(token));
    enc.extend_from_slice(&word32(valid_after as u128));
    enc.extend_from_slice(&word32(valid_until as u128));
    enc.extend_from_slice(&word32(token_per_native));
    keccak256(&enc)
}

/// The digest the oracle seat signs: keccak256(0x1901 || domain || struct).
pub fn quote_digest(
    chain_id: u64, paymaster: &[u8; 20],
    token: &[u8; 20], valid_after: u64, valid_until: u64, token_per_native: u128,
) -> [u8; 32] {
    let mut msg = vec![0x19u8, 0x01];
    msg.extend_from_slice(&domain_separator(chain_id, paymaster));
    msg.extend_from_slice(&token_price_struct_hash(token, valid_after, valid_until, token_per_native));
    keccak256(&msg)
}

/// Assemble the paymasterData tail the userOp carries:
/// token(20) || validAfter(6) || validUntil(6) || rate(32) || sig(65)
pub fn encode_paymaster_data(
    token: &[u8; 20], valid_after: u64, valid_until: u64,
    token_per_native: u128, signature: &[u8; 65],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(token);
    out.extend_from_slice(&valid_after.to_be_bytes()[2..]); // uint48
    out.extend_from_slice(&valid_until.to_be_bytes()[2..]);
    out.extend_from_slice(&word32(token_per_native));
    out.extend_from_slice(signature);
    out
}

/// Assemble the full paymasterAndData field:
/// paymaster(20) || verificationGasLimit(16) || postOpGasLimit(16) || data
pub fn encode_paymaster_and_data(
    paymaster: &[u8; 20], verification_gas_limit: u128, post_op_gas_limit: u128, data: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(paymaster);
    out.extend_from_slice(&verification_gas_limit.to_be_bytes());
    out.extend_from_slice(&post_op_gas_limit.to_be_bytes());
    out.extend_from_slice(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(x: &str) -> Vec<u8> {
        crate::identity::hex_decode(&format!("0x{x}")).unwrap()
    }

    #[test]
    fn selector_matches_cast() {
        // cast sig "handleOps((address,uint256,bytes,bytes,bytes32,uint256,bytes32,bytes,bytes)[],address)"
        // = 0x765e827f
        assert_eq!(handle_ops_selector(), [0x76, 0x5e, 0x82, 0x7f]);
    }

    #[test]
    fn handle_ops_encoding_matches_cast_byte_exact() {
        // Ground truth generated with cast calldata (see FAIR-LAUNCH-style
        // discipline): single op, empty dynamic fields except 4-byte callData.
        let sender: [u8; 20] = h("2e234dae75c793f67a35089c9d99245e1c58470b").try_into().unwrap();
        let beneficiary: [u8; 20] = h("0000000000000000000000000000000000000b0b").try_into().unwrap();
        let mut agl = [0u8; 32];
        agl[16..].copy_from_slice(&0x30d40u128.to_be_bytes()); // both halves 0x30d40 in this fixture
        let mut gf = [0u8; 32];
        gf[16..].copy_from_slice(&0xf4240u128.to_be_bytes());
        // packed per fixture: maxPriority 0xf4240 in high half, maxFee 0x3b9aca00 in low
        let mut gf2 = [0u8; 32];
        gf2[0..16].copy_from_slice(&0xf4240u128.to_be_bytes());
        gf2[16..].copy_from_slice(&0x3b9aca00u128.to_be_bytes());
        let op = UserOp {
            sender, nonce: 0,
            init_code: vec![],
            call_data: vec![0xb6, 0x1d, 0x27, 0xf6],
            account_gas_limits: {
                let mut v = [0u8; 32];
                v[0..16].copy_from_slice(&0x30d40u128.to_be_bytes());
                v[16..].copy_from_slice(&0x30d40u128.to_be_bytes());
                v
            },
            pre_verification_gas: 50000,
            gas_fees: gf2,
            paymaster_and_data: vec![],
            signature: vec![],
        };
        let got = encode_handle_ops(&[op], &beneficiary);
        let expected = h(&CAST_HANDLE_OPS.strip_prefix("0x").unwrap_or(CAST_HANDLE_OPS));
        assert_eq!(got.len(), expected.len(), "length mismatch: got {} want {}", got.len(), expected.len());
        assert_eq!(got, expected, "handleOps encoding diverges from cast ground truth");
        // silence unused warnings for fixture scaffolding
        let _ = (agl, gf);
    }


    fn arr20(s: &str) -> [u8; 20] { h(s).try_into().unwrap() }

    #[test]
    fn quote_digest_matches_cast_byte_exact() {
        // vector: chainid 84532, paymaster 0x1111..11, WETH, validAfter 0,
        // validUntil 1740000000, rate 1.4e18 — ground truth assembled with
        // cast abi-encode + keccak piecewise (independent implementation)
        let paymaster = arr20("1111111111111111111111111111111111111111");
        let token = arr20("4200000000000000000000000000000000000006");
        let got = quote_digest(84532, &paymaster, &token, 0, 1740000000, 1_400_000_000_000_000_000);
        let expected = h("805abf17624c945a44586cf6ffe1ab28224c34e2bdae93f1b8921e63aa9c07f6");
        assert_eq!(got.as_slice(), expected.as_slice(), "quote digest diverges from cast ground truth");
    }

    #[test]
    fn paymaster_data_layout() {
        let token = arr20("4200000000000000000000000000000000000006");
        let sig = [0xABu8; 65];
        let got = encode_paymaster_data(&token, 0, 1740000000, 1_400_000_000_000_000_000, &sig);
        assert_eq!(got.len(), 20 + 6 + 6 + 32 + 65);
        assert_eq!(&got[0..20], &token[..]);
        assert_eq!(&got[20..26], &[0u8; 6]); // validAfter 0
        assert_eq!(&got[26..32], &1740000000u64.to_be_bytes()[2..]);
        // rate occupies the low 32 bytes — high bytes zero
        assert_eq!(&got[32..48], &[0u8; 16]);
        assert_eq!(got[128], 0xAB); // sig tail byte present at end
    }

    // populated by the build-time fixture below — written as a const so the
    // byte-exact comparison is self-contained
    const CAST_HANDLE_OPS: &str = "0x765e827f00000000000000000000000000000000000000000000000000000000000000400000000000000000000000000000000000000000000000000000000000000b0b000000000000000000000000000000000000000000000000000000000000000100000000000000000000000000000000000000000000000000000000000000200000000000000000000000002e234dae75c793f67a35089c9d99245e1c58470b00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000120000000000000000000000000000000000000000000000000000000000000014000000000000000000000000000030d4000000000000000000000000000030d40000000000000000000000000000000000000000000000000000000000000c350000000000000000000000000000f42400000000000000000000000003b9aca00000000000000000000000000000000000000000000000000000000000000018000000000000000000000000000000000000000000000000000000000000001a000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000004b61d27f60000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
}
