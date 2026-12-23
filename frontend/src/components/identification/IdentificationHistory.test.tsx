import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider } from "react-redux";
import { MemoryRouter } from "react-router-dom";
import { store } from "../../store";
import { IdentificationHistory } from "./IdentificationHistory";
import type { Identification } from "../../services/types";

const CHIP = "Observation edited since";

function identification(overrides: Partial<Identification>): Identification {
  return {
    identifier: { did: "did:plc:bob", handle: "bob.test" },
    uri: "at://did:plc:bob/bio.lexicons.temp.v0-1.identification/1",
    cid: "bafyid1",
    did: "did:plc:bob",
    subject_uri: "at://did:plc:alice/bio.lexicons.temp.v0-1.occurrence/1",
    subject_cid: "bafyoccurrence",
    scientific_name: "Quercus robur",
    date_identified: "2026-04-13T09:00:00Z",
    ...overrides,
  };
}

function show(...identifications: Identification[]) {
  render(
    <MemoryRouter>
      <IdentificationHistory identifications={identifications} />
    </MemoryRouter>,
  );
}

describe("IdentificationHistory", () => {
  afterEach(cleanup);

  it("says what was edited after an identification", async () => {
    show(identification({ changedSinceId: ["eventDate", "location"] }));
    fireEvent.mouseOver(screen.getByText(CHIP));
    expect(await screen.findByRole("tooltip")).toHaveProperty(
      "textContent",
      "Date and location changed after this ID",
    );
  });

  it("shows nothing when no evidence changed, or it isn't known", () => {
    show(
      identification({ changedSinceId: [] }),
      identification({ uri: "at://did:plc:carol/id/1", did: "did:plc:carol" }),
    );
    expect(screen.queryByText(CHIP)).toBeNull();
  });

  it("doesn't mark a superseded identification", () => {
    show(
      identification({ changedSinceId: ["photos"] }),
      identification({
        uri: "at://did:plc:bob/bio.lexicons.temp.v0-1.identification/2",
        date_identified: "2026-04-14T09:00:00Z",
        changedSinceId: [],
      }),
    );
    expect(screen.getByText("Superseded")).toBeTruthy();
    expect(screen.queryByText(CHIP)).toBeNull();
  });

  describe("Still agree", () => {
    const outdated = identification({ changedSinceId: ["photos"] });
    const reconfirm = vi.fn(async () => undefined);

    function showTo(currentUserDid: string | undefined, id: Identification) {
      render(
        <Provider store={store}>
          <MemoryRouter>
            <IdentificationHistory
              identifications={[id]}
              currentUserDid={currentUserDid}
              onReconfirmIdentification={reconfirm}
            />
          </MemoryRouter>
        </Provider>,
      );
      return screen.queryByRole("button", { name: "Still agree" });
    }

    it("reconfirms your own outdated identification, once", async () => {
      showTo("did:plc:bob", outdated);
      const button = screen.getByRole("button", { name: "Still agree" });
      fireEvent.click(button);
      fireEvent.click(button);
      expect(reconfirm).toHaveBeenCalledExactlyOnceWith(outdated);
      await vi.waitFor(() => expect(button).toHaveProperty("disabled", false));
    });

    it("isn't offered on others' identifications, signed out, or when nothing changed", () => {
      expect(showTo("did:plc:carol", outdated)).toBeNull();
      cleanup();
      expect(showTo(undefined, outdated)).toBeNull();
      cleanup();
      expect(showTo("did:plc:bob", { ...outdated, changedSinceId: [] })).toBeNull();
    });
  });
});
