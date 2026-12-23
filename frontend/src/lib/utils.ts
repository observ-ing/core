/**
 * Shared utility functions for the Observ.ing frontend
 */

/** Maximum number of results shown in autocomplete dropdowns. */
export const MAX_AUTOCOMPLETE_RESULTS = 5;

/** Decimal places used when formatting latitude/longitude for display and inputs. */
export const COORDINATE_PRECISION = 6;

/** Format a latitude or longitude to the standard coordinate precision. */
export function formatCoordinate(value: number): string {
  return value.toFixed(COORDINATE_PRECISION);
}

/** A count with its noun, which takes a plain "s" in the plural: "1 photo", "3 photos". */
export function plural(count: number, word: string): string {
  return `${count} ${word}${count === 1 ? "" : "s"}`;
}

/**
 * Format a Date as a compact relative time string (e.g., "now", "5m", "2h", "3d")
 * For dates older than a week, returns a formatted date string.
 */
export function formatTimeAgo(date: Date): string {
  const seconds = Math.floor((Date.now() - date.getTime()) / 1000);

  if (seconds < 60) return "now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`;
  if (seconds < 604800) return `${Math.floor(seconds / 86400)}d`;

  return date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/**
 * Format a date string as a relative time with "ago" suffix (e.g., "5m ago", "2h ago")
 * For dates older than a week, returns a formatted date string without "ago".
 */
export function formatRelativeTime(dateString: string): string {
  const date = new Date(dateString);
  const now = new Date();
  const diffMs = now.getTime() - date.getTime();
  const diffMins = Math.floor(diffMs / 60000);
  const diffHours = Math.floor(diffMs / 3600000);
  const diffDays = Math.floor(diffMs / 86400000);

  if (diffMins < 1) return "just now";
  if (diffMins < 60) return `${diffMins}m ago`;
  if (diffHours < 24) return `${diffHours}h ago`;
  if (diffDays < 7) return `${diffDays}d ago`;
  return date.toLocaleDateString();
}

/**
 * Format a date string as a long-form date (e.g., "January 15, 2024")
 */
export function formatDate(dateString: string): string {
  const date = new Date(dateString);
  return date.toLocaleDateString(undefined, {
    year: "numeric",
    month: "long",
    day: "numeric",
  });
}

const YEAR_RE = /^\d{4}$/;
const YEAR_MONTH_RE = /^\d{4}-\d{2}$/;
const DATE_ONLY_RE = /^\d{4}-\d{2}-\d{2}$/;

/**
 * Format one endpoint of a Darwin Core eventDate at its own precision. Reduced
 * precision is shown as-is ("1971", "June 1906"); date-only values are
 * formatted in UTC so they don't shift a day across timezones. Unparseable
 * input is returned verbatim.
 */
function formatEventDatePart(part: string): string {
  const p = part.trim();
  if (YEAR_RE.test(p)) return p;
  if (YEAR_MONTH_RE.test(p)) {
    const [y = "", m = ""] = p.split("-");
    return new Date(Date.UTC(Number(y), Number(m) - 1, 1)).toLocaleDateString(undefined, {
      year: "numeric",
      month: "long",
      timeZone: "UTC",
    });
  }
  if (DATE_ONLY_RE.test(p)) {
    const [y = "", m = "", d = ""] = p.split("-");
    return new Date(Date.UTC(Number(y), Number(m) - 1, Number(d))).toLocaleDateString(undefined, {
      year: "numeric",
      month: "long",
      day: "numeric",
      timeZone: "UTC",
    });
  }
  const date = new Date(p);
  if (Number.isNaN(date.getTime())) return p;
  return date.toLocaleDateString(undefined, {
    year: "numeric",
    month: "long",
    day: "numeric",
  });
}

/**
 * Format a Darwin Core eventDate, which may be a single date, a date-time, a
 * reduced-precision value ("1971", "1906-06"), or an interval whose endpoints
 * are separated by a solidus ("1995-05-21/1995-05-23"). Intervals render as
 * "<start> – <end>".
 */
export function formatEventDate(value: string): string {
  const slash = value.indexOf("/");
  if (slash === -1) return formatEventDatePart(value);
  return `${formatEventDatePart(value.slice(0, slash))} – ${formatEventDatePart(
    value.slice(slash + 1),
  )}`;
}

/**
 * Generate a PDSLS URL for viewing an AT Protocol record
 */
export function getPdslsUrl(atUri: string): string {
  return `https://pdsls.dev/${atUri}`;
}

/**
 * Parse an AT URI into its components
 * Format: at://did:plc:xxx/collection/rkey
 */
export function parseAtUri(
  atUri: string,
): { did: string; collection: string; rkey: string } | null {
  const match = atUri.match(/^at:\/\/([^/]+)\/([^/]+)\/([^/]+)$/);
  if (!match) return null;
  const [, did, collection, rkey] = match;
  if (!did || !collection || !rkey) return null;
  return { did, collection, rkey };
}

/**
 * Build an observation URL from an AT URI
 * Converts: at://did:plc:xxx/bio.lexicons.temp.v0-1.occurrence/rkey
 * To: /observation/did:plc:xxx/rkey
 */
export function getObservationUrl(atUri: string): string {
  const parsed = parseAtUri(atUri);
  if (!parsed) return `/observation/${encodeURIComponent(atUri)}`;
  return `/observation/${parsed.did}/${parsed.rkey}`;
}

/**
 * Reconstruct an AT URI from did and rkey (for occurrences)
 */
export function buildOccurrenceAtUri(did: string, rkey: string): string {
  return `at://${did}/bio.lexicons.temp.v0-1.occurrence/${rkey}`;
}

/** Get a display name for an actor, with consistent fallback chain */
export function getDisplayName(
  actor: { displayName?: string | null; handle?: string | null; did?: string },
  fallback = "Unknown",
): string {
  return actor.displayName || actor.handle || actor.did?.slice(0, 20) || fallback;
}

/**
 * Extract a human-readable error message from an unknown caught value.
 */
export function getErrorMessage(error: unknown, fallback = "Unknown error"): string {
  return error instanceof Error ? error.message : fallback;
}

/**
 * Read a file/blob and return just the base64 payload (the part after the
 * `data:...;base64,` prefix of a data URL). Rejects if the result isn't a
 * usable data URL.
 */
export function fileToBase64(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result !== "string") {
        reject(new Error("Expected string result"));
        return;
      }
      const base64 = reader.result.split(",")[1];
      if (!base64) {
        reject(new Error("Invalid data URL format"));
        return;
      }
      resolve(base64);
    };
    // `onerror` gets an event, not an Error, so its message would be lost.
    reader.onerror = () =>
      reject(new Error("Couldn't read the photo. Try again.", { cause: reader.error }));
    reader.readAsDataURL(file);
  });
}
