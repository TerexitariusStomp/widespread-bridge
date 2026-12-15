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
- @atproto/api — MIT (AT Protocol receipts)
- @defuse-protocol/one-click-sdk-typescript — ISC
- probot — ISC; @octokit/rest — MIT (GitHub App surface)
- isomorphic-git — MIT; dockerode — Apache-2.0 (runner)
- @noble/ed25519 / @noble/curves / @noble/hashes — MIT (cryptographic primitives)
- sigstore, @sigstore/rekor-types — Apache-2.0 (Rekor attestations)
- kleros — MIT (dispute arbitration interface)
- hermes-agent — MIT (agent runtime)
- nostr-tools — Unlicense
- MPL-licensed imaging/font transitive dependencies — MPL-2.0 where present

## Certified-judge OSS inventory

The authoritative inventory for evaluation, injection robustness,
post-training, serving, provenance, competitor interoperability, exclusions,
and license status is [`docs/OSS-LEDGER.md`](docs/OSS-LEDGER.md) plus the
machine-readable [`docs/oss-ledger.json`](docs/oss-ledger.json).

## Existing copyleft ports

`PORTED.md` documents AGPL-3.0 LocalChimera ports in
`src/coordinator/{didkey,registry,coordinator-do}.ts`. Those files retain their
AGPL notices and attribution. New Widespread-owned code is MIT unless a file
header states otherwise.

## Toolchain / demo-only (NOT shipped in product code)

- edge-tts — CC BY-NC-SA 4.0 — demo narration only, never a dependency.
