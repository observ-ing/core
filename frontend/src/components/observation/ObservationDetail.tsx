import { lazy, Suspense, useState } from "react";
import { useParams, useNavigate } from "react-router-dom";
import {
  Box,
  Container,
  Divider,
  Typography,
  Button,
  Stack,
  IconButton,
  ButtonBase,
  List,
} from "@mui/material";
import ArrowBackIcon from "@mui/icons-material/ArrowBack";
import InfoOutlinedIcon from "@mui/icons-material/InfoOutlined";
import MyLocationIcon from "@mui/icons-material/MyLocation";
import NotesIcon from "@mui/icons-material/Notes";
import NumbersIcon from "@mui/icons-material/Numbers";
import EventNoteIcon from "@mui/icons-material/EventNote";
import SearchOffIcon from "@mui/icons-material/SearchOff";
import { getImageUrl } from "../../services/api";
import { useAppSelector, useAppDispatch } from "../../store";
import { usePageTitle } from "../../hooks/usePageTitle";
import { detailHeaderSx, coverImageSx, thumbnailFrameSx } from "../common/layoutSx";
import { DetailHeaderTitle } from "../common/DetailHeaderTitle";
import { useToast } from "../../hooks/useToast";
import { useInatCrosspost } from "../../hooks/useInatCrosspost";
import { useObservation } from "../../lib/query/hooks";
import { useLike, useDeleteIdentification } from "../../lib/query/mutations";
import { openDeleteConfirm, openDuplicateModal, openEditModal } from "../../store/uiSlice";
import { checkAuth } from "../../store/authSlice";
import { LikeButton } from "../common/LikeButton";
import { IdentificationPanel } from "../identification/IdentificationPanel";
import { IdentificationHistory } from "../identification/IdentificationHistory";
import { CommentSection } from "../comment/CommentSection";
import { TaxonLink, shouldItalicizeTaxonName, taxonNamePartFontStyle } from "../common/TaxonLink";
import { ObservationDetailSkeleton } from "./ObservationDetailSkeleton";
import {
  OBSERVATION_CONTENT_SX,
  OBSERVATION_HEADER_DIVIDER_SX,
  OBSERVATION_OBSERVER_ROW_SX,
  OBSERVATION_PHOTO_LICENSE_SX,
  OBSERVATION_PHOTO_MAX_HEIGHT,
  OBSERVATION_PHOTO_RADIUS,
  OBSERVATION_PHOTO_STAGE_SX,
  OBSERVATION_SECTION_SPACING,
  OBSERVATION_SPECIES_HEADER_SX,
} from "./observationLayout";
import { PhotoLightbox } from "./PhotoLightbox";
import { DataQualitySection } from "./DataQualitySection";
import { ExternalRecordsItem } from "./ExternalRecordsItem";
import { UserCard } from "../common/UserCard";
import { Section, SectionHeader, sectionIconSx } from "../common/Section";
import { DetailListItem, detailIconSx } from "../common/DetailListItem";
import { RecordOverflowMenu } from "../common/RecordOverflowMenu";
import { CenteredSpinner } from "../common/CenteredSpinner";
import { FullPageStatus } from "../common/FullPageStatus";
import { fullPageStatusSecondaryActionSx } from "../common/layoutSx";
import { formatEventDate, buildOccurrenceAtUri, getErrorMessage } from "../../lib/utils";
import { getLicenseLabel } from "../../lib/licenses";
import { orderTaxonNames, useTaxonNameOrder } from "../../lib/taxonNames";

// Lazy so maplibre-gl is split into its own chunk, loaded only when an
// observation actually has a location to map.
const LocationMap = lazy(() =>
  import("../map/LocationMap").then((m) => ({ default: m.LocationMap })),
);

/** Remarks are free prose: keep the author's line breaks and wrap long words. */
const remarkSx = { whiteSpace: "pre-wrap", overflowWrap: "anywhere" } as const;

