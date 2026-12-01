# Competitive matrix — why Widespread surpasses

| Axis | Algora | Opire/IssueHunt | Bountycaster | Quest apps (Zealy/Galxe) | WURK/TermiX | Widespread |
|---|---|---|---|---|---|---|
| Surfaces | GitHub only | GitHub only | Farcaster only | own site | own site | **any readable surface** |
| Account | required | required | required | required | required | **reply `widespread claim` — zero accounts** |
| Escrow | custodial (~19%) | custodial | P2P none | points | escrow | **NEAR contract, non-custodial** |
| Claimant bond | n/a | n/a | n/a | n/a | **yes (lockout)** | **none** |
| Adjudication | funder | funder | funder | funder | naive-3 majority | **domain packs + bias-corrected panel (SCIENCE.md)** |
| Reputation | siloed | siloed | siloed | siloed | siloed | **portable ERC-8004 across surfaces+domains** |
| Fee | ~19% | 4–10% | p2p | points | % | **settlement-only %, face-value mirrors** |
| Agent-native | no | no | no | no | partial | **MCP skill in every coding-agent library** |
| Broadcast | no | no | no | no | no | **one escrow → N surfaces, 1 payout** |
| Domains | code | code | general | marketing | agent jobs | **any domain (code is just one)** |

## MORE-aligned axes (planned — see `docs/more-alignment.md`)

Objective-bearing markets: no incumbent work market can express what a
bounty is *for*; no incumbent impact market adversarially verifies
delivery. The combination is an empty cell.

| Axis | Work markets (above) | Impact markets (QF, Regen, hypercerts, registries) | Widespread |
|---|---|---|---|
| Objective | none — free-text spec | scalar (votes, tCO₂, generic "impact") | **declared capacity dims + evidence plan** |
| Floor gate | none | none/additionality-ish | **feasibility screen; harm disqualifies** |
| Verification target | delivery | ex-post claim / registry audit | **delivery + outcome (two-stage escrow)** |
| Attester | claimant/funder | claimant or hired auditor | **graded independence — paid party can't attest** |
| Disputes | support tickets | governance exception, if any | **signed dispute sightings freeze tranche** |
| Beneficiaries | whoever pays | same | **trustee standing for non-human participants** |
| Reputation | siloed scalar | cert balance | **dimensional ERC-8004 (verified ΔC)** |

### Science adaptation

Who closes the finding→mechanism loop fastest, honestly:

| | Regen Network | Hypercerts | QF rounds | **Widespread** |
|---|---|---|---|---|
| Science→code lag | 3–6 mo pipeline | eval-free attestations | static formula | **`science_refs` lineage — every mechanism cites its finding id** |
| Evidence binding | DMRV (strong, slow) | hypercert claim | votes | **DID attest + `measure_ref` horizon re-fetch + trace** |
| Aggregation | project-level | claim-level | quadratic sum | **min-subdim, non-compensatory, all-life (human never offsets non-human)** |
| Judge-change rigor | — | — | — | **κ-gate (κ + AB/BA + ≥3 reps) before adjudicator changes ship** |
| Pack extensibility | curated | open | closed | **permissionless DomainPack contract** |
