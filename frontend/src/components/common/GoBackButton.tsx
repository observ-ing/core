import { Button, type ButtonProps } from "@mui/material";
import { useGoBack } from "../../hooks/useGoBack";
import { fullPageStatusSecondaryActionSx } from "./layoutSx";

export interface GoBackButtonProps {
  /** Button color. Use `"inherit"` beside a primary action; defaults to `"primary"` for a lone button. */
  color?: ButtonProps["color"];
}

/**
 * Outlined "Go back" action for a `FullPageStatus` (page, profile, taxon or
 * observation not found). Goes home instead when there is no previous page.
 */
export function GoBackButton({ color = "primary" }: GoBackButtonProps) {
  const goBack = useGoBack();
  return (
    <Button variant="outlined" color={color} onClick={goBack} sx={fullPageStatusSecondaryActionSx}>
      Go back
    </Button>
  );
}
