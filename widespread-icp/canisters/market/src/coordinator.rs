//! coordinator.rs — the volunteer compute-node mesh, spec-object port
//! of the worker's CoordinatorDO. Pure logic lives here (selection,
//! result validation, scoring, audit chain) — lib.rs holds the records.
//!
//! Transport difference, honestly stated: the DO pushes JOB_DISPATCH
//! over websockets; a canister can't hold server-side ws connections,
//! so nodes poll — nodePoll() returns the node's outstanding
//! assignments. Semantics identical, delivery pull-not-push.

use serde_json::{json, Value};

// task-type registry — registered ranges collapse out-of-range to 0
pub const CANONICAL_STORAGE: i64 = 1;
const CANONICAL_BANDWIDTH: i64 = 3;
pub const PROJECT_CANARY: i64 = 206;      // project-range canary
pub const WIDESPREAD_CANARY: i64 = 420;
pub const RESOURCE_COMPUTE: i64 = 410;
pub const RESOURCE_BANDWIDTH: i64 = 411;
pub const RESOURCE_STORAGE: i64 = 412;
pub const MAX_REPLICAS: i64 = 4;
pub const HEARTBEAT_MS: u64 = 60_000;
pub const HARD_JOB_MIN_SCORE: i64 = 15;

pub fn in_registered_range(n: i64) -> bool {
    (0..=3).contains(&n)
        || (100..=103).contains(&n)
        || (200..=206).contains(&n)
        || (300..=301).contains(&n)
        || (400..=499).contains(&n)
}

pub fn normalize_task_types(tt: &[i64]) -> Vec<i64> {
    tt.iter().map(|&n| if in_registered_range(n) { n } else { 0 }).collect()
}

/// Gated-tier claims (300+: swarm + widespread) require durable nodes.
pub fn strip_gated_claims(tt: &[i64], durable: bool) -> Vec<i64> {
    if durable { tt.to_vec() } else {
        tt.iter().map(|&n| if n >= 300 { 0 } else { n }).collect()
    }
}

/// Capability score — webgpu10 + gpu5 + min(cores,8) + min(ram,16)
/// + deviceTrust*10 + coordinator trust + battery nudge.
pub fn node_score(v: &Value) -> i64 {
    let c = v.get("capabilities").cloned().unwrap_or(json!({}));
    let num = |k: &str| c.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0) as i64;
    let flag = |k: &str| c.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    (if flag("hasWebGPU") { 10 } else { 0 })
        + (if flag("hasGpu") { 5 } else { 0 })
        + num("cpuCores").min(8)
        + num("ramGb").min(16)
        + num("deviceTrustScore") * 10
        + v.get("trust").and_then(|x| x.as_i64()).unwrap_or(0)
        + if flag("batterySaver") { -3 } else { 0 }
}

fn alive(v: &Value, now_ns: u64) -> bool {
    let hb: u64 = v.get("lastHeartbeat").and_then(|x| {
        x.as_str().and_then(|s| s.parse().ok()).or_else(|| x.as_u64())
    }).unwrap_or(0);
    now_ns.saturating_sub(hb) < HEARTBEAT_MS * 1_000_000
}

/// Idle-first, capability-scored volunteer selection (selectVolunteer
/// port — preference cascade: project → site → global; difficulty>=2
/// filters to capable nodes when any exist).
pub fn select_volunteer<'a>(
    volunteers: impl Iterator<Item = &'a Value>,
    task_type: i64, networks: &[String], now_ns: u64,
    prefer_site: Option<&str>, prefer_project: Option<&str>,
    difficulty: Option<i64>, classification: Option<&str>,
) -> Option<&'a Value> {
    let internal = classification == Some("INTERNAL");
    let eligible = |v: &Value| {
        let tts: Vec<i64> = v.get("taskTypes")
            .and_then(|x| serde_json::from_value(x.clone()).ok())
            .unwrap_or_default();
        alive(v, now_ns)
            && tts.contains(&task_type)
            && v.get("trust").and_then(|x| x.as_i64()).unwrap_or(0) > -15
            && (task_type < 300
                || v.get("durable").and_then(|d| d.as_bool()) == Some(true))
            && (!internal || (v.get("durable").and_then(|d| d.as_bool())
                == Some(true) && v.get("did").is_some()))
            && (networks.is_empty() || {
                let vnets: Vec<String> = v.get("networks")
                    .and_then(|x| serde_json::from_value(x.clone()).ok())
                    .unwrap_or_default();
                networks.iter().any(|n| vnets.contains(n))
            })
    };
    let mut cands: Vec<&Value> = volunteers.filter(|v| eligible(v)).collect();
    if let Some(pp) = prefer_project {
        let own: Vec<&Value> = cands.iter().copied()
            .filter(|v| v.get("project").and_then(|x| x.as_str()) == Some(pp))
            .collect();
        if !own.is_empty() { cands = own; }
    }
    if let Some(ps) = prefer_site {
        let own: Vec<&Value> = cands.iter().copied()
            .filter(|v| v.get("site").and_then(|x| x.as_str()) == Some(ps))
            .collect();
        if !own.is_empty() { cands = own; }
    }
    if cands.is_empty() { return None; }
    if difficulty.unwrap_or(0) >= 2 {
        let capable: Vec<&Value> = cands.iter().copied()
            .filter(|v| node_score(v) >= HARD_JOB_MIN_SCORE).collect();
        if !capable.is_empty() { cands = capable; }
    }
    cands.sort_by(|a, b| {
        let ai = a.get("status").and_then(|x| x.as_str()) == Some("idle");
        let bi = b.get("status").and_then(|x| x.as_str()) == Some("idle");
        bi.cmp(&ai).then(node_score(b).cmp(&node_score(a)))
    });
    cands.into_iter().next()
}

