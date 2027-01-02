import ExpandMoreIcon from "@mui/icons-material/ExpandMore";

interface ExpandChevronProps {
  expanded: boolean;
}

/**
 * The site-wide rotating chevron used to hint an expand/collapse toggle.
 * A decorative icon, not a control: the surrounding header is the button and
 * announces its own `aria-expanded`, so nesting a second button here would give
 * keyboard users two tab stops for one toggle.
 */
export function ExpandChevron({ expanded }: ExpandChevronProps) {
  return (
    <ExpandMoreIcon
      fontSize="small"
      color="action"
      sx={{
        m: 0.25,
        transform: expanded ? "rotate(180deg)" : "rotate(0deg)",
        transition: (theme) => theme.transitions.create("transform"),
      }}
    />
  );
}
