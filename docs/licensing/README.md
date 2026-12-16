# Compliance and SBOM workflow

`npm run compliance` is the reproducible local gate for dependency inventory,
licenses, vulnerability scanning, and the custom-code ledger. The scanner
binaries are deliberately not committed. They are expected in `.tools/bin` or
on `PATH`:

- Syft 1.57.2 — scoped SBOM generation
- Grype 0.122.1 — vulnerability matching
- Grant 0.8.0 — SBOM license policy
- cargo-deny 0.22.3 — Rust license policy
- pip-licenses — Python license inventory
- license-checker — npm license policy
- scc 4.1.0 — LOC measurement

Generated SBOMs and scan reports are local artifacts under `sbom/` and
`docs/licensing/`; they are ignored rather than committed because they are
large, timestamped, and reproducible from locked inputs.

## Scoped surfaces

The first full-repository Syft scan mixed production dependencies with research
references, nested package locks, vendored artifacts, and test fixtures. That
was not a meaningful product surface. The gate therefore scans pinned inputs
for four separately deployable dependency graphs:

| surface | input | SBOM |
| --- | --- | --- |
| worker/npm | `package-lock.json` | `sbom/scoped/js.{cdx,spdx}.json` |
| certification Python | `eval/requirements.lock.txt` | `sbom/scoped/python.{cdx,spdx}.json` |
| ICP Rust workspace | `widespread-icp/Cargo.lock` | `sbom/scoped/rust-icp.{cdx,spdx}.json` |
| NEAR Rust contract | `widespread-near/contracts/market-rs/Cargo.lock` | `sbom/scoped/rust-near.{cdx,spdx}.json` |

Grype runs against every scoped CycloneDX SBOM and writes
`docs/licensing/scoped/grype-*.json`. High or critical findings fail the
compliance gate. Medium and low findings are reported in
`docs/licensing/compliance-summary.json` and require documented remediation or
a bounded upstream-unfixed exception because several findings are transitive
major-version upgrades or upstream-unfixed advisories.

## License policy

`docs/licensing/grant.yaml` is the explicit license policy. It allows
permissive licenses and copyleft, and denies non-commercial/unknown licenses.
Grant is authoritative for the npm SBOM because npm lock/package metadata
carries license information. Python and Rust lockfiles do not carry enough
license metadata for Syft/Grant to evaluate them honestly, so their
authoritative ecosystem gates are `pip-licenses` and `cargo-deny`.

Grant exceptions are narrow and documented in the policy file:
`widespread-discovery` is a first-party workspace package, while four legacy
npm transitive packages whose lock metadata lacks license fields were manually
verified in `node_modules` (`sylvester` MIT, `eyes` MIT, `isostring` MIT, and
`text-encoding-utf-8` public-domain dedication). Python metadata likewise omits
licenses for `agent-client-protocol` and `sigstore-models`; their installed
license files were manually verified as Apache-2.0 and MIT respectively.

Copyleft currently present in the npm graph:

- `satori`, `@resvg/resvg-wasm`, and `lightningcss`: MPL-2.0. They are used as
  unmodified package dependencies; their MPL file-level copyleft remains inside
  those packages.
- `@img/sharp-libvips-linux-x64` and `@img/sharp-libvips-linuxmusl-x64`:
  LGPL-3.0-or-later optional platform binaries in the development/tooling
  graph. They are unmodified upstream shared-library distributions and are not
  copied into first-party Widespread source files.

SciPy wheels can bundle LGPL-licensed runtime support libraries such as
libquadmath. We use the unmodified upstream wheel; notices are retained in the
installed distribution. No copyleft upstream source is copied into first-party
Widespread source files.

## Residual vulnerability exceptions, 2026-12-15

The scoped gate has zero high/critical findings, zero Python findings, and zero
Rust findings. One low-severity npm advisory remains without a fixed upstream
release:

- GHSA-848j-6mx2-7j84 (`elliptic`, all versions): reached through
  `@nearai/inference-sdk` → `@phala/dcap-qvl` and through `@x402/near` →
  `@near-js/crypto` → `secp256k1`. npm audit reports the same single advisory
  once per dependent branch. This is a bounded upstream-unfixed exception, not
  a dismissal: replacing it would require upstream NEAR/x402/TEE verifier
  changes or a protocol-level replacement. Reassess on every dependency update;
  any high/critical finding now fails `npm run compliance` automatically.

