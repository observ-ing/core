import type { Request } from "@playwright/test";
import { test, expect } from "./fixtures/mock-auth";
import type { Identification } from "../src/services/types";
import {
  buildMockObservation,
  MOCK_OBS_DID,
  mockObservationDetailRoute,
  navigateToMockedDetail,
} from "./helpers/mock-observation";

import { mockJson } from "./helpers/mock-api";

test.describe("Identification - Logged In", () => {
  test("Agree button sends POST identification", async ({ authenticatedPage: page }) => {
    await mockJson(
      page,
      "**/api/identifications",
      { uri: "at://test/id/1", cid: "bafyid" },
      { method: "POST" },
    );
    await navigateToMockedDetail(page);
    const agreeBtn = page.getByRole("button", { name: "Agree" });
    await expect(agreeBtn).toBeVisible({ timeout: 10_000 });

    const postRequest = page.waitForRequest(
      (req: Request) => req.method() === "POST" && req.url().includes("/api/identifications"),
    );
    await agreeBtn.click();
    const req = await postRequest;
    const body = JSON.parse(req.postData() || "{}");
    expect(typeof body.scientificName).toBe("string");
    expect(body.scientificName.length).toBeGreaterThan(0);
  });

  test("Suggest Different ID button opens form with species input", async ({
    authenticatedPage: page,
  }) => {
    await navigateToMockedDetail(page);
    const suggestBtn = page.getByRole("button", {
      name: "Suggest Different ID",
    });
    await expect(suggestBtn).toBeVisible({ timeout: 10_000 });
    await suggestBtn.click();

    await expect(page.getByLabel("Taxon Name")).toBeVisible({
      timeout: 10_000,
    });
  });

  test("submitting different ID sends POST with new scientificName", async ({
    authenticatedPage: page,
  }) => {
    await mockJson(
      page,
      "**/api/identifications",
      { uri: "at://test/id/1", cid: "bafyid" },
      { method: "POST" },
    );
    await navigateToMockedDetail(page);
    const suggestBtn = page.getByRole("button", {
      name: "Suggest Different ID",
    });
    await expect(suggestBtn).toBeVisible({ timeout: 10_000 });
    await suggestBtn.click();

    const taxonInput = page.getByLabel("Taxon Name");
    await taxonInput.fill("Quercus rubra");
    // Dismiss the autocomplete popper so it doesn't cover the Kingdom select.
    await taxonInput.press("Escape");

    // Free-form names that don't match a known taxon require a Kingdom,
    // matching the new-observation flow.
    await page.getByRole("combobox", { name: "Kingdom" }).click();
    await page.getByRole("option", { name: "Plants" }).click();

    const postRequest = page.waitForRequest(
      (req: Request) => req.method() === "POST" && req.url().includes("/api/identifications"),
    );
    await page.getByRole("button", { name: "Submit ID" }).click();
    const req = await postRequest;
    const body = JSON.parse(req.postData() || "{}");
    expect(body.scientificName).toBe("Quercus rubra");
    expect(body.kingdom).toBe("Plantae");
  });

  test("Still agree reposts your outdated ID against the current version", async ({
    authenticatedPage: page,
  }) => {
    const mine: Identification = {
      uri: `at://${MOCK_OBS_DID}/bio.lexicons.temp.v0-1.identification/old`,
      cid: "bafyold",
      did: MOCK_OBS_DID,
      identifier: { did: MOCK_OBS_DID },
      subject_uri: buildMockObservation().uri,
      subject_cid: "bafybefore",
      scientific_name: "Quercus rubra",
      taxon_id: "https://www.gbif.org/species/2880539",
      date_identified: "2024-06-16T00:00:00Z",
      changedSinceId: ["location"],
    };
    const reposted: Identification = {
      ...mine,
      uri: `at://${MOCK_OBS_DID}/bio.lexicons.temp.v0-1.identification/new`,
      subject_cid: "bafytest",
      date_identified: "2024-06-17T00:00:00Z",
      changedSinceId: [],
    };
    await navigateToMockedDetail(page, { identifications: [mine] });
    await expect(page.getByText("Observation edited since")).toBeVisible();

    await mockJson(
      page,
      "**/api/identifications",
      { uri: reposted.uri, cid: "bafynew" },
      { method: "POST" },
    );
    await mockObservationDetailRoute(page, { identifications: [mine, reposted] });
    const postRequest = page.waitForRequest(
      (req: Request) => req.method() === "POST" && req.url().includes("/api/identifications"),
    );
    await page.getByRole("button", { name: "Still agree" }).click();
    // The community ID is Quercus alba; this keeps the user's own.
    expect((await postRequest).postDataJSON()).toEqual({
      occurrenceUri: mine.subject_uri,
      occurrenceCid: "bafytest",
      scientificName: "Quercus rubra",
      taxonId: "https://www.gbif.org/species/2880539",
    });

    await expect(page.getByText("Superseded")).toBeVisible();
    await expect(page.getByText("Observation edited since")).not.toBeVisible();
    await expect(page.getByRole("button", { name: "Still agree" })).not.toBeVisible();
  });

  test("Cancel closes the suggest form", async ({ authenticatedPage: page }) => {
    await navigateToMockedDetail(page);
    const suggestBtn = page.getByRole("button", {
      name: "Suggest Different ID",
    });
    await expect(suggestBtn).toBeVisible({ timeout: 10_000 });
    await suggestBtn.click();
    await expect(page.getByLabel("Taxon Name")).toBeVisible();

    await page.getByRole("button", { name: "Cancel" }).click();
    await expect(page.getByLabel("Taxon Name")).not.toBeVisible();
  });
});
