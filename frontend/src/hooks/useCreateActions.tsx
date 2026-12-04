import type { ReactNode } from "react";
import CameraAltIcon from "@mui/icons-material/CameraAlt";
import CenterFocusStrongIcon from "@mui/icons-material/CenterFocusStrong";
import PhotoLibraryIcon from "@mui/icons-material/PhotoLibrary";
import { useNavigate } from "react-router-dom";
import { useAppDispatch } from "../store";
import { openUploadModal } from "../store/uiSlice";
import { BATCH_UPLOAD_PATH } from "../components/layout/NavConfig";

export interface CreateAction {
  icon: ReactNode;
  name: string;
  action: () => void;
}

/**
 * The ways to create observations, shared by the mobile speed dial and the
 * desktop top-bar menu. Callers close their own menu before running an action.
 */
export function useCreateActions(): CreateAction[] {
  const dispatch = useAppDispatch();
  const navigate = useNavigate();

  return [
    {
      icon: <CameraAltIcon />,
      name: "New Observation",
      action: () => dispatch(openUploadModal()),
    },
    {
      icon: <PhotoLibraryIcon />,
      name: "Batch upload",
      action: () => void navigate(BATCH_UPLOAD_PATH),
    },
    {
      icon: <CenterFocusStrongIcon />,
      name: "Live ID",
      action: () => void navigate("/identify"),
    },
  ];
}
