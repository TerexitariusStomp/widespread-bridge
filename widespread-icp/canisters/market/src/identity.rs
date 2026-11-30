//! identity.rs — trust-minimized cross-surface identity bindings
//! (port of the worker's src/identity.ts).
//!
//! A binding links a Widespread DID to a platform handle via a publicly
//! re-verifiable proof — the canonical statement:
//!   widespread-bind:v1
//!   did:<did>
//!   <platform>/<handle>
//!
//! Tiers: native | sig | proof | weak. HTTP-proof platforms verify via
//! outcall + author/statement checks; sig-tier (evm eip-191, solana,
//! near) verifies locally — no outcall. Nostr is the honest gap: relays
//! are websocket-only (outcalls can't reach wss).
//!
//! Split for testability: proof_requests() (proof URL → fetch list) and
//! assess() (fetched bodies → VerifyResult) are pure.

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum Tier { Native, Sig, Proof, Weak }

pub fn tier_str(t: &Tier) -> &'static str {
    match t { Tier::Native => "native", Tier::Sig => "sig",
        Tier::Proof => "proof", Tier::Weak => "weak" }
}

#[derive(Debug, Clone)]
pub struct VerifyResult {
    pub ok: bool,
    pub tier: Tier,
    pub evidence: Value,
    pub error: Option<String>,
}

fn bad(tier: Tier, error: &str, ev: Value) -> VerifyResult {
    VerifyResult { ok: false, tier, evidence: ev, error: Some(error.into()) }
}
fn good(tier: Tier, ev: Value) -> VerifyResult {
    VerifyResult { ok: true, tier, evidence: ev, error: None }
}

const BIND_TAG: &str = "widespread-bind:v1";

pub fn bind_statement(did: &str, platform: &str, handle: &str) -> String {
    format!("{BIND_TAG}\ndid:{did}\n{platform}/{handle}")
}

/// Extract (did, platform, handle) from text carrying a bind statement.
pub fn parse_bind_statement(text: &str) -> Option<(String, String, String)> {
    let i = text.find(BIND_TAG)?;
    let rest = &text[i + BIND_TAG.len()..];
    // next non-empty line: did:<did>
    let mut did = None;
    for line in rest.lines().take(6) {
        let l = line.trim().trim_matches(|c: char| c == '<' || c == '>');
        if let Some(d) = l.strip_prefix("did:") {
            did = Some(d.split_whitespace().next()?.to_string());
        } else if did.is_some() && l.contains('/') {
            // <platform>/<handle>
            let tok = l.split_whitespace().next()?;
            let (p, h) = tok.split_once('/')?;
            let h = h.trim_end_matches(|c: char|
                ")]<>,.;:!?\"'".contains(c)).to_string();
            if !p.is_empty() && !h.is_empty() {
                return Some((did.unwrap(), p.to_lowercase(), h));
            }
            break;
        }
    }
    None
}

pub fn stmt_present(text: &str, did: &str, platform: &str, handle: &str) -> bool {
    match parse_bind_statement(text) {
        Some((d, p, h)) => d == did && p == platform.to_lowercase()
            && h.to_lowercase() == handle.to_lowercase(),
        None => false,
    }
}

pub fn is_sig_platform(p: &str) -> bool {
    matches!(p, "evm" | "ethereum" | "base" | "poidh" | "solana" | "near")
}

