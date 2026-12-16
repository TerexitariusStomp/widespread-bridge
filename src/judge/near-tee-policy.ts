import { verifyComposeManagerDeploymentImageProvenance } from "@nearai/inference-sdk";
import type { Env } from "../types";
import type { JudgeCertificate } from "./certification";

export type ComposeManagerAction = {
  action?: string;
  commit?: string;
  file?: string;
  file_sha256?: string;
};
export type AttestedDeploymentShape = {
  composeManager?: { actions?: readonly ComposeManagerAction[] };
};

function certifiedHfArtifact(cert: JudgeCertificate): { repo: string; pin: string } {
  const repo = cert.model.artifact_uri.replace(/^hf:\/\//, "").split("@")[0];
  const pin = cert.model.artifact_pin;
  if (!cert.model.artifact_uri.startsWith("hf://") || !/^[A-Za-z0-9][A-Za-z0-9._-]*\/[A-Za-z0-9][A-Za-z0-9._-]*$/.test(repo)) {
    throw new Error("certified artifact is not a Hugging Face repository");
  }
  if (!/^[0-9a-f]{40}$/.test(pin)) throw new Error("certified artifact pin is not a Hugging Face commit revision");
  return { repo, pin };
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function composeHasArtifactBinding(compose: string, repo: string, pin: string, servedModel: string): boolean {
  const lines = compose.split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"));
  const cacheRepo = repo.replaceAll("/", "--");
  const repoRe = escapeRegExp(repo);
  const pinRe = escapeRegExp(pin);
  const servedRe = escapeRegExp(servedModel);
  const downloaded = lines.some((line) =>
    new RegExp(`(?:^|\\s)${repoRe}(?:\\s|$)`).test(line) &&
    new RegExp(`--revision(?:=|\\s+)["']?${pinRe}["']?(?:\\s|$)`).test(line));
  const servedLine = (line: string) =>
    new RegExp(`--served-model-name(?:=|\\s+)["']?${servedRe}["']?(?:\\s|$)`).test(line);
  const snapshotServed = lines.some((line, index) =>
    line.includes(`models--${cacheRepo}`) &&
    new RegExp(`/snapshots/${pinRe}(?:[\\s/"']|$)`).test(line) &&
    lines.slice(index + 1, index + 4).some(servedLine));
  return downloaded && snapshotServed;
}

export function composeImagesDigestPinned(compose: string): boolean {
  const images = compose.split("\n")
    .map((line) => line.trim())
    .filter((line) => line.startsWith("image:") && !line.startsWith("#"))
    .map((line) => line.slice("image:".length).trim().replace(/^["']|["']$/g, ""));
  return images.length > 0 && images.every((image) => /@sha256:[0-9a-f]{64}(?:\s|$)/i.test(image));
}

const composeCache = new Map<string, string>();

async function fetchAttestedCompose(env: Env, action: ComposeManagerAction): Promise<string> {
  const { commit, file, file_sha256: expected } = action;
  if (!/^[0-9a-f]{40}$/i.test(commit ?? "") || !/^[0-9a-f]{64}$/i.test(expected ?? "") ||
      !file || !/^[A-Za-z0-9._/-]+$/.test(file) || file.split("/").some((part) => !part || part === "." || part === "..")) {
    throw new Error("attested compose reference is malformed");
  }
  const cacheKey = `${commit!.toLowerCase()}|${file}|${expected!.toLowerCase()}`;
  const cached = composeCache.get(cacheKey);
  if (cached !== undefined) return cached;
  const base = ((env as { NEAR_AI_COMPOSE_RAW_BASE?: string }).NEAR_AI_COMPOSE_RAW_BASE ??
    "https://raw.githubusercontent.com/nearai/cvm-compose-files").replace(/\/$/, "");
  const res = await fetch(`${base}/${commit}/${file}`, {
    headers: { accept: "text/plain" },
    signal: AbortSignal.timeout(10000),
  });
  if (!res.ok) throw new Error(`compose fetch HTTP ${res.status}`);
  const bytes = await res.arrayBuffer();
  if (bytes.byteLength > 512 * 1024) throw new Error("attested compose file too large");
  const digestBytes = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  const digest = [...digestBytes].map((x) => x.toString(16).padStart(2, "0")).join("");
  if (digest !== expected!.toLowerCase()) throw new Error("attested compose hash mismatch");
  const text = new TextDecoder().decode(bytes);
  if (composeCache.size >= 64) composeCache.delete(composeCache.keys().next().value!);
  composeCache.set(cacheKey, text);
  return text;
}

export async function verifyAttestedArtifactDeployment(env: Env, cert: JudgeCertificate, model: string, deployment: AttestedDeploymentShape): Promise<ComposeManagerAction> {
  const { repo, pin } = certifiedHfArtifact(cert);
  const actions = deployment.composeManager?.actions ?? [];
  const seenFiles = new Set<string>();
  const candidates = actions
    .map((action, index) => ({ action, index }))
    .filter(({ action }) => action.action === "compose_up" && action.commit && action.file && action.file_sha256)
    .sort((a, b) => b.index - a.index)
    .filter(({ action }) => {
      const file = action.file!;
      if (seenFiles.has(file)) return false;
      seenFiles.add(file);
      return true;
    })
    .slice(0, 8);
  if (!candidates.length) throw new Error("attested deployment has no pinned compose_up evidence");
  const errors: string[] = [];
  const inactiveErrors: string[] = [];
  const bound: ComposeManagerAction[] = [];
  const servedRe = new RegExp(`--served-model-name(?:=|\\s+)["']?${escapeRegExp(model)}["']?(?:\\s|$)`);
  for (const { action, index } of candidates) {
    const superseded = actions.slice(index + 1).some((later) =>
      later.action === "compose_down" && (!later.file || later.file === action.file));
    if (superseded) {
      inactiveErrors.push(`${action.file}: superseded by a later compose_down`);
      continue;
    }
    try {
      const compose = await fetchAttestedCompose(env, action);
      const servesModel = compose.split("\n").some((line) => {
        const trimmed = line.trim();
        return trimmed && !trimmed.startsWith("#") && servedRe.test(trimmed);
      });
      if (!servesModel) continue;
      if (!composeImagesDigestPinned(compose)) {
        errors.push(`${action.file}: one or more container images are not digest-pinned`);
        continue;
      }
      if (!composeHasArtifactBinding(compose, repo, pin, model)) {
        errors.push(`${action.file}: certified artifact/serving pin absent`);
        continue;
      }
      await verifyComposeManagerDeploymentImageProvenance({
        deployment: deployment as never,
        composeFile: action.file,
        imagePolicies: {
          "nearaidev/vllm-proxy-rs": {
            repository: "nearai/inference-proxy",
            workflow: ".github/workflows/build.yml",
          },
        },
        composeManagerImagePolicy: {
          imageRepository: "nearaidev/compose-manager",
          repository: "nearai/compose-manager",
          workflow: ".github/workflows/build.yml",
        },
        ...(env.GITHUB_TOKEN ? { githubToken: env.GITHUB_TOKEN } : {}),
      });
      bound.push(action);
    } catch (e) {
      errors.push(`${action.file}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  const problems = [...errors, ...(bound.length ? [] : inactiveErrors)];
  if (problems.length || !bound.length) {
    throw new Error(`certified artifact is not bound to the attested deployment (${problems.slice(0, 3).join("; ") || "no active compose file serves the certified model"})`);
  }
  return bound[0];
}
