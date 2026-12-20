import { afterEach, describe, expect, it, vi } from "vitest";
import { newTid } from "./tid";

/** The atproto TID syntax: 13 base32-sortable characters, high bit clear. */
const TID = /^[234567abcdefghij][234567abcdefghijklmnopqrstuvwxyz]{12}$/;
const S32 = "234567abcdefghijklmnopqrstuvwxyz";

/** The microseconds since the epoch a TID encodes. */
const timestampOf = (tid: string) =>
  Number([...tid].reduce((n, c) => (n << 5n) | BigInt(S32.indexOf(c)), 0n) >> 10n);

describe("newTid", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("makes a valid TID", () => {
    expect(newTid()).toMatch(TID);
  });

  // Later than any earlier call, which a TID never goes back before.
  it("encodes the current time in microseconds", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2099-01-01T00:00:00Z"));
    expect(timestampOf(newTid())).toBe(Date.parse("2099-01-01T00:00:00Z") * 1000);
  });

  it("never repeats, even within one millisecond", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2099-01-01T00:00:01Z"));
    const tids = Array.from({ length: 5 }, newTid);
    expect(new Set(tids).size).toBe(5);
    expect([...tids].sort()).toEqual(tids);
  });
});