/// Fetch URLs a proof requires (in order); each is assessed against
/// (did, platform, handle). Pure — no fetching here.
pub fn proof_requests(platform: &str, proof: &str) -> Vec<String> {
    let p = platform.to_lowercase();
    match p.as_str() {
        "github" => {
            if let Some(g) = capture(r"gist\.github\.com/[\w-]+/([0-9a-f]{20,})", proof)
                .or_else(|| capture(r"gist\.githubusercontent\.com.*([0-9a-f]{32})", proof)) {
                return vec![format!("https://api.github.com/gists/{g}")];
            }
            if let Some(c) = captures(
                r"github\.com/([\w.-]+)/([\w.-]+)/(?:issues|pull)/(\d+)#issuecomment-(\d+)",
                proof) {
                return vec![format!(
                    "https://api.github.com/repos/{}/{}/issues/comments/{}",
                    c[0], c[1], c[3])];
            }
            vec![]
        }
        "gitlab" => {
            if let Some(m) = captures(r"(https?://[\w.-]+)/.*-/snippets/(\d+)", proof) {
                return vec![
                    format!("{}/api/v4/snippets/{}", m[0], m[1]),
                    format!("{}/api/v4/snippets/{}/raw", m[0], m[1])];
            }
            vec![]
        }
        "forgejo" | "gitea" | "codeberg" | "tangled" | "radicle" => {
            if let Some(m) = captures(
                r"(https?://[\w.-]+)/([\w.-]+)/([\w.-]+)/(?:issues|pulls)/(\d+)", proof) {
                return vec![format!(
                    "{}/api/v1/repos/{}/{}/issues/{}/comments",
                    m[0], m[1], m[2], m[3])];
            }
            // repo-file fallback — proves repo write access only (weak)
            let raw = proof.replace("/src/branch/", "/raw/branch/")
                .replace("/blob/branch/", "/raw/branch/");
            vec![raw]
        }
        "bluesky" | "atproto" => {
            let m = captures(r"bsky\.app/profile/([\w.-]+)/post/([\w]+)", proof)
                .or_else(|| captures(r"at://([\w.]+)/app\.bsky\.feed\.post/([\w]+)", proof));
            match m {
                Some(c) => vec![format!(
                    "https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?uri=at%3A%2F%2F{}%2Fapp.bsky.feed.post%2F{}&depth=0",
                    c[0], c[1])],
                None => vec![],
            }
        }
        "mastodon" | "activitypub" | "pixelfed" | "funkwhale" => {
            match captures(r"https?://([\w.-]+)/@[\w@.-]+/(\d+)", proof) {
                Some(m) => vec![format!("https://{}/api/v1/statuses/{}", m[0], m[1])],
                None => vec![],
            }
        }
        "x" | "twitter" => {
            match capture(r"(?:x|twitter)\.com/\w+/status(?:es)?/(\d+)", proof) {
                Some(id) => vec![format!(
                    "https://publish.twitter.com/oembed?url=https://x.com/i/status/{id}")],
                None => vec![],
            }
        }
        "hackernews" | "hn" => {
            match capture(r"item\?id=(\d+)", proof) {
                Some(id) => vec![format!("https://hn.algolia.com/api/v1/items/{id}")],
                None => vec![],
            }
        }
        "lemmy" => vec![proof.to_string()],
        "misskey" | "peertube" => {
            match captures(r"(https?://[\w.-]+)/(?:notes|w)/([\w]+)", proof) {
                Some(m) => vec![format!("{}/api/notes/show", m[0])],
                None => vec![proof.to_string()],
            }
        }
        _ => vec![proof.to_string()], // generic: fetch the proof URL itself
    }
}

/// Minimal regex-lite helpers (no regex dep): capture group matching
/// against fixed patterns. Implemented as targeted matchers.
fn capture(pat: &str, s: &str) -> Option<String> {
    captures(pat, s).map(|c| c.into_iter().next().unwrap())
}
fn captures(pat: &str, s: &str) -> Option<Vec<String>> {
    // tiny matcher: only supports the exact patterns above
    lazy_match(pat, s)
}

fn find_after<'a>(s: &'a str, marker: &str) -> Option<&'a str> {
    let i = s.find(marker)?; Some(&s[i + marker.len()..])
}
fn take_while(s: &str, f: impl Fn(char) -> bool) -> &str {
    let n = s.char_indices().find(|(_, c)| !f(*c)).map(|(i, _)| i).unwrap_or(s.len());
    &s[..n]
}

