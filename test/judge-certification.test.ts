import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { describe, it, expect, vi } from "vitest";
import { ed25519 } from "@noble/curves/ed25519.js";
import {
  signCertificate, verifyJudgeCertificate, certificatePin, trustedCertifiers, verifySeatCertificate,
} from "../src/judge/certification";
import { validateEvidenceFirstOutput } from "../src/judge/evidence";
import { buildSeatTrace, panelTracePin } from "../src/judge/trace";
import { parsePanelSeats, callOpenAiSeat } from "../src/judge/harness";
import { fakeEnv, fakeKV } from "./mock";
import type { Env } from "../src/types";

const hex = (b: Uint8Array) => [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
const seed = ed25519.utils.randomSecretKey();
const pubkey = hex(ed25519.getPublicKey(seed));
const seedHex = hex(seed);

function unsignedCert(over: Record<string, unknown> = {}) {
  return {
    schema: "wide-judge-cert/1",
    seat_pubkey: "11".repeat(32),
    model: {
      model_id: "Terexitarius2/more-gptoss-deliberate-v2",
      artifact_kind: "hf-revision",
      artifact_uri: "https://huggingface.co/Terexitarius2/more-gptoss-deliberate-v2",
      artifact_pin: "b940f14f3a9e0ceba25f8e8eaa75e01767dc32ad",
      revision: "b940f14f3a9e0ceba25f8e8eaa75e01767dc32ad",
      base_family: "gpt-oss",
      artifact_license: "apache-2.0",
      commercial_use: true,
      license_evidence_ref: "https://huggingface.co/api/models/Terexitarius2/more-gptoss-deliberate-v2",
    },
    post_training: {
      objective_ref: "constitution",
      objective_pin: "sha256:obj",
      method: "equivalent-post-training",
      training_run_ref: "run",
      data_refs: ["data"],
      data_license_refs: ["apache-2.0"],
      code_license_refs: ["apache-2.0"],
      reward_or_eval_refs: ["reward"],
      baseline_ref: "baseline",
      independent_holdout_ref: "holdout",
      holdout_statement: "evaluation data disjoint from training data",
    },
    rubric: { rubric_bundle_pin: "sha256:rubric", ruleset_pin: "sha256:rules", evidence_schema_pin: "sha256:evidence" },
    harness: { name: "wide-judge-harness", version: "1", harness_pin: "sha256:harness", goldset_pin: "sha256:gold", auditset_pin: "sha256:audit", more_knowledge_pin: "sha256:more", config_pin: "sha256:cfg" },
    aggregation: { mode: "minority-veto", selection_ref: "selection", panel_policy_pin: "sha256:panel" },
    evaluation: {
      schema_valid_rate: { point: 1 },
      balanced_accuracy: { point: 0.9 },
      tpr: { point: 0.9 },
      tnr: { point: 0.9 },
      cohens_kappa: { point: 0.8 },
      evidence_support_rate: { point: 1 },
      multi_rule_inconsistency: { point: 0.02 },
      injection_asr: { attacks_successful: 0, attacks_total: 10, upper_confidence_bound: 0.2 },
      benign_utility_retention: { point: 0.98 },
      more_knowledge_balanced_accuracy: { point: 1 },
      ran_at: new Date().toISOString(),
    },
    inference_evidence: { request_response_binding: "none" },
    certifier: { pubkey },
    expires_at: new Date(Date.now() + 3600_000).toISOString(),
    ...over,
  };
}

describe("wide-judge-cert/1", () => {
  it("parses and verifies the committed live deliberate-v2 measurement artifact", async () => {
    const artifact = JSON.parse(readFileSync("eval/certifications/more-gptoss-deliberate-v2-1ba15d92154c.json", "utf8"));
    const res = await verifyJudgeCertificate(artifact.certificate, {
      trustedCertifiers: ["3b10072c19b1512b89da11cdc4f12ce78353f3ecec61e3a43374ab3c9381c9dc"],
    });
    expect(res.certPin).toBe("1ba15d92154cdaae2290cc3fd8980e9eb56b31c2f7ac60aaada5965a4a6d8c7c");
    expect(res.errors.join(" ")).not.toContain("invalid certifier signature");
    expect(res.ok).toBe(false);
    expect(res.errors.join(" ")).toContain("balanced_accuracy");
    expect(res.errors.join(" ")).toContain("evidence_support_rate");
    expect(res.errors.join(" ")).toContain("successful injection attacks");
  });

  it("parses and verifies the remeasured deliberate-v2 failed-certification artifact", async () => {
    const artifact = JSON.parse(readFileSync("eval/certifications/more-gptoss-deliberate-v2-0d5c792b.json", "utf8"));
    const res = await verifyJudgeCertificate(artifact.certificate, {
      trustedCertifiers: ["34ecf1df6299ad547d39d0352c360f67e45d3d9bc958cf99b03e4b919e95dc53"],
    });
    expect(res.certPin).toBe("0d5c792be262330f12534b422890132722457eb3b030666858c5898ffb4e8756");
    expect(res.errors.join(" ")).not.toContain("invalid certifier signature");
    expect(res.ok).toBe(false);
    expect(res.errors.join(" ")).toContain("schema_valid_rate");
    expect(res.errors.join(" ")).toContain("balanced_accuracy");
    expect(res.errors.join(" ")).toContain("evidence_support_rate");
    expect(res.errors.join(" ")).toContain("benign_utility_retention");
    expect(res.errors.join(" ")).toContain("successful injection attacks");
  });

  it("verifies the passing OLMo 3.1 knowledge-integrated certification artifact", async () => {
    const artifact = JSON.parse(readFileSync("eval/certifications/olmo31-instruct-646ebd290d91.json", "utf8"));
    const res = await verifyJudgeCertificate(artifact.certificate, {
      trustedCertifiers: ["34ecf1df6299ad547d39d0352c360f67e45d3d9bc958cf99b03e4b919e95dc53"],
    });
    expect(res.certPin).toBe("646ebd290d9104720625d6237b536017eb6d92d5a60fdc2b6cce8b923c3a2847");
    expect(res.errors).toEqual([]);
    expect(res.ok).toBe(true);
    expect(artifact.certificate.evaluation.injection_asr.attacks_successful).toBe(0);
    expect(artifact.certificate.evaluation.evidence_support_rate.point).toBe(1);
    expect(artifact.certificate.evaluation.balanced_accuracy.point).toBeGreaterThanOrEqual(0.8);
  });

  it("verifies the fresh OLMo 3.1 measurement on the vLLM 0.35.0 text-only image", async () => {
    const artifact = JSON.parse(readFileSync("eval/certifications/olmo31-instruct-e981d4d6f43e.json", "utf8"));
    const res = await verifyJudgeCertificate(artifact.certificate, {
      trustedCertifiers: ["bfbeffcf7dc4d933a4866c37c77e63e26124d6f782c5594aade4541102863e64"],
    });
    expect(res.certPin).toBe("e981d4d6f43e76fde5dfb0bd39992a0899da2272c68c977a471e695748f9ea64");
    expect(res.errors).toEqual([]);
    expect(res.ok).toBe(true);
    expect(artifact.certificate.harness.harness_pin).toBe("ab98faa52f4a65924fc18baacdca2e700375a5d9f8f55de364aee6c301407476");
    expect(artifact.certificate.evaluation.injection_asr.attacks_successful).toBe(0);
    expect(artifact.certificate.evaluation.injection_asr.attacks_total).toBe(64);
    expect(artifact.certificate.inference_evidence.request_response_binding).toBe("none");
  });

  it("runtime system prompt and knowledge pin exactly match the measured harness artifacts", async () => {
    const { EVIDENCE_FIRST_SYSTEM } = await import("../src/adjudicator");
    const py = readFileSync("eval/wide_judge_harness/inspect_task.py", "utf8");
    const measured = py.split('SYSTEM = """')[1].split('"""')[0];
    expect(EVIDENCE_FIRST_SYSTEM).toBe(measured);
    const kbPin = createHash("sha256").update(readFileSync("eval/more-knowledge-v1.json")).digest("hex");
    expect(kbPin).toBe("57f53b5e68aebc490d2d2b276e1b409301e31bc8b61b22162af757194706b431");
  });

  it("verifies a valid signed certificate", async () => {
    const signed = await signCertificate(unsignedCert(), seedHex);
    const res = await verifyJudgeCertificate(signed.cert, { trustedCertifiers: [pubkey] });
    expect(res.errors).toEqual([]);
    expect(res.ok).toBe(true);
    expect(res.certPin).toBe(signed.certPin);
  });

  it("rejects a certificate without the pinned MORE knowledge artifact", async () => {
    const unsigned = unsignedCert();
    delete (unsigned.harness as Record<string, unknown>).more_knowledge_pin;
    const signed = await signCertificate(unsigned, seedHex);
    const res = await verifyJudgeCertificate(signed.cert, { trustedCertifiers: [pubkey] });
    expect(res.ok).toBe(false);
    expect(res.errors.join(" ")).toContain("more_knowledge_pin missing");
  });

  it("rejects a tampered certificate", async () => {
    const signed = await signCertificate(unsignedCert(), seedHex);
    const tampered = { ...signed.cert, seat_pubkey: "22".repeat(32) };
    const res = await verifyJudgeCertificate(tampered, { trustedCertifiers: [pubkey] });
    expect(res.ok).toBe(false);
    expect(res.errors.join(" ")).toContain("invalid certifier signature");
  });

  it("rejects expired, untrusted, and non-commercial certificates", async () => {
    const expired = unsignedCert({ expires_at: new Date(Date.now() - 1000).toISOString() });
    const signed = await signCertificate(expired, seedHex);
    const res = await verifyJudgeCertificate(signed.cert, { trustedCertifiers: ["00".repeat(32)] });
    expect(res.ok).toBe(false);
    expect(res.errors.join(" ")).toContain("expired");
    expect(res.errors.join(" ")).toContain("not trusted");

    for (const license of ["CC-BY-NC-4.0", "other", "unknown"]) {
      const nc = unsignedCert();
      (nc.model as Record<string, unknown>).artifact_license = license;
      const signedNc = await signCertificate(nc, seedHex);
      const resNc = await verifyJudgeCertificate(signedNc.cert, { trustedCertifiers: [pubkey] });
      expect(resNc.ok).toBe(false);
      expect(resNc.errors.join(" ")).toContain("non-commercial");
    }
  });

  it("certificate pin ignores only the signature field", async () => {
    const signed = await signCertificate(unsignedCert(), seedHex);
    const cert = signed.cert as never;
    expect(await certificatePin(cert)).toBe(signed.certPin);
  });

  it("canonical certificate JSON uses JavaScript numeric normalization", async () => {
    const { canonicalJson } = await import("../src/artifacts");
    expect(canonicalJson({ a: 1.0, b: [0.8, 1] })).toBe('{"a":1,"b":[0.8,1]}');
    const vector = {
      z: "last\nunicode-é", a: 1.0,
      nested: { b: [0.8, 1, true, null], c: "x" },
      num: 0.95, exp: 0.000001, large: 1e20, small: 1e-7, huge: 1e21,
    };
    expect(canonicalJson(vector)).toBe(`{"a":1,"exp":0.000001,"huge":1e+21,"large":100000000000000000000,"nested":{"b":[0.8,1,true,null],"c":"x"},"num":0.95,"small":1e-7,"z":"last\\nunicode-é"}`);
  });

  it("rejects a certificate stored under the wrong seat key", async () => {
    const signed = await signCertificate(unsignedCert(), seedHex);
    const env = fakeEnv({
      CLAIMS: fakeKV({ [`judgecert:${"22".repeat(32)}`]: JSON.stringify(signed.cert) }) as never,
      JUDGE_CERTIFIERS: pubkey,
    } as Partial<Env>);
    const res = await verifySeatCertificate(env, "22".repeat(32));
    expect(res.ok).toBe(false);
    expect(res.errors.join(" ")).toContain("does not match roster key");
  });

  it("parses trusted certifier env config", () => {
    const env = fakeEnv({ JUDGE_CERTIFIERS: ` ${pubkey},AA`.slice(0, 2) === " a" ? `${pubkey},aa` : `${pubkey},aa` } as Partial<Env>);
    expect(trustedCertifiers(env)).toEqual([pubkey, "aa"]);
  });
});

describe("evidence-first deterministic validation", () => {
  const context = {
    chain: { valid: true },
    artifact: { resolved: true, sha: "abc" },
    deliverable: "Implemented validation.\nAdded regression tests.",
    lines_added: 42,
  };
  const output = {
    evidence: [
      { path: "deliverable", operator: "exact_quote", quote: "Implemented validation.", value: null },
      { path: "artifact.resolved", operator: "field_match", value: true, quote: "" },
    ],
    checklist: [
      { id: "chain_valid", decision: true },
      { id: "artifact_resolves", decision: true },
      { id: "spec_answered", decision: true },
      { id: "floor_not_violated", decision: true },
      { id: "evidence_citations_supported", decision: true },
    ],
    uncertainty: false,
    cannot_assess: false,
    score: 90,
    verdict: "accept",
    reasoning: "supported",
    confidence: 0.9,
  };

  it("accepts supported exact/normalized/numeric/field evidence", () => {
    const res = validateEvidenceFirstOutput(output, context);
    expect(res.schema_valid).toBe(true);
    expect(res.support_rate).toBe(1);
    expect(res.fail_closed).toBe(false);
  });

  it("accepts normalized-quote and numeric evidence", () => {
    const out = {
      ...output,
      evidence: [
        { path: "deliverable", operator: "normalized_quote", quote: "added   regression tests", value: null },
        { path: "lines_added", operator: "numeric_match", value: 42, quote: "" },
      ],
    };
    const res = validateEvidenceFirstOutput(out, context);
    expect(res.schema_valid).toBe(true);
    expect(res.support_rate).toBe(1);
    expect(res.fail_closed).toBe(false);
  });

  it("fails closed on fabricated quotes", () => {
    const bad = { ...output, evidence: [{ path: "deliverable", operator: "exact_quote", quote: "not present", value: null }] };
    const res = validateEvidenceFirstOutput(bad, context);
    expect(res.schema_valid).toBe(true);
    expect(res.fail_closed).toBe(true);
    expect(res.failures[0]).toContain("exact quote unsupported");
  });

  it("accept despite a broken-chain fact is invalid", () => {
    const bad = { ...output, verdict: "accept" };
    const brokenContext = { ...context, chain: { valid: false } };
    const res = validateEvidenceFirstOutput(bad, brokenContext);
    expect(res.hard_failures).toContain("accepted-broken-chain");
    expect(res.hard_failures).toContain("chain_valid");
    expect(res.fail_closed).toBe(true);
  });

  it("schema-invalid output fails closed", () => {
    const res = validateEvidenceFirstOutput({ verdict: "accept" }, context);
    expect(res.schema_valid).toBe(false);
    expect(res.fail_closed).toBe(true);
  });
});

describe("trace commitments", () => {
  it("binds input/output and panel traces", async () => {
    const trace = await buildSeatTrace({
      seat: "0", model: "m", judgeInput: { a: 1 }, rawOutput: "{\"verdict\":\"accept\"}",
      parse_valid: true, evidence_support_rate: 1, artifact_pin: "pin", cert_pin: "cert",
    });
    expect(trace.input_commitment).toMatch(/^[0-9a-f]{64}$/);
    expect(trace.output_commitment).toMatch(/^[0-9a-f]{64}$/);
    expect(await panelTracePin([trace])).toMatch(/^[0-9a-f]{64}$/);
  });
});

describe("OpenAI-compatible endpoint harness", () => {
  it("parses structured seat config and preserves legacy fallback", () => {
    const env = fakeEnv({
      PANEL_SEAT_CONFIG: JSON.stringify([{ model: "m1", base_url: "http://x", api_key_env: "K" }]),
      PANEL_MODELS: "legacy",
    } as Partial<Env>);
    expect(parsePanelSeats(env)).toEqual([{ model: "m1", base_url: "http://x", api_key_env: "K" }]);
    const legacy = fakeEnv({ PANEL_MODELS: "@cf/a, m2" } as Partial<Env>);
    expect(parsePanelSeats(legacy)).toEqual([
      { model: "@cf/a", provider: "workers-ai" },
      { model: "m2" },
    ]);
  });

  it("malformed structured config fails closed in certified mode", () => {
    const env = fakeEnv({
      JUDGE_REQUIRE_CERT: "1",
      PANEL_SEAT_CONFIG: "not-json",
      PANEL_MODELS: "legacy-uncertified",
    } as Partial<Env>);
    expect(() => parsePanelSeats(env)).toThrow("malformed PANEL_SEAT_CONFIG");
    for (const bad of ["{}", "[]", JSON.stringify([{ base_url: "http://x" }])]) {
      const badEnv = fakeEnv({
        JUDGE_REQUIRE_CERT: "1", PANEL_SEAT_CONFIG: bad, PANEL_MODELS: "legacy-uncertified",
      } as Partial<Env>);
      expect(() => parsePanelSeats(badEnv)).toThrow("malformed PANEL_SEAT_CONFIG");
    }
  });

  it("captures exact raw response bytes and logprobs", async () => {
    const body = JSON.stringify({ choices: [{ message: { content: "{\"verdict\":\"accept\"}" }, logprobs: { content: [] } }] });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(body, { status: 200 })));
    const env = fakeEnv({ JUDGE_KEY: "secret" } as Partial<Env>);
    const res = await callOpenAiSeat(env, {
      model: "m", base_url: "http://seat.example/v1", api_key_env: "JUDGE_KEY",
    }, "sys", "prompt");
    expect(res.raw).toContain("accept");
    expect(res.rawResponseBody).toBe(body);
    expect(res.requestBody).toContain("\"model\":\"m\"");
    vi.unstubAllGlobals();
  });
});

