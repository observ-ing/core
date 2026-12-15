import { Box, CircularProgress, Typography } from "@mui/material";
import { alpha } from "@mui/material/styles";
import { SimpleTreeView } from "@mui/x-tree-view/SimpleTreeView";
import { TreeItem } from "@mui/x-tree-view/TreeItem";
import type { TaxonTreeItem } from "./TaxonExplorer";
import { TaxonSearchBox } from "./TaxonSearchBox";
import { taxonNamePartFontStyle } from "../common/TaxonLink";
import { orderTaxonNames, useTaxonNameOrder } from "../../lib/taxonNames";
import { GradientSwatch } from "../common/GradientSwatch";
import { cardRadius, coverImageSx, finePrintFontSize } from "../common/layoutSx";

interface TaxonTreePanelProps {
  items: TaxonTreeItem[];
  expandedItems: string[];
  selectedItems: string;
  loadingNodeId: string | null;
  thumbnails: Map<string, string>;
  disabled?: boolean;
  onExpandedItemsChange: (ids: string[]) => void;
  onSelectedItemsChange: (id: string) => void;
  onItemExpansionToggle: (id: string, isExpanded: boolean) => void;
  /** Called after the search box navigates (e.g. to close the mobile drawer). */
  onSearchNavigate?: (() => void) | undefined;
}

function renderTreeItems(
  items: TaxonTreeItem[],
  selectedId: string,
  loadingNodeId: string | null,
  thumbnails: Map<string, string>,
  scientificNameFirst: boolean,
) {
  return items.map((item) => {
    if (item.loadMoreFor) {
      // Selecting this row (click or Enter) asks the explorer for the next
      // page of its parent's children rather than navigating.
      return (
        <TreeItem
          key={item.id}
          itemId={item.id}
          label={
            <Box sx={{ display: "flex", alignItems: "center", gap: 0.75, py: 0.5 }}>
              <Typography variant="body2" component="span" sx={{ color: "primary.main" }}>
                {item.label}
              </Typography>
              {loadingNodeId === item.id && <CircularProgress size={14} />}
            </Box>
          }
        />
      );
    }
    const thumb = thumbnails.get(String(item.label));
    const isSelected = item.id === selectedId;
    const names = orderTaxonNames(String(item.label), item.commonName, scientificNameFirst);
    return (
      <TreeItem
        key={item.id}
        itemId={item.id}
        // The expand/collapse arrow lives inside the selectable content, so a
        // click on it bubbles up and selects (navigates to) the item. Stop the
        // arrow click from reaching the content handler; MUI runs this before
        // its own expansion logic, so collapsing/expanding still works.
        slotProps={{ iconContainer: { onClick: (event) => event.stopPropagation() } }}
        label={
          <Box sx={{ display: "flex", alignItems: "center", gap: 0.75, py: 0.5 }}>
            {/* Avatar swatch: the real Wikidata thumbnail when we have one, else
                a deterministic colored square (GradientSwatch) so every row
                carries a visual anchor. The selected row gets a subtle ring. */}
            <GradientSwatch
              seed={String(item.label)}
              size={22}
              sx={
                isSelected
                  ? { boxShadow: (theme) => `0 0 0 2px ${alpha(theme.palette.primary.main, 0.35)}` }
                  : undefined
              }
            >
              {thumb && <Box component="img" src={thumb} alt="" loading="lazy" sx={coverImageSx} />}
            </GradientSwatch>
            <Box sx={{ display: "flex", flexDirection: "column", minWidth: 0, flexGrow: 1 }}>
              <Typography
                variant="body2"
                component="span"
                noWrap
                title={names.primary.text}
                sx={{
                  fontStyle: taxonNamePartFontStyle(names.primary, item.rank),
                  fontWeight: item.id === selectedId ? 700 : 400,
                }}
              >
                {names.primary.text}
              </Typography>
              {names.secondary && (
                <Typography
                  variant="caption"
                  component="span"
                  noWrap
                  title={names.secondary.text}
                  sx={{
                    color: "text.secondary",
                    fontStyle: taxonNamePartFontStyle(names.secondary, item.rank),
                    lineHeight: 1.2,
                  }}
                >
                  {names.secondary.text}
                </Typography>
              )}
            </Box>
            {/* Rank yields to the name: with a large flex-shrink it collapses
                before the (more important) name truncates, so short names show
                the rank and long names reclaim the full row. */}
            <Typography
              variant="caption"
              component="span"
              sx={{
                ml: 0.75,
                flexShrink: 100,
                minWidth: 0,
                overflow: "hidden",
                whiteSpace: "nowrap",
                color: "text.disabled",
                fontSize: finePrintFontSize,
                letterSpacing: "0.04em",
                textTransform: "uppercase",
              }}
            >
              {item.rank}
            </Typography>
            {loadingNodeId === item.id && <CircularProgress size={14} />}
          </Box>
        }
      >
        {item.children &&
          renderTreeItems(
            item.children,
            selectedId,
            loadingNodeId,
            thumbnails,
            scientificNameFirst,
          )}
      </TreeItem>
    );
  });
}

export function TaxonTreePanel({
  items,
  expandedItems,
  selectedItems,
  loadingNodeId,
  thumbnails,
  disabled,
  onExpandedItemsChange,
  onSelectedItemsChange,
  onItemExpansionToggle,
  onSearchNavigate,
}: TaxonTreePanelProps) {
  const { scientificNameFirst } = useTaxonNameOrder();
  return (
    <Box
      sx={{
        p: 1,
        height: "100%",
        overflow: "auto",
        transition: "opacity 0.15s",
      }}
    >
      <Box sx={{ px: 1, pt: 1, pb: 0.5 }}>
        <TaxonSearchBox onNavigate={onSearchNavigate} />
      </Box>
      <Box
        sx={{
          pointerEvents: disabled ? "none" : "auto",
          opacity: disabled ? 0.5 : 1,
          transition: "opacity 0.15s",
        }}
      >
        <Typography
          variant="overline"
          component="div"
          sx={{ color: "text.disabled", px: 1, py: 1 }}
        >
          Classification
        </Typography>
        <SimpleTreeView
          expansionTrigger="iconContainer"
          expandedItems={expandedItems}
          selectedItems={selectedItems}
          onExpandedItemsChange={(_e, ids) => onExpandedItemsChange(ids)}
          onSelectedItemsChange={(_e, id) => {
            if (id) onSelectedItemsChange(id);
          }}
          onItemExpansionToggle={(_e, id, isExpanded) => onItemExpansionToggle(id, isExpanded)}
          sx={(theme) => ({
            "& .MuiTreeItem-content": {
              borderRadius: cardRadius,
              "&:hover": { backgroundColor: "action.hover" },
              "&.Mui-selected, &.Mui-selected:hover, &.Mui-selected.Mui-focused": {
                backgroundColor: alpha(theme.palette.primary.main, 0.1),
                boxShadow: `inset 3px 0 0 0 ${theme.palette.primary.main}`,
              },
            },
          })}
        >
          {renderTreeItems(items, selectedItems, loadingNodeId, thumbnails, scientificNameFirst)}
        </SimpleTreeView>
      </Box>
    </Box>
  );
}