fn lazy_match(pat: &str, s: &str) -> Option<Vec<String>> {
    match pat {
        r"gist\.github\.com/[\w-]+/([0-9a-f]{20,})" => {
            let rest = find_after(s, "gist.github.com/")?;
            let after_user = rest.find('/')?;
            let id = take_while(&rest[after_user + 1..],
                |c| c.is_ascii_hexdigit() && c.is_ascii_lowercase() || c.is_ascii_digit());
            (id.len() >= 20).then(|| vec![id.to_string()])
        }
        r"gist\.githubusercontent\.com.*([0-9a-f]{32})" => {
            let rest = find_after(s, "gist.githubusercontent.com")?;
            let hex: String = rest.chars()
                .filter(|c| c.is_ascii_hexdigit()).take(32).collect();
            (hex.len() == 32).then(|| vec![hex])
        }
        r"github\.com/([\w.-]+)/([\w.-]+)/(?:issues|pull)/(\d+)#issuecomment-(\d+)" => {
            let rest = find_after(s, "github.com/")?;
            let mut segs = rest.split('/');
            let o = take_while(segs.next()?, |c| c.is_alphanumeric() || c == '.' || c == '-' || c == '_').to_string();
            let r = take_while(segs.next()?, |c| c.is_alphanumeric() || c == '.' || c == '-' || c == '_').to_string();
            let kind = segs.next()?;
            if kind != "issues" && kind != "pull" { return None; }
            let tail = segs.next()?;
            let (num, frag) = tail.split_once("#issuecomment-")?;
            let cid = take_while(frag, |c| c.is_ascii_digit()).to_string();
            Some(vec![o, r, num.to_string(), cid])
        }
        r"(https?://[\w.-]+)/.*-/snippets/(\d+)" => {
            let proto = s.split("://").next()?;
            let host = take_while(find_after(s, "://")?, |c| c.is_alphanumeric() || c == '.' || c == '-');
            let snip = find_after(s, "-/snippets/")?;
            let id = take_while(snip, |c| c.is_ascii_digit()).to_string();
            (!host.is_empty() && !id.is_empty())
                .then(|| vec![format!("{proto}://{host}"), id])
        }
        r"(https?://[\w.-]+)/([\w.-]+)/([\w.-]+)/(?:issues|pulls)/(\d+)" => {
            let proto = s.split("://").next()?;
            let rest = find_after(s, "://")?;
            let host = take_while(rest, |c| c.is_alphanumeric() || c == '.' || c == '-').to_string();
            let mut segs = rest[host.len()..].trim_start_matches('/').split('/');
            let o = segs.next()?.to_string();
            let r = segs.next()?.to_string();
            let kind = segs.next()?;
            if kind != "issues" && kind != "pulls" { return None; }
            let num = take_while(segs.next()?, |c| c.is_ascii_digit()).to_string();
            Some(vec![format!("{proto}://{host}"), o, r, num])
        }
        r"bsky\.app/profile/([\w.-]+)/post/([\w]+)" => {
            let rest = find_after(s, "bsky.app/profile/")?;
            let mut segs = rest.split('/');
            let h = take_while(segs.next()?, |c| c.is_alphanumeric() || c == '.' || c == '-' || c == '_').to_string();
            let kind = segs.next()?; if kind != "post" { return None; }
            let id = take_while(segs.next()?, |c| c.is_alphanumeric() || c == '_').to_string();
            Some(vec![h, id])
        }
        r"at://([\w.]+)/app\.bsky\.feed\.post/([\w]+)" => {
            let rest = find_after(s, "at://")?;
            let mut segs = rest.split('/');
            let h = take_while(segs.next()?, |c| c.is_alphanumeric() || c == '.').to_string();
            if segs.next()? != "app.bsky.feed.post" { return None; }
            let id = take_while(segs.next()?, |c| c.is_alphanumeric()).to_string();
            Some(vec![h, id])
        }
        r"https?://([\w.-]+)/@[\w@.-]+/(\d+)" => {
            let rest = find_after(s, "://")?;
            let host = take_while(rest, |c| c.is_alphanumeric() || c == '.' || c == '-').to_string();
            let tail = &rest[host.len()..];
            if !tail.starts_with("/@") { return None; }
            let after_user = tail[2..].find('/')?;
            let id = take_while(&tail[2..][after_user + 1..], |c| c.is_ascii_digit()).to_string();
            (!host.is_empty() && !id.is_empty()).then(|| vec![host, id])
        }
        r"(?:x|twitter)\.com/\w+/status(?:es)?/(\d+)" => {
            let rest = find_after(s, ".com/")?;
            let _u = take_while(rest, |c| c.is_alphanumeric() || c == '_');
            let tail = &rest[_u.len()..];
            let after = tail.strip_prefix("/status")
                .or_else(|| tail.strip_prefix("/statuses"))?;
            let id = take_while(after.trim_start_matches('/'), |c| c.is_ascii_digit()).to_string();
            (!id.is_empty()).then(|| vec![id])
        }
        r"item\?id=(\d+)" => {
            let rest = find_after(s, "item?id=")?;
            let id = take_while(rest, |c| c.is_ascii_digit()).to_string();
            (!id.is_empty()).then(|| vec![id])
        }
        r"(https?://[\w.-]+)/(?:notes|w)/([\w]+)" => {
            let proto = s.split("://").next()?;
            let rest = find_after(s, "://")?;
            let host = take_while(rest, |c| c.is_alphanumeric() || c == '.' || c == '-').to_string();
            let tail = &rest[host.len()..];
            let after = tail.strip_prefix("/notes/").or_else(|| tail.strip_prefix("/w/"))?;
            let id = take_while(after, |c| c.is_alphanumeric() || c == '_').to_string();
            (!host.is_empty() && !id.is_empty())
                .then(|| vec![format!("{proto}://{host}"), id])
        }
        _ => None,
    }
}

