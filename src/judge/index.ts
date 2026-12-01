// judge/ — science-current verifier layer (see SCIENCE.md).
// Findings → mechanisms:
//  TNR<25%: judges approve slop → minority-veto panel (exists in adjudicator)
//  pairwise flips 35% on distractors vs 9% absolute → rank by absolute rubric
//  position bias → order-swap when comparisons are unavoidable
//  verbosity bias → observable length normalization
//  uncalibrated confidence → per-model rolling accuracy, Platt-style adjust
//  slop economics → rolling FP-rate claim cost (no blanket bond)
//  dedupe before judges (Hai Triage) → content-hash + similarity pre-check
import type { Env } from "../types";

/** Absolute rubric: score one submission 0-100 against the spec.
 * Absolute scoring resists distractor-feature manipulation (arxiv 2504.14716). */
export const ABSOLUTE_RUBRIC = `Score this submission against the acceptance spec on a 0-100 absolute scale.
Penalize length beyond what the spec requires — padding is not quality.
Return JSON only: {"score": <0-100>, "verdict": "accept"|"reject", "reasoning": "<2 sentences citing concrete evidence>"}`;

/** Order-swap: run the prompt with content in both orders, average the
 * result — cancels position bias (Verdict-Bench 2025). */
export function orderSwapped(contents: [string, string]): [string, string][] {
  return [contents, [contents[1], contents[0]]];
}

/** Verbosity correction: normalize a raw score by the deliverable's length
 * vs the spec's expectation — observable, not learned. */
export function verbosityAdjust(score: number, text: string, specMaxLen?: number): number {
  const len = text.length;
  const cap = specMaxLen ?? 4000;
  if (len <= cap) return score;
  const over = Math.log(len / cap) / Math.log(10);           // decades over cap
  return Math.max(0, score - Math.min(20, over * 15));       // ≤20pt penalty
}

/** Rolling FP-rate claim cost: claimants with high recent reject rate pay a
 * small escalating cost, refunded on accept. Window (last N=10), not lifetime
 * — reinsertion is always possible. Stays permissionless: no blanket bond. */
const FP_WINDOW = 10;
export async function claimCost(env: Env, actor: string): Promise<{ cost: string; window_rejects: number; window_total: number }> {
  const rec = (await env.CLAIMS.get(`fprate:${actor}`, "json").catch(() => null)) as { rejects?: number[] } | null;
  const w = (rec?.rejects ?? []).slice(-FP_WINDOW);
  const total = w.length, rejects = w.reduce((a, b) => a + b, 0);
  const rate = total >= 3 ? rejects / total : 0;
  const cost = rate <= 0.3 ? "0" : (0.5 * (rate - 0.3) * 10).toFixed(2); // $0 → $3.50 max
  return { cost, window_rejects: rejects, window_total: total };
}
export async function recordOutcome(env: Env, actor: string, accepted: boolean): Promise<void> {
  const rec = (await env.CLAIMS.get(`fprate:${actor}`, "json").catch(() => null)) as { rejects?: number[] } | null;
  const rejects = [...(rec?.rejects ?? []), accepted ? 0 : 1].slice(-FP_WINDOW);
  await env.CLAIMS.put(`fprate:${actor}`, JSON.stringify({ rejects }));
}

/** Content dedupe — exact hash + n-gram jaccard vs other submissions on the
 * market. Exact dupes reject free; near-dupes compete on earliest timestamp. */
const grams = (s: string, n = 5) => { const out = new Set<string>(); const w = s.toLowerCase().replace(/\s+/g, " "); for (let i = 0; i <= w.length - n; i++) out.add(w.slice(i, i + n)); return out; };
const jaccard = (a: Set<string>, b: Set<string>) => { let i = 0; for (const g of a) if (b.has(g)) i++; return i / (a.size + b.size - i || 1); };

