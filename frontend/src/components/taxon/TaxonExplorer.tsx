import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useParams, useNavigate } from "react-router-dom";
import { Box, Button, Drawer } from "@mui/material";
import SearchOffIcon from "@mui/icons-material/SearchOff";
import type { TreeViewDefaultItemModelProperties } from "@mui/x-tree-view";
import {
  fetchTaxonChildren,
  TAXON_CHILDREN_PAGE_SIZE,
  type TaxonChildrenPage,
} from "../../services/api";
import type { TaxonDetail } from "../../services/types";
import { slugToName, buildTaxonUrl } from "../../lib/taxonSlug";
import { useTaxon, useTaxonOccurrences } from "../../lib/query/hooks";
import { usePageTitle } from "../../hooks/usePageTitle";
import { useWikidataThumbnails } from "../../hooks/useWikidataThumbnails";
import { TaxonDetailPanel } from "./TaxonDetailPanel";
import { TaxonTreePanel } from "./TaxonTreePanel";
import { TaxonDetailSkeleton } from "./TaxonDetailSkeleton";
import { FullPageStatus } from "../common/FullPageStatus";
import { fullPageStatusSecondaryActionSx } from "../common/layoutSx";

const TREE_WIDTH = 312;

interface TreeNode {
  id: string;
  name: string;
  commonName?: string | undefined;
  rank: string;
  kingdom: string;
  /** Whether the first page of children has been fetched. */
  childrenLoaded: boolean;
  /** Offset of the next page of children to fetch. */
  nextChildOffset: number;
  /** Whether the taxonomy has children past those fetched so far. */
  hasMoreChildren: boolean;
  childIds: string[];
}

/** Suffix of the synthetic "Show more" tree item a paged parent ends with. */
const LOAD_MORE_SUFFIX = "::more";

/** A tree node with nothing loaded yet. */
function newNode(
  id: string,
  name: string,
  rank: string,
  kingdom: string,
  commonName?: string,
  childIds: string[] = [],
): TreeNode {
  return {
    id,
    name,
    commonName,
    rank,
    kingdom,
    childrenLoaded: false,
    nextChildOffset: 0,
    hasMoreChildren: false,
    childIds,
  };
}

/** Build a stable node ID from kingdom + name */
function nodeId(kingdom: string, name: string): string {
  return `${kingdom}/${name}`;
}

export interface TaxonTreeItem extends TreeViewDefaultItemModelProperties {
  rank: string;
  commonName?: string | undefined;
  children?: TaxonTreeItem[];
  /** Set on the synthetic "Show more" item: the id of the parent it pages. */
  loadMoreFor?: string;
}

/** Recursively build items array for RichTreeView from the node map */
function buildItems(id: string, nodes: Map<string, TreeNode>): TaxonTreeItem[] {
  const node = nodes.get(id);
  if (!node) return [];
  const children: TaxonTreeItem[] = [];
  for (const childId of node.childIds) {
    children.push(...buildItems(childId, nodes));
  }
  const item: TaxonTreeItem = {
    id: node.id,
    label: node.name,
    rank: node.rank,
    commonName: node.commonName,
  };
  if (children.length > 0 && node.hasMoreChildren) {
    children.push({
      id: node.id + LOAD_MORE_SUFFIX,
      label: "Show more",
      rank: "",
      loadMoreFor: node.id,
    });
  }
  if (children.length > 0) {
    item.children = children;
  }
  return [item];
}

