import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import type { ReactNode } from "react";
import { Provider } from "react-redux";
import { renderHook, act } from "@testing-library/react";
import { makeStore } from "../store";
import { checkAuth } from "../store/authSlice";
import { useAuthCheck } from "./useAuthCheck";

const USER = { did: "did:plc:tester", handle: "tester.example" };
const fetchMock = vi.fn<typeof fetch>();
const signedIn = async () => Response.json({ user: USER });
const signedOut = async () => Response.json({ user: null });
const offline = async () => {
  throw new TypeError("Failed to fetch");
};
const serverError = async () => new Response("", { status: 503 });

function setup() {
  const store = makeStore();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <Provider store={store}>{children}</Provider>
  );
  return { store, ...renderHook(() => useAuthCheck(), { wrapper }) };
}
const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

describe("useAuthCheck", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it.each([
    ["offline", offline],
    ["a server error", serverError],
  ])("signs in by itself once %s has passed", async (_name, failure) => {
    fetchMock.mockImplementationOnce(failure).mockImplementationOnce(signedIn);
    const { store } = setup();
    await advance(0);
    expect(store.getState().auth).toMatchObject({ user: null, isLoading: false });
    await advance(5_000);
    expect(store.getState().auth.user).toEqual(USER);
    await advance(600_000);
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it("asks again at once when the browser comes back online", async () => {
    fetchMock.mockImplementationOnce(offline).mockImplementationOnce(signedIn);
    const { store } = setup();
    await advance(0);
    window.dispatchEvent(new Event("online"));
    await advance(0);
    expect(store.getState().auth.user).toEqual(USER);
  });

  it("doesn't ask again once the server has answered", async () => {
    fetchMock.mockImplementation(signedOut);
    setup();
    await advance(0);
    window.dispatchEvent(new Event("online"));
    await advance(600_000);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("retries a later check made elsewhere, so an expired session ends", async () => {
    fetchMock
      .mockImplementationOnce(signedIn)
      .mockImplementationOnce(offline)
      .mockImplementationOnce(signedOut);
    const { store } = setup();
    await advance(0);
    await act(() => store.dispatch(checkAuth()));
    expect(store.getState().auth.user).toEqual(USER);
    await advance(5_000);
    expect(store.getState().auth.user).toBeNull();
    await advance(600_000);
    expect(fetchMock).toHaveBeenCalledTimes(3);
  });

  it("waits longer after each failure, up to a minute", async () => {
    fetchMock.mockImplementation(offline);
    setup();
    await advance(0);
    let calls = 1;
    for (const wait of [5_000, 10_000, 20_000, 40_000, 60_000, 60_000]) {
      // oxlint-disable-next-line no-await-in-loop -- each wait follows the last
      await advance(wait - 1);
      expect(fetchMock).toHaveBeenCalledTimes(calls);
      // oxlint-disable-next-line no-await-in-loop
      await advance(1);
      calls += 1;
      expect(fetchMock).toHaveBeenCalledTimes(calls);
    }
  });

  it("stops when unmounted", async () => {
    fetchMock.mockImplementation(offline);
    const { unmount } = setup();
    await advance(0);
    unmount();
    await advance(600_000);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});
