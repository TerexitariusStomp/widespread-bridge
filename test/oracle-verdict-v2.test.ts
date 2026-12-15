import { describe, expect, it } from "vitest";
import { ed25519 } from "@noble/curves/ed25519.js";
import { signVerdictV2, verdictV2Message } from "../src/oracle";

const hex = (b: Uint8Array) => [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
const bytes = (h: string) => Uint8Array.from(h.match(/.{2}/g)!.map((x) => parseInt(x, 16)));

describe("wide-verdict-v2", () => {
  it("binds market, verdict, deadline, model/cert/harness/rubric/trace pins", async () => {
    const seed = ed25519.utils.randomSecretKey();
    const cfg = {
      contract: "m.testnet", rpc: "http://x", accountId: "", secretKey: "",
      oracleKeyHex: hex(seed), oraclePubkeyHex: hex(ed25519.getPublicKey(seed)),
    };
    const pins = { modelPin: "m", certPin: "c", harnessPin: "h", rubricPin: "r", tracePin: "t" };
    const msg = verdictV2Message("1", "claim", "accept", "123", pins);
    expect(msg).toBe("wide-verdict-v2|1|claim|accept|123|m|c|h|r|t");
    const signed = await signVerdictV2(cfg, "1", "claim", "accept", "123", pins);
    expect(signed.message).toBe(msg);
    expect(ed25519.verify(bytes(signed.sig), new TextEncoder().encode(msg), bytes(cfg.oraclePubkeyHex))).toBe(true);
  });
});
