import { Box, Button, Stack, Chip, Tooltip } from "@mui/material";
import CheckIcon from "@mui/icons-material/Check";
import HistoryIcon from "@mui/icons-material/History";
import type { EvidenceField } from "../../bindings/EvidenceField";
import type { Identification } from "../../services/types";
import { useFormSubmit } from "../../hooks/useFormSubmit";
import { TaxonLink } from "../common/TaxonLink";
import { Section, SectionHeader, sectionIconSx } from "../common/Section";
import { RecordListItem } from "../common/RecordListItem";
import { CountChip } from "../common/CountChip";
import { EmptyState } from "../common/EmptyState";

const EVIDENCE_LABELS: Record<EvidenceField, string> = {
  eventDate: "date",
  location: "location",
  organismQuantity: "quantity",
  photos: "photos",
};

/** What changed, as a sentence: "Date and location changed after this ID". */
function changedAfterId(fields: EvidenceField[]): string {
  const list = new Intl.ListFormat("en").format(fields.map((field) => EVIDENCE_LABELS[field]));
  return `${list.charAt(0).toUpperCase()}${list.slice(1)} changed after this ID`;
}

/** Reposts the user's own identification against the observation as it is now. */
function StillAgreeButton({ onReconfirm }: { onReconfirm: () => Promise<unknown> }) {
  const { isSubmitting, handleSubmit } = useFormSubmit(onReconfirm, {
    successMessage: "Your identification has been reconfirmed!",
  });
  return (
    <Button
      variant="outlined"
      size="small"
      startIcon={<CheckIcon />}
      onClick={handleSubmit}
      disabled={isSubmitting}
      sx={{ mt: 1 }}
    >
      Still agree
    </Button>
  );
}

export interface IdentificationHistoryProps {
  identifications: Identification[];
  /** Fallback kingdom to use if identification doesn't have kingdom data */
  kingdom?: string | undefined;
  /** DID of the observation's creator, used to show "Observer's ID" badge */
  observerDid?: string | undefined;
  /** Optional content rendered at the bottom of the panel (e.g. login prompt, add ID form) */
  footer?: React.ReactNode | undefined;
  /** Current user's DID, used to show delete button on own identifications */
  currentUserDid?: string | undefined;
  /** Called when an identification is deleted */
  onDeleteIdentification?: ((uri: string) => Promise<void>) | undefined;
  /** Called when the user still agrees with their own identification after the observation was edited */
  onReconfirmIdentification?: ((identification: Identification) => Promise<unknown>) | undefined;
}

export function IdentificationHistory({
  identifications,
  kingdom,
  observerDid,
  footer,
  currentUserDid,
  onDeleteIdentification,
  onReconfirmIdentification,
}: IdentificationHistoryProps) {
  // Sort oldest first
  const sortedIds = [...identifications].sort(
    (a, b) => new Date(a.date_identified).getTime() - new Date(b.date_identified).getTime(),
  );

  // Build set of superseded identification URIs (user has a newer ID)
  const supersededUris = new Set<string>();
  const latestByUser = new Map<string, Identification>();
  for (const id of sortedIds) {
    const existing = latestByUser.get(id.did);
    if (
      !existing ||
      new Date(id.date_identified).getTime() > new Date(existing.date_identified).getTime()
    ) {
      if (existing) supersededUris.add(existing.uri);
      latestByUser.set(id.did, id);
    } else {
      supersededUris.add(id.uri);
    }
  }

  // Find the observer's earliest (first) identification for the "Observer's ID" badge
  const observerFirstIdUri = observerDid
    ? sortedIds.find((id) => id.did === observerDid)?.uri
    : undefined;

  return (
    <Section>
      <SectionHeader
        icon={<HistoryIcon sx={sectionIconSx} />}
        title="Identification History"
        sx={{ mb: 2 }}
        {...(sortedIds.length > 0
          ? {
              trailing: <CountChip count={sortedIds.length} />,
            }
          : {})}
      />
      {sortedIds.length === 0 ? (
        <EmptyState
          message="No identifications yet. Be the first to suggest an ID!"
          p={0}
          sx={{ textAlign: "left" }}
        />
      ) : (
        <Stack spacing={2}>
          {sortedIds.map((id) => {
            const isSuperseded = supersededUris.has(id.uri);
            const changedSinceId = id.changedSinceId ?? [];
            const isOutdated = !isSuperseded && changedSinceId.length > 0;
            const isOwn = !!currentUserDid && id.did === currentUserDid;
            return (
              <RecordListItem
                key={id.uri}
                actor={id.identifier ?? {}}
                linkDid={id.identifier?.did || id.did}
                date={new Date(id.date_identified)}
                atUri={id.uri}
                borderColor={isSuperseded ? "text.disabled" : "primary.main"}
                opacity={isSuperseded ? 0.5 : 1}
                {...(isOwn && onDeleteIdentification
                  ? { onDelete: () => onDeleteIdentification(id.uri) }
                  : {})}
                badges={
                  <>
                    {id.uri === observerFirstIdUri && (
                      <Chip label="Observer's ID" size="small" color="info" variant="outlined" />
                    )}
                    {isSuperseded && <Chip label="Superseded" size="small" variant="outlined" />}
                    {isOutdated && (
                      <Tooltip
                        title={changedAfterId(changedSinceId)}
                        describeChild
                        enterTouchDelay={0}
                        leaveTouchDelay={4000}
                      >
                        <Chip
                          label="Observation edited since"
                          size="small"
                          color="warning"
                          variant="outlined"
                          tabIndex={0}
                        />
                      </Tooltip>
                    )}
                  </>
                }
                belowName={
                  <>
                    <Box sx={{ mt: 0.5, textDecoration: isSuperseded ? "line-through" : "none" }}>
                      <TaxonLink
                        name={id.scientific_name}
                        kingdom={id.kingdom || kingdom}
                        rank={id.taxon_rank}
                        taxonId={id.taxon_id}
                      />
                    </Box>
                    {isOutdated && isOwn && onReconfirmIdentification && (
                      <StillAgreeButton onReconfirm={() => onReconfirmIdentification(id)} />
                    )}
                  </>
                }
              />
            );
          })}
        </Stack>
      )}
      {footer}
    </Section>
  );
}
