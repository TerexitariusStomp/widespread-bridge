# AKK token — deployment recipe (xERC20 + canister-minted)

Token: **xERC20 (ERC-7281)** — defi-wonderland's audited implementation
(MIT): https://github.com/defi-wonderland/xERC20. Per-bridge rate-limit
buckets are enforced in-contract; the canister-bridge is one whitelisted
bridge among potentially several (OFT/ITS/CCIP adapters adoptable later).

## Deployment shape

1. **xERC20 token** — deploy `XERC20` (name/symbol AKK, 21M supply cap is
   the canister-side global invariant; the per-chain contract cap is a
   backstop, set = 21M). Owner = governance-controlled EOA or the
   canister EOA directly (preferred — no human key in the loop).
2. **`CanisterBridgeAdapter` per chain** — `forge create` with
   (xERC20, CANISTER_EOA); whitelist it in xERC20 via
   `setLimits(adapter, mintLimit, burnLimit)` per chain — this IS the
   in-contract rate bucket.
3. **Canister config** — `bridgeConfigure("AKK", {capWei, deployments,
   confirmations, bucket})` — mirrors the contract buckets canister-side.
4. **Emission** — Tullock round winner → canister signs
   `adapter.bridgeIn(winner, roundReward, roundRef)` OR direct
   `xerc20.mint` if the canister is a minter-bucket holder itself
   (preferred: canister gets its own bridge slot — mints are mints).

## Registry row

`proposeChain`/`registerChain` entry: `"akk"` evm-chain-agnostic (token,
not chain) — markets escrow AKK on its home chains via
`confirmExternalDeposit` (Base already seeded with 2 RPC sources).

## Why xERC20 over plain Capped+Mintable

- In-contract rate buckets = the `loss ≤ min{V, C0 + rΔ}` bound from the
  2026 bridge-loss literature, enforced even if the canister path fails.
- Expansion-neutral: OFT adapter / Axelar ITS / CCIP pools adoptable later
  under the same interface — no migration.
- Audited upstream (audits/ in-repo); custom Solidity stays ~60 lines.
