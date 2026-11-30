// Money-minting surfaces fail CLOSED — an unset ADMIN_TOKEN no longer
// opens every admin endpoint; bot-verdict + mirror verdicts gate.
import { describe, expect, it } from "vitest";
import { isAuthorized, botVerdictAuthorized } from "../src/auth";
import { fakeEnv } from "./mock";

const req = (auth?: string) => new Request("https://x", {
  method: "POST", headers: auth ? { authorization: auth } : {},
});

describe("isAuthorized — fail-closed", () => {
  it("no ADMIN_TOKEN and no DEV_OPEN → denied", () => {
    const env = fakeEnv({ DEV_OPEN: undefined });
    expect(isAuthorized(req(), env)).toBe(false);
    expect(isAuthorized(req("Bearer anything"), env)).toBe(false);
  });
  it("ADMIN_TOKEN set → bearer must match", () => {
    const env = fakeEnv({ ADMIN_TOKEN: "adm", DEV_OPEN: undefined });
    expect(isAuthorized(req(), env)).toBe(false);
    expect(isAuthorized(req("Bearer wrong"), env)).toBe(false);
    expect(isAuthorized(req("Bearer adm"), env)).toBe(true);
  });
  it("DEV_OPEN=1 is the explicit escape", () => {
    const env = fakeEnv({ ADMIN_TOKEN: undefined, DEV_OPEN: "1" });
    expect(isAuthorized(req(), env)).toBe(true);
  });
  it("DEV_OPEN does not bypass a set ADMIN_TOKEN", () => {
    const env = fakeEnv({ ADMIN_TOKEN: "adm", DEV_OPEN: "1" });
    expect(isAuthorized(req(), env)).toBe(false);
    expect(isAuthorized(req("Bearer adm"), env)).toBe(true);
  });
});

describe("botVerdictAuthorized — oracle-sig minting gated", () => {
  it("closed with no secrets at all", () => {
    const env = fakeEnv({ ATTEST_SECRET: undefined, ADMIN_TOKEN: undefined,
      BOT_VERDICT_TOKEN: undefined, DEV_OPEN: undefined });
    expect(botVerdictAuthorized(req(), env)).toBe(false);
  });
  it("BOT_VERDICT_TOKEN wins as the bot credential", () => {
    const env = fakeEnv({ BOT_VERDICT_TOKEN: "bvt", DEV_OPEN: undefined });
    expect(botVerdictAuthorized(req("Bearer bvt"), env)).toBe(true);
    expect(botVerdictAuthorized(req(), env)).toBe(false);
    expect(botVerdictAuthorized(req("Bearer test-attest-secret"), env)).toBe(false);
  });
  it("falls back ATTEST_SECRET → ADMIN_TOKEN", () => {
    const env = fakeEnv({ BOT_VERDICT_TOKEN: undefined,
      ATTEST_SECRET: "test-attest-secret", DEV_OPEN: undefined });
    expect(botVerdictAuthorized(req("Bearer test-attest-secret"), env)).toBe(true);
  });
});
