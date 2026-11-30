//! Forge-evidence recomputation — the Phase-1 "moat" ported from the
//! worker's `src/evidence.ts`. A judge trusting the bridge's report is
//! bridge-trusted; a canister pulling the diffs itself through HTTPS
//! outcalls makes the same recomputation consensus-queried. The parse
//! and compare layers are pure (unit-tested); `recomputeEvidence` in
//! lib.rs only fetches + stores.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Count changed paths and +/- lines in a unified / format-patch body.
/// Same counting contract as the forge verifier: `diff --git` b-paths,
/// +/− lines inside hunks, +++/--- header lines excluded.
pub struct ParsedDiff {
    pub files: Vec<String>,
    pub lines_added: u64,
    pub lines_removed: u64,
}

pub fn parse_unified_diff(text: &str) -> ParsedDiff {
    let mut files = Vec::new();
    let (mut added, mut removed, mut in_hunk) = (0u64, 0u64, false);
    for line in text.split('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            in_hunk = false;
            // `a/<path> b/<path>` — keep the b-path
            if let Some(bpos) = rest.rfind(" b/") {
                files.push(rest[bpos + 3..].to_string());
            }
            continue;
        }
        if line.starts_with("@@") { in_hunk = true; continue; }
        if !in_hunk { continue; }
        if line.starts_with("+++") || line.starts_with("---") { continue; }
        if line.starts_with('+') { added += 1; }
        else if line.starts_with('-') { removed += 1; }
    }
    ParsedDiff { files, lines_added: added, lines_removed: removed }
}

/// Commit subject line out of a format-patch body.
pub fn patch_subject(patch: &str) -> Option<String> {
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("Subject: ") {
            let s = rest.trim();
            let s = if s.starts_with("[PATCH") {
                s.find("] ").map(|i| s[i + 2..].trim()).unwrap_or(s)
            } else { s };
            return Some(s.to_string());
        }
    }
    None
}

/// Context-insensitive diff fingerprint — the `git patch-id` idea:
/// normalized +/- content only; filenames, line numbers, index lines
/// and commit metadata stripped; whitespace collapsed.
pub fn patch_fingerprint(diff: &str) -> String {
    let normalized = diff.split('\n')
        .filter(|l| (l.starts_with('+') && !l.starts_with("+++"))
            || (l.starts_with('-') && !l.starts_with("---")))
        .map(|l| {
            let mut out = String::from(&l[..1]);
            out.push_str(l[1..].split_whitespace().collect::<Vec<_>>()
                .join(" ").trim());
            out
        })
        .collect::<Vec<_>>().join("\n");
    hex(&Sha256::digest(normalized.as_bytes()))
}

/// Compare the claim's self-reported stats to the recomputed evidence.
/// `evidences` entries: {source, files, lines_added, lines_removed}.
/// "unavailable" sources don't count toward verified.
pub fn crosscheck(claimed_files: Option<u64>, claimed_lines: Option<u64>,
    evidences: &[Value]) -> Value {
    let mut files = std::collections::HashSet::new();
    let (mut lines, mut verified) = (0u64, 0usize);
    for c in evidences {
        if c.get("source").and_then(|s| s.as_str()) == Some("unavailable") {
            continue;
        }
        verified += 1;
        if let Some(fs) = c.get("files").and_then(|f| f.as_array()) {
            for f in fs { files.insert(f.as_str().unwrap_or("").to_string()); }
        }
        lines += c.get("lines_added").and_then(|n| n.as_u64()).unwrap_or(0)
            + c.get("lines_removed").and_then(|n| n.as_u64()).unwrap_or(0);
    }
    let partial = verified < evidences.len();
    let consistent = |claimed: Option<u64>, recomputed: u64| -> Value {
        if claimed.is_none() || partial { Value::Null }
        else { json!(claimed.unwrap() == recomputed) }
    };
    json!({
        "claimed_files": claimed_files,
        "recomputed_files": files.len(),
        "files_consistent": consistent(claimed_files, files.len() as u64),
        "claimed_lines": claimed_lines,
        "recomputed_lines": lines,
        "lines_consistent": consistent(claimed_lines, lines),
        "commits_verified": verified,
        "commits_total": evidences.len(),
        "partial": partial,
    })
}

/// "Used my code, never accepted" — does any later upstream commit carry
/// the same patch fingerprint?
pub fn find_derivative(claim_fp: &str, later: &[(String, String)])
    -> Option<String> {
    later.iter().find(|(_, fp)| fp == claim_fp).map(|(s, _)| s.clone())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 111..222 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,4 @@\n line1\n+new line\n-old line\n line2\n+another\ndiff --git a/src/b.rs b/src/b.rs\nindex 333..444 100644\n--- a/src/b.rs\n+++ b/src/b.rs\n@@ -5,2 +5,3 @@\n ctx\n+add\n";

    #[test]
    fn parse_counts() {
        let p = parse_unified_diff(DIFF);
        assert_eq!(p.files, vec!["src/a.rs", "src/b.rs"]);
        assert_eq!(p.lines_added, 3);
        assert_eq!(p.lines_removed, 1);
    }

    #[test]
    fn subject_and_fingerprint_stable() {
        let patch = "From abc Mon Sep 17 00:00:00 2001\nSubject: [PATCH v2] fix the thing\n\n body\n";
        assert_eq!(patch_subject(patch).as_deref(), Some("fix the thing"));
        // fingerprint ignores cosmetic context changes
        let f1 = patch_fingerprint("+hello world\n-bye");
        let f2 = patch_fingerprint("index x..y\n+hello   world\n-bye\n");
        assert_eq!(f1, f2);
        assert_eq!(f1.len(), 64);
    }

    #[test]
    fn crosscheck_consistency() {
        let evs = vec![
            json!({"source":"forge-diff","files":["a.rs"],"lines_added":3,"lines_removed":1}),
            json!({"source":"unavailable"}),
        ];
        let c = crosscheck(Some(1), Some(4), &evs);
        assert_eq!(c["commits_verified"], json!(1));
        assert_eq!(c["partial"], json!(true));
        assert_eq!(c["files_consistent"], Value::Null);
        let c2 = crosscheck(Some(1), Some(4), &evs[..1]);
        assert_eq!(c2["files_consistent"], json!(true));
        assert_eq!(c2["lines_consistent"], json!(true));
    }

    #[test]
    fn derivative_scan() {
        let later = vec![("sha1".into(), "fpX".into()), ("sha2".into(), "fpY".into())];
        assert_eq!(find_derivative("fpY", &later).as_deref(), Some("sha2"));
        assert_eq!(find_derivative("fpZ", &later), None);
    }
}
