# OSS ledger + custom-code accounting

Goal: Widespread is glue over commercially usable OSS and platform primitives.
Copyleft is acceptable; non-commercial code is not shipped in product,
certification, or training paths. The machine-readable inventory is
[`docs/oss-ledger.json`](oss-ledger.json), and the gate is:

```sh
node scripts/oss-ledger-check.mjs
```

## Corrections to earlier accounting

- `nostr-tools` npm metadata reports **Unlicense** (not BSD-2-Clause).
- The older discovery-only denominator was an estimate, not a measured fact.
- The `<0.2%` claim in `THIRD_PARTY_NOTICES.md` was not reproducible from a
  checked-in methodology and must not be repeated unless a future measured
  ledger supports it.
- Raw repository LOC is not the denominator: it mixes implementation, tests,
  generated files, docs, vendored code, and separate subprojects.

## Measurement rule

The hard gate applies to the certified-judge workstream. The numerator is
net-added non-comment implementation lines since the ledger base commit in
these paths:

- `src/judge/{certification,evidence,trace,harness}.ts`
- `src/{adjudicator,index,onchainscan,oracle,review,types}.ts` (net-added
  certified-judge integration lines only, measured against the base commit)
- `eval/wide_judge_harness/`
- `widespread-near/oracle-runner/`
- `widespread-near/contracts/market-rs/src/lib.rs`
- `widespread-icp/canisters/market/src/`
- `scripts/oss-ledger-check.mjs`

Tests, fixtures, docs, schemas/data, generated files, lockfiles, unchanged
vendored upstream code, and platform APIs are excluded. Modified upstream or
forked lines count as custom. Untracked files are counted locally; committed
work is counted against the base commit.

The denominator is upstream replacement-equivalent LOC recorded per capability
in `oss-ledger.json`. Current entries are deliberately conservative estimates
until the upstream source snapshots are measured with `scc`; each entry must be
upgraded to `scc-measured` with commit/version/path rationale before public
`<5%` claims are made. The interim hard cap is 4,000 net implementation LOC,
target ≤2,500, and the ratio must remain below 5%.

## Selected commercially usable OSS

### Judge evaluation, robustness, and statistics

| Capability | OSS | License | Status |
|---|---|---|---|
| primary scientific eval harness | `UKGovernmentBEIS/inspect_ai` | MIT | selected |
| CI prompt/red-team regression | `promptfoo/promptfoo` | MIT | selected |
| locked evidence rubric pattern | `LabRAI/Rulers` | MIT | selected |
| multi-rule consistency | `princeton-polaris-lab/inconsistent-judges` | MIT | selected |
| tool-use indirect injection | `ethz-spylab/agentdojo` | MIT | selected |
| coding/filesystem injection | `judydnguyen/infuse` | MIT | selected |
| adaptive injection attacker | `mrc-lakera/eggshell` | MIT | selected |
| attack/defense arena | `sleeepeer/PIArena` | MIT | selected |
| live injection benchmark data | `leizhao7/livepi` | CC-BY-4.0 | selected; attribution required |
| broad vulnerability scanning | `NVIDIA/garak` | Apache-2.0 | periodic security tooling |
| adaptive red teaming | `microsoft/PyRIT` | MIT | periodic security tooling |
| typed provenance/sanitization | `saintmachines/spillway` | Apache-2.0 | Python runner/harness; Worker shim parity-tested |
| statistics | numpy/scipy/scikit-learn/statsmodels | BSD-family | certification tooling |

### Post-training and serving

| Capability | OSS | License | Status |
|---|---|---|---|
| HF training stack | transformers/datasets/peft/accelerate | Apache-2.0 | selected |
| first-choice post-training | `huggingface/trl` | Apache-2.0 | selected |
| scalable RL post-training | `verl-project/verl` | Apache-2.0 | selected/backup |
| RLHF backup | `OpenRLHF/OpenRLHF` | Apache-2.0 | backup |
| serving | `vllm-project/vllm` | Apache-2.0 | selected |
| constitutional midtraining reference | `desBugger/constitutional-mt` | MIT code; CC-BY-4.0 data | attribution required |

### Provenance, signing, and transparency