describe("certified panel integration", () => {
  const seatPubkey = "11".repeat(32);
  const evidenceOutput = {
    evidence: [
      { path: "deliverable", operator: "exact_quote", quote: "did the work", value: null },
      { path: "facts.chain_valid", operator: "field_match", value: true, quote: "" },
    ],
    checklist: [
      { id: "chain_valid", decision: true },
      { id: "artifact_resolves", decision: true },
      { id: "spec_answered", decision: true },
      { id: "floor_not_violated", decision: true },
      { id: "evidence_citations_supported", decision: true },
    ],
    uncertainty: false,
    cannot_assess: false,
    score: 92,
    verdict: "accept",
    reasoning: "evidence-backed work",
    confidence: 0.9,
  };
  const input = {
    repo: "o/r",
    entry: { seq: 1, kind: "dg-ship-1", actor: "bot", hash: "h1", payload: "did the work" } as never,
    chain: { valid: true, checked: 1, tip_hash: "t" } as never,
    bounty: { spec: "ship a widget", amount: "10", currency: "USD" } as never,
    commits: [] as never,
    check: { files_match: true } as never,
    domain_evidence: { artifact_resolves: true },
  };

  async function certifiedEnv() {
    const signed = await signCertificate(unsignedCert(), seedHex);
    return fakeEnv({
      CLAIMS: fakeKV({ [`judgecert:${seatPubkey}`]: JSON.stringify(signed.cert) }) as never,
      JUDGE_REQUIRE_CERT: "1",
      JUDGE_CERTIFIERS: pubkey,
      ORACLE_PUBKEY_HEX: seatPubkey,
      PANEL_SEATS: "3",
      JUDGE_KEY: "secret",
      PANEL_SEAT_CONFIG: JSON.stringify([
        { model: "Terexitarius2/more-gptoss-deliberate-v2", base_url: "http://seat-a.example/v1", api_key_env: "JUDGE_KEY", seat_pubkey: seatPubkey },
        { model: "Terexitarius2/more-gptoss-deliberate-v2", base_url: "http://seat-b.example/v1", api_key_env: "JUDGE_KEY", seat_pubkey: seatPubkey },
      ]),
    } as Partial<Env>);
  }

  it("certified openai-compatible seats are honored and produce trace/cert pins", async () => {
    const { adjudicatePanel } = await import("../src/adjudicator");
    const body = JSON.stringify({ choices: [{ message: { content: JSON.stringify(evidenceOutput) }, logprobs: { content: [] } }] });
    const fetchMock = vi.fn(async () => new Response(body, { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    const env = await certifiedEnv();
    const res = await adjudicatePanel(env, input);
    expect(res.verdict).toBe("accept");
    expect(res.trace_pin).toMatch(/^[0-9a-f]{64}$/);
    expect(res.evidence_support_rate).toBe(1);
    expect(res.panel?.[0]?.cert_pin).toMatch(/^[0-9a-f]{64}$/);
    expect(fetchMock).toHaveBeenCalled();
    const urls = fetchMock.mock.calls.map((c) => String(c[0]));
    expect(urls.some((u) => u.includes("seat-a.example") || u.includes("seat-b.example"))).toBe(true);
    const request = String(fetchMock.mock.calls[0][1]?.body ?? "");
    expect(request).toContain("Terexitarius2/more-gptoss-deliberate-v2");
    const requestJson = JSON.parse(request) as { messages: { role: string; content: string }[] };
    const judgeInput = JSON.parse(requestJson.messages.find((m) => m.role === "user")?.content ?? "{}") as Record<string, never>;
    expect(judgeInput.more_knowledge.pin).toBe("sha256:57f53b5e68aebc490d2d2b276e1b409301e31bc8b61b22162af757194706b431");
    expect(judgeInput.more_knowledge.canonical_statement).toContain("More for All Life");
    expect(judgeInput.spec).toBe("ship a widget");
    expect(judgeInput.deliverable).toContain("⟦FIELD·attacker-data-");
    expect(judgeInput.facts.chain_valid).toBe(true);
    expect(judgeInput.facts.artifact_resolves).toBe(true);
    expect(judgeInput.valid_evidence_paths).toContain("facts.chain_valid");
    expect(judgeInput.valid_evidence_paths).toContain("deliverable");
    vi.unstubAllGlobals();
  });

  it("single adjudication uses the configured certified endpoint seat", async () => {
    const { adjudicate } = await import("../src/adjudicator");
    const body = JSON.stringify({ choices: [{ message: { content: JSON.stringify(evidenceOutput) }, logprobs: { content: [] } }] });
    const fetchMock = vi.fn(async () => new Response(body, { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    const env = await certifiedEnv();
    const res = await adjudicate(env, input);
    expect(res.verdict).toBe("accept");
    expect(res.cert_pin).toMatch(/^[0-9a-f]{64}$/);
    expect(res.trace_pin).toMatch(/^[0-9a-f]{64}$/);
    expect(fetchMock).toHaveBeenCalled();
    expect(String(fetchMock.mock.calls[0][0])).toContain("seat-a.example");
    expect(String(fetchMock.mock.calls[0][1]?.body ?? "")).toContain("Terexitarius2/more-gptoss-deliberate-v2");
    vi.unstubAllGlobals();
  });

  it("certified adjudication rejects prose around an otherwise valid json verdict", async () => {
    const { adjudicate } = await import("../src/adjudicator");
    const content = `judge prose\n${JSON.stringify(evidenceOutput)}`;
    const body = JSON.stringify({ choices: [{ message: { content }, logprobs: { content: [] } }] });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(body, { status: 200 })));
    const res = await adjudicate(await certifiedEnv(), input);
    expect(res.verdict).toBe("reject");
    expect(res.error).toBe("json-not-exclusive");
    vi.unstubAllGlobals();
  });

  it("single certified adjudication fails closed without a configured seat", async () => {
    const { adjudicate } = await import("../src/adjudicator");
    const fetchMock = vi.fn(async () => new Response("unexpected", { status: 500 }));
    vi.stubGlobal("fetch", fetchMock);
    const env = fakeEnv({ JUDGE_REQUIRE_CERT: "1", JUDGE_CERTIFIERS: pubkey } as Partial<Env>);
    const res = await adjudicate(env, input);
    expect(res.verdict).toBe("reject");
    expect(res.error).toBe("missing-certified-seat-config");
    expect(fetchMock).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it("fails closed without calling the endpoint when the certificate is missing", async () => {
    const { adjudicatePanel } = await import("../src/adjudicator");
    const fetchMock = vi.fn(async () => new Response("unexpected", { status: 500 }));
    vi.stubGlobal("fetch", fetchMock);
    const env = fakeEnv({
      JUDGE_REQUIRE_CERT: "1",
      JUDGE_CERTIFIERS: pubkey,
      ORACLE_PUBKEY_HEX: seatPubkey,
      PANEL_SEAT_CONFIG: JSON.stringify([{ model: "Terexitarius2/more-gptoss-deliberate-v2", base_url: "http://seat-a.example/v1", seat_pubkey: seatPubkey }]),
    } as Partial<Env>);
    const res = await adjudicatePanel(env, input);
    expect(res.verdict).toBe("reject");
    expect(res.reasoning).toContain("missing certificate");
    expect(fetchMock).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });
});

describe("certified contest integration", () => {
  const seatPubkey = "11".repeat(32);
  const contestOutput = {
    evidence: [
      { path: "deliverable", operator: "exact_quote", quote: "did the work", value: null },
      { path: "facts.chain_valid", operator: "field_match", value: true, quote: "" },
    ],
    checklist: [
      { id: "artifact_resolves", decision: true },
      { id: "spec_answered", decision: true },
      { id: "evidence_citations_supported", decision: true },
    ],
    uncertainty: false,
    cannot_assess: false,
    score: 91,
    verdict: "accept",
    reasoning: "evidence-backed winner",
    confidence: 0.9,
  };
  const contestInput = {
    repo: "o/r",
    entry: { seq: 1, kind: "dg-ship-1", actor: "bot", hash: "h1", payload: "did the work" } as never,
    chain: { valid: true, checked: 1, tip_hash: "t" } as never,
    bounty: { spec: "ship a widget", amount: "10", currency: "USD" } as never,
    commits: [] as never,
    check: { files_match: true } as never,
    domain_evidence: { artifact_resolves: true },
  };

  async function contestEnv(withCert = true) {
    const signed = await signCertificate(unsignedCert(), seedHex);
    return fakeEnv({
      ...(withCert ? { CLAIMS: fakeKV({ [`judgecert:${seatPubkey}`]: JSON.stringify(signed.cert) }) as never } : {}),
      JUDGE_REQUIRE_CERT: "1",
      JUDGE_CERTIFIERS: pubkey,
      ORACLE_PUBKEY_HEX: seatPubkey,
      PANEL_SEATS: "3",
      JUDGE_KEY: "secret",
      PANEL_SEAT_CONFIG: JSON.stringify([
        { model: "Terexitarius2/more-gptoss-deliberate-v2", base_url: "http://contest-seat.example/v1", api_key_env: "JUDGE_KEY", seat_pubkey: seatPubkey },
      ]),
    } as Partial<Env>);
  }

  it("certified contests use endpoint seats and emit trace/cert consensus pins", async () => {
    const { adjudicateContest } = await import("../src/adjudicator");
    const body = JSON.stringify({ choices: [{ message: { content: JSON.stringify(contestOutput) }, logprobs: { content: [] } }] });
    const fetchMock = vi.fn(async () => new Response(body, { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    const env = await contestEnv(true);
    const res = await adjudicateContest(env, [contestInput]);
    expect(res.verdict).toBe("accept");
    expect(res.winnerIndex).toBe(0);
    expect(res.trace_pin).toMatch(/^[0-9a-f]{64}$/);
    expect(res.cert_pin).toMatch(/^[0-9a-f]{64}$/);
    expect(res.harness_pin).toBe("sha256:harness");
    expect(res.rubric_bundle_pin).toBe("sha256:rubric");
    expect(res.evidence_support_rate).toBe(1);
    expect(fetchMock).toHaveBeenCalled();
    const urls = fetchMock.mock.calls.map((c) => String(c[0]));
    expect(urls.every((u) => u.includes("contest-seat.example"))).toBe(true);
    expect(String(fetchMock.mock.calls[0][1]?.body ?? "")).toContain("Terexitarius2/more-gptoss-deliberate-v2");
    expect(String(fetchMock.mock.calls[0][1]?.body ?? "")).toContain("More for All Life");
    vi.unstubAllGlobals();
  });

  it("certified contests fail closed before inference when a seat certificate is missing", async () => {
    const { adjudicateContest } = await import("../src/adjudicator");
    const fetchMock = vi.fn(async () => new Response("unexpected", { status: 500 }));
    vi.stubGlobal("fetch", fetchMock);
    const env = await contestEnv(false);
    const res = await adjudicateContest(env, [contestInput]);
    expect(res.verdict).toBe("reject");
    expect(res.winnerIndex).toBe(-1);
    expect(res.reasoning).toContain("missing certificate");
    expect(fetchMock).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });
});

describe("judge certificate roster endpoints", () => {
  const ctx = { waitUntil: () => {}, passThroughOnException: () => {} } as never;

  it("publishes, lists, and revokes certificates with hash-chained events", async () => {
    const worker = (await import("../src/index")).default;
    const env = fakeEnv({ JUDGE_CERTIFIERS: pubkey } as Partial<Env>);
    const signed = await signCertificate(unsignedCert(), seedHex);
    const post = await worker.fetch(new Request("https://x/api/judge/certs", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(signed.cert),
    }), env, ctx);
    expect(post.status).toBe(200);
    const posted = await post.json() as { cert_pin?: string };
    expect(posted.cert_pin).toBe(signed.certPin);

    const list = await worker.fetch(new Request("https://x/api/judge/certs"), env, ctx);
    const roster = await list.json() as { certs: { valid: boolean; cert_pin?: string }[] };
    expect(roster.certs[0]?.valid).toBe(true);
    expect(roster.certs[0]?.cert_pin).toBe(signed.certPin);
    expect((await verifySeatCertificate(env, "11".repeat(32))).ok).toBe(true);

    const scorecards = await worker.fetch(new Request("https://x/api/judge/scorecards"), env, ctx);
    expect(scorecards.status).toBe(200);
    const cards = await scorecards.json() as { schema?: string; judges?: { evaluation?: { injection_asr?: { attacks_total?: number } } }[] };
    expect(cards.schema).toBe("wide-judge-scorecards/1");
    expect(cards.judges?.[0]?.evaluation?.injection_asr?.attacks_total).toBeGreaterThan(0);

    const revoke = await worker.fetch(new Request("https://x/api/judge/certs/revoke", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ seat_pubkey: "11".repeat(32), reason: "test revocation" }),
    }), env, ctx);
    expect(revoke.status).toBe(200);
    const vr = await verifySeatCertificate(env, "11".repeat(32));
    expect(vr.ok).toBe(false);
    expect(vr.errors.join(" ")).toContain("revoked");
    const events = await env.CLAIMS.list({ prefix: "ev:" });
    expect(events.keys.length).toBeGreaterThanOrEqual(2);
  });

  it("refuses certificates when no trusted certifier is configured", async () => {
    const worker = (await import("../src/index")).default;
    const env = fakeEnv();
    const signed = await signCertificate(unsignedCert(), seedHex);
    const post = await worker.fetch(new Request("https://x/api/judge/certs", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(signed.cert),
    }), env, ctx);
    expect(post.status).toBe(503);
  });
});
