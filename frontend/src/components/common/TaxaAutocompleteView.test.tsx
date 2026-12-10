import { afterEach, describe, it, expect } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { TaxaAutocompleteView } from "./TaxaAutocompleteView";
import { TaxonNameOrderContext } from "../../lib/taxonNames";
import type { TaxaResult } from "../../services/types";

const loquat: TaxaResult = {
  id: "Plantae/Rhaphiolepis bibas",
  scientificName: "Rhaphiolepis bibas",
  commonName: "Loquat",
  rank: "species",
  kingdom: "Plantae",
  source: "gbif",
  matchedSynonym: "Eriobotrya japonica",
};

function renderWith(options: TaxaResult[], { scientificNameFirst = false } = {}) {
  const noop = () => undefined;
  render(
    <TaxonNameOrderContext.Provider value={{ scientificNameFirst, setScientificNameFirst: noop }}>
      <TaxaAutocompleteView
        value="eriobotrya japonica"
        onChange={noop}
        options={options}
        loading={false}
        open
        onSearch={noop}
        onClear={noop}
      />
    </TaxonNameOrderContext.Provider>,
  );
}

/** The option's name lines, top to bottom. */
function nameLines(): (string | null)[] {
  const common = screen.getByText("Loquat");
  const scientific = screen.getByText("Rhaphiolepis bibas");
  const commonFirst = common.compareDocumentPosition(scientific) & Node.DOCUMENT_POSITION_FOLLOWING;
  return commonFirst
    ? [common.textContent, scientific.textContent]
    : [scientific.textContent, common.textContent];
}

describe("TaxaAutocompleteView", () => {
  afterEach(cleanup);

  it("names the synonym a result matched, alongside its common name", () => {
    renderWith([loquat]);

    expect(screen.getByText("Eriobotrya japonica")).toBeTruthy();
    expect(screen.getByText(/syn\./)).toBeTruthy();
    expect(screen.getByText("Loquat")).toBeTruthy();
  });

  it("names no synonym when the result matched by its own names", () => {
    const { matchedSynonym: _, ...plain } = loquat;
    renderWith([plain]);

    expect(screen.queryByText(/syn\./)).toBeNull();
  });

  it("puts the common name first by default, with the scientific name in italics", () => {
    renderWith([loquat]);

    expect(nameLines()).toEqual(["Loquat", "Rhaphiolepis bibas"]);
    expect(getComputedStyle(screen.getByText("Rhaphiolepis bibas")).fontStyle).toBe("italic");
    expect(getComputedStyle(screen.getByText("Loquat")).fontStyle).not.toBe("italic");
  });

  it("puts the scientific name first when the viewer prefers it", () => {
    renderWith([loquat], { scientificNameFirst: true });

    expect(nameLines()).toEqual(["Rhaphiolepis bibas", "Loquat"]);
  });
});
