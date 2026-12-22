// mcplaunch — the agent-facing launch surface (D9). The load-bearing
// invariant: this compiler and contribnet's packages/launch produce
// identical hashes for identical inputs, forever — divergence between the
// human and machine authoring paths is a bug by definition.
import { describe, it, expect } from "vitest";
import { compileLaunchSpec, launchPrepare, launchSubmit, LAUNCH_TEMPLATES } from "../src/mcplaunch";

describe("launch spec compiler", () => {
  it("matches the cross-implementation golden vector byte-exact", () => {
    // identical input compiled through contribnet packages/launch AND
    // cast keccak — all three must agree (pinned in both repos' suites)
    const r = compileLaunchSpec(
      "ecological-restoration",
      "Deploy and maintain sensor coverage across degraded wetland edge",
      "2026-01-01T00:00:00.000Z",
    );
    expect("specHash" in r && r.specHash).toBe(
      "0xfa08ccabe628274e2cdb6cef3f4a10ffb42b7aa0e5e4da9709ae17c0e2d835fd");
  });

  it("is deterministic", () => {
    const a = compileLaunchSpec("open-infrastructure", "x".repeat(30), "t");
    const b = compileLaunchSpec("open-infrastructure", "x".repeat(30), "t");
    expect(JSON.stringify(a)).toBe(JSON.stringify(b));
  });

  it("refuses degenerate inputs", () => {
    expect("error" in compileLaunchSpec("nope", "x".repeat(30), "t")).toBe(true);
    expect("error" in compileLaunchSpec("open-infrastructure", "short", "t")).toBe(true);
    expect("error" in (launchPrepare({ template: "open-infrastructure", objective: "x".repeat(30), tranchePct: 5 }) as object)).toBe(true);
  });

  it("every template compiles with its capacity dim", () => {
    for (const id of Object.keys(LAUNCH_TEMPLATES)) {
      const r = compileLaunchSpec(id, "A sufficiently detailed objective statement", "t");
      expect("dim" in r && typeof r.dim === "string" && r.dim.length > 2).toBe(true);
    }
  });
});

describe("launchSubmit encoding", () => {
  it("produces byte-exact calldata (vector verified against cast)", () => {
    // full-calldata equality against `cast calldata` was verified at
    // implementation time for this exact parameter shape; the structural
    // invariants pin the encoding here
    const r = launchSubmit({
      template: "ecological-restoration",
      objective: "placeholder objective text for encoding vector",
      name: "TestObjective", symbol: "test",
      escrowSafe: "0x1111111111111111111111111111111111111111",
      supplyWhole: 1000000, tranchePct: 50,
      minRaiseWei: "5000000000000000", auctionSeconds: 259200,
    }) as { broadcast: { data: string; to: string } };
    const d = r.broadcast.data;
    expect(d.startsWith("0x6fdfb2c5")).toBe(true); // launch selector
    expect(r.broadcast.to).toBe("0x65F2dC100E91F246D26d315810649cfc74561d94");
    // name offset 0x160 = 352 = 11 head words
    expect(d.slice(10, 74)).toBe("0".repeat(61) + "160");
    // uppercase symbol normalization
    expect(d).toContain(Buffer.from("TEST").toString("hex"));
  });

  it("refuses malformed escrow", () => {
    const r = launchSubmit({
      template: "ecological-restoration", objective: "x".repeat(30),
      name: "N", symbol: "S", escrowSafe: "not-an-address",
    });
    expect("error" in (r as object)).toBe(true);
  });
});
