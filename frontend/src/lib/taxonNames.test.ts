import { describe, expect, it } from "vitest";
import { orderTaxonNames } from "./taxonNames";

describe("orderTaxonNames", () => {
  it("leads with the common name by default", () => {
    expect(orderTaxonNames("Egretta thula", "Snowy Egret", false)).toEqual({
      primary: { text: "Snowy Egret", scientific: false },
      secondary: { text: "Egretta thula", scientific: true },
    });
  });

  it("leads with the scientific name when the viewer prefers it", () => {
    expect(orderTaxonNames("Egretta thula", "Snowy Egret", true)).toEqual({
      primary: { text: "Egretta thula", scientific: true },
      secondary: { text: "Snowy Egret", scientific: false },
    });
  });

  it("shows only the scientific name when there is no common name", () => {
    for (const commonName of [undefined, null, ""]) {
      for (const scientificFirst of [false, true]) {
        expect(orderTaxonNames("Ardeidae", commonName, scientificFirst)).toEqual({
          primary: { text: "Ardeidae", scientific: true },
        });
      }
    }
  });
});
