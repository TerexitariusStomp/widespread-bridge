#!/usr/bin/env bash
# Widespread-ICP — one-command deploy. After this script exits, every
# runtime path is automatic: the tick closes mining epochs, events
# self-heal its verb registry on upgrade, and (unless KEEP_CONTROLLER=1)
# the controller handover leaves zero human principals in power.
#
#   ./deploy.sh              → local replica, auto handover to governance
#   NETWORK=ic ./deploy.sh   → mainnet
#   KEEP_CONTROLLER=1 ./deploy.sh → skip handover (dev/testnet)
#   MINING_CONFIG=path.json  → override the baseline mining cfg
set -euo pipefail
cd "$(dirname "$0")"

DFX="${DFX:-$HOME/.local/share/dfx/bin/dfx}"
NETWORK="${NETWORK:-local}"

if [ "$NETWORK" = "ic" ]; then
  IDENTITY="$($DFX identity whoami 2>/dev/null || echo unknown)"
  if { [ "$IDENTITY" = "default" ] || [ "$IDENTITY" = "anonymous" ] || [ "$IDENTITY" = "unknown" ]; } \
      && [ "${ALLOW_INSECURE_MAINNET_IDENTITY:-0}" != "1" ]; then
    echo "refusing mainnet deploy with insecure/unselected dfx identity '$IDENTITY'" >&2
    echo "create/select a password-protected or hardware-backed funded identity first" >&2
    exit 1
  fi
fi

echo "== build =="
cargo build --release --target wasm32-unknown-unknown

W=target/wasm32-unknown-unknown/release
M=$($DFX canister id market --network "$NETWORK" 2>/dev/null || true)
E=$($DFX canister id events --network "$NETWORK" 2>/dev/null || true)
G=$($DFX canister id governance --network "$NETWORK" 2>/dev/null || true)
T=$($DFX canister id treasury --network "$NETWORK" 2>/dev/null || true)
N=$($DFX canister id entity --network "$NETWORK" 2>/dev/null || true)

if [ -z "${M:-}" ]; then
  echo "== fresh deploy =="
  # init args carry the wiring: events writers=[market], governance
  # electorateSource=market — created first, then args resolved by id.
  for n in market events governance treasury entity; do
    $DFX canister create "$n" --network "$NETWORK"
  done
  M=$($DFX canister id market --network "$NETWORK")
  E=$($DFX canister id events --network "$NETWORK")
  G=$($DFX canister id governance --network "$NETWORK")
  T=$($DFX canister id treasury --network "$NETWORK")
  N=$($DFX canister id entity --network "$NETWORK")
  $DFX canister install events --wasm "$W/widespread_events.wasm" \
      --argument "(opt vec{\"$M\"})" --network "$NETWORK"
  $DFX canister install governance --wasm "$W/widespread_governance.wasm" \
      --argument "(opt \"$M\")" --network "$NETWORK"
  for pair in "market:widespread_market" "treasury:widespread_treasury" "entity:widespread_entity"; do
    n=${pair%%:*}; w=${pair##*:}
    $DFX canister install "$n" --wasm "$W/$w.wasm" --network "$NETWORK"
  done
else
  echo "== upgrade =="
  for pair in "market:widespread_market" "treasury:widespread_treasury" \
      "events:widespread_events" "governance:widespread_governance" \
      "entity:widespread_entity"; do
    n=${pair%%:*}; w=${pair##*:}
    $DFX canister install "$n" --mode upgrade --wasm "$W/$w.wasm" --network "$NETWORK"
  done
  # upgrade re-arms: verb registry self-heals via post_upgrade; belt+braces:
  $DFX canister call events initTxTypes '()' --network "$NETWORK" || true
fi

echo "== wire =="
$DFX canister call market setEventsCanister "(\"$E\")" --network "$NETWORK"

CFG=${MINING_CONFIG:-/dev/stdin}
[ "$CFG" = "/dev/stdin" ] && CFG_JSON='{"enabled":true,"roundRewardWei":"0","alphaBps":"7000","betaBps":"3000","scoutCutBps":"1000","lifePacks":["regnet-eval","tasern-impact","regnet-health"]}' || CFG_JSON=$(cat "$CFG")
$DFX canister call market miningConfigure "(\"$(echo "$CFG_JSON" | sed 's/"/\\"/g')\")" --network "$NETWORK"

echo "== handover =="
if [ "${KEEP_CONTROLLER:-0}" = "1" ]; then
  echo "  KEEP_CONTROLLER=1 — deploy key stays a controller (dev mode)"
else
  DEPLOYER=$($DFX identity get-principal)
  for n in market events treasury entity; do
    $DFX canister update-settings "$n" --add-controller "$G" --network "$NETWORK"
    $DFX canister update-settings "$n" --remove-controller "$DEPLOYER" --network "$NETWORK"
  done
  # governance controls itself — even its own upgrades ride proposals
  $DFX canister update-settings governance --add-controller "$G" --network "$NETWORK"
  $DFX canister update-settings governance --remove-controller "$DEPLOYER" --network "$NETWORK"
  echo "  root is now the governance canister: $G"
fi
echo "done. market=$M events=$E governance=$G treasury=$T entity=$N"