export function TaxonExplorer() {
  const { kingdom, name, id } = useParams<{ kingdom?: string; name?: string; id?: string }>();
  const navigate = useNavigate();

  // Tree state
  const nodesRef = useRef<Map<string, TreeNode>>(new Map());
  // Kingdom whose classification currently populates nodesRef. The explorer
  // shows one kingdom at a time, so a change means we've jumped kingdoms (e.g.
  // via search) and must drop the old nodes.
  const treeKingdomRef = useRef<string>("");
  const [treeItems, setTreeItems] = useState<TaxonTreeItem[]>([]);
  const [expandedItems, setExpandedItems] = useState<string[]>([]);
  const [selectedItem, setSelectedItem] = useState<string>("");
  const [loadingNodeId, setLoadingNodeId] = useState<string | null>(null);
  const [mobileTreeOpen, setMobileTreeOpen] = useState(false);

  const lookupKingdom = kingdom ? slugToName(decodeURIComponent(kingdom)) : undefined;
  const lookupName = name ? slugToName(decodeURIComponent(name)) : undefined;
  const lookupId = id ? slugToName(decodeURIComponent(id)) : undefined;

  // Map the route params onto the (kingdomOrId, name?) arg shape the read hooks
  // expect — matching how the old fetchTaxon/fetchTaxonObservations were called.
  const queryKingdomOrId =
    lookupKingdom && lookupName ? lookupKingdom : (lookupId ?? lookupKingdom ?? "");
  const queryName = lookupKingdom && lookupName ? lookupName : undefined;

  const taxonQuery = useTaxon(queryKingdomOrId || undefined, queryName);
  const occurrencesQuery = useTaxonOccurrences(queryKingdomOrId, queryName);

  const taxon = taxonQuery.data ?? null;
  const observations = occurrencesQuery.data?.pages.flatMap((page) => page.occurrences) ?? [];
  const hasMore = occurrencesQuery.hasNextPage;
  const loadingMore = occurrencesQuery.isFetchingNextPage;
  const noTaxonSpecified = !queryKingdomOrId && !lookupId;
  // Mirror the old `loading` flag: true while the taxon read is in flight (on
  // first load and on every subsequent navigation) so the tree stays frozen.
  // The disabled query (no taxon specified) is never "loading" — it shows the
  // error view immediately, as before.
  const loading = !noTaxonSpecified && taxonQuery.isFetching;
  const error = noTaxonSpecified
    ? "No taxon specified"
    : taxonQuery.isError
      ? taxonQuery.error instanceof Error
        ? taxonQuery.error.message
        : "Failed to load taxon"
      : !taxonQuery.isFetching && taxonQuery.isSuccess && taxon === null
        ? "Taxon not found"
        : null;

  usePageTitle(taxon?.scientificName || "Taxon");

  // Wikidata thumbnail for hero image. useWikidataThumbnails keys its effect
  // on names.join("|"), so reference identity of the array doesn't matter.
  const heroNames = taxon ? [taxon.scientificName] : [];
  const heroThumbnails = useWikidataThumbnails(heroNames, 44);

  const heroUrl = useMemo(() => {
    if (!taxon) return undefined;
    if (taxon.photoUrl) return taxon.photoUrl;
    const thumb = heroThumbnails.get(taxon.scientificName);
    if (!thumb) return undefined;
    return thumb.replace(/\?width=\d+/, "?width=600");
  }, [taxon, heroThumbnails]);

  // Wikidata thumbnails for every taxon currently in the tree
  const treeNames = useMemo(() => {
    const names: string[] = [];
    function walk(items: TaxonTreeItem[]) {
      for (const item of items) {
        if (item.loadMoreFor) continue;
        names.push(String(item.label));
        if (item.children) walk(item.children);
      }
    }
    walk(treeItems);
    return names;
  }, [treeItems]);
  const treeThumbnails = useWikidataThumbnails(treeNames, 48);

  /** Merge a taxon detail's ancestors + children into the tree node map */
  const mergeIntoTree = useCallback(
    (detail: TaxonDetail) => {
      const k = detail.kingdom || lookupKingdom || "";
      // Jumped to a different kingdom — drop the previous kingdom's nodes so a
      // stale root can't win in rebuildTreeFromRoot (which picks the first root
      // it finds). Within a kingdom we keep nodes so the tree stays expanded
      // across navigation.
      if (k && treeKingdomRef.current && treeKingdomRef.current !== k) {
        nodesRef.current = new Map();
      }
      if (k) treeKingdomRef.current = k;
      const nodes = nodesRef.current;
      const ancestors = detail.ancestors ?? [];

      // Add ancestor nodes (linked parent → child along the path)
      for (let i = 0; i < ancestors.length; i++) {
        const a = ancestors[i];
        if (!a) continue;
        const aId = a.rank === "kingdom" ? a.name : nodeId(k, a.name);
        const existing = nodes.get(aId);
        const next = ancestors[i + 1];
        const nextId = next
          ? next.rank === "kingdom"
            ? next.name
            : nodeId(k, next.name)
          : nodeId(k, detail.scientificName);

        if (existing) {
          if (!existing.childIds.includes(nextId)) {
            existing.childIds.push(nextId);
          }
        } else {
          nodes.set(aId, newNode(aId, a.name, a.rank, k, undefined, [nextId]));
        }
      }

      // Add the current taxon node
      const currentId = nodeId(k, detail.scientificName);
      const currentChildren = [
        ...new Set((detail.children ?? []).map((c) => nodeId(k, c.scientificName))),
      ];
      // The detail carries only a preview of the children; the full, paged
      // list is backfilled from the children endpoint below.
      const existing = nodes.get(currentId);
      if (existing) {
        if (!existing.commonName) existing.commonName = detail.commonName;
        // Merge children (union)
        for (const cid of currentChildren) {
          if (!existing.childIds.includes(cid)) {
            existing.childIds.push(cid);
          }
        }
      } else {
        nodes.set(
          currentId,
          newNode(
            currentId,
            detail.scientificName,
            detail.rank,
            k,
            detail.commonName,
            currentChildren,
          ),
        );
      }

      // Add child nodes
      for (const child of detail.children ?? []) {
        const childId = nodeId(k, child.scientificName);
        if (!nodes.has(childId)) {
          nodes.set(
            childId,
            newNode(childId, child.scientificName, child.rank, k, child.commonName),
          );
        }
      }

      // Rebuild tree items from root
      const firstAncestor = ancestors[0];
      const rootId = firstAncestor
        ? firstAncestor.rank === "kingdom"
          ? firstAncestor.name
          : nodeId(k, firstAncestor.name)
        : currentId;
      setTreeItems(buildItems(rootId, nodes));

      // Expand all ancestors + current
      const expandIds = ancestors.map((a) => (a.rank === "kingdom" ? a.name : nodeId(k, a.name)));
      expandIds.push(currentId);
      setExpandedItems((prev) => {
        const set = new Set(prev);
        for (const id of expandIds) set.add(id);
        return Array.from(set);
      });

      setSelectedItem(currentId);
    },
    [lookupKingdom],
  );

  /**
   * Add a page of children (fetched at `offset`) to a parent node without
   * rebuilding the tree (mutates nodesRef)
   */
  const addChildrenToNodes = useCallback(
    (parentId: string, offset: number, page: TaxonChildrenPage) => {
      const nodes = nodesRef.current;
      const parent = nodes.get(parentId);
      if (!parent) return;

      parent.childrenLoaded = true;
      // A page that lands late (e.g. a background first page after the user
      // already paged further) mustn't rewind the cursor.
      const next = offset + TAXON_CHILDREN_PAGE_SIZE;
      if (next >= parent.nextChildOffset) {
        parent.nextChildOffset = next;
        parent.hasMoreChildren = page.hasMore;
      }
      for (const child of page.children) {
        const childId = nodeId(parent.kingdom, child.scientificName);
        if (!parent.childIds.includes(childId)) {
          parent.childIds.push(childId);
        }
        if (!nodes.has(childId)) {
          nodes.set(
            childId,
            newNode(childId, child.scientificName, child.rank, parent.kingdom, child.commonName),
          );
        }
      }
    },
    [],
  );

  /** Find the root (a node with no parent) and rebuild treeItems from it */
  const rebuildTreeFromRoot = useCallback(() => {
    const nodes = nodesRef.current;
    const allChildIds = new Set<string>();
    for (const n of nodes.values()) {
      for (const cid of n.childIds) allChildIds.add(cid);
    }
    for (const n of nodes.values()) {
      if (!allChildIds.has(n.id)) {
        setTreeItems(buildItems(n.id, nodes));
        return;
      }
    }
  }, []);

  /** Merge a lazily-loaded page of children into the tree (single-parent convenience) */
  const mergeChildren = useCallback(
    (parentId: string, offset: number, page: TaxonChildrenPage) => {
      addChildrenToNodes(parentId, offset, page);
      rebuildTreeFromRoot();
    },
    [addChildrenToNodes, rebuildTreeFromRoot],
  );

  // When the taxon read resolves, merge it into the tree and lazily backfill
  // each ancestor's children (aunts/uncles) in the background. The taxon +
  // observations fetches themselves are handled by the read hooks above.
  useEffect(() => {
    if (!taxon) return;

    // Guard against a stale invocation (e.g. StrictMode double-fire, or rapid
    // navigation) backfilling the tree after the taxon has already changed.
    let cancelled = false;

    mergeIntoTree(taxon);

    // Fetch the first page of children of each ancestor in parallel so the
    // tree shows aunts/uncles (and direct siblings of the current taxon)
    // without waiting for user interaction, plus the current taxon's own
    // (the detail only previews them). Nodes already paged in are skipped.
    // Runs in the background — don't await.
    const k = taxon.kingdom || lookupKingdom || "";
    const targets = [
      ...(taxon.ancestors ?? []).map((a) => {
        const isKingdom = a.rank === "kingdom";
        // Kingdom-rank ancestors are looked up with their own name as the kingdom param
        return {
          id: isKingdom ? a.name : nodeId(k, a.name),
          kingdom: isKingdom ? a.name : k,
          name: a.name,
        };
      }),
      { id: nodeId(k, taxon.scientificName), kingdom: k, name: taxon.scientificName },
    ].filter((t) => !nodesRef.current.get(t.id)?.childrenLoaded);
    if (targets.length > 0) {
      Promise.all(
        targets.map(async (t) => {
          try {
            return { id: t.id, page: await fetchTaxonChildren(t.kingdom, t.name) };
          } catch {
            return null;
          }
        }),
      ).then((settled) => {
        if (cancelled) return;
        for (const entry of settled) {
          if (entry) addChildrenToNodes(entry.id, 0, entry.page);
        }
        rebuildTreeFromRoot();
      });
    }

    return () => {
      cancelled = true;
    };
  }, [taxon, lookupKingdom, mergeIntoTree, addChildrenToNodes, rebuildTreeFromRoot]);

  const handleBack = () => {
    if (window.history.length > 1) {
      navigate(-1);
    } else {
      navigate("/");
    }
  };

  const loadMoreObservations = () => {
    if (!hasMore || loadingMore) return;
    void occurrencesQuery.fetchNextPage();
  };

  /** Fetch the next page of a parent's children (the "Show more" item). */
  const loadMoreChildren = async (parentId: string) => {
    const node = nodesRef.current.get(parentId);
    if (!node || !node.hasMoreChildren || loadingNodeId) return;
    const offset = node.nextChildOffset;
    setLoadingNodeId(parentId + LOAD_MORE_SUFFIX);
    try {
      mergeChildren(parentId, offset, await fetchTaxonChildren(node.kingdom, node.name, offset));
    } catch {
      // Leave "Show more" in place so the user can retry.
    }
    setLoadingNodeId(null);
  };

  const handleTreeSelect = (id: string) => {
    // Freeze the tree while a load is in progress so users can't start a
    // second navigation mid-fetch.
    if (loading) return;
    if (id.endsWith(LOAD_MORE_SUFFIX)) {
      void loadMoreChildren(id.slice(0, -LOAD_MORE_SUFFIX.length));
      return;
    }
    const node = nodesRef.current.get(id);
    if (!node) return;
    setMobileTreeOpen(false);
    const url = buildTaxonUrl(node.name, node.kingdom, node.rank);
    if (url) navigate(url);
  };

  const handleTreeExpansionToggle = async (id: string, isExpanded: boolean) => {
    if (loading) return;
    if (!isExpanded) return;
    const node = nodesRef.current.get(id);
    if (!node || node.childrenLoaded) return;

    setLoadingNodeId(id);
    try {
      mergeChildren(id, 0, await fetchTaxonChildren(node.kingdom, node.name));
    } catch {
      // Mark as loaded even on error to avoid retrying
      node.childrenLoaded = true;
    }
    setLoadingNodeId(null);
  };

  const treePanelProps = {
    items: treeItems,
    expandedItems,
    selectedItems: selectedItem,
    loadingNodeId,
    thumbnails: treeThumbnails,
    disabled: loading,
    onExpandedItemsChange: setExpandedItems,
    onSelectedItemsChange: handleTreeSelect,
    onItemExpansionToggle: handleTreeExpansionToggle,
    onSearchNavigate: () => setMobileTreeOpen(false),
  };

  // Only show the skeleton on the very first load. On subsequent navigations
  // we keep the current taxon visible until the new one is fully loaded, so
  // the detail panel transitions smoothly instead of flashing empty.
  if (loading && !taxon) {
    return (
      <Box sx={{ display: "flex", height: "100%", overflow: "hidden" }}>
        <Box
          sx={{
            width: TREE_WIDTH,
            minWidth: TREE_WIDTH,
            borderRight: 1,
            borderColor: "divider",
            display: { xs: "none", md: "block" },
          }}
        />
        <Box sx={{ flex: 1, overflow: "auto" }}>
          <TaxonDetailSkeleton />
        </Box>
      </Box>
    );
  }

  if (error || !taxon) {
    return (
      <FullPageStatus
        icon={<SearchOffIcon />}
        title="Taxon not found"
        description={error || "It may have been removed, or the link you followed is incorrect."}
        actions={
          <Button variant="outlined" onClick={handleBack} sx={fullPageStatusSecondaryActionSx}>
            Go Back
          </Button>
        }
      />
    );
  }

  return (
    <Box sx={{ display: "flex", height: "100%", overflow: "hidden" }}>
      {/* Desktop Tree */}
      <Box
        sx={{
          width: TREE_WIDTH,
          minWidth: TREE_WIDTH,
          borderRight: 1,
          borderColor: "divider",
          overflow: "auto",
          display: { xs: "none", md: "block" },
        }}
      >
        <TaxonTreePanel {...treePanelProps} />
      </Box>

      {/* Mobile Tree Drawer */}
      <Drawer
        anchor="left"
        open={mobileTreeOpen}
        onClose={() => setMobileTreeOpen(false)}
        sx={{ display: { md: "none" } }}
        slotProps={{ paper: { sx: { width: TREE_WIDTH } } }}
      >
        <TaxonTreePanel {...treePanelProps} />
      </Drawer>

      {/* Detail Panel */}
      <TaxonDetailPanel
        taxon={taxon}
        heroUrl={heroUrl}
        observations={observations}
        hasMore={hasMore}
        loadingMore={loadingMore}
        loading={loading}
        onLoadMore={loadMoreObservations}
        onBack={handleBack}
        onToggleTree={() => setMobileTreeOpen(true)}
      />
    </Box>
  );
}
