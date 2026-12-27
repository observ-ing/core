import { useCallback } from "react";
import { useNavigate } from "react-router-dom";

/**
 * Handler for "back" controls: returns to the previous history entry, or goes
 * home when there is none (a link opened in a fresh tab), so the control is
 * never a dead end.
 */
export function useGoBack(): () => void {
  const navigate = useNavigate();
  return useCallback(() => {
    if (window.history.length > 1) {
      void navigate(-1);
    } else {
      void navigate("/");
    }
  }, [navigate]);
}
