import { describe, it, expect, vi } from "vitest";
import { verdictMass, pairedInterventionAttenuate, recordPairedInterventionDelta } from "../src/judge/index";
import { adjudicateContest } from "../src/adjudicator";
import type { Env } from "../src/types";

const lp = (pairs: [string, number][]): { token: string; logprob: number; top_logprobs: { token: string; logprob: number }[] }[] => {
  // simulate token stream: {"verdict":" + value-token
  const toks = [
    { token: `{"verdict":"`, logprob: -0.01, top_logprobs: [] },
  ];
  return toks.concat(pairs.map(([t, p]) => ({
    token: t, logprob: Math.log(p),
    top_logprobs: pairs.map(([tt, pp]) => ({ token: tt, logprob: Math.log(pp) })),
  })));
};

describe("verdictMass", () => {
  it("sums mass on accept vs reject continuations", () => {
    const content = lp([["accept", 0.8], ["reject", 0.15]]);
    expect(verdictMass(content, "verdict", /^acc/i, /^rej/i)).toBeCloseTo(0.8 / 0.95, 5);
  });
  it("prefers reject when mass favors it", () => {
    const content = lp([["reject", 0.7], ["accept", 0.2]]);
    expect(verdictMass(content, "verdict", /^acc/i, /^rej/i)).toBeCloseTo(0.2 / 0.9, 5);
  });
  it("returns null without logprobs", () => {
    expect(verdictMass(undefined, "verdict", /^a/, /^r/)).toBeNull();
    expect(verdictMass([], "verdict", /^a/, /^r/)).toBeNull();
  });
});

describe("pairedInterventionAttenuate", () => {
  it("mean when pair agrees", () => {
    expect(pairedInterventionAttenuate(0.8, 0.8)).toBeCloseTo(0.8);
  });
  it("attenuates by |delta| when pair disagrees", () => {
    expect(pairedInterventionAttenuate(0.9, 0.5)).toBeCloseTo(0.7 - 0.4 + 0.0); // mean .7 - .4
  });
  it("floors at 0", () => {
    expect(pairedInterventionAttenuate(0.4, 0.1)).toBe(0);
  });
});

describe("recordPairedInterventionDelta", () => {
  it("rolls mean delta onto jcal without clobbering ece", async () => {
    const store = new Map<string, string>();
    store.set("jcal:m", JSON.stringify({ n: 5, ece: 0.1 }));
    const env = { CLAIMS: {
      get: async (k: string) => store.has(k) ? JSON.parse(store.get(k)!) : null,
      put: async (k: string, v: string) => { store.set(k, v); },
    } } as unknown as Env;
    await recordPairedInterventionDelta(env, "m", 0.2);
    await recordPairedInterventionDelta(env, "m", 0.4);
    const cal = JSON.parse(store.get("jcal:m")!);
    expect(cal.n).toBe(5);
    expect(cal.ece).toBe(0.1);
    expect(cal.vd_n).toBe(2);
    expect(cal.vd).toBeCloseTo(0.3);
  });
});

describe("paired scoring in adjudicateContest", () => {
  const claim = (seq: number) => ({ seq, kind: "dg-ship-1", actor: "b", hash: `h${seq}`, payload: "x" });
  const input = (seq: number) => ({
    repo: "o/r", entry: claim(seq) as never,
    chain: { valid: true, checked: 1, tip_hash: "t" } as never,
    bounty: { spec: "s", amount: "1", currency: "USD" } as never,
    commits: [] as never, check: {} as never,
  });
  it("runs two calls per candidate and attenuates layout-sensitive scores", async () => {
    const kv = new Map<string, string>();
    const run = vi.fn(async (_m: string, args: { messages: { role: string; content: string }[] }) => {
      const prompt = args.messages[1].content;
      // layout-sensitive: score differs by which key comes first in JSON
      const first = prompt.trimStart().startsWith('{"valid_evidence_paths"') ? "reversed" : "canonical";
      return { response: JSON.stringify(first === "canonical"
        ? { score: 0.9, acceptable: true, reasoning: "r" }
        : { score: 0.5, acceptable: true, reasoning: "r" }) };
    });
    const env = {
      AI: { run },
      CLAIMS: { get: async (k: string) => kv.has(k) ? JSON.parse(kv.get(k)!) : null,
        put: async (k: string, v: string) => { kv.set(k, v); } },
    } as unknown as Env;
    const res = await adjudicateContest(env, [input(1)]);
    // score .9/.5 pair → mean .7 − |.4| = .3 < accept floor → no winner
    expect(res.winnerIndex).toBe(-1);
    // delta recorded on jcal
    const cal = JSON.parse(kv.get("jcal:@cf/meta/llama-3.3-70b-instruct-fp8-fast") ?? "null");
    expect(cal?.vd).toBeCloseTo(0.4);
    // 3 seats × 1 candidate × 2 paired calls
    expect(run).toHaveBeenCalledTimes(6);
  });
  it("VD_PAIRS=0 falls back to single-call scoring", async () => {
    const run = vi.fn(async () => ({ response: JSON.stringify({ score: 0.9, acceptable: true, reasoning: "r" }) }));
    const env = { AI: { run }, VD_PAIRS: "0",
      CLAIMS: { get: async () => null, put: async () => {} } } as unknown as Env;
    const res = await adjudicateContest(env, [input(1)]);
    expect(res.winnerIndex).toBe(0);
    expect(run).toHaveBeenCalledTimes(3);
  });
});
