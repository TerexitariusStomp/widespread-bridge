import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { InferenceClient } from "@nearai/inference-sdk";
import { canonicalJson } from "../src/artifacts";
import { verifyAttestedArtifactDeployment, type AttestedDeploymentShape, type ComposeManagerAction } from "../src/judge/near-tee-policy";
import type { JudgeCertificate } from "../src/judge/certification";
import type { Env } from "../src/types";

const args: Record<string, string | boolean> = {};
for (let i = 2; i < process.argv.length; i++) {
  const arg = process.argv[i];
  if (!arg.startsWith("--")) throw new Error(`unexpected argument ${arg}`);
  const key = arg.slice(2);
  if (key === "help") args.help = true;
  else {
    const value = process.argv[++i];
    if (!value || value.startsWith("--")) throw new Error(`--${key} requires a value`);
    args[key] = value;
  }
}
const usage = `usage: node scripts/near-tee-evidence.mjs --model <id> --artifact-pin <hf-commit> [options]
options: --artifact-uri <uri> (default hf://<model>) --base <url> --out <path> --compose-raw-base <url>`;
if (args.help) {
  console.error(usage);
  process.exit(2);
}
const model = String(args.model ?? "");
const artifactPin = String(args["artifact-pin"] ?? "").toLowerCase();
if (!model || !/^[0-9a-f]{40}$/.test(artifactPin)) {
  console.error(usage);
  process.exit(2);
}
const artifactUri = String(args["artifact-uri"] ?? `hf://${model}`);
const base = String(args.base ?? "https://cloud-api.near.ai/v1");
const cert = {
  model: { model_id: model, artifact_uri: artifactUri, artifact_pin: artifactPin },
  inference_evidence: { request_response_binding: "verified-tee" },
} as JudgeCertificate;
const env = {
  ...(args["compose-raw-base"] ? { NEAR_AI_COMPOSE_RAW_BASE: String(args["compose-raw-base"]) } : {}),
  ...(process.env.GITHUB_TOKEN ? { GITHUB_TOKEN: process.env.GITHUB_TOKEN } : {}),
} as Env;
const client = new InferenceClient({
  baseUrl: base,
  e2ee: false,
  deploymentPolicy: async ({ model: servedModel, deployment }: { model: string; deployment: AttestedDeploymentShape }) => {
    await verifyAttestedArtifactDeployment(env, cert, servedModel, deployment);
  },
});

function latestComposeUps(actions: readonly ComposeManagerAction[] | undefined): ComposeManagerAction[] {
  const seen = new Set<string>();
  return [...(actions ?? [])].reverse().filter((action) => {
    if (action.action !== "compose_up" || !action.file || seen.has(action.file)) return false;
    seen.add(action.file);
    return true;
  }).slice(0, 4).map(({ action, commit, file, file_sha256 }) => ({ action, commit, file, file_sha256 }));
}

const attestation = await client.verify(model);
const models = attestation.models ?? [];
if (!models.length) throw new Error("verified attestation contained no model instances");
const instances = models.map((entry) => ({
  signing_address: entry.signer?.signingAddress,
  signing_algo: entry.signer?.signingAlgo,
  tcb_status: entry.tcbStatus,
  advisory_ids: entry.advisoryIds ?? [],
  deployment_provenance: entry.deploymentProvenance,
  gpu_evidence_count: Object.keys(entry.gpuEvidence ?? {}).length,
  compose_refs: latestComposeUps(entry.deployment?.composeManager?.actions),
}));
if (instances.some((entry) => entry.deployment_provenance !== "verified")) {
  throw new Error("one or more model instances did not pass deployment provenance verification");
}
const { verifiedAt, ...verificationTranscript } = attestation;
let sdkVersion = "unknown";
try {
  sdkVersion = JSON.parse(readFileSync("node_modules/@nearai/inference-sdk/package.json", "utf8")).version;
} catch {}
const evidence = {
  schema: "wide-near-tee-evidence/1",
  generated_at: new Date().toISOString(),
  model,
  artifact_uri: artifactUri,
  artifact_pin: artifactPin,
  base_url: base,
  verifier: {
    sdk: "@nearai/inference-sdk",
    sdk_version: sdkVersion,
    artifact_binding: "near-compose-manager-hf-revision",
    image_provenance: "nearai-compose-manager-and-inference-proxy-slsa",
    compose_repository: "nearai/cvm-compose-files",
  },
  attestation: {
    verified_at: verifiedAt,
    model_instances: instances.length,
    instances,
    verification_transcript_sha256: createHash("sha256").update(canonicalJson(verificationTranscript), "utf8").digest("hex"),
  }
};
const text = `${JSON.stringify(evidence, null, 2)}\n`;
if (args.out) {
  const out = String(args.out);
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, text);
  console.log(out);
} else {
  process.stdout.write(text);
}
