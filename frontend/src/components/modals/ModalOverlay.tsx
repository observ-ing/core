import type { ReactNode } from "react";
import { Dialog, DialogContent, DialogTitle, Typography } from "@mui/material";
import { useMobileFullScreen } from "../../hooks/useMobileFullScreen";
import { CloseIconButton } from "../common/CloseIconButton";
import { cornerPinSx } from "../common/layoutSx";

interface ModalOverlayProps {
  open: boolean;
  onClose: () => void;
  /** Heading at the top of the modal; also the dialog's accessible name. */
  title: string;
  /** Explanatory text under the title. */
  description?: string | undefined;
  children: ReactNode;
  maxWidth?: "xs" | "sm" | "md" | "lg" | "xl" | false;
}

export function ModalOverlay({
  open,
  onClose,
  title,
  description,
  children,
  maxWidth = "sm",
}: ModalOverlayProps) {
  const fullScreen = useMobileFullScreen();

  return (
    <Dialog
      open={open}
      onClose={onClose}
      maxWidth={maxWidth}
      fullWidth
      fullScreen={fullScreen}
      slotProps={{
        paper: { sx: fullScreen ? undefined : { maxHeight: "90vh" } },
      }}
    >
      <CloseIconButton onClick={onClose} sx={[cornerPinSx("top-right"), { zIndex: 1 }]} />
      <DialogContent sx={{ p: 3 }}>
        {/* DialogTitle carries the id the Dialog's aria-labelledby points at. It
            sits in the content, which already has the padding, so it scrolls
            with the form. */}
        <DialogTitle variant="h5" sx={{ p: 0, mb: description ? 0.5 : 2 }}>
          {title}
        </DialogTitle>
        {description && (
          <Typography variant="body2" sx={{ color: "text.secondary", mb: 2 }}>
            {description}
          </Typography>
        )}
        {children}
      </DialogContent>
    </Dialog>
  );
}