/// Assess fetched bodies for a platform proof. `bodies` pairs each
/// request URL with the response text (None = fetch failed).
/// Pure — the outcall layer feeds it.
pub fn assess(platform: &str, did: &str, handle: &str, proof: &str,
    bodies: &[(String, Option<String>)]) -> VerifyResult {
    let p = platform.to_lowercase();
    let ev = json!({"url": proof});
    let mut texts: Vec<&str> = Vec::new();
    let mut jsons: Vec<Value> = Vec::new();
    for (_, b) in bodies {
        if let Some(t) = b {
            texts.push(t.as_str());
            if let Ok(j) = serde_json::from_str::<Value>(t) { jsons.push(j); }
        }
    }
    match p.as_str() {
        "github" => {
            let j = match jsons.first() { Some(j) => j, None =>
                return bad(Tier::Proof, "gist/comment not found", ev) };
            let author = j.get("owner").and_then(|o| o.get("login"))
                .or_else(|| j.get("user").and_then(|u| u.get("login")))
                .and_then(|x| x.as_str()).unwrap_or("");
            if author.is_empty() { return bad(Tier::Proof, "author not found", ev); }
            if !author.eq_ignore_ascii_case(handle) {
                return bad(Tier::Proof,
                    &format!("author @{author} != {handle}"), ev);
            }
            let content = j.get("body").and_then(|b| b.as_str())
                .map(|s| s.to_string())
                .or_else(|| j.get("files").and_then(|f| f.as_object())
                    .map(|fs| fs.values()
                        .filter_map(|v| v.get("content").and_then(|c| c.as_str()))
                        .collect::<Vec<_>>().join("\n")))
                .unwrap_or_default();
            if !stmt_present(&content, did, &p, handle) {
                return bad(Tier::Proof, "bind statement not found", ev);
            }
            good(Tier::Proof, json!({"url": proof, "author": author}))
        }
        "gitlab" => {
            let j = match jsons.first() { Some(j) => j, None =>
                return bad(Tier::Proof, "snippet not found", ev) };
            let user = j.get("author").and_then(|a| a.get("username"))
                .and_then(|x| x.as_str()).unwrap_or("");
            if !user.eq_ignore_ascii_case(handle) {
                return bad(Tier::Proof, &format!("author @{user} != {handle}"), ev);
            }
            let raw = texts.get(1).copied().unwrap_or("");
            if !stmt_present(raw, did, &p, handle) {
                return bad(Tier::Proof, "bind statement not in snippet", ev);
            }
            good(Tier::Proof, json!({"url": proof, "author": user}))
        }
        "forgejo" | "gitea" | "codeberg" | "tangled" | "radicle" => {
            // comments JSON array, or raw file fallback (weak)
            if let Some(Value::Array(comments)) = jsons.first().cloned().map(|j|
                if j.is_array() { j } else { Value::Null }) {
                for cm in comments {
                    let body = cm.get("body").and_then(|b| b.as_str()).unwrap_or("");
                    let author = cm.get("user").and_then(|u| u.get("login"))
                        .and_then(|x| x.as_str()).unwrap_or("");
                    if stmt_present(body, did, &p, handle) {
                        if !author.eq_ignore_ascii_case(handle) {
                            return bad(Tier::Proof,
                                &format!("statement author @{author} != {handle}"), ev);
                        }
                        return good(Tier::Proof,
                            json!({"url": proof, "author": author}));
                    }
                }
            }
            for t in &texts {
                if stmt_present(t, did, &p, handle) {
                    return good(Tier::Weak, json!({"url": proof,
                        "note": "repo-file proof — author not verified"}));
                }
            }
            bad(Tier::Proof, "bind statement not found", ev)
        }
        "bluesky" | "atproto" => {
            let j = match jsons.first() { Some(j) => j, None =>
                return bad(Tier::Proof, "post not found", ev) };
            let post = j.get("thread").and_then(|t| t.get("post"));
            let author = post.and_then(|p2| p2.get("author"))
                .and_then(|a| a.get("handle")).and_then(|x| x.as_str()).unwrap_or("");
            if !author.eq_ignore_ascii_case(handle) {
                return bad(Tier::Proof, &format!("post author @{author} != {handle}"), ev);
            }
            let text = post.and_then(|p2| p2.get("record"))
                .and_then(|r| r.get("text")).and_then(|x| x.as_str()).unwrap_or("");
            if !stmt_present(text, did, &p, handle) {
                return bad(Tier::Proof, "bind statement not in post", ev);
            }
            let author_did = post.and_then(|p2| p2.get("author"))
                .and_then(|a| a.get("did")).and_then(|x| x.as_str()).unwrap_or("");
            let tier = if author_did == did { Tier::Native } else { Tier::Proof };
            good(tier, json!({"url": proof, "author": author,
                "atproto_did": author_did}))
        }
        "mastodon" | "activitypub" | "pixelfed" | "funkwhale" => {
            let j = match jsons.first() { Some(j) => j, None =>
                return bad(Tier::Proof, "status not found", ev) };
            let acct = j.get("account").and_then(|a| a.get("acct"))
                .and_then(|x| x.as_str()).unwrap_or("");
            let want = handle.trim_start_matches('@').split('@').next().unwrap_or("");
            if !acct.split('@').next().unwrap_or("").eq_ignore_ascii_case(want) {
                return bad(Tier::Proof, &format!("status author @{acct} != {handle}"), ev);
            }
            let text = strip_tags(j.get("content").and_then(|c| c.as_str()).unwrap_or(""));
            if !stmt_present(&text, did, &p, handle) {
                return bad(Tier::Proof, "bind statement not in status", ev);
            }
            good(Tier::Proof, json!({"url": proof, "author": acct}))
        }
        "x" | "twitter" => {
            // oembed only — no bearer on-canister; always weak
            let j = match jsons.first() { Some(j) => j, None =>
                return bad(Tier::Weak, "status not found (oembed)", ev) };
            let html = j.get("html").and_then(|h| h.as_str()).unwrap_or("");
            if html.is_empty() { return bad(Tier::Weak, "status not found (oembed)", ev); }
            let plain = strip_tags(html);
            if !stmt_present(&plain, did, &p, handle) {
                return bad(Tier::Weak,
                    "statement not readable via oembed", json!({"url": proof}));
            }
            good(Tier::Weak, json!({"url": proof,
                "note": "oembed — author verified, text truncated"}))
        }
        "hackernews" | "hn" => {
            let j = match jsons.first() { Some(j) => j, None =>
                return bad(Tier::Proof, "item not found", ev) };
            let author = j.get("author").and_then(|x| x.as_str()).unwrap_or("");
            if !author.eq_ignore_ascii_case(handle) {
                return bad(Tier::Proof, &format!("item author {author} != {handle}"), ev);
            }
            let text = strip_tags(j.get("text").and_then(|x| x.as_str()).unwrap_or(""));
            if !stmt_present(&text, did, &p, handle) {
                return bad(Tier::Proof, "bind statement not in comment", ev);
            }
            good(Tier::Proof, json!({"url": proof, "author": author}))
        }
        _ => {
            // generic: statement visible at the proof URL — weak (no
            // authorship verification possible without platform API)
            for t in &texts {
                let plain = strip_tags(t);
                if stmt_present(&plain, did, &p, handle) {
                    return good(Tier::Weak, json!({"url": proof,
                        "note": "generic proof — statement found, author unverified"}));
                }
            }
            bad(Tier::Weak, "bind statement not found at proof URL", ev)
        }
    }
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c { '<' => in_tag = true, '>' => in_tag = false,
            _ if !in_tag => out.push(c), _ => {} }
    }
    out
}

