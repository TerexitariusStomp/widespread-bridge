# Controller handover — machine root

The last human act. After this recipe no human principal holds power
over any canister: the root is a bonded-seat machine bound by
timelock + slashing.

## What routes where (the 55-gate audit)

**Class A — policy/config → governance `execute(target, method)`**
(zero code once governance is a controller): `setLedger`,
`setArbitrator`, `setFeeSink`, `importCredit`, `bridgeConfigure`,
`miningConfigure`, `setChain`, `setEventsCanister`, hats/mirrors,
writers, wasm upgrades. These *should* require proposal + timelock —
the bridge-loss bound already requires timelock > challenge window.

**Class B — operational → bonded seats** (`is_controller || is_seat`):
`bridgeResolve`, `coordinatorDrill`, court ops. Bonded seats are the
operational layer; their stake prices bad calls.

## Recipe

1. Deploy the 5 canisters; wire cross-refs:
   - `setEventsCanister(events_id)` on market
   - governance `setElectorateSource(market_id)` (bonded oracles)
   - `miningConfigure` + `bridgeConfigure` on market
   - entity `setMandate` (allowlisted calls/recipients)
2. Set controllers: market, events, treasury, entity →
   `[governance_canister_id]` (`dfx canister update-settings
   --add-controller` then `--remove-controller` the deploy key).
3. Governance's own controller → **itself** (self-governing: even its
   upgrades ride its own proposals).
4. Verify: `dfx canister status <id>` shows only canister principals.

## Residuals (outside protocol reach)

- The ICP subnet's validator set — infra we inherit, not own.
- Bond-weighted governance — permissionless, plutocratic-ish;
  time-maturing weight + slashability mitigate.
- Bootstrap seeding (packs, first chain registry) — one-time,
  pre-handover.
