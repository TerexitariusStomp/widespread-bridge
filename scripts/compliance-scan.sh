#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
TOOLS="$PWD/.tools/bin"
[ -x "$TOOLS/syft" ] && export PATH="$TOOLS:$HOME/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH"
mkdir -p sbom/scoped docs/licensing/scoped sbom/tmp
export TMPDIR="${COMPLIANCE_TMPDIR:-$PWD/sbom/tmp}"

scan_names=(js python rust-icp rust-near)
surfaces=(
  "js package-lock.json"
  "python eval/requirements.lock.txt"
  "rust-icp widespread-icp/Cargo.lock"
  "rust-near widespread-near/contracts/market-rs/Cargo.lock"
)
for item in "${surfaces[@]}"; do
  read -r name target <<<"$item"
  syft "file:$target" -o "cyclonedx-json=sbom/scoped/$name.cdx.json" -o "spdx-json=sbom/scoped/$name.spdx.json" >/dev/null
  grype "sbom:sbom/scoped/$name.cdx.json" -o json > "docs/licensing/scoped/grype-$name.json"
done

# The serving image is built from the pinned text-only Dockerfile used by the
# Modal deployment. Scanning is opt-in because the GPU image is heavyweight;
# SCAN_JUDGE_IMAGE=1 builds locally (using cache when possible) and scans that
# exact derived filesystem rather than the mutable upstream base surface.
if [ "${SCAN_JUDGE_IMAGE:-0}" = "1" ]; then
  python3 -c 'import sys; d=open("eval/judge-vllm-text.Dockerfile").read(); s=open("eval/modal_judge_server.py").read(); base=next((l for l in d.splitlines() if l.startswith("FROM ")),""); bad=None if "@sha256:" in base and "from_dockerfile(\"eval/judge-vllm-text.Dockerfile\")" in s else "judge deployment must use the digest-pinned text Dockerfile"; bad and sys.exit(bad)'
  docker build -q -f eval/judge-vllm-text.Dockerfile -t widespread-judge-vllm:compliance-scan eval >/dev/null
  scan_names+=(judge-image)
  syft docker:widespread-judge-vllm:compliance-scan -o "cyclonedx-json=sbom/scoped/judge-image.cdx.json" -o "spdx-json=sbom/scoped/judge-image.spdx.json" >/dev/null
  grype "sbom:sbom/scoped/judge-image.cdx.json" -o json > "docs/licensing/scoped/grype-judge-image.json"
fi

# Grant evaluates licenses discoverable from the SBOM. Python/Rust lockfiles do
# not carry license metadata, so their authoritative gates are pip-licenses and
# cargo-deny below; Grant remains the SBOM license-policy gate for the npm graph.
grant check sbom/scoped/js.cdx.json -c docs/licensing/grant.yaml \
  -f docs/licensing/scoped/grant-js.json --no-output >/dev/null

npx --yes license-checker@25 --summary --excludePrivatePackages \
  --onlyAllow "MIT;Apache-2.0;BSD-2-Clause;BSD-3-Clause;ISC;0BSD;Unlicense;CC0-1.0;Public Domain;BlueOak-1.0.0;MPL-2.0;LGPL-3.0-only;LGPL-3.0-or-later;GPL-3.0-only;GPL-3.0-or-later;AGPL-3.0-only;AGPL-3.0-or-later" \
  > docs/licensing/scoped/license-checker.txt

if [ -x .venv-judge/bin/pip-licenses ]; then
  .venv-judge/bin/pip-licenses --format=json --output-file=docs/licensing/python-licenses.json >/dev/null
else
  echo "missing .venv-judge/bin/pip-licenses" >&2
  exit 1
fi

python3 - <<'PYGATE'
import json, sys
rows = json.load(open('docs/licensing/python-licenses.json'))
unknown_ok = {'agent-client-protocol', 'sigstore-models'}  # manually verified Apache-2.0/MIT
allowed = ('mit', 'apache', 'bsd', 'isc', '0bsd', 'unlicense', 'cc0', 'public domain', 'blueoak',
           'mpl', 'lgpl', 'gpl', 'agpl', 'psf', 'python software foundation', 'cnri-python', 'zlib')
bad = []
for row in rows:
    name, lic = row.get('Name', '?'), row.get('License', '')
    low = lic.lower()
    if 'non-commercial' in low or 'cc-by-nc' in low:
        bad.append(f'{name}: non-commercial license {lic[:80]}')
    elif low in ('unknown', '') and name not in unknown_ok:
        bad.append(f'{name}: unknown license')
    elif low not in ('unknown', '') and not any(x in low for x in allowed):
        bad.append(f'{name}: unreviewed license {lic[:80]}')
if bad:
    sys.exit('python license gate failed: ' + '; '.join(bad))
print('python licenses ok')
PYGATE

(cd widespread-icp && cargo-deny check licenses)
(cd widespread-near/contracts/market-rs && cargo-deny check licenses)

python3 - "${scan_names[@]}" <<'PY'
import json, collections, sys
summary = {}
scan_names = sys.argv[1:]
for name in scan_names:
    path = f'docs/licensing/scoped/grype-{name}.json'
    matches = json.load(open(path)).get('matches', [])
    sev = collections.Counter((m.get('vulnerability') or {}).get('severity', 'unknown') for m in matches)
    unique = len({(m.get('vulnerability') or {}).get('id') for m in matches})
    summary[name] = {'matches': len(matches), 'unique_advisories': unique, 'severity': dict(sev)}
blocking = {
    name: {'High': v['severity'].get('High', 0), 'Critical': v['severity'].get('Critical', 0)}
    for name, v in summary.items() if v['severity'].get('High', 0) or v['severity'].get('Critical', 0)
}
out = {'schema': 'wide-compliance-summary/1', 'grype': summary, 'high_or_critical': blocking}
open('docs/licensing/compliance-summary.json', 'w').write(json.dumps(out, indent=2, sort_keys=True) + '\n')
print(json.dumps(out, indent=2, sort_keys=True))
if blocking:
    sys.exit('high/critical vulnerabilities in scoped dependency graph: ' + ', '.join(sorted(blocking)))
PY
