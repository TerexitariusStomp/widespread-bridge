import { describe, it, expect } from "vitest";
import {
  formatNormalize, panelVoteWeighted, cyclicSeat, voteOutcomeStats,
  recordVoteOutcome, bucketCalibratedScore, recordCalibrationOutcome,
} from "../src/judge/index";

const KV = () => {
  const m = new Map<string, string>();
  return {
    get: async (k: string, t?: string) => {
      const v = m.get(k);
      return v === undefined ? null : (t === "json" ? JSON.parse(v) : v);
    },
    put: async (k: string, v: string) => void m.set(k, v),
    _m: m,
  };
};
const env = () => ({ CLAIMS: KV() }) as never;

describe("formatNormalize (dominant-bias strip)", () => {
  it("strips markdown chrome, keeps content", () => {
    const rich = "## Summary\n\n**Bold** claim with *emphasis*, `code` and\n\n- bullet\n- [link](https://x)\n> quote\n\n| a | b |\n";
    const out = formatNormalize(rich);
    expect(out).not.toMatch(/^#/m);
    expect(out).not.toContain("**");
    expect(out).not.toContain("[link]");
    expect(out).not.toContain("|");
    expect(out).toContain("Summary");
    expect(out).toContain("Bold claim with emphasis, code and");
    expect(out).toContain("- bullet");
    expect(out).toContain("link");
  });

  it("two presentations of the same content converge", () => {
    const plain = "Fixed the retry loop; adds a regression test covering the nil-map case.";
    const fancy = "## Change\n\n- **Fixed** the *retry* loop\n- Adds a `regression` test\n> covering the nil-map case\n";
    // every substantive content word survives the format strip
    const words = (s: string) => new Set(formatNormalize(s).toLowerCase().match(/\w+/g));
    const substantive = [...words(plain)].filter(w => w.length > 4);
    expect([...words(fancy)]).toEqual(expect.arrayContaining(substantive));
  });
});

describe("panelVoteWeighted (FP/FN-weighted)", () => {
  it("no-history judges fall to an uninformative tie", () => {
    const p = panelVoteWeighted(
      [{ model: "a", accept: true }, { model: "b", accept: false }], {},
    );
    expect(p).toBeCloseTo(0.5, 2);
  });
  it("a judge strong on accepts outweighs a weak-accepter", () => {
    const stats = {
      strong: { tp: 90, tn: 10, fp: 5, fn: 5 },
      weak:   { tp: 10, tn: 60, fp: 30, fn: 10 },
    };
    const p = panelVoteWeighted(
      [{ model: "strong", accept: true }, { model: "weak", accept: true }],
      stats,
    );
    const pWeakOnly = panelVoteWeighted([{ model: "weak", accept: true }], stats);
    const pStrongOnly = panelVoteWeighted([{ model: "strong", accept: true }], stats);
    expect(pStrongOnly).toBeGreaterThan(pWeakOnly);
    expect(p).toBeGreaterThan(0.5);
  });
  it("a reject from a strong-rejecter can overturn accept votes", () => {
    const stats = {
      acc: { tp: 50, tn: 10, fp: 40, fn: 10 },   // accept-happy, poor TNR
      rej: { tp: 80, tn: 90, fp: 5,  fn: 10 },   // strong all-around
    };
    const p = panelVoteWeighted(
      [{ model: "acc", accept: true }, { model: "rej", accept: false }],
      stats,
    );
    expect(p).toBeLessThan(0.5);
  });
});

describe("cyclicSeat (CyclicJudge rotation)", () => {
  const roster = ["m1", "m2", "m3"];
  it("stable for the same claim, rotates across claims", () => {
    const s1 = cyclicSeat(roster, 0, "claimA");
    expect(cyclicSeat(roster, 0, "claimA")).toBe(s1);           // replication-stable
    const seats = new Set([0, 1, 2, 3, 4].map(i => cyclicSeat(roster, 0, `claim${i}`)));
    expect(seats.size).toBeGreaterThan(1);                       // actually rotates
  });
  it("every seat maps into the roster", () => {
    for (let i = 0; i < 6; i++) expect(roster).toContain(cyclicSeat(roster, i, "x"));
  });
});

describe("bucketCalibratedScore + records", () => {
  it("empty buckets return the raw score", async () => {
    expect(await bucketCalibratedScore(env(), "m", 0.7)).toBe(0.7);
  });
  it("a well-populated bucket pulls the score toward observed rate", async () => {
    const e = env();
    for (let i = 0; i < 20; i++) await recordCalibrationOutcome(e, "m", 0.8, i < 4); // 20% realized
    const out = await bucketCalibratedScore(e, "m", 0.85);
    expect(out).toBeLessThan(0.85);
    expect(out).toBeGreaterThan(0.2);
  });
});

describe("voteOutcomeStats", () => {
  it("records tp/fp/fn/tn on jcal and reads them back", async () => {
    const e = env();
    await recordVoteOutcome(e, "m1", true, true);   // tp
    await recordVoteOutcome(e, "m1", true, false);  // fp
    await recordVoteOutcome(e, "m1", false, false); // tn
    const stats = await voteOutcomeStats(e, ["m1"]);
    expect(stats.m1).toEqual({ tp: 1, tn: 1, fp: 1, fn: 0 });
  });
});
