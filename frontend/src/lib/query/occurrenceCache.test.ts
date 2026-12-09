import { afterEach, describe, expect, it } from "vitest";
import type { Occurrence, Profile } from "../../services/types";
import {
  clearPendingTombstones,
  forgetTombstone,
  makeTombstoneOccurrence,
  prependOccurrence,
  reconcileOccurrence,
  withPendingTombstones,
} from "./occurrenceCache";

const AUTHOR: Profile = { did: "did:plc:author", handle: "author.example" };
const OTHER = "did:plc:other";
const uriOf = (n: number) => `at://${AUTHOR.did}/bio.lexicons.temp.v0-1.occurrence/obs${n}`;

function tombstone(n: number): Occurrence {
  return makeTombstoneOccurrence({
    uri: uriOf(n),
    cid: `cid${n}`,
    observer: AUTHOR,
    latitude: 1,
    longitude: 2,
    scientificName: "Quercus alba",
    kingdom: "Plantae",
    imageUrls: [`data:image/jpeg;base64,preview${n}`],
    createdAt: new Date(0).toISOString(),
  });
}

/** The server's row once the occurrence is ingested but its identification isn't yet. */
function unidentified(n: number): Occurrence {
  const { effectiveTaxonomy: _, ...rest } = tombstone(n);
  return { ...rest, images: [{ url: `https://cdn.example/${n}.jpg` }] };
}

afterEach(clearPendingTombstones);

describe("withPendingTombstones", () => {
  // #1013: the batch uploader lands on the profile, which fetches the server's
  // row before the identification record is ingested.
  it("keeps a pending tombstone over the server's not-yet-identified row", () => {
    prependOccurrence(tombstone(1), AUTHOR.did);
    const page = withPendingTombstones({ occurrences: [unidentified(1)] }, AUTHOR.did);
    expect(page.occurrences).toEqual([tombstone(1)]);
  });

  it("puts tombstones the server doesn't have yet on top, newest first", () => {
    prependOccurrence(tombstone(1), AUTHOR.did);
    prependOccurrence(tombstone(2), AUTHOR.did);
    const older = { ...unidentified(0), effectiveTaxonomy: { scientificName: "Acer" } };
    const page = withPendingTombstones({ occurrences: [older] }, AUTHOR.did);
    expect(page.occurrences.map((o) => o.uri)).toEqual([uriOf(2), uriOf(1), uriOf(0)]);
  });

  it("doesn't add the author's tombstones to someone else's profile", () => {
    prependOccurrence(tombstone(1), AUTHOR.did);
    expect(withPendingTombstones({ occurrences: [] }, OTHER).occurrences).toEqual([]);
  });

  it("passes the server's rows through once a tombstone is reconciled or forgotten", () => {
    prependOccurrence(tombstone(1), AUTHOR.did);
    prependOccurrence(tombstone(2), AUTHOR.did);
    reconcileOccurrence({ occurrence: unidentified(1), identifications: [], comments: [] });
    forgetTombstone(uriOf(2));
    const page = withPendingTombstones({ occurrences: [unidentified(1)] }, AUTHOR.did);
    expect(page.occurrences).toEqual([unidentified(1)]);
  });
});