export async function dedupe(env: Env, marketId: string, contentHash: string, text: string): Promise<{ dup: "exact" | "near" | null; similarity: number }> {
  const seen = (await env.CLAIMS.get(`subs:${marketId}`, "json").catch(() => null)) as { hash: string; text: string }[] | null ?? [];
  if (seen.some((s) => s.hash === contentHash)) return { dup: "exact", similarity: 1 };
  const g = grams(text);
  let best = 0;
  for (const s of seen) best = Math.max(best, jaccard(g, grams(s.text)));
  if (seen.length >= 50) seen.shift();
  seen.push({ hash: contentHash, text: text.slice(0, 4000) });
  await env.CLAIMS.put(`subs:${marketId}`, JSON.stringify(seen));
  return { dup: best > 0.85 ? "near" : null, similarity: best };
}

/** Per-model calibration: track rolling accuracy vs outcomes; adjust raw
 * confidence by the model's observed calibration factor (Platt-lite). */
export async function calibratedConfidence(env: Env, model: string, raw: number): Promise<number> {
  const cal = (await env.CLAIMS.get(`jcal:${model}`, "json").catch(() => null)) as { n?: number; ece?: number } | null;
  const bias = cal?.ece ?? 0;
  return Math.max(0, Math.min(1, raw - bias));
}
export async function recordJudgeOutcome(env: Env, model: string, confidence: number, correct: boolean): Promise<void> {
  const cal = (await env.CLAIMS.get(`jcal:${model}`, "json").catch(() => null)) as { n?: number; ece?: number } | null;
  const n = (cal?.n ?? 0) + 1;
  const err = Math.abs(confidence - (correct ? 1 : 0));
  const ece = ((cal?.ece ?? 0) * (n - 1) + err) / n;
  await env.CLAIMS.put(`jcal:${model}`, JSON.stringify({ ...cal, n, ece }));
}

/** VoirDire counterfactual debiasing (arXiv 2611.00491): score each
 * target under a paired surface-attribute intervention (prompt-layout
 * permutation — the "who" stays fixed, the "how it's presented" flips).
 * |s1−s2| measures the judge's sensitivity along a nuisance direction;
 * attenuation = mean − κ·|delta| pulls nuisance-sensitive scores toward
 * the floor so order/layout-driven confidence can't win a contest.
 * Rolling mean delta lands on jcal: as `vd` — a judge whose deltas stay
 * high is flagged as surface-sensitive, not precise. */
export function voirDireAttenuate(s1: number, s2: number, kappa = 1): number {
  return Math.max(0, Math.min(1, (s1 + s2) / 2 - kappa * Math.abs(s1 - s2)));
}
export async function recordVoirDireDelta(env: Env, model: string, delta: number): Promise<void> {
  const cal = (await env.CLAIMS.get(`jcal:${model}`, "json").catch(() => null)) as
    { n?: number; ece?: number; vd?: number; vd_n?: number } | null;
  const vdN = (cal?.vd_n ?? 0) + 1;
  const vd = ((cal?.vd ?? 0) * (vdN - 1) + delta) / vdN;
  await env.CLAIMS.put(`jcal:${model}`, JSON.stringify({ ...cal, vd, vd_n: vdN }));
}

/** Logprob-derived confidence (Phase A): probability mass on the verdict
 * token beats the self-reported confidence field — the model can't
 * inflate what it can't edit. `content` is choices[0].logprobs.content;
 * we walk tokens until the `"key":` position, then sum top_logprobs mass
 * over positive vs negative continuations. Returns null when the API
 * gave no logprobs — caller falls back to self-reported conf. */
