# Dependency license inventory

Generated audit of direct dependencies across both protocol repos.
Verdict: **every dependency is commercially usable** — MIT, Apache-2.0,
ISC, Unlicense, or MPL-2.0 (weak file-level copyleft; used unmodified as
libraries, so only license notices are required). No GPL/AGPL anywhere.

## widespread-bridge

| package | installed | license |
|---|---|---|
| @ar-agents/ap2 | 0.3.1 | MIT |
| @atproto/api | 0.31.2 | MIT |
| @cloudflare/workers-types | 5.20261029.1 | MIT OR Apache-2.0 |
| @defuse-protocol/one-click-sdk-typescript | 0.1.26 | ISC |
| @modelcontextprotocol/sdk | 1.32.2 | MIT |
| @noble/curves | 1.9.0 | MIT |
| @noble/hashes | 1.8.0 | MIT |
| @resvg/resvg-wasm | 2.6.2 | MPL-2.0 |
| @serenity-kit/noble-sodium | 0.2.3 | MIT |
| @x402/core | 2.31.0 | Apache-2.0 |
| @x402/near | 2.31.0 | Apache-2.0 |
| chainsig.js | 1.1.16 | MIT |
| elo-rank | 1.0.4 | MIT |
| hono | 4.13.18 | MIT |
| masto | 8.0.0 | MIT |
| metascraper | 5.58.6 | MIT |
| ml-logistic-regression | 2.0.0 | MIT |
| natural | 8.2.6 | MIT |
| nostr-tools | 2.26.0 | Unlicense |
| rss-parser | 3.13.0 | MIT |
| satori | 0.63.2 | MPL-2.0 |
| typescript | 5.9.3 | Apache-2.0 |
| viem | 2.57.17 | MIT |
| vitest | 5.0.5 | MIT |
| wrangler | 4.155.0 | MIT OR Apache-2.0 |
| zod | 4.6.7 | MIT |

## widespread-near

| package | installed | license |
|---|---|---|
| @seer-pm/sdk | 0.0.20 | MIT |
| chainsig.js | 1.1.16 | MIT |
| esbuild | 0.24.2 | MIT |
| near-api-js | 7.4.0 | (MIT AND Apache-2.0) |
| near-sdk-js | 2.0.0 | (MIT AND Apache-2.0) |
| viem | 2.57.17 | MIT |

## Vendored / network deps (no npm package)

| component | source | license |
|---|---|---|
| OPS_HTML / UI surfaces | vendored | project |
| Kleros IArbitrable interface | kleros/kleros | MIT |
| NEAR Intents / 1Click API | api clients | n/a |
| IPFS Kubo RPC + Pinning Service API | protocol | n/a |
## widespread-icp/contrib (authored-for-upstream artifacts)

Reference artifacts this project authored for external repos — see
`widespread-icp/contrib/README.md` for the per-file table. All MIT
(project-authored); not compiled into the canisters. Upstream deps they
target: `@openzeppelin/contracts` (MIT), defi-wonderland `xERC20` (MIT).
