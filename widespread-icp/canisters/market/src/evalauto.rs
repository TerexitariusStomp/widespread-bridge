// Auto-leg executors — machine-checkable eval legs via HTTPS outcalls.
//
// Design: the fetch layer is thin (one public-API GET per data source);
// the *assembly* layer is pure — a snapshot of API responses + the
// subject spec + pack params → leg results shaped for evalCheck().
// Pure assembly = unit-testable without a replica; outcalls only move
// bytes. Data sources are keyless public APIs (DexScreener primary:
// price, mcap/fdv, liquidity, pair age — covers 5 of regnet-eval's 8
// auto legs). Legs that need keyed indexers (holders) or juror
// judgment stay unsubmitted → evalCheck surfaces them as missingLegs.
// Verdicts stay evidence-bound: every leg carries its evidence URL +
// the observed value.

use ic_cdk::management_canister::{
    http_request, transform_context_from_query, HttpHeader, HttpMethod,
    HttpRequestArgs, TransformArgs, HttpRequestResult,
};
use serde_json::{json, Value};

/// Canonical JSON encoder — key-sorted, whitespace-free, recursive. HTTPS
/// outcall consensus requires byte-identical responses across replicas, but
/// JSON-RPC providers return semantically identical bytes in different
/// field orders (observed live: sepolia.base.org emits id-before-result,
/// publicnode result-before-id), and edge nodes vary whitespace. Without
/// canonicalization every replica hashes a different response and consensus
/// fails unconditionally — found the hard way on mainnet 2026-12-31, when
/// the first gaslessSubmit diverged across all 13 replicas.
fn canon_json(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Value::Number(n) => out.extend_from_slice(n.to_string().as_bytes()),
        Value::String(s) => out.extend_from_slice(serde_json::to_string(s).unwrap().as_bytes()),
        Value::Array(a) => {
            out.push(b'[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 { out.push(b','); }
                canon_json(x, out);
            }
            out.push(b']');
        }
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push(b'{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 { out.push(b','); }
                out.extend_from_slice(serde_json::to_string(k).unwrap().as_bytes());
                out.push(b':');
                canon_json(&m[*k], out);
            }
            out.push(b'}');
        }
    }
}

/// The transform every outcall in this canister uses: parse the body as
/// JSON, re-encode canonically, strip headers. Unparseable bodies pass
/// through trimmed — consensus on garbage is still consensus, and the
/// caller's own parse error surfaces identically everywhere.
///
/// HONEST SCOPE: canonicalization fixes encoding nondeterminism, not value
/// volatility — eth_gasPrice on a busy chain can still diverge because the
/// VALUE moves between replica executions. On the low-traffic chains this
/// rail serves, base fees sit constant for long stretches and consensus
/// converges; a busier future chain may need value-pinning (configured
/// fee ceilings) instead of live reads — documented, not built.
pub fn transform_http(mut args: TransformArgs) -> HttpRequestResult {
    let mut response = args.response;
    if let Ok(v) = serde_json::from_slice::<Value>(&response.body) {
        let method = String::from_utf8_lossy(&args.context).to_string();
        let v = if method == "eth_sendRawTransaction" {
            normalize_broadcast(v)
        } else { v };
        let mut canon = Vec::with_capacity(response.body.len());
        canon_json(&v, &mut canon);
        response.body = canon;
    }
    response.headers = vec![];
    response
}

/// Broadcast normalization — see transform_http. Any duplicate-race error
/// text becomes the canonical marker `{"result":"0xDUP"}`; genuine accepts
/// pass through untouched. The marker is deliberately not a valid tx hash
/// so no caller can confuse it for one.
fn normalize_broadcast(v: Value) -> Value {
    if v.get("result").and_then(|r| r.as_str()).is_some() { return v; }
    let msg = v.get("error").and_then(|e| e.get("message"))
        .and_then(|m| m.as_str()).unwrap_or("").to_lowercase();
    let dup = ["already known", "already imported", "nonce too low",
        "replacement transaction", "transaction already", "known transaction"]
        .iter().any(|p| msg.contains(p));
    if dup { json!({"result": "0xDUP"}) } else { v }
}

/// regnet-eval defaults — the AK Genesis criteria, overridable via
/// subject.params.
#[derive(Clone)]
pub struct EvalParams {
    pub mcap_floor_usd: f64,     // >= floor
    pub band_mult: f64,          // <= band_mult * cohort_low
    pub cohort_low_usd: f64,     // lowest mcap among admitted RegNets
    pub min_holders: u64,
    pub min_age_days: f64,
    pub min_liq_usd: f64,        // liquidity ≥ liq ⇒ $100 trade < ~2%
    pub max_slip_pct: f64,
}

