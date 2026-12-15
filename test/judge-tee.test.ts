import { describe, it, expect, vi } from "vitest";
import { fakeEnv } from "./mock";
import type { Env } from "../src/types";

vi.mock("@nearai/inference-sdk", () => ({
  InferenceClient: class {
    constructor(_opts: unknown) {}
    async fetch(_req: Request): Promise<Response> {
      return new Response(JSON.stringify({
        choices: [{ message: { content: JSON.stringify({
          verdict: "accept", confidence: 0.9, reasoning: "solid evidence",
        }) } }],
      }), { status: 200, headers: { "content-type": "application/json" } });
    }
    async verifyResponse(_id: string): Promise<never> {
      throw new Error("verify unavailable");
    }
  },
}));

const input = {
  repo: "o/r",
  entry: { seq: 1, kind: "dg-ship-1", actor: "bot", hash: "h1", payload: "did the work" } as never,
  chain: { valid: true, checked: 1, tip_hash: "t" } as never,
  bounty: { spec: "ship a widget", amount: "10", currency: "USD" } as never,
  commits: [] as never,
  check: { files_match: true } as never,
};

describe("NEAR AI TEE fail-closed posture", () => {
  it("rejects when TEE verification is required and no provider_tee receipt exists", async () => {
    const { adjudicate } = await import("../src/adjudicator");
    const env = fakeEnv({
      NEAR_AI_API_KEY: "near-key",
      NEAR_AI_REQUIRE_TEE: "1",
    } as Partial<Env>);
    const res = await adjudicate(env, input);
    expect(res.verdict).toBe("reject");
    expect(res.reasoning).toContain("unverified-tee");
    expect(res.tee_verification?.verified).toBe(false);
  });

  it("does not reject solely for a missing receipt when TEE verification is not required", async () => {
    const { adjudicate } = await import("../src/adjudicator");
    const env = fakeEnv({ NEAR_AI_API_KEY: "near-key" } as Partial<Env>);
    const res = await adjudicate(env, input);
    expect(res.verdict).toBe("accept");
  });
});
