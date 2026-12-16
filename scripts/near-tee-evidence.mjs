#!/usr/bin/env node
import { mkdirSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { build } from "esbuild";

const outfile = "node_modules/.cache/near-tee-evidence.mjs";
mkdirSync("node_modules/.cache", { recursive: true });
await build({
  entryPoints: ["scripts/near-tee-evidence.ts"],
  bundle: true,
  platform: "node",
  format: "esm",
  outfile,
  external: ["@nearai/inference-sdk"],
  logLevel: "silent",
});
await import(`${pathToFileURL(outfile).href}?v=${Date.now()}`);
