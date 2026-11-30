import { describe, it, expect } from "vitest";
import { checkPublicUrl, guardedFetch } from "../src/ssrf";

describe("checkPublicUrl", () => {
  const bad = [
    "http://127.0.0.1/admin",
    "http://localhost:8080",
    "http://169.254.169.254/latest/meta-data", // cloud metadata
    "http://10.0.0.1",
    "http://172.16.5.4",
    "http://192.168.1.1",
    "http://100.64.0.1",                       // CGNAT
    "http://[::1]/",
    "http://[fe80::1]/",
    "http://[fd00::1]/",                       // ULA
    "http://0.0.0.0",
    "http://metadata.google.internal/",
    "http://redis.svc.internal",
    "file:///etc/passwd",
    "gopher://example.com",
    "ftp://example.com/x",
    "http://example.com:6379",                 // odd port
    "http://user:pw@example.com",              // creds in URL
    "http://2130706433",                       // decimal 127.0.0.1
    "http://0x7f000001",                       // hex 127.0.0.1
  ];
  for (const u of bad) {
    it(`blocks ${u}`, () => expect(checkPublicUrl(u).ok).toBe(false));
  }
  it("allows public https", () => {
    expect(checkPublicUrl("https://api.github.com/repos/x/y").ok).toBe(true);
    expect(checkPublicUrl("https://example.com:443/a?b=c").ok).toBe(true);
    expect(checkPublicUrl("http://example.com/").ok).toBe(true);
  });
});

describe("guardedFetch", () => {
  const base = async () => new Response("ok", { status: 200 });
  it("refuses private targets without calling fetch", async () => {
    let called = 0;
    const spy: typeof fetch = async () => { called++; return new Response("x"); };
    const res = await guardedFetch("http://169.254.169.254/latest", {}, {}, spy);
    expect(res.status).toBe(403);
    expect(called).toBe(0);
  });
  it("follows a redirect to a public host", async () => {
    const spy: typeof fetch = async (u) =>
      String(u).includes("a.example")
        ? new Response(null, { status: 302, headers: { location: "https://b.example/final" } })
        : new Response("done", { status: 200 });
    const res = await guardedFetch("https://a.example/start", {}, {}, spy);
    expect(await res.text()).toBe("done");
  });
  it("blocks redirect chains that land on internal hosts", async () => {
    const spy: typeof fetch = async (u) =>
      String(u).includes("public.example")
        ? new Response(null, { status: 302, headers: { location: "http://169.254.169.254/meta" } })
        : new Response("reached internal", { status: 200 });
    const res = await guardedFetch("https://public.example/go", {}, {}, spy);
    expect(res.status).toBe(403);
  });
  it("caps redirect depth", async () => {
    const spy: typeof fetch = async () =>
      new Response(null, { status: 302, headers: { location: "https://loop.example/x" } });
    const res = await guardedFetch("https://loop.example/", {}, { maxRedirects: 2 }, spy);
    expect(res.status).toBe(403);
  });
  it("respects policy.blockedHosts", async () => {
    const spy: typeof fetch = async () => new Response("x");
    const res = await guardedFetch("https://ops.dev.internal.corp", {}, { blockedHosts: ["dev.internal.corp"] }, spy);
    expect(res.status).toBe(403);
  });
});