| Capability | OSS | License | Status |
|---|---|---|---|
| model signing | `sigstore/model-transparency` / `model-signing` | Apache-2.0 | selected |
| attestations | `in-toto/in-toto`, `in-toto/attestation` | Apache-2.0 | selected |
| SLSA verification | `slsa-framework/verifier` | Apache-2.0 | selected |
| DSSE/reference signing | `secure-systems-lab/securesystemslib` | MIT | already used in MCP |
| Python canonical JSON | `titusz/jcs` or `trailofbits/rfc8785.py` | Apache-2.0 | selected |
| TypeScript canonical JSON | `canonicalize` npm | Apache-2.0 | candidate, byte-compat required |
| Rust canonical JSON | `evik42/serde-json-canonicalizer` | MIT | selected for chain contract pins |
| AT Protocol publication | `MarshalX/atproto`, `@atproto/api` | MIT | already used |
| content-addressed storage | `ipfs/kubo` | MIT/Apache-2.0 transition/dual | already optional integration |

### Agent commerce and competitor interoperability

| Capability | OSS | License | Status |
|---|---|---|---|
| ERC-8183 reference | `erc-8183/base-contracts` | MIT | selected reference |
| ERC-8004 SDK | `agent0lab/agent0-ts` / `agent0-sdk` | MIT | evaluate before runtime import |
| ERC-8004 contracts | `erc-8004/erc-8004-contracts` | contract SPDX MIT; spec CC0; root license unclear | verify before vendoring |
| Virtuals ACP | `@virtuals-protocol/acp-node*` | ISC npm metadata; verify repo | adapter/reference |
| AGIRAILS ACTP | `agirails/actp-kernel`, SDKs, AIPs | Apache-2.0 | comparison/interop |
| DAN Protocol | `DAN-Protocol/dan-protocol` | Apache-2.0 | comparison/interop |
| Society Protocol | `societycomputer/society-protocol` | MIT | comparison/interop |
| Olas | `valory-xyz/open-autonomy`, `open-aea` | Apache-2.0 | reference only |
| Bittensor | `RaoFoundation/bittensor` SDK / `subtensor` | MIT / public-domain posture | reference only |
| Allora | `allora-network/allora-chain` | Apache-2.0 | reference only |
| NEAR agent market | `nearai/agents-market-sdk` | MIT | reference/adapter |
| Agora | `agoraproto/agora` | Apache-2.0 | reference/adapter |
| AgentLedger / Claudelance / TaskMarket | respective repos | MIT | reference |
| TermiX | `TermiX-official/termix-sdk-*` | MIT | comparison/interop |
| A2A/x402/AP2 | existing packages | Apache-2.0/MIT | already used |
| NEAR toolchain | near-api-js/near-workspaces/near-sdk | MIT AND/OR Apache-2.0 | already used |
| ICP toolchain | ic-cdk/pocket-ic/candid/ic-http-certification | Apache-2.0 | already used |

### Compliance and measurement

| Capability | OSS | License |
|---|---|---|
| license policy automation | `oss-review-toolkit/ort` | Apache-2.0 |
| SBOMs | `anchore/syft` | Apache-2.0 |
| vulnerability scan | `anchore/grype` | Apache-2.0 |
| license enforcement | `anchore/grant` | Apache-2.0 |
| Rust license/advisories | `EmbarkStudios/cargo-deny` | Apache-2.0 |
| Python licenses | `raimon49/pip-licenses` | MIT |
| JS licenses | `license-checker` | BSD-3-Clause |
| LOC counting | `boyter/scc` | MIT |

## Excluded / do not vendor

- `Coral-Protocol/coral-server` and `Coral-Protocol/Anemoi` — no license
  detected; may be read as public documentation/research but not copied.
- `Swarm-Base/swarmbase` — no license detected / all-rights-reserved posture;
  documentation comparison only.
- `garyyang-finchip/swarm-ai-framework` — unclear/empty license file; use the
  CC0 ERC-8447 specification text only unless upstream fixes licensing.
- `facebookresearch/Meta_SecAlign` — mixed/non-commercial code; do not vendor.
  Model weights may be separately commercially usable under their own license,
  but that requires explicit separation.
- Nango integration templates — custom/unaudited license.
- Composio/Arcade — closed source; competitive reference only.
- Cookie-store decryption tooling — infostealer-shaped; rejected on threat
  model grounds.

## Existing copyleft/porting posture

`PORTED.md` documents AGPL-3.0 LocalChimera ports in
`src/coordinator/{didkey,registry,coordinator-do}.ts`. Copyleft is allowed by
this policy, but those files must retain notices and be represented accurately
in third-party notices and SBOMs. New Widespread-owned code remains MIT unless
explicitly marked otherwise.