export function verdictMass(
  content: { token: string; logprob: number; top_logprobs?: { token: string; logprob: number }[] }[] | undefined,
  key: string,
  posRe: RegExp,
  negRe: RegExp,
): number | null {
  if (!content?.length) return null;
  const norm = (t: string) => t.replace(/^[^A-Za-z0-9]+/, "");
  let acc = "";
  for (let i = 0; i < content.length; i++) {
    acc += content[i].token;
    if (new RegExp(`"${key}"\\s*:\\s*["']?$`).test(acc) && i + 1 < content.length) {
      const nt = content[i + 1];
      let pos = 0, neg = 0;
      const seen = new Set();
      for (const tl of nt.top_logprobs ?? []) {
        const p = Math.exp(tl.logprob);
        const tn = norm(tl.token);
        seen.add(tn);
        if (posRe.test(tn)) pos += p;
        else if (negRe.test(tn)) neg += p;
      }
      // chosen token's mass — only when it isn't already a top candidate
      const cn = norm(nt.token);
      if (!seen.has(cn)) {
        if (posRe.test(cn)) pos += Math.exp(nt.logprob);
        else if (negRe.test(cn)) neg += Math.exp(nt.logprob);
      }
      return pos + neg > 0 ? pos / (pos + neg) : null;
    }
  }
  return null;
}

/** Format-normalize (arXiv 2604.23178): style/format is the DOMINANT
 * judge bias (0.76–0.92 across 4 families; position ≤0.04) — bigger than
 * every bias we already strip. Deterministic: remove prose-presentation
 * features (markdown chrome, decorative structure, link/quote syntax)
 * from claimant-controlled text so polish can't buy score. Content
 * survives; the judge weighs the work, not its typography.
 * Applied to the deliverable surfaces in buildPrompt — spec text and
 * code/diff evidence stay raw (their format IS meaning). */
