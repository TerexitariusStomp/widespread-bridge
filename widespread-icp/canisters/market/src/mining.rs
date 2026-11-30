//! mining.rs — pure layer for Proof-of-Purposeful-Work emission.
//!
//! Round weight = α·work_points + β·burn_points per claimant per epoch.
//! The Tullock r=1 draw is deterministic over a `raw_rand` seed — any
//! replica or light client can replay a round from (entries, seed) and
//! get the identical winner. Proportional weighting is sybil-proof by
//! construction (splitting weight across identities can't beat the
//! single-identity share).
//!
//! The maximin multiplier implements MORE's maximin weighting: the
//! least-funded life-dimension earns the top multiplier, so emission
//! continuously chases the marginal gap in life-capacity rather than
//! a fixed class bonus.

use serde_json::{json, Value};

/// α/β blend: weight = alpha_bps·work + beta_bps·burn, /10000.
/// Uses u128 arithmetic — inputs are already u128.
pub fn round_weight(work: u128, burn: u128, alpha_bps: u64, beta_bps: u64) -> u128 {
    work * alpha_bps as u128 / 10_000 + burn * beta_bps as u128 / 10_000
}

/// Deterministic Tullock r=1 winner pick.
/// `weights` = [(participant, weight)]; `seed` = 32 bytes from raw_rand.
/// Returns the index of the winner, or None if total weight is 0.
/// Replay: same inputs → same winner (auditable by anyone).
pub fn tullock_pick(weights: &[(String, u128)], seed: &[u8; 32]) -> Option<usize> {
    let total: u128 = weights.iter().map(|w| w.1).sum();
    if total == 0 || weights.is_empty() { return None; }
    // Draw a uniform point in [0, total) from the seed's first 16 bytes.
    let mut x = [0u8; 16];
    x.copy_from_slice(&seed[..16]);
    let target = u128::from_be_bytes(x) % total;
    let mut acc = 0u128;
    for (i, w) in weights.iter().enumerate() {
        acc += w.1;
        if target < acc { return Some(i); }
    }
    Some(weights.len() - 1)
}

/// Maximin multiplier in bps: the least-funded eligible dim earns
/// `max_bps`, others scale toward `base_bps` by funding rank.
/// `dims` = [(dim, funded_amount)] restricted to life-class dims;
/// `dim` = the dim being scored. Funding is u128 units of the cap:
/// ledger. Empty/unknown dims get `base_bps` (neutral).
pub fn maximin_bps(dim: &str, dims: &[(String, u128)], base_bps: u64, max_bps: u64) -> u64 {
    if dims.is_empty() || max_bps <= base_bps { return base_bps; }
    let mut sorted: Vec<u128> = dims.iter().map(|d| d.1).collect();
    sorted.sort_unstable();
    let min = *sorted.first().unwrap();
    let max = *sorted.last().unwrap();
    let mine = dims.iter().find(|d| d.0 == dim).map(|d| d.1);
    match mine {
        None => base_bps,
        Some(_f) if max == min => max_bps, // all equal → all least-funded
        Some(f) => {
            // least-funded → max_bps, most-funded → base_bps (linear)
            let span = max - min;
            let inv = (f - min) as f64 / span as f64; // 0=least funded, 1=most
            (max_bps as f64 - inv * (max_bps - base_bps) as f64).round() as u64
        }
    }
}

/// Scout-cut in bps: convex on agent rep at delegation time.
/// Early discovery pays more than bandwagoning — the curve prices the
/// value-add (finding new contributors), not stacking on proven ones.
/// cut_bps = cap_bps / (1 + rep_at_delegation / REP_SCALE), floored at 0.
/// REP_SCALE ~ the rep mass where cut halves.
pub const REP_SCALE: u64 = 100;
pub fn scout_cut_bps(agent_rep: u64, cap_bps: u64) -> u64 {
    cap_bps * REP_SCALE / (REP_SCALE + agent_rep)
}

