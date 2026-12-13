import type { Page } from "@playwright/test";
import { test, expect } from "./fixtures/mock-auth";
import { buildMockObservation, mockFeed, mockOwnObservationFeed } from "./helpers/mock-observation";
import { gotoUploadStep, openFirstCardMenu } from "./helpers/navigation";
import { mockJson } from "./helpers/mock-api";

const SOURCE_URI = "at://did:plc:test/bio.lexicons.temp.v0-1.occurrence/test123";

const photo = (page: Page, n: number) =>
  page.getByRole("dialog").getByRole("button", { name: `Enlarge photo ${n}` });

/** Open the duplicate form for one of the user's own observations with photos of these blob CIDs. */
async function duplicatePhotoObservation(page: Page, blobCids = ["blob-a", "blob-b"]) {
  await mockOwnObservationFeed(page, {
    uri: SOURCE_URI,
    eventDate: "2024-06-15T10:30:00Z",
    location: { latitude: 37.7749, longitude: -122.4194 },
    images: blobCids.map((cid) => ({ url: `/media/blob/did:plc:test/${cid}` })),
    occurrenceRemarks: "A gall on the leaf.",
  });
  await mockJson(
    page,
    "**/api/occurrences",
    { uri: "at://did:plc:test/bio.lexicons.temp.v0-1.occurrence/dup456", cid: "bafydup" },
    { method: "POST" },
  );
  await page.goto("/");
  await openFirstCardMenu(page);
  await page.getByRole("menuitem", { name: "Duplicate" }).click();
  await expect(page.getByText("Duplicate Observation")).toBeVisible({ timeout: 5000 });
  await expect(photo(page, blobCids.length)).toBeVisible();
}

async function submittedBody(page: Page) {
  const postRequest = page.waitForRequest(
    (req) => req.method() === "POST" && req.url().includes("/api/occurrences"),
  );
  await gotoUploadStep(page, "Date & details");
  await page.getByRole("button", { name: "Submit" }).click();
  return (await postRequest).postDataJSON();
}

test.describe("Observation Duplicate", () => {
  test("more menu offers Duplicate only for own observations", async ({
    authenticatedPage: page,
  }) => {
    const otherUserObs = buildMockObservation({
      uri: "at://did:plc:otheruser/bio.lexicons.temp.v0-1.occurrence/other123",
      observer: { did: "did:plc:otheruser", handle: "other.bsky.social" },
    });
    await mockFeed(page, [buildMockObservation(), otherUserObs]);
    await page.goto("/");

    const menus = page.getByLabel("More options");
    await menus.first().click();
    await expect(page.getByRole("menuitem", { name: "Duplicate" })).toBeVisible();
    await page.keyboard.press("Escape");

    await menus.nth(1).click();
    await expect(page.getByRole("menuitem", { name: "View on AT Protocol" })).toBeVisible();
    await expect(page.getByRole("menuitem", { name: "Duplicate" })).not.toBeVisible();
  });

  test("starts from the observation's photos, time and place, with a blank taxon", async ({
    authenticatedPage: page,
  }) => {
    await duplicatePhotoObservation(page);

    await gotoUploadStep(page, "Identify");
    await expect(page.getByLabel(/Taxon/i)).toHaveValue("");
  });

  test("submitting creates an observation sharing the photos", async ({
    authenticatedPage: page,
  }) => {
    await duplicatePhotoObservation(page);

    const body = await submittedBody(page);
    expect(body.duplicateOf).toBe(SOURCE_URI);
    expect(body.photoOrder).toEqual([{ retained: "blob-a" }, { retained: "blob-b" }]);
    // Shared, not uploaded again.
    expect(body.images).toBeUndefined();
    expect(body.latitude).toBe(37.7749);
    expect(body.longitude).toBe(-122.4194);
    expect(new Date(body.eventDate).toISOString()).toBe("2024-06-15T10:30:00.000Z");
    // The notes are about the other organism, so they aren't carried over.
    expect(body.occurrenceRemarks).toBeUndefined();
    expect(body.scientificName).toBeUndefined();
  });

  test("a photo removed from the duplicate is left out of it", async ({
    authenticatedPage: page,
  }) => {
    await duplicatePhotoObservation(page);

    await page.getByRole("dialog").getByRole("button", { name: "Remove photo 1" }).click();

    const body = await submittedBody(page);
    expect(body.photoOrder).toEqual([{ retained: "blob-b" }]);
  });
});
