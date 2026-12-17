// unverifiable — transient infra failure is never a verdict on the work.
// A domain pack that can't FETCH evidence (network down, upstream 5xx)
// records "unverifiable" (retried automatically), while affirmative
// content failures (404, missing DOI) stay "rejected".
import { describe, expect, it, vi, beforeEach } from "vitest";
import { bountyDeclare } from "../src/declare";
import { runReview, reviewOutstanding } from "../src/review";
import { entryHash } from "../src/forges/deltagit";
import { fakeEnv, fakeKV, fetchRouter, jsonRes } from "./mock";
import type { Env } from "../src/types";

beforeEach(() => vi.unstubAllGlobals());

const CAP = { dims: ["C_k" as const], evidence_plan: { measure: "paper resolves", horizon_days: 30 } };
const DOI = "10.1234/test";

async function setup(crossref: () => Response) {
  const kv = fakeKV();
  const env = fakeEnv({
    CLAIMS: kv as unknown as Env["CLAIMS"],
    FORGES: JSON.stringify({ "widespread/sci": { type: "deltagit", base: "https://forge.test" } }),
    AI: { run: async () => ({ response: JSON.stringify({ verdict: "accept", reasoning: "ok", confidence: 0.9 }) }) },
  } as Partial<Env>);
  const d = await bountyDeclare(env, {
    domain: "knowledge", spec: "replicate the result", amount: "50", capacity: CAP,
  });
  expect(d.error).toBeUndefined();
  const entry = {
    seq: 1, kind: "push.patch", actor: "did:key:zWorker",
    payload: { work_id: d.hash, ref: `doi:${DOI}`, actor: "did:key:zWorker", commits: [] },
    created_at: Date.now(), prev_hash: "genesis", hash: "",
  };
  entry.hash = await entryHash(entry as never, "genesis");
  vi.stubGlobal("fetch", fetchRouter([
    ["/dg/oplog", () => jsonRes({ entries: [entry] })],
    ["api.crossref.org", crossref],
    ["/commits/", () => jsonRes({ message: "ship" })],
    ["proof.t16z", () => jsonRes({})],
    ["signature/", () => jsonRes({})],
  ]));
  return env;
}

describe("unverifiable — transient infra vs affirmative rejection", () => {
  it("crossref network failure → unverifiable, no verdict, no negative reputation", async () => {
    const env = await setup(() => { throw new TypeError("fetch failed"); });
    const rec = await runReview(env, "widespread/sci", 1, { force: true });
    expect(rec.status).toBe("unverifiable");
    expect(rec.adjudication).toBeNull();
    expect(rec.reputation_8004).toBeUndefined();
    expect(JSON.stringify(rec.domain_evidence)).toMatch(/resolve-net:/);
  });

  it("crossref 5xx → unverifiable", async () => {
    const env = await setup(() => new Response("upstream broken", { status: 502 }));
    const rec = await runReview(env, "widespread/sci", 1, { force: true });
    expect(rec.status).toBe("unverifiable");
  });

  it("judge transport failure → unverifiable rather than a permanent verdict", async () => {
    const env = await setup(() => jsonRes({ message: { DOI, title: ["A paper"], type: "journal-article" } }));
    (env as unknown as { AI: { run: unknown } }).AI.run = async () => { throw new Error("judge endpoint down"); };
    const rec = await runReview(env, "widespread/sci", 1, { force: true });
    expect(rec.status).toBe("unverifiable");
    expect(rec.adjudication?.error).toBe("model-call-failed");
    expect(rec.adjudication?.verdict).toBe("reject");
  });

  it("crossref affirmative absence (404) → rejected, not unverifiable", async () => {
    const env = await setup(() => jsonRes({}, 404));
    const rec = await runReview(env, "widespread/sci", 1, { force: true });
    expect(rec.status).toBe("rejected");
    expect(rec.adjudication?.reasoning).toMatch(/not found in Crossref/);
  });

  it("unverifiable records re-review automatically once infra recovers", async () => {
    let down = true;
    const env = await setup(() => down
      ? new Response("upstream broken", { status: 502 })
      : jsonRes({ message: { DOI, title: ["A paper"], type: "journal-article" } }));
    const first = await runReview(env, "widespread/sci", 1, { force: true });
    expect(first.status).toBe("unverifiable");
    down = false;
    // no force — an ordinary pass must retry because unverifiable never
    // short-circuits the already-reviewed check.
    const second = await runReview(env, "widespread/sci", 1);
    expect(second.status).not.toBe("unverifiable");
    expect(second.status).toMatch(/^accepted/);
  });

  it("reviewOutstanding retries unverifiable, skips settled records", async () => {
    let down = true;
    const env = await setup(() => down
      ? new Response("upstream broken", { status: 502 })
      : jsonRes({ message: { DOI, title: ["A paper"], type: "journal-article" } }));
    const first = await runReview(env, "widespread/sci", 1, { force: true });
    expect(first.status).toBe("unverifiable");
    down = false;
    const batch = await reviewOutstanding(env, "widespread/sci");
    expect(batch.length).toBe(1);
    expect(batch[0].status).toMatch(/^accepted/);
    // settled now — further passes skip it
    expect((await reviewOutstanding(env, "widespread/sci")).length).toBe(0);
  });
});