/// Anti-guild-capture: dynamic cap on effective scout-cut as a
/// sponsor's share of total delegated mass grows (IOTA dynamic-
/// commission pattern). Below `soft_share_bps` of all delegated stake
/// the cap is `cap_bps`; above, it decays linearly to a floor.
pub fn scout_cut_capped(raw_bps: u64, sponsor_mass: u128, total_mass: u128,
    cap_bps: u64, soft_share_bps: u64, min_mass: u128) -> u64 {
    // bootstrap: below min_mass of total delegated stake a "dominant"
    // sponsor is just the first scout — no guild exists to cap.
    if total_mass < min_mass { return raw_bps.min(cap_bps); }
    if total_mass == 0 { return raw_bps.min(cap_bps); }
    let share = sponsor_mass * 10_000 / total_mass; // bps of delegated mass
    if share <= soft_share_bps as u128 { return raw_bps.min(cap_bps); }
    // decay: cap_bps at soft_share → cap_bps/4 at 100% share
    let over = (share - soft_share_bps as u128) as f64
        / (10_000 - soft_share_bps) as f64;
    let dyn_cap = cap_bps as f64 * (1.0 - 0.75 * over.min(1.0));
    raw_bps.min(dyn_cap.round().max(cap_bps as f64 / 4.0) as u64)
}

/// Lifecycle tx for the events chain — the `emit`/`work_credit` audit
/// record one row produces.
pub fn emit_tx(round: u64, recipient: &str, amount: u128, tx_hash: &str) -> Value {
    json!({"round": round.to_string(), "recipient": recipient,
           "amount": amount.to_string(), "txHash": tx_hash})
}

