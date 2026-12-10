// Which of a taxon's names leads wherever both are shown: the common name
// (the default) or the scientific one (#1026). People recognize a common name
// faster, but naturalists differ on this, so it's a preference.
import { createContext, useCallback, useContext, useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import { useAppSelector } from "../store";
import { useUserPreferences } from "./query/hooks";
import { useUpdatePreferences } from "./query/mutations";

/** One of a taxon's names, and whether it is the scientific one (which may be
 * italic, by rank) rather than a common name (never italic). */
export interface TaxonNamePart {
  text: string;
  scientific: boolean;
}

export interface OrderedTaxonNames {
  primary: TaxonNamePart;
  /** Absent when the taxon has no common name. */
  secondary?: TaxonNamePart;
}

/**
 * A taxon's names in display order. Without a common name the scientific name
 * leads whatever the preference, so every row still has a primary line.
 */
export function orderTaxonNames(
  scientificName: string,
  commonName: string | null | undefined,
  scientificNameFirst: boolean,
): OrderedTaxonNames {
  const scientific = { text: scientificName, scientific: true };
  if (!commonName) return { primary: scientific };
  const common = { text: commonName, scientific: false };
  return scientificNameFirst
    ? { primary: scientific, secondary: common }
    : { primary: common, secondary: scientific };
}

interface TaxonNameOrder {
  scientificNameFirst: boolean;
  setScientificNameFirst: (value: boolean) => void;
}

/**
 * Defaults to common name first, so a view rendered without the provider (a
 * test, a story) shows the default order. Stories can provide a value to show
 * the other one.
 */
export const TaxonNameOrderContext = createContext<TaxonNameOrder>({
  scientificNameFirst: false,
  setScientificNameFirst: () => undefined,
});

export function useTaxonNameOrder(): TaxonNameOrder {
  return useContext(TaxonNameOrderContext);
}

/** A taxon's names in the viewer's preferred order. */
export function useOrderedTaxonNames(
  scientificName: string,
  commonName: string | null | undefined,
): OrderedTaxonNames {
  const { scientificNameFirst } = useTaxonNameOrder();
  return orderTaxonNames(scientificName, commonName, scientificNameFirst);
}

const STORAGE_KEY = "observing-scientific-name-first";

function getStored(): boolean {
  try {
    return localStorage.getItem(STORAGE_KEY) === "true";
  } catch {
    return false;
  }
}

function setStored(value: boolean): void {
  try {
    localStorage.setItem(STORAGE_KEY, String(value));
  } catch {
    // Storage disabled (private mode): the choice lasts until reload.
  }
}

/**
 * Holds the viewer's name order. Like the basemap, the choice is kept in
 * localStorage (so it works signed out and survives reloads) and, when signed
 * in, saved to the user's preferences so it follows them across devices; the
 * saved value wins once it loads. Mount inside the Redux and query providers.
 */
export function TaxonNameOrderProvider({ children }: { children: ReactNode }) {
  const isAuthenticated = useAppSelector((s) => s.auth.user !== null);
  const { data: prefs } = useUserPreferences();
  const updatePrefs = useUpdatePreferences();
  const [local, setLocal] = useState(getStored);

  // Other tabs' changes.
  useEffect(() => {
    const sync = (e: StorageEvent) => {
      if (e.key === STORAGE_KEY) setLocal(getStored());
    };
    window.addEventListener("storage", sync);
    return () => window.removeEventListener("storage", sync);
  }, []);

  const saved = isAuthenticated ? (prefs?.scientificNameFirst ?? undefined) : undefined;
  useEffect(() => {
    if (saved !== undefined) {
      setStored(saved);
      setLocal(saved);
    }
  }, [saved]);

  const { mutate } = updatePrefs;
  const setScientificNameFirst = useCallback(
    (value: boolean) => {
      setStored(value);
      setLocal(value);
      if (isAuthenticated) mutate({ scientificNameFirst: value });
    },
    [isAuthenticated, mutate],
  );

  const scientificNameFirst = saved ?? local;
  const value = useMemo(
    () => ({ scientificNameFirst, setScientificNameFirst }),
    [scientificNameFirst, setScientificNameFirst],
  );
  return <TaxonNameOrderContext.Provider value={value}>{children}</TaxonNameOrderContext.Provider>;
}
