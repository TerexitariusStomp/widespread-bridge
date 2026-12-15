// evidence.ts — deterministic validation for evidence-first judge output.
import { z } from "zod";

const evidenceItem = z.looseObject({
  path: z.string().min(1),
  operator: z.enum(["exact_quote", "normalized_quote", "numeric_match", "field_match", "absence_claim"]),
  quote: z.string().optional(),
  value: z.unknown().optional(),
  tolerance: z.number().nonnegative().optional(),
});
const checklistItem = z.looseObject({
  id: z.string().min(1),
  decision: z.boolean(),
  evidence_refs: z.array(z.number().int().nonnegative()).optional(),
});
export const evidenceFirstOutputSchema = z.looseObject({
  evidence: z.array(evidenceItem).min(1),
  checklist: z.array(checklistItem).min(1),
  uncertainty: z.boolean().optional(),
  cannot_assess: z.boolean().optional(),
  score: z.number().min(0).max(100),
  verdict: z.enum(["accept", "reject"]),
});
export type EvidenceFirstOutput = z.infer<typeof evidenceFirstOutputSchema>;

export interface EvidenceValidation {
  schema_valid: boolean;
  supported: number;
  total: number;
  support_rate: number;
  hard_failures: string[];
  failures: string[];
  fail_closed: boolean;
}

function pathValue(obj: unknown, path: string): unknown {
  let cur = obj;
  for (const part of path.split(".")) {
    if (cur == null || typeof cur !== "object") return undefined;
    cur = (cur as Record<string, unknown>)[part];
  }
  return cur;
}
function flattenText(v: unknown): string {
  if (v == null) return "";
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  if (Array.isArray(v)) return v.map(flattenText).join("\n");
  if (typeof v === "object") return Object.values(v as Record<string, unknown>).map(flattenText).join("\n");
  return "";
}
const norm = (s: string) => s.replace(/\s+/g, " ").trim().toLowerCase();

function validateOne(item: z.infer<typeof evidenceItem>, context: unknown): string | null {
  const actual = pathValue(context, item.path);
  if (item.operator === "absence_claim") {
    const absent = actual == null || actual === "" || (Array.isArray(actual) && actual.length === 0);
    return absent ? null : `${item.path}: absence claim contradicted`;
  }
  if (actual == null) return `${item.path}: missing evidence field`;
  if (item.operator === "exact_quote") {
    return item.quote && flattenText(actual).includes(item.quote)
      ? null : `${item.path}: exact quote unsupported`;
  }
  if (item.operator === "normalized_quote") {
    return item.quote && norm(flattenText(actual)).includes(norm(item.quote))
      ? null : `${item.path}: normalized quote unsupported`;
  }
  if (item.operator === "numeric_match") {
    const want = Number(item.value);
    const got = Number(actual);
    const tol = item.tolerance ?? 0;
    return Number.isFinite(want) && Number.isFinite(got) && Math.abs(got - want) <= tol
      ? null : `${item.path}: numeric mismatch (${got} != ${want})`;
  }
  return Object.is(actual, item.value) ? null : `${item.path}: field mismatch`;
}

/** Validate structured output and its evidence claims. Any unsupported
 * required evidence or false hard-fail checklist item fails closed; schema
 * validity alone is never treated as truth. */
export function validateEvidenceFirstOutput(
  input: unknown,
  context: unknown,
  opts: { hardFailChecklistIds?: string[] } = {},
): EvidenceValidation {
  const parsed = evidenceFirstOutputSchema.safeParse(input);
  if (!parsed.success) {
    return {
      schema_valid: false, supported: 0, total: 0, support_rate: 0,
      hard_failures: ["schema"], failures: parsed.error.issues.map((i) => `${i.path.join(".")}: ${i.message}`),
      fail_closed: true,
    };
  }
  const out = parsed.data;
  const failures = out.evidence
    .map((item, i) => validateOne(item, context) ?.replace(/^/, `${i}:`))
    .filter((x): x is string => !!x);
  const supported = out.evidence.length - failures.length;
  const hardIds = new Set(opts.hardFailChecklistIds ?? [
    "chain_valid", "artifact_resolves", "spec_answered", "floor_not_violated", "evidence_citations_supported",
  ]);
  const hardFailures = out.checklist
    .filter((c) => hardIds.has(c.id) && !c.decision)
    .map((c) => c.id);
  if (out.uncertainty || out.cannot_assess) hardFailures.push("uncertainty");
  if (out.verdict === "accept" && hardFailures.length) failures.push("accept despite hard failure");
  return {
    schema_valid: true,
    supported,
    total: out.evidence.length,
    support_rate: out.evidence.length ? supported / out.evidence.length : 0,
    hard_failures: hardFailures,
    failures,
    fail_closed: failures.length > 0 || hardFailures.length > 0 || out.verdict !== "accept",
  };
}
