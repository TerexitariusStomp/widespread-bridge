import { describe, it, expect, vi } from "vitest";
import { fakeEnv } from "./mock";
import type { Env } from "../src/types";

const provenanceMock = vi.hoisted(() => vi.fn(async (): Promise<void> => {}));

vi.mock("@nearai/inference-sdk", () => ({
  verifyComposeManagerDeploymentImageProvenance: provenanceMock,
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

describe("attested compose artifact binding", () => {
  const repo = "allenai/Olmo-3.1-32B-Instruct";
  const pin = "ac0587e4a7744a551c059d8cd17ba220bc940dae";
  const compose = `services:
  model-downloader:
    command: >
      uvx --from 'huggingface_hub[hf_xet]' hf download ${repo} --revision ${pin}
  vllm:
    image: nearaidev/vllm@sha256:${"a".repeat(64)}
    command: >
      /root/.cache/huggingface/hub/models--allenai--Olmo-3.1-32B-Instruct/snapshots/${pin}
      --served-model-name ${repo}
      --max-model-len 32768
`;
  const cert = {
    model: {
      model_id: repo,
      artifact_uri: `hf://${repo}`,
      artifact_pin: pin,
    },
    inference_evidence: { request_response_binding: "verified-tee" },
  } as never;

  it("accepts the NEAR downloader plus snapshot serving pattern", async () => {
    const { composeHasArtifactBinding, composeImagesDigestPinned } = await import("../src/judge/near-tee-policy");
    expect(composeHasArtifactBinding(compose, repo, pin, repo)).toBe(true);
    expect(composeImagesDigestPinned(`${compose}  vllm:\n    image: nearaidev/vllm@sha256:${"a".repeat(64)}\n`)).toBe(true);
    expect(composeImagesDigestPinned(`${compose}  vllm:\n    image: nearaidev/vllm:latest\n`)).toBe(false);
    expect(composeHasArtifactBinding(compose, repo, "0".repeat(40), repo)).toBe(false);
    expect(composeHasArtifactBinding(compose, repo, pin, "other/model")).toBe(false);
    expect(composeHasArtifactBinding(compose.replace(`--served-model-name ${repo}`, `--served-model-name ${repo}-evil`), repo, pin, repo)).toBe(false);
    const sglangStyle = compose.replace(
      `/root/.cache/huggingface/hub/models--allenai--Olmo-3.1-32B-Instruct/snapshots/${pin}`,
      `--model-path /root/.cache/huggingface/hub/models--allenai--Olmo-3.1-32B-Instruct/snapshots/${pin}`);
    expect(composeHasArtifactBinding(sglangStyle, repo, pin, repo)).toBe(true);
  });

  it("verifies the attested compose hash and rejects a superseded deployment", async () => {
    const { verifyAttestedArtifactDeployment } = await import("../src/judge/near-tee-policy");
    const bytes = new TextEncoder().encode(compose);
    const digest = [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))]
      .map((x) => x.toString(16).padStart(2, "0")).join("");
    const commit = "1".repeat(40);
    const file = "prod/olmo31.yaml";
    const fetchMock = vi.fn(async () => new Response(compose, { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    try {
      const env = fakeEnv({ NEAR_AI_COMPOSE_RAW_BASE: "https://compose.example/repo" } as Partial<Env>);
      const deployment = { composeManager: { actions: [
        { action: "compose_up", commit, file, file_sha256: digest },
      ] } };
      await expect(verifyAttestedArtifactDeployment(env, cert, repo, deployment)).resolves.toMatchObject({ file });
      expect(fetchMock).toHaveBeenCalledWith(`https://compose.example/repo/${commit}/${file}`, expect.anything());
      expect(provenanceMock).toHaveBeenCalledWith(expect.objectContaining({
        composeFile: file,
        imagePolicies: expect.objectContaining({ "nearaidev/vllm-proxy-rs": expect.anything() }),
      }));

      provenanceMock.mockRejectedValueOnce(new Error("untrusted image build"));
      await expect(verifyAttestedArtifactDeployment(env, cert, repo, deployment)).rejects.toThrow("untrusted image build");

      const superseded = { composeManager: { actions: [
        { action: "compose_up", commit, file, file_sha256: digest },
        { action: "compose_down", file },
      ] } };
      await expect(verifyAttestedArtifactDeployment(env, cert, repo, superseded)).rejects.toThrow("superseded");

      const newerWrongUp = { composeManager: { actions: [
        { action: "compose_up", commit, file, file_sha256: digest },
        { action: "compose_up", commit, file, file_sha256: "0".repeat(64) },
      ] } };
      await expect(verifyAttestedArtifactDeployment(env, cert, repo, newerWrongUp)).rejects.toThrow("hash mismatch");

      const wrongCompose = compose.replace(pin, "0".repeat(40));
      const wrongDigest = [...new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(wrongCompose)))]
        .map((x) => x.toString(16).padStart(2, "0")).join("");
      fetchMock.mockImplementation(async (url) => new Response(String(url).includes("wrong.yaml") ? wrongCompose : compose, { status: 200 }));
      const ambiguous = { composeManager: { actions: [
        { action: "compose_up", commit, file, file_sha256: digest },
        { action: "compose_up", commit, file: "prod/wrong.yaml", file_sha256: wrongDigest },
      ] } };
      await expect(verifyAttestedArtifactDeployment(env, cert, repo, ambiguous)).rejects.toThrow("certified artifact/serving pin absent");
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
