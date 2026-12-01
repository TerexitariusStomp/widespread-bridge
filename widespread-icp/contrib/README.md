# contrib/ — provenance + license

Artifacts authored by this project **for upstream/external repos**, kept
in-tree as reference. They are not runtime dependencies of the canister
workspace — nothing here is compiled into the canisters. Everything in
this directory is **MIT** (same as the repo root `LICENSE`); the `.sol`
files carry SPDX headers.

| artifact | authored for | upstream license context |
|---|---|---|
| `ak/B3TRBurnableWrapper.sol` | VeBetterDAO B3TR (VeChain) — wraps non-burnable B3TR 1:1 into wB3TR with a readable burn event | wrapper is ours (MIT); depends on `@openzeppelin/contracts` (MIT) |
| `ak/DOVUBurnableWrapper.sol` | DOVU — same lock-mint/burn-for-regen shape | ours (MIT); OpenZeppelin (MIT) |
| `ak/CanisterBridgeAdapter.sol` | AKK xERC20 bridge — per-chain adapter the market canister's chain-key EOA drives | ours (MIT); targets defi-wonderland `xERC20` (MIT) |
| `ak/regnet-normalization.md` | anti-krisis RegNet admission — burn-weight normalization spec | doc, ours (MIT) |
| `ak/pause-on-challenge.diff` | anti-krisis miner lifecycle — challenge-window freeze sketch (shape only; their contract is private) | ours (MIT) |
| `ak/AKK-token-deploy.md` | AKK token deployment recipe on defi-wonderland `xERC20` (ERC-7281, MIT) | doc, ours (MIT) |
| `jimbo/widespread-entries.patch` | `agents.json` registration entries for the widespread market surface | ours (MIT); patch targets the external registry repo |
| `jimbo/llms-entry.md` | llms.txt entry advertising the market surface to tasern.quest agents | ours (MIT) |

If an artifact is ever upstreamed and dropped from this tree, delete its
row. If a third-party file is ever vendored here, it gets its own row
with upstream license + a license-file copy — same discipline as
`LICENSES.md`.
