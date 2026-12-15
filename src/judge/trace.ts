// trace.ts — replayable verdict proof commitments.
import { canonicalJson } from "../artifacts";
import { sha256Hex } from "./certification";

export interface JudgeSeatTrace {
  seat: string;
  model: string;
  artifact_pin?: string;
  artifact_license?: string;
  cert_pin?: string;
  harness_pin?: string;
  rubric_bundle_pin?: string;
  prompt_template_pin?: string;
  input_commitment: string;
  request_commitment?: string;
  output_commitment: string;
  parse_valid: boolean;
  evidence_support_rate?: number;
  evidence_failures?: string[];
  tee_status: "none" | "provider-signature" | "verified-tee" | "failed";
}

export async function commitment(value: unknown): Promise<string> {
  return sha256Hex(canonicalJson(value));
}

export async function rawCommitment(raw: string): Promise<string> {
  return sha256Hex(raw);
}

export async function buildSeatTrace(input: {
  seat: string; model: string; judgeInput: unknown; rawOutput: string;
  rawRequest?: string;
  parse_valid: boolean; evidence_support_rate?: number; evidence_failures?: string[];
  artifact_pin?: string; artifact_license?: string; cert_pin?: string;
  harness_pin?: string; rubric_bundle_pin?: string; prompt_template_pin?: string;
  tee_status?: JudgeSeatTrace["tee_status"];
}): Promise<JudgeSeatTrace> {
  return {
    seat: input.seat,
    model: input.model,
    ...(input.artifact_pin ? { artifact_pin: input.artifact_pin } : {}),
    ...(input.artifact_license ? { artifact_license: input.artifact_license } : {}),
    ...(input.cert_pin ? { cert_pin: input.cert_pin } : {}),
    ...(input.harness_pin ? { harness_pin: input.harness_pin } : {}),
    ...(input.rubric_bundle_pin ? { rubric_bundle_pin: input.rubric_bundle_pin } : {}),
    ...(input.prompt_template_pin ? { prompt_template_pin: input.prompt_template_pin } : {}),
    input_commitment: await commitment(input.judgeInput),
    ...(input.rawRequest ? { request_commitment: await rawCommitment(input.rawRequest) } : {}),
    output_commitment: await rawCommitment(input.rawOutput),
    parse_valid: input.parse_valid,
    ...(input.evidence_support_rate != null ? { evidence_support_rate: input.evidence_support_rate } : {}),
    ...(input.evidence_failures?.length ? { evidence_failures: input.evidence_failures.slice(0, 20) } : {}),
    tee_status: input.tee_status ?? "none",
  };
}

export async function panelTracePin(traces: JudgeSeatTrace[]): Promise<string> {
  return commitment(traces);
}
