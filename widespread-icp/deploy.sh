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

CREATE_CYCLES="${CREATE_CYCLES:-3000000000000}"
if [ "$NETWORK" = "ic" ]; then
  IDENTITY="$($DFX identity whoami 2>/dev/null || echo unknown)"
  if { [ "$IDENTITY" = "default" ] || [ "$IDENTITY" = "anonymous" ] || [ "$IDENTITY" = "unknown" ]; } \
      && [ "${ALLOW_INSECURE_MAINNET_IDENTITY:-0}" != "1" ]; then
    echo "refusing mainnet deploy with insecure/unselected dfx identity '$IDENTITY'" >&2
    echo "create/select a password-protected or hardware-backed funded identity first" >&2
    exit 1
  fi
  case "$IDENTITY" in
    compromised*|*do-not-use*)
      echo "refusing mainnet deploy with compromised/do-not-use identity '$IDENTITY'" >&2
      exit 1
      ;;
  esac
  PRINCIPAL="$($DFX identity get-principal 2>/dev/null || echo unknown)"
  ACCOUNT_ID="$($DFX ledger account-id 2>/dev/null || echo unknown)"
  CYCLES_TEXT="$($DFX cycles balance --network ic 2>/dev/null || true)"
  TC="$(printf '%s\n' "$CYCLES_TEXT" | sed -n 's/^\([0-9][0-9.]*\) TC.*/\1/p' | head -1)"
  echo "mainnet identity: $IDENTITY"
  echo "principal:        $PRINCIPAL"
  echo "ICP account:      $ACCOUNT_ID"
  echo "cycles balance:   ${CYCLES_TEXT:-unknown}"
  # dfx provisions 3T per fresh canister by default; five canisters need 15T
  # before install/execution margin. CREATE_CYCLES is raw cycles per canister.
  MINIMUM_TC="${MINIMUM_TC:-$(awk -v c="$CREATE_CYCLES" 'BEGIN { printf "%.3f", c * 5 / 1000000000000 }')}"
  if [ "${SKIP_MAINNET_FUNDING_CHECK:-0}" != "1" ]; then
    if ! awk -v have="${TC:-0}" -v need="$MINIMUM_TC" 'BEGIN { exit !(have + 0 >= need + 0) }'; then
      echo "insufficient cycles for a fresh five-canister deploy: need ${MINIMUM_TC}T" >&2
      echo "fund the identity above, convert ICP with: dfx cycles convert --network ic --amount <icp>" >&2
      echo "then re-run; set SKIP_MAINNET_FUNDING_CHECK=1 only for pre-created canisters" >&2
      exit 1
    fi
  fi
fi

echo "== build =="
cargo build --release --target wasm32-unknown-unknown

W_RAW=target/wasm32-unknown-unknown/release
W="$W_RAW"
if [ "${WASM_OPT:-1}" != "0" ]; then
  echo "== optimize wasm =="
  mkdir -p "$W_RAW/opt"
  for w in widespread_market widespread_treasury widespread_events widespread_governance widespread_entity; do
    if command -v wasm-opt >/dev/null 2>&1; then
      wasm-opt -Oz --strip-debug --strip-producers "$W_RAW/$w.wasm" -o "$W_RAW/opt/$w.wasm"
    else
      npx --yes -p binaryen@132.0.0 wasm-opt -Oz --strip-debug --strip-producers "$W_RAW/$w.wasm" -o "$W_RAW/opt/$w.wasm"
    fi
    if command -v libdeflate-gzip >/dev/null 2>&1; then
      libdeflate-gzip -n -12 -c "$W_RAW/opt/$w.wasm" > "$W_RAW/opt/$w.wasm.gz"
    else
      gzip -n -9 -c "$W_RAW/opt/$w.wasm" > "$W_RAW/opt/$w.wasm.gz"
    fi
  done
  W="$W_RAW/opt"
fi
WSUF=.wasm.gz
[ "${WASM_OPT:-1}" = "0" ] && WSUF=.wasm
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
    $DFX canister create "$n" --network "$NETWORK" --with-cycles "$CREATE_CYCLES"
  done
  M=$($DFX canister id market --network "$NETWORK")
  E=$($DFX canister id events --network "$NETWORK")
  G=$($DFX canister id governance --network "$NETWORK")
  T=$($DFX canister id treasury --network "$NETWORK")
  N=$($DFX canister id entity --network "$NETWORK")
  $DFX canister install events --wasm "$W/widespread_events$WSUF" \
      --argument "(opt vec{\"$M\"})" --network "$NETWORK"
  $DFX canister install governance --wasm "$W/widespread_governance$WSUF" \
      --argument "(opt \"$M\")" --network "$NETWORK"
  for pair in "market:widespread_market" "treasury:widespread_treasury" "entity:widespread_entity"; do
    n=${pair%%:*}; w=${pair##*:}
    $DFX canister install "$n" --wasm "$W/$w$WSUF" --network "$NETWORK"
  done
else
  echo "== upgrade =="
  for pair in "market:widespread_market" "treasury:widespread_treasury" \
      "events:widespread_events" "governance:widespread_governance" \
      "entity:widespread_entity"; do
    n=${pair%%:*}; w=${pair##*:}
    $DFX canister install "$n" --mode upgrade --wasm "$W/$w$WSUF" --network "$NETWORK"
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