/// Pro-rata split: `total` distributed across `weights` proportionally,
/// largest-remainder method (Hare–Niemeyer) — floor shares first, then
/// the leftover units go one each to the largest fractional remainders.
/// Sum-conserving by construction: Σ out == total. Deterministic —
/// ties break by weight order (largest remainder first, stable order).
/// The cooperative-mining form: every unit of verified weight earns.
pub fn prorata_shares(weights: &[(String, u128)], total: u128)
    -> Vec<(String, u128)> {
    if weights.is_empty() || total == 0 { return vec![]; }
    let wsum: u128 = weights.iter().map(|w| w.1).sum();
    if wsum == 0 { return vec![]; }
    // floor shares + remainders
    let mut parts: Vec<(String, u128, u128)> = weights.iter()
        .map(|(o, w)| {
            let num = w.saturating_mul(total);
            (o.clone(), num / wsum, num % wsum)
        }).collect();
    let mut used: u128 = parts.iter().map(|p| p.1).sum();
    // distribute the remainder to largest fractional remainders first
    parts.sort_by(|a, b| b.2.cmp(&a.2));
    for p in parts.iter_mut() {
        if used >= total { break; }
        p.1 += 1;
        used += 1;
    }
    parts.into_iter().map(|(o, s, _)| (o, s)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_blend() {
        assert_eq!(round_weight(1000, 500, 7000, 3000), 850);
        assert_eq!(round_weight(0, 0, 7000, 3000), 0);
        assert_eq!(round_weight(100, 0, 10_000, 0), 100);
    }

    #[test]
    fn tullock_deterministic_and_proportional() {
        let w = vec![("a".into(), 100u128), ("b".into(), 300), ("c".into(), 600)];
        let seed = [7u8; 32];
        let i1 = tullock_pick(&w, &seed);
        let i2 = tullock_pick(&w, &seed);
        assert_eq!(i1, i2, "same seed must replay identically");
        // every seed lands somewhere
        for s in 0u8..50 {
            let mut sd = [0u8; 32]; sd[31] = s;
            assert!(tullock_pick(&w, &sd).is_some());
        }
        // zero-weight total → no winner
        assert_eq!(tullock_pick(&[("a".into(), 0u128)], &seed), None);
        // single entry always wins
        assert_eq!(tullock_pick(&[("solo".into(), 5u128)], &seed), Some(0));
    }

    #[test]
    fn tullock_sybil_invariant() {
        // splitting weight changes individual win odds only proportionally
        let a = vec![("x".into(), 400u128), ("y".into(), 600)];
        let b = vec![("x".into(), 200u128), ("x2".into(), 200), ("y".into(), 600)];
        // the x-family holds 40% in both → expected share identical
        for s in 0u8..32 {
            let mut sd = [0u8; 32]; sd[0] = s;
            let i_a = tullock_pick(&a, &sd).unwrap();
            let i_b = tullock_pick(&b, &sd).unwrap();
            let x_a = a[i_a].0.starts_with('x');
            let x_b = b[i_b].0.starts_with('x');
            assert_eq!(x_a, x_b, "seed {s}: x-family outcome must be identical");
        }
    }

    #[test]
    fn prorata_conserves_and_scales() {
        let w = vec![("a".into(), 5u128), ("b".into(), 3u128), ("c".into(), 2u128)];
        let out = prorata_shares(&w, 1_000_001);
        let total: u128 = out.iter().map(|x| x.1).sum();
        assert_eq!(total, 1_000_001, "must conserve exactly");
        // 5:3:2 of ~1e6 → a≈500000, b≈300000, c≈200000 (+dust)
        let a = out.iter().find(|x| x.0 == "a").unwrap().1;
        let b = out.iter().find(|x| x.0 == "b").unwrap().1;
        let c = out.iter().find(|x| x.0 == "c").unwrap().1;
        assert!(a >= 500_000 && a <= 500_001);
        assert!(b >= 300_000 && b <= 300_001);
        assert!(c >= 200_000 && c <= 200_001);
        // empty/zero → empty
        assert!(prorata_shares(&[], 100).is_empty());
        assert!(prorata_shares(&w, 0).is_empty());
        assert!(prorata_shares(&[("z".into(), 0u128)], 100).is_empty());
        // dust: 1 wei across 3 equal weights → one unit each impossible;
        // largest-remainder gives it to the first (deterministic)
        let dust = prorata_shares(
            &[("x".into(), 1u128), ("y".into(), 1u128), ("z".into(), 1u128)], 1);
        assert_eq!(dust.iter().map(|x| x.1).sum::<u128>(), 1);
    }

    #[test]
    fn maximin_steers_to_least_funded() {
        let dims = vec![("ecology".into(), 10u128), ("water".into(), 100), ("air".into(), 50)];
        let base = 10_000u64; let max = 20_000u64;
        let eco = maximin_bps("ecology", &dims, base, max);
        let wat = maximin_bps("water", &dims, base, max);
        let air = maximin_bps("air", &dims, base, max);
        assert_eq!(eco, max, "least-funded gets top multiplier");
        assert_eq!(wat, base, "most-funded gets base");
        assert!(air > base && air < max, "mid funds interpolate");
        assert_eq!(maximin_bps("other", &dims, base, max), base);
        assert_eq!(maximin_bps("x", &[], base, max), base, "empty → neutral");
    }

    #[test]
    fn scout_cut_convexity() {
        // unknown agent → full cap; famous agent → decayed
        assert_eq!(scout_cut_bps(0, 1000), 1000);
        assert_eq!(scout_cut_bps(100, 1000), 500); // halves at REP_SCALE
        assert!(scout_cut_bps(900, 1000) <= 100);
    }

    #[test]
    fn scout_concentration_cap() {
        // small sponsor keeps full cut
        assert_eq!(scout_cut_capped(1000, 100, 10_000, 1000, 2000, 0), 1000);
        // dominant sponsor (>20% of delegated mass) gets capped down
        let capped = scout_cut_capped(1000, 9_000, 10_000, 1000, 2000, 0);
        assert!(capped < 400, "mega-sponsor cut must decay, got {capped}");
        // floor: never below cap/4
        assert!(scout_cut_capped(1000, 10_000, 10_000, 1000, 2000, 0) >= 250);
    }
}
