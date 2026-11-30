# AKK-chain light-client verification

The events canister is the AKK chain's block store: every `append` creates
a hash-chained block (`{id, phash, ts, kind, tx, writer, hash}`) and the
tip is pushed into certified data (`ic-certificate` on `tip()`, or the
subnet signature on `/api/*` HTTP responses). A light client needs:

## Verification recipe

1. **Certified tip** — query `tip()`. The response carries
   `ic-certificate` / `ic-certificateexpression` headers when fetched
   over `raw.icp0.io`, or via an agent `read_state` proof against
   `certified_data`. Verify the subnet signature on
   `certified_data = {id, hash}`.
2. **Walk back** — `verifyRange(from, limit)` returns pages of blocks
   (each `{id, phash, hash}`). Recompute `hash` from the block fields
   (sha256 of the canonical JSON minus `hash`), check `block.phash ==
   prev.hash` for every pair, and check the range's tip hash equals the
   certified `tip().hash`.
3. **Tx kinds** — registered verbs (`txTypes()` lists them):
   `declare_market`, `claim`, `submit_evidence`, `verdict`,
   `regnet_attest`, `regnet_health`, `burn`, `emit`, `bridge_out`,
   `bridge_in`, `universal_mint`. Registered kinds are schema-validated
   at append; unknown kinds still append (open namespace).

A chain that re-verifies end-to-end from genesis to certified tip is
the AKK-chain — issuance (`emit`), RegNet burns (`burn`), and bridge
settlements (`bridge_out`/`bridge_in`) are all auditable txs on it.

## Global supply invariant

`bridgeSupply(tokenId)` on the market canister returns
`{minted, burned}` (wei) tracked against the per-token `capWei`. The
canister enforces `minted - burned <= capWei` globally; each bridged
transfer pairs one `bridge_out` (confirmed burn on source) with one
`bridge_in` (destination mint) — the supply ledger IS the light-client's
invariant check.

## S2R — the flywheel metric

S2R = burn-emitted value ÷ issuance, per epoch window (Helium's
burned-vs-issued ratio, generalized). Compute off-chain from the chain:

```
S2R(window) = Σ(tx.amount for tx in blocks where kind=="burn")
            / Σ(tx.amount for tx in blocks where kind=="emit")
```

S2R < 1.0 = net inflationary (normal early); sustained S2R > 1.0 =
the sink stack outruns emission — the economy is self-sustaining. The
halving is the lever that pushes the crossing (Helium crossed at epoch
~10, then ~25, ~37, ~39, ~43, ~48).