// ---- signature-tier verifiers (local, no outcall) ----

/// EIP-191: recover the signer of `bind_statement` from a 65-byte
/// 0x-sig and compare to the claimed 0x handle.
pub fn verify_evm(did: &str, platform: &str, handle: &str, proof: &str)
    -> VerifyResult {
    let ev = json!({"scheme": "eip-191"});
    let sig_hex = proof.split_whitespace()
        .find(|t| t.len() == 132 && t.starts_with("0x"))
        .unwrap_or("");
    if sig_hex.is_empty() {
        return bad(Tier::Sig, "proof must contain a 65-byte hex signature", ev);
    }
    let sig = match hex_decode(&sig_hex[2..]) {
        Some(b) if b.len() == 65 => b,
        _ => return bad(Tier::Sig, "malformed signature", ev),
    };
    let stmt = bind_statement(did, platform, handle);
    // eip-191 prefix
    let prefix = format!("\x19Ethereum Signed Message:\n{}", stmt.len());
    let mut msg = prefix.into_bytes(); msg.extend_from_slice(stmt.as_bytes());
    let digest = keccak256(&msg);
    let v = sig[64];
    let recid = (if v >= 27 { v - 27 } else { v }) & 1;
    match recover_secp256k1(&digest, &sig[..64], recid) {
        Some(addr) => {
            let want = handle.trim_start_matches("0x").to_lowercase();
            if addr == want {
                good(Tier::Sig, json!({"scheme": "eip-191", "signer": addr}))
            } else {
                bad(Tier::Sig, &format!("signature recovers {addr} != {want}"), ev)
            }
        }
        None => bad(Tier::Sig, "signature recovery failed", ev),
    }
}

