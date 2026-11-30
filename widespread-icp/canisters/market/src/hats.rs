// hats.rs — Intentional-Hats semantics ported to the canister.
// The worker reads NEAR-contract hat records and scores specs in TS;
// here hats are spec objects in the market map and the scoring is the
// same deterministic machinery — vetoes absolute, alignment = mean of
// matched-domain prefs, opportunities ranked alignment × reward / cost.
//
// Keyword→domain matching uses substring sets rather than the worker's
// regexes — same mechanism, slightly coarser granularity.

use serde_json::{json, Map, Value};

fn vstr(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

/// domain → keyword alternatives (substring match on lowercased spec).
/// Mirrors the worker's DOMAIN_KEYWORDS regexes.
fn domain_keywords() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("oss-infra", vec!["oss", "open source", "open-source", "infra",
            "protocol", "refactor", "dependency"]),
        ("climate", vec!["climate", "carbon", "regen", "energy",
            "environment"]),
        ("security", vec!["secur", "audit", "vuln", "crypto", "key",
            "auth"]),
        ("surveillance", vec!["surveil", "tracking", "ads", "dark pattern",
            "dark-pattern"]),
        ("docs", vec!["docs", "readme", "tutorial", "guide"]),
        ("frontend", vec!["ui", "frontend", "design", "css", "component"]),
    ]
}

/// Domains a spec matches — same output shape as specDomains().
pub fn spec_domains(spec: &str) -> Vec<String> {
    let s = spec.to_lowercase();
    domain_keywords().into_iter()
        .filter(|(_, kws)| kws.iter().any(|k| s.contains(k)))
        .map(|(d, _)| d.to_string())
        .collect()
}

/// Deterministic stance eval — port of stanceScore(): vetoes are
/// absolute; otherwise alignment is the mean of matched-domain prefs
/// (no match → support, score 0).
pub fn stance_score(hat: &Value, spec: &str) -> Value {
    let stance = hat.get("stance").cloned().unwrap_or(json!({}));
    let prefs = stance.get("prefs").cloned().unwrap_or(json!({}));
    let vetoes: Vec<String> = stance.get("vetoes")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let mut reasons: Vec<String> = vec![];
    let low = spec.to_lowercase();
    for v in &vetoes {
        // worker strips "-adja…" suffixes and trailing 's' then substring-
        // matches — same here.
        let mut probe = v.to_lowercase();
        if let Some(i) = probe.find("-adja") { probe.truncate(i); }
        if probe.ends_with('s') { probe.pop(); }
        if low.contains(&probe) {
            return json!({"support": false, "score": -1,
                "reasons": [format!("veto: {v}")]});
        }
    }
    let domains = spec_domains(spec);
    let (mut sum, mut hits) = (0.0f64, 0usize);
    for d in &domains {
        if let Some(p) = prefs.get(d).and_then(|x| x.as_f64()) {
            sum += p; hits += 1;
            reasons.push(format!("{}:{}{}", d, if p >= 0.0 { "+" } else { "" }, p));
        }
    }
    let score = if hits > 0 { sum / hits as f64 } else { 0.0 };
    json!({"support": score > 0.0 || hits == 0, "score": score,
        "reasons": reasons})
}

/// Complexity estimate — port of estCost().
pub fn est_cost(spec: &str) -> f64 {
    let s = spec.to_lowercase();
    let mut c = 1.0f64;
    if ["smart contract", "smartcontract", "consensus", "crypt", "mpc",
        "tee", "zero knowledge", "zero-knowledge"]
        .iter().any(|k| s.contains(k)) { c += 3.0; }
    if ["audit", "security", "vuln"].iter().any(|k| s.contains(k)) { c += 2.0; }
    if ["refactor", "migrat", "architecture"].iter().any(|k| s.contains(k)) { c += 1.5; }
    if ["docs", "readme", "typo", "comment"].iter().any(|k| s.contains(k)) { c -= 0.5; }
    c.max(0.5)
}

/// Earned stance — port of earnedStance(): paid verdicts nudge prefs up,
/// refunds/derivatives/rejections down. verdicts = [{spec, outcome}].
pub fn earned_stance(hat: &Value, verdicts: &[Value]) -> Value {
    let mut prefs: Map<String, Value> = hat.get("stance")
        .and_then(|s| s.get("prefs"))
        .and_then(|p| p.as_object()).cloned().unwrap_or_default();
    let mut earned: Map<String, Value> = Map::new();
    let mut used = 0usize;
    for v in verdicts {
        let outcome = vstr(v, "outcome").to_lowercase();
        let delta = match outcome.as_str() {
            "paid" => 0.15, "derivative" => -0.1,
            "refunded" | "rejected" => -0.2, _ => continue,
        };
        used += 1;
        for d in spec_domains(&vstr(v, "spec")) {
            let cur = prefs.get(&d).and_then(|x| x.as_f64()).unwrap_or(0.0);
            prefs.insert(d.clone(), json!(cur + delta));
            let ecur = earned.get(&d).and_then(|x| x.as_f64()).unwrap_or(0.0);
            earned.insert(d, json!(ecur + delta));
        }
    }
    json!({"prefs": prefs, "earned": earned, "verdictsUsed": used})
}