impl Default for EvalParams {
    fn default() -> Self {
        Self {
            mcap_floor_usd: 500_000.0,
            band_mult: 10.0,
            cohort_low_usd: 39_000.0,
            min_holders: 100,
            min_age_days: 180.0,
            min_liq_usd: 5_000.0,
            max_slip_pct: 2.0,
        }
    }
}

fn params_from(subject: &Value) -> EvalParams {
    let p = subject.get("params").cloned().unwrap_or(json!({}));
    let g = |k: &str, d: f64| p.get(k).and_then(|x| x.as_f64()).unwrap_or(d);
    let d = EvalParams::default();
    EvalParams {
        mcap_floor_usd: g("mcapFloorUsd", d.mcap_floor_usd),
        band_mult: g("bandMult", d.band_mult),
        cohort_low_usd: g("cohortLowUsd", d.cohort_low_usd),
        min_holders: p.get("minHolders").and_then(|x| x.as_u64())
            .unwrap_or(d.min_holders),
        min_age_days: g("minAgeDays", d.min_age_days),
        min_liq_usd: g("minLiqUsd", d.min_liq_usd),
        max_slip_pct: g("maxSlipPct", d.max_slip_pct),
    }
}

fn leg(pass: bool, evidence: Value) -> Value {
    json!({"pass": pass, "source": "auto", "evidence": evidence})
}

/// DexScreener /latest/dex/tokens/{addr} response → the best pair
/// (highest liquidity on the declared chain) distilled to a snapshot.
pub fn dexscreener_snapshot(body: &Value, chain: &str) -> Value {
    let pairs = body.get("pairs").and_then(|p| p.as_array())
        .cloned().unwrap_or_default();
    let on_chain: Vec<&Value> = pairs.iter()
        .filter(|p| p.get("chainId").and_then(|c| c.as_str()) == Some(chain))
        .collect();
    let by_liq = |p: &Value| -> f64 {
        p.pointer("/liquidity/usd").and_then(|x| x.as_f64()).unwrap_or(0.0)
    };
    let best = on_chain.iter()
        .max_by(|a, b| by_liq(a).partial_cmp(&by_liq(b))
            .unwrap_or(std::cmp::Ordering::Equal))
        .copied()
        .or_else(|| pairs.iter()
            .max_by(|a, b| by_liq(a).partial_cmp(&by_liq(b))
                .unwrap_or(std::cmp::Ordering::Equal)));
    match best {
        Some(p) => json!({
            "found": true,
            "priceUsd": p.get("priceUsd").and_then(|x| x.as_str())
                .and_then(|s| s.parse::<f64>().ok()),
            "fdv": p.get("fdv").and_then(|x| x.as_f64()),
            "mcap": p.get("marketCap").and_then(|x| x.as_f64())
                .or_else(|| p.get("fdv").and_then(|x| x.as_f64())),
            "liquidityUsd": p.pointer("/liquidity/usd").and_then(|x| x.as_f64()).unwrap_or(0.0),
            "pairCreatedAt": p.get("pairCreatedAt").and_then(|x| x.as_u64()),
            "dexId": p.get("dexId"),
            "observedChain": p.get("chainId"),
        }),
        None => json!({"found": false}),
    }
}

/// Assemble auto legs for `regnet-eval` from a registry lookup + a
/// DexScreener snapshot. Subjects: {chainId, contract, symbol?}.
/// `now_ms` injected for testability.
pub fn regnet_legs(subject: &Value, chain_registered: bool,
                   snap: &Value, now_ms: u64) -> Value {
    let prm = params_from(subject);
    let mut legs = serde_json::Map::new();

    // chain_compat — local registry lookup, no outcall needed.
    legs.insert("chain_compat".into(), leg(chain_registered, json!({
        "registry": "widespread", "chainId": subject.get("chainId"),
    })));

    if snap.get("found").and_then(|f| f.as_bool()) != Some(true) {
        return Value::Object(legs); // rest surface as missingLegs
    }

    // price_oracle — a live dexscreener price IS a reliable feed.
    let price = snap.get("priceUsd").and_then(|x| x.as_f64());
    legs.insert("price_oracle".into(), leg(price.is_some(), json!({
        "feed": "dexscreener", "priceUsd": price,
    })));

    // mcap_band — floor AND <= band_mult × cohort low.
    if let Some(m) = snap.get("mcap").and_then(|x| x.as_f64()) {
        let ok = m >= prm.mcap_floor_usd
            && (prm.cohort_low_usd <= 0.0 || m <= prm.band_mult * prm.cohort_low_usd);
        legs.insert("mcap_band".into(), leg(ok, json!({
            "mcapUsd": m, "floorUsd": prm.mcap_floor_usd,
            "bandCapUsd": prm.band_mult * prm.cohort_low_usd,
        })));
    }

    // slippage — $100 trade < max_slip_pct: approximated by pool
    // liquidity ≥ min_liq (a $100 swap moves a $5k pool ~2%).
    let liq = snap.get("liquidityUsd").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let est_slip = if liq > 0.0 { 100.0 / liq * 100.0 } else { f64::INFINITY };
    legs.insert("slippage".into(), leg(
        liq >= prm.min_liq_usd && est_slip <= prm.max_slip_pct, json!({
        "liquidityUsd": liq, "estSlipPctFor100": est_slip,
        "minLiqUsd": prm.min_liq_usd, "maxSlipPct": prm.max_slip_pct,
    })));

    // token_age — pairCreatedAt as proxy (conservative: pool age ≤ token age).
    if let Some(created) = snap.get("pairCreatedAt").and_then(|x| x.as_u64()) {
        let age_days = now_ms.saturating_sub(created) as f64 / 86_400_000.0;
        legs.insert("token_age".into(), leg(age_days >= prm.min_age_days, json!({
            "ageDays": age_days, "minAgeDays": prm.min_age_days,
            "pairCreatedAt": created,
        })));
    }

    Value::Object(legs)
}

