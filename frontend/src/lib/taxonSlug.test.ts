import { describe, it, expect } from "vitest";
import {
  buildTaxonUrl,
  colIdFromTaxonId,
  gbifKeyFromTaxonId,
  nameToSlug,
  slugToName,
} from "./taxonSlug";

describe("nameToSlug", () => {
  it("replaces spaces with hyphens", () => {
    expect(nameToSlug("Quercus alba")).toBe("Quercus-alba");
  });

  it("handles multi-word names with multiple spaces", () => {
    expect(nameToSlug("Homo sapiens sapiens")).toBe("Homo-sapiens-sapiens");
  });

  it("leaves names without spaces unchanged", () => {
    expect(nameToSlug("Plantae")).toBe("Plantae");
  });

  it("returns the empty string unchanged", () => {
    expect(nameToSlug("")).toBe("");
  });

  it("preserves existing hyphens", () => {
    expect(nameToSlug("Homo neanderthalensis")).toBe("Homo-neanderthalensis");
    expect(nameToSlug("X-Y Z")).toBe("X-Y-Z");
  });
});

describe("slugToName", () => {
  it("replaces hyphens with spaces", () => {
    expect(slugToName("Quercus-alba")).toBe("Quercus alba");
  });

  it("leaves slugs without hyphens unchanged", () => {
    expect(slugToName("Plantae")).toBe("Plantae");
  });

  it("returns the empty string unchanged", () => {
    expect(slugToName("")).toBe("");
  });
});

describe("nameToSlug / slugToName round-trip", () => {
  // The pair is *not* a perfect inverse — a name already containing hyphens
  // round-trips to a different string. These tests pin that behavior so any
  // future change to use a reversible encoding is intentional.
  it("round-trips a space-only name", () => {
    const name = "Quercus alba";
    expect(slugToName(nameToSlug(name))).toBe(name);
  });

  it("does NOT round-trip a name containing hyphens (known limitation)", () => {
    const name = "Foo-bar baz";
    // After encode: "Foo-bar-baz". After decode: "Foo bar baz" — hyphen lost.
    expect(slugToName(nameToSlug(name))).toBe("Foo bar baz");
  });
});

describe("gbifKeyFromTaxonId", () => {
  it("reads the key from a GBIF species URI", () => {
    expect(gbifKeyFromTaxonId("https://www.gbif.org/species/9747581")).toBe("9747581");
    expect(gbifKeyFromTaxonId("http://gbif.org/species/9747581/")).toBe("9747581");
  });

  it("reads the key from the gbif: shorthand", () => {
    expect(gbifKeyFromTaxonId("gbif:9747581")).toBe("9747581");
  });

  it("returns null for other sources and missing values", () => {
    expect(gbifKeyFromTaxonId("https://www.inaturalist.org/taxa/47792")).toBeNull();
    expect(gbifKeyFromTaxonId(undefined)).toBeNull();
  });
});

describe("colIdFromTaxonId", () => {
  it("reads the id from a Catalogue of Life taxon URI", () => {
    expect(colIdFromTaxonId("https://www.catalogueoflife.org/data/taxon/7NFHZ")).toBe("7NFHZ");
    expect(colIdFromTaxonId("http://catalogueoflife.org/data/taxon/4QHKG/")).toBe("4QHKG");
  });

  it("reads the id from the col: shorthand and gbif.org's COL pages", () => {
    expect(colIdFromTaxonId("col:7NFHZ")).toBe("7NFHZ");
    expect(colIdFromTaxonId("https://www.gbif.org/taxon/7NFHZ")).toBe("7NFHZ");
  });

  it("returns null for other sources and missing values", () => {
    expect(colIdFromTaxonId("https://www.gbif.org/species/9747581")).toBeNull();
    expect(colIdFromTaxonId("gbif:9747581")).toBeNull();
    expect(colIdFromTaxonId(undefined)).toBeNull();
  });
});

describe("buildTaxonUrl", () => {
  it("links by Catalogue of Life id when the taxonID has one", () => {
    expect(
      buildTaxonUrl(
        "Oniscidea",
        "Animalia",
        "suborder",
        "https://www.catalogueoflife.org/data/taxon/7NFHZ",
      ),
    ).toBe("/taxon/col:7NFHZ");
  });

  it("links by GBIF key when the taxonID has one", () => {
    expect(
      buildTaxonUrl("Anisoptera", "Animalia", "genus", "https://www.gbif.org/species/9747581"),
    ).toBe("/taxon/gbif:9747581");
  });

  it("falls back to kingdom and name without a GBIF taxonID", () => {
    expect(buildTaxonUrl("Quercus alba", "Plantae", "species")).toBe("/taxon/Plantae/Quercus-alba");
    expect(
      buildTaxonUrl(
        "Danaus plexippus",
        "Animalia",
        "species",
        "https://www.inaturalist.org/taxa/48662",
      ),
    ).toBe("/taxon/Animalia/Danaus-plexippus");
  });

  it("links kingdoms directly and gives up without a kingdom", () => {
    expect(buildTaxonUrl("Plantae", undefined, "kingdom")).toBe("/taxon/Plantae");
    expect(buildTaxonUrl("Quercus alba")).toBeNull();
  });
});