Earlier moderate/high npm findings were removed by dropping unused root-worker
dependencies (`@atproto/api`, `metascraper`, and `chainsig.js`; their separate
nested-project uses were not removed) and by pinning the vulnerable `fflate`
line. The ICP `rand`/`getrandom` wasm-build blocker was remediated by pinning
`libsecp256k1` 0.7.2 with default features disabled and only `static-context`
enabled; the recovery primitive is covered by a regression test and the scoped
Rust scan remains clean.

## Why not ORT in this phase

ORT is a orchestration framework, not a license database. In this repository it
would invoke the same classes of ecosystem analyzers and then require a second
policy layer for npm/Python/Rust. The current phase uses the underlying tools
directly against pinned lock artifacts: Syft for SBOM shape, Grype for
vulnerabilities, Grant for SBOM license policy, license-checker for npm,
pip-licenses for Python, and cargo-deny for Rust. That is more precise and
easier to reproduce than adding an unconfigured ORT abstraction. ORT should be
revisited when the project needs multi-repository policy inheritance or a
single audited container-image release process.

## Container surfaces

The certified-judge serving deployment now uses the pinned text-only derived
image in `eval/judge-vllm-text.Dockerfile`. Its immutable upstream base is
`docker.io/vllm/vllm-openai@sha256:2bc6605febd23ee04e059289f098f85346c403fb43c674df16279ed1aeb7d9ff`
(vLLM `v0.35.0`, linux/amd64). The derived image removes the optional
multimodal/KV-connector runtime packages that carried the worst inherited
exposure (`ffmpeg`, OpenCV, torchcodec, PyNvVideoCodec, and Mooncake), updates
the vulnerable OS/Python packages needed by the text serving path, removes the
`uv` installer after build, and restores the `python`/`python3` executables
required by Modal and the vLLM entrypoint.

`SCAN_JUDGE_IMAGE=1 npm run compliance` builds that Dockerfile locally (using
Docker layer cache when the input is unchanged) and scans the resulting derived
filesystem, not merely the upstream base. The scan is opt-in because the GPU
image is very large. Image extraction uses `sbom/tmp` by default rather than a
small tmpfs `/tmp`; set `COMPLIANCE_TMPDIR` to override that location. A
2026-12-16 Syft 1.57.2/Grype 0.122.1 scan of local build
`widespread-judge-vllm@sha256:4efe52796a7455ceb33ea11f4f94429eae6ded9ff9534f499f0700f476c69369`
produced **zero high or critical matches**. Grype reported 403 total matches:
348 medium, 47 low, and 8 negligible. These are match instances rather than
unique advisories; the remaining medium/low instances are all Ubuntu `deb`
userland/toolchain matches (96 unique medium advisories and 12 unique low
advisories), not Python/Rust application dependencies or the removed
multimodal/ffmpeg stacks. They are a bounded residual exception because the
vLLM runtime image intentionally carries CUDA/compiler userland needed for its
kernel/toolchain environment; reassess them on every base-image or Grype-DB
update. They do not weaken the automatic high/critical failure gate.

This replaces the historical Halo convenience image
`public.ecr.aws/whitecircle/halo@sha256:d52223b873a9e58f281591b1fb1f149d8fd5a75da2ed44ddb6cf18c729f930db`
(`vllm-0.32.0-1.3.0`). The exact digest scan of that old image on 2026-12-16
failed badly: 4,280 total Grype matches, including 8 Critical and 157 High
severity match instances. That measurement remains evidence that the Halo
image was not production-clean; it must not be treated as a clean-image
baseline.

The derived image is source-pinned and compliance-scanned, but it is not yet an
immutable registry-published production digest. Modal builds the same pinned
Dockerfile through `modal.Image.from_dockerfile`; the scan therefore validates
the exact locally built filesystem while the deployed-build digest remains
operationally bounded by Modal's build of the same input. The OLMo measurement
endpoint has been redeployed from this source-pinned image, GPU-loaded, smoke
tested, and behaviorally remeasured. Publishing the built image to an immutable
registry digest and pinning that digest remains the stronger final promotion
step.

The repository also has development container definitions (`Dockerfile` and
`marketplace/Dockerfile`), but no committed production digest for images built
from this repository. Scanning a base image alone would not represent the final
image; scanning the whole build context without a digest is equally misleading.
The dependency portions are covered by the pinned npm/Python scans above.
`.dockerignore` now prevents the multi-GiB work tree from being sent as build
context, but exact first-party image SBOMs remain gated on producing immutable
build digests.
