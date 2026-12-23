import { useEffect } from "react";
import { useAppDispatch } from "../store";
import { checkAuth } from "../store/authSlice";

const FIRST_RETRY_MS = 5_000;
const MAX_RETRY_MS = 60_000;

/**
 * Check who is signed in on page load. If the server can't be asked (offline,
 * or a server error), keep asking, less often each time and at once when the
 * browser comes back online, so an outage doesn't leave the page signed out.
 */
export function useAuthCheck() {
  const dispatch = useAppDispatch();

  useEffect(() => {
    let stopped = false;
    let delay = FIRST_RETRY_MS;
    // Set only while waiting to retry.
    let timer: ReturnType<typeof setTimeout> | undefined;

    const check = async () => {
      timer = undefined;
      const result = await dispatch(checkAuth());
      if (stopped || !checkAuth.rejected.match(result)) return;
      timer = setTimeout(() => void check(), delay);
      delay = Math.min(delay * 2, MAX_RETRY_MS);
    };
    const handleOnline = () => {
      if (timer === undefined) return;
      clearTimeout(timer);
      void check();
    };

    void check();
    window.addEventListener("online", handleOnline);
    return () => {
      stopped = true;
      clearTimeout(timer);
      window.removeEventListener("online", handleOnline);
    };
  }, [dispatch]);
}
