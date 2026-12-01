# human-flourishing domain pack

Domain pack for the **human capacity dim (`C_h`)** under the all-life
flourishing frame — "more for all life". Human flourishing instruments
(FAI 7-dim taxonomy, Harvard Flourishing Index, WHO-5, PERMA) are *measure
families*, not the frame: non-human dims (`sentient_welfare`,
`ecological_integrity`, `biodiversity`, `habitat`) are declared and
weighted identically, and aggregation is min-subdim — a human gain never
compensates non-human harm, or vice versa.

## Checks

| Leg | Rule |
|---|---|
| `flourishing_dims` | claimed ⊆ funder's `capacity.flourishing` |
| `attestation` | `{did,platform,handle,proof}` → `verifyBindProof`; attester ≠ claimant |
| `evidence_kind` | `survey` → `human_report`, needs trace/attestation alongside |
| `metric` (optional) | `verification.params.metric {url,threshold,field?}` — guarded fetch, numeric compare |

## Science lineage

See `domain.yaml` — every mechanism cites its source (FAI arXiv:2507.07787,
RoF 2608.00151, survey≠trace 2611.08510, FI Information 17(1):88).
Honest limit: `flourishing_delta` is a model estimate (RoF caveat) —
bonus-only, never a reward function.