export function formatNormalize(text: string): string {
  return text
    .replace(/```[\w]*\n?|```/g, "")            // code fences (content kept)
    .replace(/^#{1,6}\s*/gm, "")                 // headers → plain lines
    .replace(/(\*\*|__)(.*?)\1/gs, "$2")         // bold
    .replace(/(^|[^\w])\*([^*]+)\*(?!\w)/gm, "$1$2") // *italic*
    .replace(/(^|[^\w])_([^_]+)_(?!\w)/gm, "$1$2")   // _italic_
    .replace(/~~(.*?)~~/g, "$1")                 // strikethrough
    .replace(/`([^`]*)`/g, "$1")                 // inline code
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")   // links/images → label
    .replace(/^\s*>+\s?/gm, "")                  // blockquotes
    .replace(/^\s*[-*+•]\s+/gm, "- ")            // bullet markers unified
    .replace(/^\s*\d+\.\s+/gm, "- ")             // ordered → unordered
    .replace(/\|/g, " ")                         // table pipes
    .replace(/[ \t]+/g, " ")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

/** FP/FN-weighted panel aggregation (arXiv 2609.12002): weight each
 * vote by the judge's competence on the class it voted for — accept
 * votes by smoothed true-positive rate, reject votes by smoothed
 * true-negative rate — rather than counting heads. Laplace prior keeps
 * a judge with no history at weight ~0 (log-odds of 0.5). Returns
 * P(accept) in (0,1): a calibrated strength signal, NOT the verdict —
 * minority-veto stays the TNR floor. */
export interface JudgeErrorStats { tp: number; tn: number; fp: number; fn: number }
export function panelVoteWeighted(
  votes: { model: string; accept: boolean }[],
  stats: Record<string, JudgeErrorStats | undefined>,
): number {
  let acc = 0, rej = 0;
  for (const v of votes) {
    const s = stats[v.model];
    const tpr = ((s?.tp ?? 0) + 1) / ((s?.tp ?? 0) + (s?.fn ?? 0) + 2);
    const tnr = ((s?.tn ?? 0) + 1) / ((s?.tn ?? 0) + (s?.fp ?? 0) + 2);
    if (v.accept) acc += Math.log(tpr / (1 - tpr));
    else rej += Math.log(tnr / (1 - tnr));
  }
  return 1 / (1 + Math.exp(-(acc - rej)));
}

/** Rolling per-model confusion stats on jcal:{model} — the online error
 * rates panelVoteWeighted reads. Call where the panel's final outcome
 * is known (dispute resolution / settle), same site as
 * recordJudgeOutcome. */
export async function recordVoteOutcome(
  env: Env, model: string, predictedAccept: boolean, actualAccept: boolean,
): Promise<void> {
  const cal = (await env.CLAIMS.get(`jcal:${model}`, "json").catch(() => null)) as
    Record<string, unknown> | null ?? {};
  const k = predictedAccept
    ? (actualAccept ? "tp" : "fp")
    : (actualAccept ? "fn" : "tn");
  await env.CLAIMS.put(`jcal:${model}`, JSON.stringify({
    ...cal, [k]: ((cal[k] as number | undefined) ?? 0) + 1,
  }));
}
export async function voteOutcomeStats(
  env: Env, models: string[],
): Promise<Record<string, JudgeErrorStats | undefined>> {
  const out: Record<string, JudgeErrorStats | undefined> = {};
  await Promise.all(models.map(async (m) => {
    const cal = (await env.CLAIMS.get(`jcal:${m}`, "json").catch(() => null)) as
      Partial<JudgeErrorStats> | null;
    if (cal) out[m] = { tp: cal.tp ?? 0, tn: cal.tn ?? 0, fp: cal.fp ?? 0, fn: cal.fn ?? 0 };
  }));
  return out;
}

/** CyclicJudge rotation (EMNLP 2026): rotating which model sits in each
 * panel seat across claims cancels a model's additive offset at
 * single-judge cost — a fixed seat→model map lets one family's bias
 * persist in the same seat forever. Rotation seed = claim hash, so the
 * same claim re-judged keeps the same seating (replication-stable). */
export function cyclicSeat(roster: string[], seat: number, seedText: string): string {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < seedText.length; i++) {
    h = (h ^ seedText.charCodeAt(i)) >>> 0;
    h = (h * 16777619) >>> 0;
  }
  return roster[(seat + h) % roster.length];
}

/** CaLLM-lite multicalibration (arXiv 2610.18108): bounds ALL bias
 * groups incl. unknown ones — post-hoc group = (model, score decile).
 * Pulls a raw panel score toward the realized accept-rate in its
 * bucket; weight grows with bucket support (n/(n+8) shrinkage — small
 * samples can't overcorrect). The verdict floor is untouched; this
 * calibrates the reported strength. */
export async function multicalibratedScore(
  env: Env, model: string, raw: number,
): Promise<number> {
  const cal = (await env.CLAIMS.get(`mcal:${model}`, "json").catch(() => null)) as
    { buckets?: Record<string, { n: number; acc: number }> } | null;
  const b = String(Math.min(9, Math.floor(Math.max(0, Math.min(0.999, raw)) * 10)));
  const bucket = cal?.buckets?.[b];
  if (!bucket || bucket.n === 0) return raw;
  const w = bucket.n / (bucket.n + 8);
  return raw * (1 - w) + (bucket.acc / bucket.n) * w;
}
export async function recordCalibrationOutcome(
  env: Env, model: string, rawScore: number, accepted: boolean,
): Promise<void> {
  const cal = (await env.CLAIMS.get(`mcal:${model}`, "json").catch(() => null)) as
    { buckets?: Record<string, { n: number; acc: number }> } | null ?? {};
  const buckets = cal.buckets ?? {};
  const b = String(Math.min(9, Math.floor(Math.max(0, Math.min(0.999, rawScore)) * 10)));
  const cur = buckets[b] ?? { n: 0, acc: 0 };
  buckets[b] = { n: cur.n + 1, acc: cur.acc + (accepted ? 1 : 0) };
  await env.CLAIMS.put(`mcal:${model}`, JSON.stringify({ ...cal, buckets }));
}
