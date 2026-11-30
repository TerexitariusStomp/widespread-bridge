# AK-TEST — Antikrisis deployment runbook

Scripted live-replica run of the capital-production objective surface.
Measure whether the steering steers: emission + demand should flow to
the thinnest *verified* capital, and the composite should reflect
per-capital production — all paid on adjudicated delivery, never on
reported claims.

Prereqs: `dfx` ≥0.33 (`~/.local/share/dfx/bin`), local replica running,
canisters deployed (`./deploy.sh`), deployer identity = controller.

```bash
export PATH="$HOME/.local/share/dfx/bin:$PATH"
cd widespread-icp
dfx start --background --clean        # or use a running replica
./deploy.sh
M=$(dfx canister id market)
```

## 0. Config — Antikrisis deployment posture

```bash
# mining on, life-packs steer, emission decay is a decision not a default
dfx canister call market miningConfigure '(
  "{\"enabled\":true,\"roundRewardWei\":\"0\",
    \"lifePacks\":[\"regnet-eval\",\"regnet-health\"],
    \"decayEveryNEpochs\":\"52\",\"decayBps\":\"5000\",
    \"scoutCutBps\":\"1000\",\"maxSeedWei\":\"100000000\"}")'

# burn lane = config on RegNet-family tokens ($-normalized rates —
# ours treats burn as weight toward verified work, not PoB's
# price-reflexivity engine)
dfx canister call market miningConfigure '(
  "{\"burnRates\":{\"REGNET\":\"1\",\"AKK\":\"1\"},
    \"burnCapPerEpoch\":\"1000000000\"}")'  # merges? NO — see note
```
NOTE: `miningConfigure` replaces the whole `mining` object — merge keys
into one call.

## 1. Capital taxonomy — 6 verifiable capitals + catch-all

```bash
dfx canister call market capacityIndex
# expect dims: ecological human knowledge cultural institutional
#              machine unverifiable-contribution
```

## 2. Verified production books a capital

```bash
# payer funds a market declaring cultural production
dfx canister call market createMarket '(
  "100000000", null,
  opt "{\"capacity\":{\"dim\":\"cultural\",\"delta\":5,
       \"horizonDays\":365}}",
  null, null, null, null, null, null, null,
  opt 1, null, null, null, null)'          # → marketId 1

# worker ships; bonded seat votes + attests; payer release → window →
# finalizeSettle books cap:cultural=5 and claimant rep:cultural=1
dfx canister call market capacityIndex   # cultural.total == 5
dfx canister call market capitalScore "(\"<worker-principal>\")"
# expect dims[].points: cultural=1, score>0, thinnestDim=next-empty
```

## 3. Steering steers — emission follows measured underweight

Settle two markets back-to-back (see pocket_ic
`maximin_steers_on_live_capital_ledger` for the machine-checked proof):

- funded-dim market attested with `regnet-eval` → work-credit ×1.0
- thin-dim claim attested with `knowledge-evidence` (pack.dim) → ×2.0

```bash
dfx canister call market miningCredits "(opt \"<worker>\")"
# lifetime points differ by the maximin multiplier (baseBps..maxBps)
```

## 4. Demand follows the same signal

```bash
dfx canister call market seedMarket '("1000000","{}",null)'
# → {"marketId": N, "underweightDim": "<first empty capital>"}
# the seeded bounty recycles fee revenue INTO the thin capital's lane
```

## 5. Retroactive recognition — verify the past, don't score it

```bash
# governance/curator opens a recognition market over pre-existing work,
# pre-binding the ORIGINAL worker — no other claimant can capture it
dfx canister call market createMarket '(
  "100000000", null,
  opt "{\"retro\":{\"claimant\":\"<original-worker>\"},
       \"capacity\":{\"dim\":\"human\",\"delta\":1}}",
  null, null, null, null, null, null, null,
  opt 1, null, null, null, null)'

# a different claimant traps; the pre-bound one settles and lands
# payout + credit on the original worker — claim stamped retro:true
dfx canister call market getClaims "(\"<marketId>\",null,null)"
```

Other retro lanes that need no convention: `mineBurn` (age satisfies
finality), `importMarket`/`importClaim` (controller replay),
`submitOutcome` (post-horizon attestation is inherently retrospective).

## 6. What to measure

- Does `underweightDim` track the `cap:{dim}` ledger (incl. negative
  after a horizon breach)?
- Do thin-dim claims attract workers (claim latency vs funded dims)?
- Does `capitalScore` concentrate or spread — is the composite usable
  as an AK69-style soul-bound multi-capital signal?
- `packStats` — is knowledge-evidence eval honest (pass-rate < 1.0,
  attester diversity)?
- `seedLog` — is governed demand landing where `underweightDim` says?

Machine-checked baseline: `cargo test -p widespread-market --test
pocket_ic -- --test-threads=4 cultural maximin seed_market retro`