/// Identity ref parsing — port of parseIdentityRef().
pub fn parse_identity_ref(r: &str) -> Value {
    if let Some(rest) = r.strip_prefix("erc8004:") {
        let mut it = rest.splitn(2, ':');
        if let (Some(cid), Some(aid)) = (it.next(), it.next()) {
            if let Ok(n) = cid.parse::<u64>() {
                return json!({"kind":"erc8004","chainId":n,"agentId":aid});
            }
        }
    }
    if let Some(rest) = r.strip_prefix("at://") {
        let mut it = rest.splitn(2, '/');
        let did = it.next().unwrap_or("");
        let rec = it.next().unwrap_or("");
        if !did.is_empty() {
            return json!({"kind":"atproto","did":did,
                "record": if rec.is_empty() { Value::Null }
                    else { json!(rec) }});
        }
    }
    let low = r.to_lowercase();
    if low.ends_with(".near") || low.ends_with(".testnet") {
        if low.chars().all(|c| c.is_ascii_lowercase()
            || c.is_ascii_digit() || c == '-' || c == '.') {
            return json!({"kind":"near","account":r});
        }
    }
    json!({"kind":"opaque","raw":r})
}

/// Ranked opportunities — port of hatsOpportunities(): funded open
/// markets scored by alignment × reward / estCost; vetoes excluded.
/// `reward` is the locked credit amount (canister units, no yocto norm).
pub fn opportunities(hat: &Value, markets: &[Value]) -> Value {
    let mut ranked: Vec<Value> = markets.iter().filter_map(|m| {
        let spec = vstr(m, "spec");
        let s = stance_score(hat, &spec);
        let reward = vstr(m, "locked").parse::<f64>()
            .or_else(|_| vstr(m, "amount").parse::<f64>()).unwrap_or(0.0);
        let cost = est_cost(&spec);
        let support = s.get("support").and_then(|x| x.as_bool()).unwrap_or(false);
        let align = s.get("score").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let score = if support { align.max(0.1) * reward / cost } else { -1.0 };
        if score <= 0.0 { return None; }
        Some(json!({"marketId": vstr(m, "marketId"), "spec": spec,
            "reward": reward, "estCost": cost, "alignment": align,
            "score": score,
            "reasons": s.get("reasons").cloned().unwrap_or(json!([]))}))
    }).collect();
    ranked.sort_by(|a, b| b.get("score").and_then(|x| x.as_f64())
        .unwrap_or(0.0)
        .partial_cmp(&a.get("score").and_then(|x| x.as_f64()).unwrap_or(0.0))
        .unwrap_or(std::cmp::Ordering::Equal));
    json!({"hatId": vstr(hat, "hatId"), "wearer": vstr(hat, "wearer")
        .if_empty(vstr(hat, "holder")), "ranked": ranked,
        "evaluated": markets.len()})
}

trait IfEmpty { fn if_empty(self, d: String) -> String; }
impl IfEmpty for String {
    fn if_empty(self, d: String) -> String { if self.is_empty() { d } else { self } }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hat() -> Value {
        json!({"hatId":"7","orgId":"2","wearer":"agent.near",
            "stance":{"prefs":{"climate":0.8,"security":0.5,"oss-infra":0.6},
                "vetoes":["surveillance","weapons"]}})
    }

    #[test]
    fn domains_match() {
        assert_eq!(spec_domains("refactor the carbon audit docs"),
            vec!["oss-infra", "climate", "security", "docs"]);
    }

    #[test]
    fn veto_is_absolute() {
        let s = stance_score(&hat(), "build surveillance tooling");
        assert_eq!(s["support"], json!(false));
    }

    #[test]
    fn alignment_is_mean_pref() {
        let s = stance_score(&hat(), "climate security audit");
        let sc = s["score"].as_f64().unwrap();
        assert!((sc - 0.65).abs() < 1e-9, "{sc}");
        assert_eq!(s["support"], json!(true));
    }

    #[test]
    fn no_match_supports_with_zero() {
        let s = stance_score(&hat(), "fix a typo in latin grammar");
        assert_eq!(s["support"], json!(true));
        assert_eq!(s["score"].as_f64().unwrap(), 0.0);
    }

    #[test]
    fn earned_nudges() {
        let e = earned_stance(&hat(), &[
            json!({"spec":"carbon capture","outcome":"paid"}),
            json!({"spec":"docs typo","outcome":"rejected"}),
        ]);
        let prefs = &e["prefs"];
        assert!((prefs["climate"].as_f64().unwrap() - 0.95).abs() < 1e-9);
        assert!((prefs["docs"].as_f64().unwrap() + 0.2).abs() < 1e-9);
        assert_eq!(e["verdictsUsed"], json!(2));
    }

    #[test]
    fn identity_refs() {
        assert_eq!(parse_identity_ref("erc8004:8453:42")["kind"], "erc8004");
        assert_eq!(parse_identity_ref("at://did:plc:x/app.bsky.feed.post/y")["kind"], "atproto");
        assert_eq!(parse_identity_ref("agent.near")["kind"], "near");
        assert_eq!(parse_identity_ref("opaque thing!")["kind"], "opaque");
    }

    #[test]
    fn opp_ranking() {
        let mkts = vec![
            json!({"marketId":"1","spec":"climate audit","locked":"100"}),
            json!({"marketId":"2","spec":"surveillance tracker","locked":"1000"}),
            json!({"marketId":"3","spec":"carbon docs","locked":"50"}),
        ];
        let o = opportunities(&hat(), &mkts);
        let ranked = o["ranked"].as_array().unwrap();
        // vetoed market excluded; docs discount makes "carbon docs"
        // (0.8×50/0.5=80) beat "climate audit" (0.65×100/3≈21.7)
        assert!(ranked.iter().all(|r| r["marketId"] != "2"));
        assert_eq!(ranked[0]["marketId"], "3", "{o}");
    }
}