export function ObservationDetail() {
  const { did, rkey } = useParams<{ did: string; rkey: string }>();
  const navigate = useNavigate();
  const dispatch = useAppDispatch();
  const toast = useToast();
  const user = useAppSelector((state) => state.auth.user);
  const { scientificNameFirst } = useTaxonNameOrder();

  const [activeImageIndex, setActiveImageIndex] = useState(0);
  const [lightboxOpen, setLightboxOpen] = useState(false);

  // Reconstruct AT URI from route params
  const atUri = did && rkey ? buildOccurrenceAtUri(did, rkey) : null;

  const obsQuery = useObservation(atUri ?? undefined);
  const observation = obsQuery.data?.occurrence ?? null;
  const identifications = obsQuery.data?.identifications ?? [];
  const comments = obsQuery.data?.comments ?? [];
  const loading = obsQuery.isLoading;

  // Like state is sourced from the cached occurrence; the optimistic mutation
  // patches it in place (and across every other cache that holds it).
  const liked = observation?.viewerHasLiked ?? false;
  const likeCount = observation?.likeCount ?? 0;
  const like = useLike();
  // Waits for the ingester to drop the identification, then refetches the
  // detail so the removed row disappears.
  const deleteId = useDeleteIdentification();
  const crosspost = useInatCrosspost(observation, user?.did);

  usePageTitle(
    observation?.communityId || observation?.effectiveTaxonomy?.scientificName || "Observation",
  );

  const handleBack = () => {
    if (window.history.length > 1) {
      navigate(-1);
    } else {
      navigate("/");
    }
  };

  if (loading) {
    return (
      <Box sx={{ flex: 1, overflow: "auto" }}>
        <Container
          maxWidth="md"
          disableGutters
          sx={{
            minHeight: "100%",
            display: "flex",
            flexDirection: "column",
            bgcolor: "background.paper",
          }}
        >
          <ObservationDetailSkeleton />
        </Container>
      </Box>
    );
  }

  if (!observation) {
    return (
      <Box sx={{ flex: 1, overflow: "auto" }}>
        <FullPageStatus
          icon={<SearchOffIcon />}
          title={atUri ? "Observation not found" : "No observation URI provided"}
          description="It may have been deleted, or the link you followed is incorrect."
          actions={
            <Button variant="outlined" onClick={handleBack} sx={fullPageStatusSecondaryActionSx}>
              Go Back
            </Button>
          }
        />
      </Box>
    );
  }

  const taxonomy = observation.effectiveTaxonomy;

  const species = observation.communityId || taxonomy?.scientificName || undefined;
  const names = species
    ? {
        scientificName: species,
        ...orderTaxonNames(species, taxonomy?.vernacularName, scientificNameFirst),
      }
    : undefined;

  const activeImage = observation.images[activeImageIndex];

  // Check if current user owns this observation
  const isOwner = user?.did === observation.observer.did;

  return (
    <Box sx={{ flex: 1, overflow: "auto" }}>
      <Container
        maxWidth="md"
        disableGutters
        sx={{
          minHeight: "100%",
          display: "flex",
          flexDirection: "column",
          bgcolor: "background.paper",
        }}
      >
        {/* Header */}
        <Box sx={detailHeaderSx}>
          <IconButton onClick={handleBack} aria-label="Back" sx={{ mr: 1 }}>
            <ArrowBackIcon />
          </IconButton>
          <DetailHeaderTitle>Observation</DetailHeaderTitle>
          <Box sx={{ ml: "auto" }}>
            <RecordOverflowMenu
              atUri={observation.uri}
              {...(isOwner
                ? {
                    onEdit: () => {
                      dispatch(openEditModal(observation));
                    },
                    onDuplicate: () => {
                      dispatch(openDuplicateModal(observation));
                    },
                    onDelete: () => {
                      dispatch(openDeleteConfirm(observation));
                    },
                  }
                : {})}
            />
          </Box>
        </Box>

        {/* Identity header: species, then observer + date with the like
            control — so what / who / when read as a single block. A divider
            keeps the taxa title visually distinct from the attribution row. */}
        <Box sx={OBSERVATION_SPECIES_HEADER_SX}>
          {names ? (
            <TaxonLink
              name={names.scientificName}
              label={names.primary.text}
              italic={
                names.primary.scientific &&
                shouldItalicizeTaxonName(names.scientificName, taxonomy?.rank)
              }
              kingdom={taxonomy?.kingdom}
              rank={taxonomy?.rank}
              taxonId={taxonomy?.taxonId}
            />
          ) : (
            <Typography variant="h5" sx={{ fontStyle: "italic", color: "text.secondary" }}>
              Unidentified
            </Typography>
          )}
          {names?.secondary && (
            <Typography
              variant="body1"
              sx={{
                color: "text.secondary",
                fontStyle: taxonNamePartFontStyle(names.secondary, taxonomy?.rank),
              }}
            >
              {names.secondary.text}
            </Typography>
          )}
        </Box>

        <Divider sx={OBSERVATION_HEADER_DIVIDER_SX} />

        <Stack direction="row" spacing={1} sx={OBSERVATION_OBSERVER_ROW_SX}>
          <UserCard
            actor={observation.observer}
            avatarSize={44}
            spacing={1.5}
            link
            showHandle
            sx={{ flex: 1, minWidth: 0 }}
            belowName={
              <Typography variant="caption" sx={{ color: "text.secondary" }}>
                {observation.eventDate
                  ? `Observed ${formatEventDate(observation.eventDate)}`
                  : "Date not recorded"}
              </Typography>
            }
          />
          <LikeButton
            liked={liked}
            count={likeCount}
            loggedOut={!user}
            onToggle={() =>
              like.mutate({ uri: observation.uri, cid: observation.cid, liked: !liked })
            }
          />
        </Stack>

        {/* Images */}
        {activeImage && (
          <Box sx={OBSERVATION_PHOTO_STAGE_SX}>
            <ButtonBase
              onClick={() => setLightboxOpen(true)}
              aria-label="Enlarge photo"
              sx={{
                display: "block",
                width: "100%",
                borderRadius: OBSERVATION_PHOTO_RADIUS,
                overflow: "hidden",
                cursor: "zoom-in",
              }}
            >
              <Box
                component="img"
                src={getImageUrl(activeImage.url)}
                alt={species || "Observation photo"}
                sx={{
                  width: "100%",
                  maxHeight: OBSERVATION_PHOTO_MAX_HEIGHT,
                  objectFit: "contain",
                  display: "block",
                  boxShadow: (theme) => ({ xs: "none", sm: theme.palette.cardShadow["photo"] }),
                }}
              />
            </ButtonBase>
            {activeImage.license && (
              <Typography
                variant="caption"
                sx={{
                  ...OBSERVATION_PHOTO_LICENSE_SX,
                  color: (theme) => theme.palette.overlay["caption"],
                }}
              >
                License: {getLicenseLabel(activeImage.license)}
              </Typography>
            )}
            {observation.images.length > 1 && (
              <Stack direction="row" spacing={1} sx={{ p: 1, justifyContent: "center" }}>
                {observation.images.map((img, idx) => (
                  <ButtonBase
                    key={img.url}
                    onClick={() => setActiveImageIndex(idx)}
                    sx={{
                      width: 60,
                      height: 60,
                      border: 2,
                      borderColor: idx === activeImageIndex ? "primary.main" : "divider",
                      ...thumbnailFrameSx,
                    }}
                  >
                    <Box
                      component="img"
                      src={getImageUrl(img.url)}
                      alt={`Photo ${idx + 1}`}
                      sx={coverImageSx}
                    />
                  </ButtonBase>
                ))}
              </Stack>
            )}
          </Box>
        )}

        {/* Content: a uniform vertical stack of peer sections. */}
        <Box sx={OBSERVATION_CONTENT_SX}>
          <Stack spacing={OBSERVATION_SECTION_SPACING}>
            {/* Details */}
            <Section>
              <SectionHeader
                icon={<InfoOutlinedIcon sx={sectionIconSx} />}
                title="Details"
                sx={{ mb: 1.5 }}
              />
              <List disablePadding>
                {observation.organismQuantity && (
                  <DetailListItem
                    icon={<NumbersIcon sx={detailIconSx} />}
                    primary="Quantity"
                    secondary={
                      <>
                        {observation.organismQuantity}
                        {observation.organismQuantityType && (
                          <Typography
                            component="span"
                            variant="body2"
                            sx={{ color: "text.disabled" }}
                          >
                            {" "}
                            ({observation.organismQuantityType.replace(/-/g, " ")})
                          </Typography>
                        )}
                      </>
                    }
                  />
                )}

                {observation.occurrenceRemarks && (
                  <DetailListItem
                    icon={<NotesIcon sx={detailIconSx} />}
                    primary="Notes"
                    secondary={<Box sx={remarkSx}>{observation.occurrenceRemarks}</Box>}
                  />
                )}

                {observation.eventRemarks && (
                  <DetailListItem
                    icon={<EventNoteIcon sx={detailIconSx} />}
                    primary="Notes on the time and place"
                    secondary={<Box sx={remarkSx}>{observation.eventRemarks}</Box>}
                  />
                )}

                {/* Defaulted: an occurrence served by an appview older than
                    this field — or replayed from a cache written before it —
                    has no `externalRecords` at all, and a missing array must
                    not take the whole page down. */}
                <ExternalRecordsItem
                  records={observation.externalRecords ?? []}
                  crosspost={crosspost}
                />

                <DetailListItem
                  icon={<MyLocationIcon sx={detailIconSx} />}
                  primary="Coordinates"
                  secondary={
                    observation.location ? (
                      <>
                        {observation.location.latitude.toFixed(5)},{" "}
                        {observation.location.longitude.toFixed(5)}
                        {observation.location.uncertaintyMeters && (
                          <Typography
                            component="span"
                            variant="body2"
                            sx={{
                              color: "text.disabled",
                            }}
                          >
                            {" "}
                            (±{observation.location.uncertaintyMeters}m)
                          </Typography>
                        )}
                      </>
                    ) : (
                      "—"
                    )
                  }
                />
                {observation.location && (
                  <Box sx={{ mt: 1 }}>
                    <Suspense fallback={<CenteredSpinner sx={{ height: 180 }} />}>
                      <LocationMap
                        latitude={observation.location.latitude}
                        longitude={observation.location.longitude}
                        uncertaintyMeters={observation.location.uncertaintyMeters}
                      />
                    </Suspense>
                  </Box>
                )}
              </List>
            </Section>

            {/* Data Quality */}
            <DataQualitySection issues={observation.qualityIssues} />

            {/* Identification History */}
            <IdentificationHistory
              identifications={identifications}
              kingdom={taxonomy?.kingdom}
              currentUserDid={user?.did}
              onDeleteIdentification={async (uri) => {
                if (!atUri) return;
                try {
                  await deleteId.mutateAsync({ uri, occurrenceUri: atUri });
                  toast.success("Identification deleted");
                } catch (error) {
                  const message = getErrorMessage(error, "Failed to delete identification");
                  toast.error(message);
                  if (message.includes("Session expired")) {
                    dispatch(checkAuth());
                  }
                  throw error;
                }
              }}
              observerDid={observation.observer.did}
              footer={
                user ? (
                  <IdentificationPanel
                    observation={{
                      uri: observation.uri,
                      cid: observation.cid,
                      scientificName: taxonomy?.scientificName,
                      communityId: observation.communityId,
                      kingdom: taxonomy?.kingdom,
                      rank: taxonomy?.rank,
                      taxonId: taxonomy?.taxonId,
                    }}
                    imageUrl={
                      observation.images[0] != null
                        ? getImageUrl(observation.images[0].url)
                        : undefined
                    }
                    latitude={observation.location?.latitude}
                    longitude={observation.location?.longitude}
                  />
                ) : (
                  <Typography
                    variant="body2"
                    sx={{
                      color: "text.secondary",
                      mt: 2,
                      textAlign: "center",
                    }}
                  >
                    Log in to add an identification
                  </Typography>
                )
              }
            />

            {/* Discussion / Comments */}
            <CommentSection
              observationUri={observation.uri}
              observationCid={observation.cid}
              comments={comments}
            />
          </Stack>
        </Box>
      </Container>

      {activeImage && (
        <PhotoLightbox
          open={lightboxOpen}
          onClose={() => setLightboxOpen(false)}
          src={getImageUrl(activeImage.url)}
          alt={species || "Observation photo"}
          license={activeImage.license}
        />
      )}
    </Box>
  );
}
