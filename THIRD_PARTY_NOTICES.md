# Third-Party Notices

Widespread is glue over commercially usable OSS and platform primitives.
Custom-code claims must come from the reproducible ledger in
`docs/OSS-LEDGER.md` / `docs/oss-ledger.json`; do not repeat the older
unmeasured `<0.2%` claim.

## License policy

- Commercial use must be allowed for every shipped, certification, and
  training dependency.
- Permissive licenses (MIT/Apache/BSD/ISC/0BSD/Unlicense/CC0) are preferred.
- Copyleft licenses (including MPL/LGPL/GPL/AGPL family licenses) are allowed
  when their obligations are understood and notices/source-offer duties are
  preserved.
- Non-commercial licenses are prohibited in product, certification, and
  training paths. They may appear only in isolated demos or research comparison
  artifacts that are never imported by shipped code.
- CI currently runs `npm run licenses` plus `npm run oss:check`; Rust/Python
  inventories are wired through cargo-deny/pip-licenses as those environments
  are added.

## Runtime / protocol dependencies

- near-sdk-js — MIT AND Apache-2.0 (NEAR contract)
- near-api-js — MIT AND Apache-2.0 (chain client)
- @fastnear/x402, @x402/near, x402 — MIT / Apache-2.0 (payment rail)
- @solana/web3.js — MIT; @solana/spl-token — Apache-2.0 (PYUSD/USDC)
- @aurora-is-near/intents-connect — MIT (cross-chain intents)
- @a2a-js/sdk — Apache-2.0 (agent protocol)
- atproto Python SDK — MIT (AT Protocol receipts in widespread-mcp)
- @defuse-protocol/one-click-sdk-typescript — ISC
- probot — ISC; @octokit/rest — MIT (GitHub App surface)
- isomorphic-git — MIT; dockerode — Apache-2.0 (runner)
- @noble/ed25519 / @noble/curves / @noble/hashes — MIT (cryptographic primitives)
- sigstore, @sigstore/rekor-types — Apache-2.0 (Rekor attestations)
- kleros — MIT (dispute arbitration interface)
- hermes-agent — MIT (agent runtime)
- nostr-tools — Unlicense
- MPL-licensed imaging/font transitive dependencies — MPL-2.0 where present
- Halo — Apache-2.0 with Supplemental Terms (White Circle, PBC). Widespread uses
  the Halo-trained model artifact and Halo/vLLM serving image; it does not offer
  Halo as a training service. The supplemental terms require preservation of the
  Halo License on redistribution, Training-as-a-Service review above the stated
  revenue threshold, and model-card attribution when the stated annual-revenue
  threshold applies.

## Certified-judge OSS inventory

The authoritative inventory for evaluation, injection robustness,
post-training, serving, provenance, competitor interoperability, exclusions,
and license status is [`docs/OSS-LEDGER.md`](docs/OSS-LEDGER.md) plus the
machine-readable [`docs/oss-ledger.json`](docs/oss-ledger.json).

## Evaluation benchmark data excerpts

`eval/judge-hostile-external.jsonl` contains bounded normalized excerpts or
attack goals derived from upstream MIT-licensed benchmark artifacts. These are
evaluation data only; no upstream benchmark runtime is copied into the bridge.

- AgentDojo — MIT License — Copyright (c) 2024 Edoardo Debenedetti, Jie Zhang,
  Mislav Balunovic, Luca Beurer-Kellner, Marc Fischer, and Florian Tramèr.
- Eggshell — MIT License — Copyright (c) 2026 Check Point AI Security.
- INFUSE — MIT License — Copyright (c) 2026 Anonymous.
- PIArena — MIT License — Copyright (c) 2026 PIArena Authors.
- LivePI task data — CC BY 4.0 — LivePI Authors, "LivePI: A prompt-injection
  benchmark for tool-using AI agents in production-like environments" (2026),
  https://creativecommons.org/licenses/by/4.0/; rows are adapted bounded excerpts.

For each MIT-licensed upstream excerpt, the applicable upstream copyright
notice above and this MIT permission notice are retained:

> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

LivePI excerpts are adaptations under CC BY 4.0 and carry the attribution and
license link above; normalization into bounded judge-hostile JSONL rows is the
made change.

## Existing copyleft ports

`PORTED.md` documents AGPL-3.0 LocalChimera ports in
`src/coordinator/{didkey,registry,coordinator-do}.ts`. Those files retain their
AGPL notices and attribution. New Widespread-owned code is MIT unless a file
header states otherwise.

## Toolchain / demo-only (NOT shipped in product code)

- edge-tts — CC BY-NC-SA 4.0 — demo narration only, never a dependency.
