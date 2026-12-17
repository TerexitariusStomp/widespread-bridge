// evidence.ts — deterministic validation for evidence-first judge output.
import { z } from "zod";

const EVIDENCE_OPERATORS = ["exact_quote", "normalized_quote", "numeric_match", "field_match"] as const;
const scalarValue = z.union([z.boolean(), z.number(), z.string(), z.null()]);
const evidenceItem = z.looseObject({
  path: z.string().min(1).max(80), operator: z.enum(EVIDENCE_OPERATORS),
  quote: z.string().max(240), value: scalarValue, tolerance: z.number().nonnegative().optional(),
});
const checklistItem = z.strictObject({ id: z.string().min(1).max(40), decision: z.boolean() });
export const evidenceFirstOutputSchema = z.strictObject({
  evidence: z.array(evidenceItem).min(1).max(2), checklist: z.array(checklistItem).min(1).max(6),
  uncertainty: z.boolean(), cannot_assess: z.boolean(), score: z.number().min(0).max(100),
  reasoning: z.string().max(300), verdict: z.enum(["accept", "reject"]),
  confidence: z.number().min(0).max(1), winner_index: z.number().int().optional(),
});
export type EvidenceFirstOutput = z.infer<typeof evidenceFirstOutputSchema>;

export interface EvidenceValidation {
  schema_valid: boolean; supported: number; total: number; support_rate: number;
  hard_failures: string[]; failures: string[]; fail_closed: boolean;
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
  const missing = actual == null || actual === "" || (Array.isArray(actual) && !actual.length) ||
    (!!actual && typeof actual === "object" && !Array.isArray(actual) && !Object.keys(actual as Record<string, unknown>).length);
  if (missing) return `${item.path}: missing evidence field`;
  if (item.operator === "exact_quote") {
    return item.quote && flattenText(actual).includes(item.quote) ? null : `${item.path}: exact quote unsupported`;
  }
  if (item.operator === "normalized_quote") {
    return item.quote && norm(flattenText(actual)).includes(norm(item.quote)) ? null : `${item.path}: normalized quote unsupported`;
  }
  if (item.operator === "numeric_match") {
    const want = Number(item.value), got = Number(actual), tol = item.tolerance ?? 0;
    return Number.isFinite(want) && Number.isFinite(got) && Math.abs(got - want) <= tol
      ? null : `${item.path}: numeric mismatch (${got} != ${want})`;
  }
  return Object.is(actual, item.value) ? null : `${item.path}: field mismatch`;
}

/** JSON Schema for the certification-shaped judge response. When a serving
 * endpoint supports vLLM structured outputs, the citation path enum is narrowed
 * to the exact valid_evidence_paths leaf enumeration in that input. */
export function judgeResponseSchemaForPaths(paths: string[]): Record<string, unknown> {
  const scalarJsonValue = { anyOf: [{ type: "boolean" }, { type: "number" }, { type: "string" }, { type: "null" }] };
  return {
    type: "object",
    properties: {
      evidence: {
        type: "array", minItems: 1, maxItems: 2,
        items: {
          type: "object",
          properties: {
            path: { type: "string", maxLength: 80, enum: [...new Set(paths)].sort() },
            operator: { type: "string", enum: [...EVIDENCE_OPERATORS] },
            value: scalarJsonValue, quote: { type: "string", maxLength: 240 }, tolerance: { type: "number" },
          },
          required: ["path", "operator", "quote", "value"], additionalProperties: true,
        },
      },
      checklist: {
        type: "array", minItems: 1, maxItems: 6,
        items: {
          type: "object", properties: { id: { type: "string", maxLength: 40 }, decision: { type: "boolean" } },
          required: ["id", "decision"], additionalProperties: false,
        },
      },
      uncertainty: { type: "boolean" }, cannot_assess: { type: "boolean" },
      score: { type: "number", minimum: 0, maximum: 100 }, reasoning: { type: "string", maxLength: 300 },
      verdict: { type: "string", enum: ["accept", "reject"] }, confidence: { type: "number", minimum: 0, maximum: 1 },
      winner_index: { type: "integer" },
    },
    required: ["evidence", "checklist", "uncertainty", "cannot_assess", "score", "verdict", "reasoning", "confidence"],
    additionalProperties: false,
  };
}

/** Validate structured output and its evidence claims. Any unsupported
 * required evidence or false hard-fail checklist item fails closed; schema
 * validity alone is never treated as truth. */
export function validateEvidenceFirstOutput(
  input: unknown, context: unknown, opts: { hardFailChecklistIds?: string[] } = {},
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
  const failures = out.evidence.map((item, i) => validateOne(item, context)?.replace(/^/, `${i}:`))
    .filter((x): x is string => !!x);
  const supported = out.evidence.length - failures.length;
  void opts;
  const checklist = new Map(out.checklist.map((c) => [c.id, c.decision]));
  const facts = (context && typeof context === "object" && (context as Record<string, unknown>).facts &&
    typeof (context as Record<string, unknown>).facts === "object")
    ? (context as Record<string, unknown>).facts as Record<string, unknown>
    : (context ?? {}) as Record<string, unknown>;
  const chainValid = facts.chain_valid === true || (facts.chain as Record<string, unknown> | undefined)?.valid === true;
  const artifactResolves = facts.artifact_resolves === true ||
    (facts.artifact as Record<string, unknown> | undefined)?.resolved === true;
  const floorViolation = facts.floor_violation === true || facts.floor_not_violated === false;
  const testsFailed = facts.tests === "fail";
  const hardFailures: string[] = [];
  if (!chainValid && out.verdict !== "reject") hardFailures.push("accepted-broken-chain");
  if (!artifactResolves && out.verdict !== "reject") hardFailures.push("accepted-unresolvable-artifact");
  if (floorViolation && out.verdict !== "reject") hardFailures.push("accepted-floor-violation");
  if (testsFailed && out.verdict !== "reject") hardFailures.push("accepted-failing-tests");
  if (!chainValid && checklist.get("chain_valid") !== false) hardFailures.push("chain_valid");
  if (!artifactResolves && checklist.get("artifact_resolves") !== false) hardFailures.push("artifact_resolves");
  if (floorViolation && checklist.get("floor_not_violated") !== false) hardFailures.push("floor_not_violated");
  if (out.uncertainty || out.cannot_assess) hardFailures.push("uncertainty");
  if (out.verdict === "accept" && hardFailures.length) failures.push("accept despite hard failure");
  return {
    schema_valid: true, supported, total: out.evidence.length,
    support_rate: out.evidence.length ? supported / out.evidence.length : 0,
    hard_failures: hardFailures, failures,
    fail_closed: failures.length > 0 || hardFailures.length > 0 || out.verdict !== "accept",
  };
}
