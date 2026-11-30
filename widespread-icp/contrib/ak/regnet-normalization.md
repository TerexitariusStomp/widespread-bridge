# RegNet normalization mechanism — the POWR/EWT blocker

## Problem

AK admits RegNets with mcap between a $0.5M floor and 10x the lowest
admitted cap. High-mcap regen tokens (POWR ~$200M, EWT ~$1B+) can't be
admitted: their cap exceeds the band, and burning them at scale would
dwarf the cohort's contribution per dollar.

## Mechanism: burn-weight normalization

The fix is not a lower band — it is **normalizing what a burn counts**.
GRIT issuance today is linear (1B GRIT per $1 burned). Introduce a
per-RegNet **burn weight** `w_i` so GRIT minted = `w_i × usd_value(burn)`:

- For large caps, `w_i < 1` — a dollar of POWR buys proportionally less
  GRIT, so a large holder can't out-mine the cohort with wealth alone.
- Weight is set at admission by the admission verdict (regnet-eval
  becomes the machine that *computes* w_i, not just gates it).

### Proposed formula

```
w_i = clamp( sqrt( cohortMedianMcap / mcap_i ), w_min, 1 )
```

- `w_min = 0.05` floor so no admitted token is worthless to burn.
- sqrt softens the penalty: 4x median cap → weight 0.5, not 0.25.
- Cohort median recomputed per epoch — weights drift toward parity as
  the allow-list diversifies.

### Why this fits AK's existing design

- GRIT was already $-normalized (1B/$1) — this adds the *cohort* axis.
- It preserves the Tullock r=1 fairness result: miners still can't buy
  guaranteed wins, and outsized capital buys outsized GRIT only at a
  *discounted* rate — keeping small RegNets attractive to burn.
- The weights are on-chain state → every weight is auditable, and
  weight changes are governance events (the auditable-override rule).

### Implementation

- `BurnWeights.setWeight(token, w)` — governance-set, bounded [0.05,1].
- GRIT mint path: `grit = w_i * usdValue(burn)` — one multiplication.
- regnet-eval adds a `burn_weight` output leg: given mcap + cohort
  stats it emits the recommended w_i — the eval produces the parameter,
  governance applies it.
- Widespread market can underwrite the mechanism rollout + the cohort
  analytics (recomputed-median oracle leg) as a funded commitment.

## What it unblocks

POWR, EWT, and every future large-cap regen token becomes admittable
without breaking cohort economics — "wait until normalization" becomes
"normalize at admission."
