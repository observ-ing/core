// Timestamp identifiers (TIDs), the record keys atproto records use: the
// microseconds since the epoch, then a random clock id, in 13 base32-sortable
// characters. The client chooses one for a new observation so that retrying
// its upload can't create it twice.
//
// exact/sync.ts copies this file into the Exact app, whose JavaScript engine
// may lack BigInt, so it sticks to safe-integer arithmetic.

const S32 = "234567abcdefghijklmnopqrstuvwxyz";

/** Chosen once per page load, so two tabs are unlikely to collide. */
const clockId = Math.floor(Math.random() * 1024);
let lastMicros = 0;

/** `value` in `length` base32-sortable characters. */
function s32(value: number, length: number): string {
  let out = "";
  for (let i = 0; i < length; i++) {
    out = S32.charAt(value % 32) + out;
    value = Math.floor(value / 32);
  }
  return out;
}

/** A new TID, later than any this page made before. */
export function newTid(): string {
  lastMicros = Math.max(Date.now() * 1000, lastMicros + 1);
  // 53 bits of microseconds in 11 characters (55 bits, so the top bit stays
  // clear), then the 10-bit clock id in 2.
  return s32(lastMicros, 11) + s32(clockId, 2);
}
