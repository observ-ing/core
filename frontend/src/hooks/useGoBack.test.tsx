import { afterEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { useGoBack } from "./useGoBack";

const wrapper = ({ children }: { children: ReactNode }) => (
  <MemoryRouter initialEntries={["/explore", "/profile/x"]} initialIndex={1}>
    {children}
  </MemoryRouter>
);

const renderGoBack = () =>
  renderHook(() => ({ goBack: useGoBack(), path: useLocation().pathname }), { wrapper });

describe("useGoBack", () => {
  afterEach(() => vi.restoreAllMocks());

  it("returns to the previous entry when there is history", () => {
    vi.spyOn(window.history, "length", "get").mockReturnValue(2);
    const { result } = renderGoBack();
    act(() => result.current.goBack());
    expect(result.current.path).toBe("/explore");
  });

  it("goes home when the page is the only history entry", () => {
    vi.spyOn(window.history, "length", "get").mockReturnValue(1);
    const { result } = renderGoBack();
    act(() => result.current.goBack());
    expect(result.current.path).toBe("/");
  });
});