// ---- per-taskType result validation (PROJECT_JOB port) ----
// zod schemas → structural checks; unknown taskTypes pass through.

fn j(v: &str) -> Option<Value> { serde_json::from_str(v).ok() }
fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn result_ok(task_type: i64, result: &str) -> bool {
    match task_type {
        // infer (instruct): non-empty text
        200 | 402 => !result.is_empty(),
        // market research: {summary}
        201 => j(result).map(|v| v.get("summary").is_some()).unwrap_or(false),
        // repo index: {vectors:[[..]]}
        202 => j(result).map(|v| v.get("vectors")
            .and_then(|x| x.as_array()).is_some()).unwrap_or(false),
        // social copy: {drafts:[..]}
        203 => j(result).map(|v| v.get("drafts")
            .and_then(|x| x.as_array()).map(|a| !a.is_empty())
            .unwrap_or(false)).unwrap_or(false),
        // web fetch: {bodyHash hex64, bytes>=0}
        205 => j(result).map(|v|
            v.get("bodyHash").and_then(|x| x.as_str())
                .map(is_hex64).unwrap_or(false)
            && v.get("bytes").and_then(|x| x.as_i64())
                .map(|b| b >= 0).unwrap_or(false)).unwrap_or(false),
        // human jury: {verdict>=0, rationale?}
        204 => j(result).map(|v| v.get("verdict")
            .and_then(|x| x.as_i64()).map(|n| n >= 0)
            .unwrap_or(false)).unwrap_or(false),
        // pin (storage): {cid hex64, verified:true}
        CANONICAL_STORAGE => j(result).map(|v|
            v.get("cid").and_then(|x| x.as_str()).map(is_hex64)
                .unwrap_or(false)
            && v.get("verified").and_then(|x| x.as_bool()) == Some(true))
            .unwrap_or(false),
        // serve (bandwidth): {served:true, bytes>=0}
        3 => j(result).map(|v|
            v.get("served").and_then(|x| x.as_bool()) == Some(true)
            && v.get("bytes").and_then(|x| x.as_i64())
                .map(|b| b >= 0).unwrap_or(false)).unwrap_or(false),
        // cid artifact (claim/artifact): {cid min8}
        400 | 403 => j(result).map(|v| v.get("cid")
            .and_then(|x| x.as_str()).map(|s| s.len() >= 8)
            .unwrap_or(false)).unwrap_or(false),
        // metered resources: {metered:{k:n}, period_secs}
        RESOURCE_COMPUTE | RESOURCE_BANDWIDTH | RESOURCE_STORAGE =>
            j(result).map(|v|
                v.get("metered").and_then(|x| x.as_object()).is_some()
                && v.get("period_secs").and_then(|x| x.as_f64()).is_some())
                .unwrap_or(false),
        // canary: echo — checked by caller against the issued nonce
        PROJECT_CANARY | WIDESPREAD_CANARY => true,
        // swarm infer: non-empty text; build_verify: {ok}
        300 => !result.is_empty(),
        301 => j(result).is_some(),
        _ => true, // unregistered/legacy types pass through (upstream compat)
    }
}

// ---- hash-chained audit (audit:* port) ----

pub fn audit_hash(seq: u64, prev: &str, event: &str, data: &Value,
    at: u64) -> String {
    use sha2::Digest;
    let canon = json!({"seq": seq, "prev": prev, "event": event,
        "data": data, "at": at.to_string()});
    format!("{:x}", sha2::Sha256::digest(
        serde_json::to_string(&canon).unwrap().as_bytes()))
}

