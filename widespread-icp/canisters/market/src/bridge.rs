//! Canister-native bridge — burn-and-mint across chains where the
//! canister IS the validator set. The in-contract xERC20 token buckets
//! are the backstop layer; this module is the accounting + schedule
//! layer (the C0 + rΔ bound enforced canister-side too — defense in
//! depth, per the 2026 bridge-loss taxonomy: limits at EVERY release
//! path, none liftable inside the challenge window).

use serde_json::{json, Value};

/// Rate bucket mirroring the xERC20 contract-side parameters —
/// maxLimit + ratePerSecond refill (token bucket).
#[derive(Clone)]
pub struct Bucket {
    pub max: u128,
    pub current: u128,
    pub rate_per_sec: u128,
    pub last_ts: u64,
}

impl Bucket {
    /// Refill to `now`, then try to spend `amount`.
    pub fn take(&mut self, now: u64, amount: u128) -> bool {
        let elapsed = now.saturating_sub(self.last_ts);
        self.current = (self.current + self.rate_per_sec.saturating_mul(elapsed as u128))
            .min(self.max);
        self.last_ts = now;
        if self.current >= amount {
            self.current -= amount;
            true
        } else { false }
    }
    pub fn from_json(v: &Value) -> Self {
        Self {
            max: v.get("max").and_then(|x| x.as_str()).and_then(|s| s.parse().ok()).unwrap_or(0),
            current: v.get("current").and_then(|x| x.as_str()).and_then(|s| s.parse().ok()).unwrap_or(0),
            rate_per_sec: v.get("ratePerSec").and_then(|x| x.as_str()).and_then(|s| s.parse().ok()).unwrap_or(0),
            last_ts: v.get("lastTs").and_then(|x| x.as_str()).and_then(|s| s.parse().ok()).unwrap_or(0),
        }
    }
    pub fn to_json(&self) -> Value {
        json!({"max": self.max.to_string(), "current": self.current.to_string(),
            "ratePerSec": self.rate_per_sec.to_string(),
            "lastTs": self.last_ts.to_string()})
    }
}

/// Challenge window scaled by transfer size — small burns execute
/// fast, outsized ones wait longer for watchtowers (fraud-proof
/// economics: detection window must scale with value at risk).
/// `cap` is the token's global supply cap.
pub fn challenge_window_ns(amount: u128, cap: u128) -> u64 {
    const MIN: u64 = 15 * 60 * 1_000_000_000;       // 15 min
    const MAX: u64 = 4 * 3600 * 1_000_000_000;      // 4 h
    if cap == 0 { return MIN; }
    // bps of cap moved; 1% of cap → +1h on top of the floor
    let share_bps = amount.saturating_mul(10_000) / cap.max(1);
    let extra = share_bps.min(10_000) as u64 * 36_000_000_000; // 100bps→3.6s ... scaled below
    // simpler tiers: <0.1% → MIN; <1% → 1h; ≥1% → MAX
    let _ = extra;
    if share_bps >= 100 { MAX }
    else if share_bps >= 10 { 3600 * 1_000_000_000 }
    else { MIN }
}

/// Parse an EVM receipt log into (address, topics, data). Returns
/// None on malformed entries.
pub fn decode_log(l: &Value) -> Option<(String, Vec<String>, String)> {
    Some((
        l.get("address")?.as_str()?.to_string(),
        l.get("topics")?.as_array()?.iter()
            .filter_map(|t| t.as_str().map(|s| s.to_string())).collect(),
        l.get("data")?.as_str().unwrap_or("0x").to_string(),
    ))
}

/// Find the BridgeOut log in a receipt: emitted by `adapter`, with
/// topics[0] == the event signature hash. Returns (outId, data).
pub fn find_bridge_out(receipt: &Value, adapter: &str, sig_hash: &str)
    -> Option<(String, String, usize)> {
    let logs = receipt.get("logs")?.as_array()?;
    for (i, l) in logs.iter().enumerate() {
        let (addr, topics, data) = decode_log(l)?;
        if !addr.eq_ignore_ascii_case(adapter) { continue; }
        if topics.first().map(|t| t.eq_ignore_ascii_case(sig_hash)) != Some(true) { continue; }
        return Some((topics.get(1).cloned().unwrap_or_default(), data, i));
    }
    None
}

/// Decode BridgeOut data: abi(amount u256, destChainId u64, destRecipient address).
pub fn decode_bridge_out_data(data: &str) -> Option<(u128, u64, String)> {
    let b = crate::identity::hex_decode(data)?;
    if b.len() < 96 { return None; }
    let amt = u128::from_be_bytes(b[16..32].try_into().ok()?);
    let dest = u64::from_be_bytes(b[56..64].try_into().ok()?);
    let rec = format!("0x{}", crate::identity::hex_encode(&b[76..96]));
    Some((amt, dest, rec))
}

/// Global-supply check: sum over chains of (minted − confirmed burned)
/// must stay ≤ cap. `depls` = per-chain {minted, burned} counters.
pub fn supply_within_cap(minted: u128, burned: u128, cap: u128) -> bool {
    minted.saturating_sub(burned) <= cap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_refill_and_spend() {
        let mut b = Bucket { max: 100, current: 10, rate_per_sec: 5, last_ts: 0 };
        assert!(!b.take(1, 20));                       // 10+5=15 < 20
        assert!(b.take(10, 20));                       // refilled to 60 → 40
        assert_eq!(b.current, 40);
        assert!(b.take(11, 40));                       // 45 → 5 left
        assert!(b.take(11, 5));
        assert!(!b.take(11, 1));                       // bucket empty
    }

    #[test]
    fn window_scales() {
        let cap = 21_000_000_000_000_000_000_000_000u128; // 21M * 1e18
        assert_eq!(challenge_window_ns(1000, cap), 15 * 60 * 1e9 as u64);
        let one_pct = cap / 100;
        assert_eq!(challenge_window_ns(one_pct, cap), 4 * 3600 * 1e9 as u64);
        let half_pct = cap / 200;
        assert_eq!(challenge_window_ns(half_pct, cap), 3600 * 1e9 as u64);
    }

    #[test]
    fn log_decode() {
        // BridgeOut(bytes32,address,uint256,uint64,address)
        let sig = crate::identity::hex_encode(
            &crate::identity::keccak256(
                b"BridgeOut(bytes32,address,uint256,uint64,address)"));
        let rec = json!({"logs":[
            {"address":"0xother","topics":["0xdead"],"data":"0x"},
            {"address":"0xADAPTER","topics":[format!("0x{sig}"),
                "0x00000000000000000000000000000000000000000000000000000000000000aa"],
             "data": format!("0x{}{}{}",
                "00000000000000000000000000000000000000000000000000000000000000ff",
                "0000000000000000000000000000000000000000000000000000000000002105",
                "0000000000000000000000001111111111111111111111111111111111111111")},
        ]});
        let (out_id, data, idx) = find_bridge_out(&rec, "0xadapter", &format!("0x{sig}")).unwrap();
        assert_eq!(idx, 1);
        assert!(out_id.ends_with("aa"));
        let (amt, dest, rcpt) = decode_bridge_out_data(&data).unwrap();
        assert_eq!(amt, 255);
        assert_eq!(dest, 0x2105); // base
        assert_eq!(rcpt, "0x1111111111111111111111111111111111111111");
    }

    #[test]
    fn supply_cap() {
        assert!(supply_within_cap(100, 30, 70));
        assert!(!supply_within_cap(101, 30, 70));
    }
}