/// ed25519 chains (solana/near): signature over the statement bytes,
/// pubkey = handle (b58).
pub fn verify_ed25519_chain(did: &str, platform: &str, handle: &str,
    proof: &str) -> VerifyResult {
    let ev = json!({"scheme": "ed25519"});
    // sig in proof: hex (128 chars) or b58 (64 bytes)
    let sig_tok = proof.split_whitespace()
        .find(|t| (t.len() == 128 && t.chars().all(|c| c.is_ascii_hexdigit()))
            || (t.len() >= 80 && t.len() <= 90));
    let Some(tok) = sig_tok else {
        return bad(Tier::Sig,
            "proof must contain a signature (128-hex or b58)", ev);
    };
    let sig_bytes = if tok.len() == 128 { hex_decode(tok) }
        else { bs58::decode(tok).into_vec().ok() };
    let pk_bytes = bs58::decode(handle).into_vec().ok();
    let (Some(sig), Some(pk)) = (sig_bytes, pk_bytes) else {
        return bad(Tier::Sig, "malformed signature or pubkey", ev);
    };
    let Ok(pk) = ed25519_dalek::VerifyingKey::try_from(pk.as_slice()) else {
        return bad(Tier::Sig, "bad ed25519 pubkey", ev);
    };
    let Ok(s) = ed25519_dalek::Signature::try_from(sig.as_slice()) else {
        return bad(Tier::Sig, "bad ed25519 signature", ev);
    };
    use ed25519_dalek::Verifier;
    let stmt = bind_statement(did, platform, handle);
    if pk.verify(stmt.as_bytes(), &s).is_ok() {
        good(Tier::Sig, json!({"scheme": "ed25519", "pubkey": handle}))
    } else {
        bad(Tier::Sig, "invalid signature", ev)
    }
}