/// Verify a stored audit chain — the drill's integrity check.
/// Entries sorted by seq; each must chain prev + recompute hash.
pub fn audit_verify(entries: &[(u64, Value)]) -> Option<u64> {
    let mut prev = "0".to_string();
    for (seq, e) in entries {
        if e.get("prev").and_then(|x| x.as_str()) != Some(prev.as_str()) {
            return Some(*seq);
        }
        let ev = e.get("event").and_then(|x| x.as_str()).unwrap_or("");
        let at: u64 = e.get("at").and_then(|x|
            x.as_str().and_then(|s| s.parse().ok()).or_else(|| x.as_u64()))
            .unwrap_or(0);
        let want = audit_hash(*seq, &prev, ev,
            &e.get("data").cloned().unwrap_or(Value::Null), at);
        if e.get("hash").and_then(|x| x.as_str()) != Some(want.as_str()) {
            return Some(*seq);
        }
        prev = want;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(tt: &[i64], durable: bool, did: bool, trust: i64, idle: bool,
        score_bonus: i64) -> Value {
        json!({"id": format!("n{}", trust), "taskTypes": tt,
            "durable": durable, "did": if did { "did:w:x" } else { "" },
            "trust": trust, "status": if idle { "idle" } else { "busy" },
            "capabilities": {"cpuCores": score_bonus},
            "networks": ["near"], "lastHeartbeat": "999999"})
    }
    const NOW: u64 = 1_000_000_000; // way past heartbeat → not alive!
    // heartbeat must be within 60s of now — use now-1s
    fn live_node(tt: &[i64], durable: bool, did: bool, trust: i64,
        idle: bool, score_bonus: i64) -> Value {
        let mut n = node(tt, durable, did, trust, idle, score_bonus);
        n.as_object_mut().unwrap().insert("lastHeartbeat".into(),
            json!((NOW - 1_000_000_000).to_string())); // 1s ago
        n
    }

    #[test]
    fn task_ranges_and_gating() {
        assert_eq!(normalize_task_types(&[0, 3, 100, 206, 300, 410, 500, 99]),
            vec![0, 3, 100, 206, 300, 410, 0, 0]);
        assert_eq!(strip_gated_claims(&[0, 300, 410], false), vec![0, 0, 0]);
        assert_eq!(strip_gated_claims(&[0, 300, 410], true), vec![0, 300, 410]);
    }

    #[test]
    fn selection_gates() {
        let nodes = vec![
            live_node(&[0], false, false, 0, true, 1),     // generic
            live_node(&[0, 410], true, true, 0, true, 30), // durable+did
            live_node(&[410], true, false, 0, true, 1),    // durable, no did
            live_node(&[0], false, false, -20, true, 99),  // killswitched
            live_node(&[0], false, false, 0, false, 99),   // busy
        ];
        // 400+ task → only durable; INTERNAL → durable+did → node[1]
        let sel = select_volunteer(nodes.iter(), 410, &[], NOW,
            None, None, None, Some("INTERNAL"));
        assert_eq!(sel.unwrap()["did"], json!("did:w:x"));
        // PUBLIC 410 → durable nodes 1 or 2 (idle, sorted by score → 1)
        let sel = select_volunteer(nodes.iter(), 410, &[], NOW,
            None, None, None, None);
        assert!(sel.unwrap()["durable"].as_bool().unwrap());
        // killswitch + busy excluded from generic task
        let sel = select_volunteer(nodes.iter(), 0, &[], NOW,
            None, None, None, None);
        assert_eq!(sel.unwrap()["trust"], json!(0));
    }

    #[test]
    fn result_validation() {
        assert!(result_ok(200, "any text"));
        assert!(!result_ok(200, ""));
        assert!(result_ok(201, r#"{"summary":"x"}"#));
        assert!(!result_ok(201, r#"{"other":1}"#));
        assert!(result_ok(205, &json!({"bodyHash": "a".repeat(64), "bytes": 9}).to_string()));
        assert!(!result_ok(205, &json!({"bodyHash": "short", "bytes": 9}).to_string()));
        assert!(result_ok(400, r#"{"cid":"bafyxxxx"}"#));
        assert!(result_ok(410, r#"{"metered":{"cpu":1.5},"period_secs":60}"#));
        assert!(!result_ok(410, r#"{"metered":{}}"#)); // no period_secs
    }

    #[test]
    fn audit_chain_integrity() {
        let mut entries = Vec::new();
        let mut prev = "0".to_string();
        for i in 1..=3u64 {
            let data = json!({"n": i});
            let h = audit_hash(i, &prev, "job.done", &data, 100 * i);
            entries.push((i, json!({"seq": i, "prev": prev, "event": "job.done",
                "data": data, "at": (100 * i).to_string(), "hash": h})));
            prev = h;
        }
        assert!(audit_verify(&entries).is_none());
        // corrupt entry 2 → its own hash check catches it at 2
        entries[1].1.as_object_mut().unwrap()
            .insert("hash".into(), json!("bad"));
        assert_eq!(audit_verify(&entries), Some(2));
    }
}
