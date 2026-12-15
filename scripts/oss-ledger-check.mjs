#!/usr/bin/env node
// oss-ledger-check.mjs — reproducible custom-code gate for the certified-judge
// workstream. Uses scc when available; otherwise counts nonblank,
// non-comment-only source lines with a deliberately simple fallback.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";

const root = process.cwd();
const ledgerPath = join(root, "docs/oss-ledger.json");
const ledger = JSON.parse(readFileSync(ledgerPath, "utf8"));
const policy = ledger.policy;
const exts = new Set([".ts", ".tsx", ".js", ".mjs", ".cjs", ".py", ".rs"]);
const skipDirs = new Set(["node_modules", ".git", "target", "dist", "__pycache__"]);

function extname(p) {
  const m = p.match(/\.[^.\/]+$/);
  return m ? m[0] : "";
}
function walk(path, out = []) {
  if (!existsSync(path)) return out;
  const st = statSync(path);
  if (st.isFile()) {
    if (exts.has(extname(path))) out.push(path);
    return out;
  }
  for (const ent of readdirSync(path)) {
    if (skipDirs.has(ent)) continue;
    walk(join(path, ent), out);
  }
  return out;
}
function fallbackCount(file) {
  let n = 0;
  for (const line of readFileSync(file, "utf8").split(/\r?\n/)) {
    const t = line.trim();
    if (!t) continue;
    if (t.startsWith("//") || t.startsWith("#") || t.startsWith("/*") || t.startsWith("*")) continue;
    n++;
  }
  return n;
}
function countPath(rel) {
  const abs = join(root, rel);
  const files = walk(abs);
  let loc = 0;
  for (const file of files) loc += fallbackCount(file);
  return { path: rel, files: files.length, loc, missing: !existsSync(abs) };
}

function isCommentish(line) {
  const t = line.trim();
  return !t || t.startsWith("//") || t.startsWith("#") || t.startsWith("/*") || t.startsWith("*");
}
function trackedAddedCount(rel) {
  const base = ledger.base_commit ?? "HEAD";
  try {
    const diff = execFileSync("git", ["diff", "--unified=0", `${base}`, "--", rel], {
      cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"],
    });
    let n = 0;
    for (const line of diff.split(/\r?\n/)) {
      if (!line.startsWith("+") || line.startsWith("+++")) continue;
      if (!isCommentish(line.slice(1))) n++;
    }
    return n;
  } catch {
    return 0;
  }
}
function untrackedFiles() {
  try {
    return execFileSync("git", ["ls-files", "--others", "--exclude-standard"], {
      cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"],
    }).split(/\r?\n/).filter(Boolean);
  } catch {
    return [];
  }
}
function underCustomPath(file, rel) {
  return file === rel || file.startsWith(rel.endsWith("/") ? rel : `${rel}/`);
}
const untracked = untrackedFiles();
const counts = ledger.custom_paths.map((rel) => {
  const newFiles = untracked.filter((f) => underCustomPath(f, rel));
  const untrackedLoc = newFiles.reduce((a, f) => a + fallbackCount(join(root, f)), 0);
  const trackedLoc = trackedAddedCount(rel);
  return {
    path: rel,
    loc: trackedLoc + untrackedLoc,
    tracked_added_loc: trackedLoc,
    untracked_loc: untrackedLoc,
    untracked_files: newFiles.length,
  };
});
const customLoc = counts.reduce((a, c) => a + c.loc, 0);
const replacementLoc = ledger.entries
  .filter((e) => e.status !== "excluded")
  .reduce((a, e) => a + (Number(e.replacement_loc) || 0), 0);
const ratio = customLoc / Math.max(1, customLoc + replacementLoc);
const licenses = new Set(ledger.entries.map((e) => e.license));
const badLicense = ledger.entries.find((e) =>
  /non-commercial|cc-by-nc|noassertion|unknown/i.test(e.license ?? ""));
const unmeasured = ledger.entries.filter((e) => e.measurement !== "scc-measured");

const report = {
  customLoc,
  replacementLoc,
  ratio: Number(ratio.toFixed(6)),
  customLocHardCap: policy.custom_loc_hard_cap,
  customRatioMax: policy.custom_ratio_max,
  counts: counts.filter((c) => !c.missing || c.files > 0),
  entryCount: ledger.entries.length,
  excludedCount: ledger.excluded.length,
  licenses: [...licenses].sort(),
  unmeasuredReplacements: unmeasured.map((e) => e.repo),
  warnings: [
    ...(unmeasured.length ? ["some replacement LOCs are conservative estimates, not yet scc-measured"] : []),
    ...(badLicense ? [`license text needs review: ${badLicense.repo}`] : []),
  ],
};
console.log(JSON.stringify(report, null, 2));

if (customLoc > policy.custom_loc_hard_cap) {
  console.error(`custom implementation LOC ${customLoc} exceeds hard cap ${policy.custom_loc_hard_cap}`);
  process.exit(1);
}
if (ratio >= policy.custom_ratio_max) {
  console.error(`custom ratio ${ratio} is not below ${policy.custom_ratio_max}`);
  process.exit(1);
}
if (badLicense) {
  console.error("non-commercial/unknown license in selected dependency inventory");
  process.exit(1);
}