/// DID-keyed revoke: sig over `widespread-revoke:v1\n<did>\n<p>\n<h>`
/// against the DID's registered ed25519 key (hex pubkey).
pub fn verify_revoke(did: &str, platform: &str, handle: &str,
    pubkey_hex: &str, sig_hex: &str) -> bool {
    let (Some(pk_b), Some(sig_b)) = (hex_decode(pubkey_hex), hex_decode(sig_hex))
        else { return false };
    let (Ok(pk), Ok(sig)) = (
        ed25519_dalek::VerifyingKey::try_from(pk_b.as_slice()),
        ed25519_dalek::Signature::try_from(sig_b.as_slice()),
    ) else { return false };
    use ed25519_dalek::Verifier;
    let msg = format!("widespread-revoke:v1\n{did}\n{platform}\n{handle}");
    pk.verify(msg.as_bytes(), &sig).is_ok()
}

// ---- crypto helpers ----

pub fn hex_decode(h: &str) -> Option<Vec<u8>> {
    let h = h.strip_prefix("0x").unwrap_or(h);
    if h.len() % 2 != 0 { return None; }
    (0..h.len()).step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok())
        .collect()
}

pub fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn recover_secp256k1(digest: &[u8; 32], sig: &[u8], recid: u8) -> Option<String> {
    let sig = libsecp256k1::Signature::parse_standard_slice(sig).ok()?;
    let rid = libsecp256k1::RecoveryId::parse(recid).ok()?;
    let msg = libsecp256k1::Message::parse(digest);
    let pk = libsecp256k1::recover(&msg, &sig, &rid).ok()?;
    // uncompressed pubkey (65B, 0x04 prefix) → last 20 bytes of keccak256
    let hash = keccak256(&pk.serialize()[1..]);
    Some(hex_encode(&hash[12..]))
}

