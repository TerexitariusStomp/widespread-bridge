# L3 loop closure — escrow sweep → market creation → capacity delta

The D8 mechanical binding, implemented. Each leg and its proof state:

## The loop

1. **Fee accrual** — graduated objective tokens stream trading fees to their
   escrow Safe (the flaunch creator-beneficiary binding; proven live in the
   Base Sepolia capstone — escrow `0x08Cef200C560a4bBf2247d58d8A0421709588ed8`
   is the fee beneficiary of a live v4 pool)
2. **Launch registration** — `putRecord` kind `launch`:
   `{chain, escrowSafe, token, fundingSink, specHash}` — binds the token's
   chain addresses to its objective spec; the funding sink is where swept
   hard currency lands to declare work markets
3. **Sweep** — `sweepEscrow` (controller-gated at this tier): reads the
   launch record, builds a Safe `execTransaction` whose inner call can ONLY
   be an ERC20 transfer to the registered funding sink, signs it with the
   canister's threshold-ECDSA seat (the EOA is one owner on the escrow
   Safe), broadcasts through the chain registry. The encoding is verified
   byte-exact against independent tooling (safetx.rs unit tests pin cast
   ground-truth vectors). **The mandate is structural**: no parameter
   combination can sign any other transaction shape
4. **Market creation** — funding-sink value declares work markets against
   the objective's eval grammar via the existing createMarket path;
   `seedMarket` machinery generalizes steering so launched-objective
   escrows are first-class inputs alongside the global maximin ledger
5. **Verification loop** — claim → commit-reveal adjudication → capacity
   delta booked → horizon re-verification. Unchanged, pocket-ic proven
   (61/61 incl. futarchy wiring)
6. **Certified read** — `/api/markets/*` + capacity index serve consensus-
   certified progress; the token page reads what no competitor can display

## Execution state

- Legs 1, 5, 6: live/proven (testnet capstone; pocket-ic)
- Legs 2, 3: implemented, encoding-proven; **execution is mainnet-gated** —
  tECDSA signing exists only on the real network (pocket-ic cannot make
  HTTPS outcalls). First execution runbook:
  1. deploy/upgrade the market canister on ic mainnet (cycles funding)
  2. rotate the oracle seat / confirm the canister EOA owns a seat on the
     objective escrow Safe (1-of-N or M-of-N — the sweep signature counts
     as one owner approval either way)
  3. `putRecord` the launch registration
  4. `sweepEscrow` with the accrued balance → verify on the chain explorer
     that the funding sink received exactly the swept amount and nothing
     else moved
  5. declare the first escrow-funded market; close the loop through
     adjudication; read the capacity delta on the certified endpoint

## Reflexivity guard (F7)

The escrow never buys its own token, never market-makes — the sweep's
structural constraint (funding-sink-only transfers) makes violation
impossible at the signing layer, not merely policed after the fact.