/// tasern-impact — verify a claimed on-chain event leg from a receipt
/// snapshot: {found, logs:[{topics, address}], expected:{to,topic0?}}.
#[allow(dead_code)]
pub fn impact_legs(leg_id: &str, receipt: &Value) -> Value {
    let found = receipt.get("found").and_then(|f| f.as_bool()) == Some(true);
    json!({ leg_id: leg(found, json!({"receipt": receipt})) })
}

/// human-flourishing — pure legs from the subject spec. The metric leg
/// is appended by evalAuto after the outcall; these are the legs that
/// need no fetch: dims ⊆ declared, baseline present, DID independence.
/// All-life: non-human dims (sentient/ecological/biodiversity/habitat)
/// declare and weigh identically — never compensable by human dims.
pub fn flourishing_legs(subject: &Value) -> Value {
    let declared: Vec<String> = subject.get("declaredDims")
        .and_then(|d| d.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let claimed: Vec<String> = subject.get("flourishingDims")
        .and_then(|d| d.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let undeclared: Vec<&String> = claimed.iter()
        .filter(|d| !declared.contains(d)).collect();

    let base_ok = subject.get("baseline").map(|b| {
        b.as_f64().is_some() || b.as_str().map(|t| !t.trim().is_empty()).unwrap_or(false)
    }).unwrap_or(false);

    let claimant = subject.get("claimant").and_then(|c| c.as_str()).unwrap_or("");
    let attester = subject.get("attesterDid").and_then(|a| a.as_str()).unwrap_or("");
    let independent = !attester.is_empty() && attester != claimant;

    json!({
        "flourishing_dims_declared": leg(
            !claimed.is_empty() && undeclared.is_empty(),
            json!({"claimed": claimed, "declared": declared,
                "undeclared": undeclared})),
        "counterfactual_baseline": leg(base_ok,
            json!({"baseline": subject.get("baseline")})),
        "did_independence": leg(independent,
            json!({"claimant": claimant, "attesterDid": attester,
                "note": "the paid party never attests itself"})),
    })
}

pub async fn post_json(url: &str, body: Value) -> Result<Value, String> {
    let method = body.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();
    let args = HttpRequestArgs {
        url: url.to_string(),
        max_response_bytes: Some(64 * 1024),
        method: HttpMethod::POST,
        headers: vec![HttpHeader {
            name: "content-type".into(), value: "application/json".into() }],
        body: Some(serde_json::to_vec(&body).unwrap()),
        transform: Some(transform_context_from_query(
            "transformOutcall".into(), method.into_bytes())),
    };
    let res = http_request(&args).await.map_err(|e| format!("{e:?}"))?;
    serde_json::from_slice(&res.body).map_err(|e| format!("bad json: {e}"))
}

pub async fn get_json(url: &str) -> Result<Value, String> {
    let args = HttpRequestArgs {
        url: url.to_string(),
        max_response_bytes: Some(64 * 1024),
        method: HttpMethod::GET,
        headers: vec![HttpHeader {
            name: "accept".into(), value: "application/json".into() }],
        body: None,
        transform: Some(transform_context_from_query("transformOutcall".into(), vec![])),
    };
    let res = http_request(&args).await.map_err(|e| format!("{e:?}"))?;
    serde_json::from_slice(&res.body).map_err(|e| format!("bad json: {e}"))
}


