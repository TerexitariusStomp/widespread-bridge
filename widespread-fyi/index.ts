// widespread-fyi — the open edge recipe. A byte-forwarding proxy:
// method, headers, and body pass through untouched; response headers —
// including `ic-certificate` / `ic-certificateexpression` — pass back
// untouched. The edge can delay or omit, never forge: clients verify
// the certificate against the response bytes themselves.
//
// UPSTREAM is the origin of record:
//   - canister origin (Phase 4 end-state):
//       https://<canister-id>.raw.icp0.io     — raw domain, all routes
//       https://<canister-id>.icp0.io         — canonical, certified only
//   - worker origin (transition): https://widespread.fyi
//
// Anyone can deploy this recipe — the custom-domain zone just needs to
// live on the deploying Cloudflare account (see wrangler.jsonc).

const DEFAULT_UPSTREAM = "https://widespread.fyi";

export default {
  async fetch(req: Request, env: { UPSTREAM?: string }): Promise<Response> {
    const url = new URL(req.url);
    const upstream = (env.UPSTREAM ?? DEFAULT_UPSTREAM).replace(/\/+$/, "");
    return fetch(new Request(upstream + url.pathname + url.search, req));
  },
} satisfies ExportedHandler<{ UPSTREAM?: string }>;
