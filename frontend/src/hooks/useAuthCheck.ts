import { useEffect } from "react";
import { useAppDispatch, useAppSelector } from "../store";
import { checkAuth } from "../store/authSlice";

const FIRST_RETRY_MS = 5_000;
const MAX_RETRY_MS = 60_000;

/**
 * Check who is signed in on page load. If the server can't be asked (offline,
 * or a server error), keep asking, less often each time and at once when the
 * browser comes back online, so an outage doesn't leave the page signed out.
 * That goes for checks made elsewhere too, such as after a "Session expired".
 */
export function useAuthCheck() {
  const dispatch = useAppDispatch();
  const failedChecks = useAppSelector((s) => s.auth.failedChecks);

  useEffect(() => {
    void dispatch(checkAuth());
  }, [dispatch]);

  // Each failure raises the count, which arms the next, later retry.
  useEffect(() => {
    if (failedChecks === 0) return;
    const retry = () => {
      stop();
      void dispatch(checkAuth());
    };
    const timer = setTimeout(
      retry,
      Math.min(FIRST_RETRY_MS * 2 ** (failedChecks - 1), MAX_RETRY_MS),
    );
    const stop = () => {
      clearTimeout(timer);
      window.removeEventListener("online", retry);
    };
    window.addEventListener("online", retry);
    return stop;
  }, [dispatch, failedChecks]);
}