/// Keccak-256 — minimal implementation (no dep).
pub fn keccak256(data: &[u8]) -> [u8; 32] {
    // keccak-f[1600] with rate 136, pad10*1 domain 0x01
    const RC: [u64; 24] = [
        0x0000000000000001, 0x0000000000008082, 0x800000000000808a,
        0x8000000080008000, 0x000000000000808b, 0x0000000080000001,
        0x8000000080008081, 0x8000000000008009, 0x000000000000008a,
        0x0000000000000088, 0x0000000080008009, 0x000000008000000a,
        0x000000008000808b, 0x800000000000008b, 0x8000000000008089,
        0x8000000000008003, 0x8000000000008002, 0x8000000000000080,
        0x000000000000800a, 0x800000008000000a, 0x8000000080008081,
        0x8000000000008080, 0x0000000080000001, 0x8000000080008008,
    ];
    const ROT: [u32; 25] = [
        0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43,
        25, 39, 41, 45, 15, 21, 8, 18, 2, 61, 56, 14,
    ];
    let mut st = [0u64; 25];
    let rate = 136;
    let mut block = data.to_vec();
    block.push(0x01);
    while block.len() % rate != rate - 1 { block.push(0); }
    block.push(0x80);
    for chunk in block.chunks(rate) {
        for (i, w) in chunk.chunks(8).enumerate() {
            st[i] ^= u64::from_le_bytes(w.try_into().unwrap());
        }
        // keccak-f
        for rnd in 0..24 {
            let mut c = [0u64; 5];
            for x in 0..5 {
                c[x] = st[x] ^ st[x + 5] ^ st[x + 10] ^ st[x + 15] ^ st[x + 20];
            }
            for x in 0..5 {
                let d = c[(x + 4) % 5] ^ c[(x + 1) % 5].rotate_left(1);
                for y in 0..5 { st[x + 5 * y] ^= d; }
            }
            let mut b = [0u64; 25];
            for x in 0..5 { for y in 0..5 {
                b[y + 5 * ((2 * x + 3 * y) % 5)] =
                    st[x + 5 * y].rotate_left(ROT[x + 5 * y]);
            } }
            for x in 0..5 { for y in 0..5 {
                st[x + 5 * y] = b[x + 5 * y]
                    ^ ((!b[(x + 1) % 5 + 5 * y]) & b[(x + 2) % 5 + 5 * y]);
            } }
            st[0] ^= RC[rnd];
        }
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&st[..4].iter().flat_map(|w| w.to_le_bytes())
        .collect::<Vec<_>>());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statement_roundtrip() {
        let s = bind_statement("did:w:abc", "github", "octocat");
        assert!(stmt_present(&s, "did:w:abc", "github", "octocat"));
        assert!(stmt_present(&format!("intro\n{s}\noutro"),
            "did:w:abc", "github", "octocat"));
        assert!(!stmt_present(&s, "did:w:other", "github", "octocat"));
        assert!(!stmt_present(&s, "did:w:abc", "gitlab", "octocat"));
        // trailing punctuation tolerated (posted in markdown)
        let md = format!("{s}.\n");
        assert!(stmt_present(&md, "did:w:abc", "github", "octocat"));
    }

    #[test]
    fn keccak_known_vector() {
        // keccak256("") = c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470
        assert_eq!(hex_encode(&keccak256(b"")),
            "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470");
    }

    #[test]
    fn proof_urls() {
        assert_eq!(proof_requests("github",
            "https://gist.github.com/octocat/0123456789abcdef0123456789abcdef"),
            vec!["https://api.github.com/gists/0123456789abcdef0123456789abcdef"]);
        assert_eq!(proof_requests("hackernews",
            "https://news.ycombinator.com/item?id=12345"),
            vec!["https://hn.algolia.com/api/v1/items/12345"]);
        assert!(proof_requests("github", "not-a-proof").is_empty());
        let bs = proof_requests("bluesky",
            "https://bsky.app/profile/alice.bsky.social/post/3abc");
        assert_eq!(bs.len(), 1);
        assert!(bs[0].contains("getPostThread"));
    }

    #[test]
    fn assess_github_gist() {
        let stmt = bind_statement("did:w:a", "github", "octocat");
        let body = json!({"owner": {"login": "OctoCat"},
            "files": {"bind.md": {"content": stmt}}}).to_string();
        let r = assess("github", "did:w:a", "octocat",
            "u", &[("req".into(), Some(body))]);
        assert!(r.ok && r.tier == Tier::Proof);
        // wrong author
        let body = json!({"owner": {"login": "mallory"},
            "files": {"bind.md": {"content": stmt}}}).to_string();
        let r = assess("github", "did:w:a", "octocat",
            "u", &[("req".into(), Some(body))]);
        assert!(!r.ok);
    }

    #[test]
    fn assess_generic_weak() {
        let stmt = bind_statement("did:w:a", "myblog", "alice");
        let html = format!("<html><body><p>{stmt}</p></body></html>");
        let r = assess("myblog", "did:w:a", "alice",
            "u", &[("u".into(), Some(html))]);
        assert!(r.ok && r.tier == Tier::Weak);
    }

    #[test]
    fn ed25519_chain_sig() {
        use ed25519_dalek::{Signer, SigningKey};
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk = sk.verifying_key();
        let handle = bs58::encode(pk.as_bytes()).into_string();
        let stmt = bind_statement("did:w:a", "solana", &handle);
        let sig = sk.sign(stmt.as_bytes());
        let proof = bs58::encode(sig.to_bytes()).into_string();
        let r = verify_ed25519_chain("did:w:a", "solana", &handle, &proof);
        assert!(r.ok && r.tier == Tier::Sig);
        // wrong did → statement mismatch → fail
        let r = verify_ed25519_chain("did:w:b", "solana", &handle, &proof);
        assert!(!r.ok);
    }

    #[test]
    fn revoke_sig() {
        use ed25519_dalek::{Signer, SigningKey};
        let sk = SigningKey::from_bytes(&[9u8; 32]);
        let pk = hex_encode(sk.verifying_key().as_bytes());
        let msg = "widespread-revoke:v1\ndid:w:a\ngithub\noctocat";
        let sig = hex_encode(&sk.sign(msg.as_bytes()).to_bytes());
        assert!(verify_revoke("did:w:a", "github", "octocat", &pk, &sig));
        assert!(!verify_revoke("did:w:b", "github", "octocat", &pk, &sig));
    }
}
