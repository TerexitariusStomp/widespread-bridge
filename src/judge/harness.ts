// harness.ts — OpenAI-compatible judge endpoint adapter with raw-byte capture.
// A thin adapter is deliberate: trace commitments need the exact response
// body bytes and heterogeneous OpenAI-compatible providers expose logprobs
// differently, so a high-level SDK would hide the evidence this layer exists
// to preserve.
import type { Env } from "../types";
import { judgeResponseSchemaForPaths } from "./evidence";

type LogprobToken = { token: string; logprob: number; top_logprobs?: { token: string; logprob: number }[] };

export interface JudgeSeatConfig {
  model: string;
  /** ed25519 pubkey of the certified seat operator; required only when
   * JUDGE_REQUIRE_CERT is active. Falls back to ORACLE_PUBKEY_HEX. */
  seat_pubkey?: string;
  base_url?: string; api_key_env?: string; headers_json_env?: string;
  provider?: "workers-ai" | "near-ai" | "openai-compatible";
  /** Trusted operator-controlled OpenAI-compatible request fields, for
   * example reasoning_effort or response_format. Secrets do not belong here.
   * The sentinel structured_outputs:"valid-evidence-paths" derives a pinned
   * wide-judge schema from the input's valid_evidence_paths array. */
  generation?: Record<string, unknown>;
}

export interface OpenAiSeatResult {
  raw: string; rawResponseBody: string; requestBody: string; model: string;
  logprobs?: LogprobToken[];
}

export function parsePanelSeats(env: Env): JudgeSeatConfig[] {
  const cfg = (env as { PANEL_SEAT_CONFIG?: string }).PANEL_SEAT_CONFIG;
  if (cfg) {
    const certified = env.JUDGE_REQUIRE_CERT === "1" || env.JUDGE_REQUIRE_CERT === "true";
    try {
      const parsed = JSON.parse(cfg) as unknown;
      if (Array.isArray(parsed)) {
        const seats = parsed
          .filter((s): s is JudgeSeatConfig => !!s && typeof s === "object" && typeof (s as JudgeSeatConfig).model === "string")
          .map((s) => ({ ...s, model: s.model.trim() })).filter((s) => s.model);
        if (seats.length === parsed.length && seats.length) return seats;
      }
    } catch {}
    // A malformed structured roster is a configuration error. In certified
    // mode falling back to legacy model names could silently select an
    // uncertified endpoint/model, so fail closed instead.
    if (certified) throw new Error("malformed PANEL_SEAT_CONFIG in certified-judge mode");
  }
  return (env.PANEL_MODELS ?? "").split(",").map((m) => m.trim()).filter(Boolean)
    .map((model) => ({ model, ...(model.startsWith("@cf/") ? { provider: "workers-ai" as const } : {}) }));
}

function envString(env: Env, key: string | undefined): string | undefined {
  const v = key ? (env as unknown as Record<string, unknown>)[key] : undefined;
  return typeof v === "string" && v ? v : undefined;
}

function extraHeaders(env: Env, seat: JudgeSeatConfig): Record<string, string> {
  const out: Record<string, string> = {};
  for (const key of ["JUDGE_HEADERS_JSON", seat.headers_json_env]) {
    const raw = envString(env, key);
    if (!raw) continue;
    try {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      for (const [k, v] of Object.entries(parsed)) if (typeof v === "string") out[k] = v;
    } catch { /* invalid secret config is handled by fetch failing closed */ }
  }
  return out;
}

export async function callOpenAiSeat(
  env: Env, seat: JudgeSeatConfig, system: string, prompt: string, maxTokens = 4096,
): Promise<OpenAiSeatResult> {
  if (!seat.base_url) throw new Error(`seat ${seat.model} has no base_url`);
  const apiKey = envString(env, seat.api_key_env);
  const headers: Record<string, string> = { "content-type": "application/json", ...extraHeaders(env, seat) };
  if (apiKey && !Object.keys(headers).some((h) => h.toLowerCase() === "authorization")) {
    headers.authorization = `Bearer ${apiKey}`;
  }
  const generation = { ...(seat.generation ?? {}) };
  if (generation.structured_outputs === "valid-evidence-paths") {
    try {
      const payload = JSON.parse(prompt) as { valid_evidence_paths?: unknown };
      const paths = Array.isArray(payload.valid_evidence_paths)
        ? payload.valid_evidence_paths.filter((x): x is string => typeof x === "string") : [];
      if (!paths.length) throw new Error("missing valid_evidence_paths");
      generation.structured_outputs = { json: judgeResponseSchemaForPaths(paths), disable_additional_properties: true };
    } catch (e) {
      throw new Error(`cannot derive structured judge schema: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  const requestBody = JSON.stringify({
    model: seat.model,
    messages: [{ role: "system", content: system }, { role: "user", content: prompt }],
    max_tokens: maxTokens, temperature: 0, logprobs: true, top_logprobs: 8, ...generation,
  });
  const base = seat.base_url.replace(/\/$/, "");
  const timeoutMs = Math.max(1000, Number((env as { JUDGE_TIMEOUT_MS?: string }).JUDGE_TIMEOUT_MS ?? 30000) || 30000);
  const res = await fetch(`${base}/chat/completions`, {
    method: "POST", headers, body: requestBody, signal: AbortSignal.timeout(timeoutMs),
  });
  const rawResponseBody = await res.text();
  if (!res.ok) throw new Error(`openai-compatible ${res.status}: ${rawResponseBody.slice(0, 200)}`);
  const out = JSON.parse(rawResponseBody) as {
    choices?: { message?: { content?: string }; logprobs?: { content?: LogprobToken[] } }[];
  };
  return {
    raw: out?.choices?.[0]?.message?.content ?? rawResponseBody,
    rawResponseBody, requestBody, model: seat.model,
    logprobs: out?.choices?.[0]?.logprobs?.content,
  };
}
