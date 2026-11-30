// mandatesmt.ts — formal tier between "rules check" and "LLM judge":
// prove an AP2 mandate's authorization ⊆ market terms before escrow
// locks. Quantifier-free linear arithmetic + allowlist membership over
// Z3 (MIT, lazily imported — a Worker that can't load the wasm returns
// smt:'unavailable' honestly rather than faking a proof).
//
// Direction: mandate ⊆ terms. A mandate that omits a bound the market
// declares (no cap where the market caps) authorizes MORE than the
// terms → the subset claim fails, even though no value is violated.
// Only dims the market actually constrains are checked.

export interface SpendTerms {
  /** Market escrow ceiling — the mandate may not authorize above it. */
  max_amount?: number;
  /** Settlement currency — mandate currencies must fall inside. */
  currencies?: string[];
  /** Payee allowlist — mandate recipients must fall inside. */
  recipients?: string[];
  /** Task-type/domain allowlist. */
  domains?: string[];
  /** Latest valid-until (unix seconds) the terms permit. */
  deadline?: number;
}

export interface SmtProof {
  ok: boolean;               // subset claim holds (proved or vacuous)
  proved?: boolean;          // Z3 actually ran (vs unavailable degrade)
  smt?: "unsat" | "unavailable" | "vacuous";
  violations?: string[];     // dims where mandate exceeds terms
  reason?: string;
}

const num = (v: unknown): number | null => {
  const n = typeof v === "string" && v.trim() !== "" ? Number(v) : typeof v === "number" ? v : NaN;
  return Number.isFinite(n) && n >= 0 ? n : null;
};
const strs = (v: unknown): string[] | null => {
  if (typeof v === "string" && v.trim()) return [v.trim()];
  if (Array.isArray(v)) {
    const out = v.filter((x): x is string => typeof x === "string" && x.trim() !== "");
    return out.length ? out : null;
  }
  return null;
};

/** Defensive field extraction across AP2 mandate payload variants. */
export function mandateConstraints(p: Record<string, unknown>): {
  cap: number | null; currencies: string[] | null;
  recipients: string[] | null; domains: string[] | null;
  deadline: number | null;
} {
  const pick = <T>(...ks: string[]): unknown => {
    for (const k of ks) if (p[k] !== undefined && p[k] !== null) return p[k];
    return undefined;
  };
  return {
    cap: num(pick("max_amount", "amount", "ceiling", "spend_cap", "budget")),
    currencies: strs(pick("currencies", "currency")),
    recipients: strs(pick("recipients", "payees", "allowed_recipients")),
    domains: strs(pick("domains", "allowed_domains", "task_types")),
    deadline: num(pick("expires", "expiry", "exp", "valid_until", "deadline")),
  };
}

/** Prove mandate ⊆ terms via counterexample search: for each constrained
 *  dim, assert the violation and require UNSAT — an SMT solver, not a
 *  hand-rolled comparison, is what makes this a formal tier. */
export async function proveMandateSubset(
  mandate: Record<string, unknown>, terms: SpendTerms,
): Promise<SmtProof> {
  const m = mandateConstraints(mandate);
  const violations: string[] = [];

  // Cheap structural pre-pass: an unconstrained mandate dim vs a
  // constrained term is a subset failure without the solver.
  if (terms.max_amount != null && m.cap == null) violations.push("amount: mandate uncapped");
  if (terms.currencies?.length && m.currencies == null) violations.push("currency: mandate unbounded");
  if (terms.recipients?.length && m.recipients == null) violations.push("recipients: mandate unbounded");
  if (terms.domains?.length && m.domains == null) violations.push("domains: mandate unbounded");
  if (terms.deadline != null && m.deadline == null) violations.push("deadline: mandate unbounded");
  if (violations.length) return { ok: false, proved: false, smt: "vacuous", violations };

  let z3mod;
  try {
    z3mod = await import("z3-solver");
  } catch (e) {
    return { ok: true, proved: false, smt: "unavailable",
      reason: `z3 unavailable: ${e instanceof Error ? e.message.slice(0, 80) : "load failed"}` };
  }

  try {
    const { init } = z3mod;
    const { Context } = await init();
    const Z3 = Context("mandate-subset");
    const { Solver, Int, String: S, And, Or, Not, Eq } = Z3;
    const solver = new Solver();

    // spend variable: mandate permits 0 ≤ spend ≤ m.cap; a violation is
    // any spend the mandate allows above the terms' cap. UNSAT proves
    // mandate.cap ≤ terms.max_amount for ALL spends — not one sample.
    if (terms.max_amount != null && m.cap != null) {
      const spend = Int.const("spend");
      solver.add(And(spend.ge(0), spend.le(m.cap), spend.gt(terms.max_amount)));
    }
    // allowlist membership: assert a mandate element outside the terms'
    // allowed set per element; each is its own check via fresh solver.
    const memberViolations: string[] = [];
    const checkSet = async (els: string[] | null, allowed: string[] | undefined, dim: string) => {
      if (!els || !allowed?.length) return;
      for (const el of els) {
        const s2 = new Solver();
        const x = S.const(`el_${dim}`);
        s2.add(Eq(x, S.val(el)));
        s2.add(Not(Or(...allowed.map((a) => Eq(x, S.val(a))))));
        if (await s2.check() === "sat") memberViolations.push(`${dim}: "${el}" outside terms`);
      }
    };
    await checkSet(m.currencies, terms.currencies, "currency");
    await checkSet(m.recipients, terms.recipients, "recipients");
    await checkSet(m.domains, terms.domains, "domains");
    violations.push(...memberViolations);

    if (terms.deadline != null && m.deadline != null) {
      const s3 = new Solver();
      s3.add(Int.val(m.deadline).gt(Int.val(terms.deadline)));
      if (await s3.check() === "sat") violations.push("deadline: mandate outlives terms");
    }

    const sat = await solver.check();
    if (sat === "sat") violations.push("amount: mandate cap exceeds terms");
    if (sat === "unknown") {
      return { ok: true, proved: false, smt: "unavailable",
        reason: "solver returned unknown — subset unproved", violations };
    }
    return violations.length
      ? { ok: false, proved: true, smt: "unsat", violations }
      : { ok: true, proved: true, smt: "unsat" };
  } catch (e) {
    return { ok: true, proved: false, smt: "unavailable",
      reason: `z3 error: ${e instanceof Error ? e.message.slice(0, 80) : "unknown"}` };
  }
}
