<!-- SPDX-License-Identifier: AGPL-3.0-only -->

# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.9.0] - 2026-12-26

### Changed

- Validation holds objects to DICOM 2026e, the current edition. Reports and
  `requirements --json` carry `dicom_edition`, and `DICOM_EDITION` exports it.
  `scripts/generate-iod-tables.py --fetch` falls back to NEMA's `current/`
  sources while an edition has no versioned DocBook; the pinned digests still
  decide what is parsed.
- **Breaking:** check names, rule sets and the core profile no longer carry
  the edition, so a new edition changes what is checked, not what it is
  called. Checks are `intrinsic-wsi-dicom-<family>`, `--profile core-2026c` is
  `--profile core` (`ValidationProfile::Core`), and reports declare rule sets
  `wsi-dicom-general-v4` and `wsi-dicom-core-profile-v5`. An edition-named
  profile is rejected with the name of its replacement.
- Version 0.9.0 is offered under AGPL-3.0-only, with a
  separately negotiated commercial license available from Frames. Previously
  released versions retain their MIT/Apache-2.0 licenses. Release archives
  include the AGPL text, commercial licensing contact, and retained permissive
  notices.
- Source tiles follow the raw tile contract of
  [wsi-rs#27](https://github.com/frames-sg/wsi-rs/issues/27). A raw tile is
  copied, or transcoded in the compressed domain, only when its encoded image
  is exactly the output frame with the tile at its origin. JPEG crops that
  start at an earlier MCU boundary, and tiles cut from a larger stored JPEG,
  JPEG 2000 codestream or JPEG XR subblock, are decoded instead. A DICOM edge
  frame, or a padded TIFF edge tile whose stored image is the full tile, still
  fills a TILED_FULL edge frame whole. Tiles of irregular tile maps (Ventana,
  MIRAX, Zeiss ZVI) stand for frames only on a frame-sized grid without offsets
  or overlaps.
- A TIFF JPEG tile whose stored image is smaller than its tile, which wsi-rs
  reads only decoded and padded, is re-encoded under `pixel_reencode` and keeps
  its source JPEG stage in the lossy history. A TIFF JPEG 2000 codestream
  smaller than its tile, which wsi-rs cannot decode, fails the export naming the
  tile.
- MONOCHROME1 source frames, which VL Whole Slide Microscopy does not admit,
  are decoded instead of being copied as MONOCHROME2. Frames with fewer
  significant bits than they occupy (DICOM Bits Stored 12 of 16) are decoded
  instead of being copied under Bits Stored equal to Bits Allocated.
- A raw read that wsi-rs refuses for memory takes the decode route, like one
  refused for want of stored bytes. PNG and BMP sources count as lossless.
- Updates to annotations 0.2.2. Its `format_dicom_decimal` formats the
  writer's Decimal String values, so both crates write the same strings.
- The exporter uses wsi-rs 0.9.3 and J2K 0.15.1. JPEG XR decoding through
  JXR 0.6.0 shares the same `j2k-core` as the other codecs.
- The reader can recover JPEG pixels when extra bytes follow the last MCU.
  Lossless raw crops still use strict JPEG decoding. PackBits-compressed
  TIFF tiles and strips count as lossless storage during export.
- Intrinsic diagnostics withhold the Value of an Attribute that the PS3.15 Table E.1-1
  Basic Profile removes or replaces (actions D, Z, X, U and their combinations),
  nor identifying values inside such Sequences or SR Content Items. A message
  gives the Value's length, and for a bad character its position and class.
  SOP Class and Transfer Syntax UIDs remain visible. External-validator
  diagnostic lines naming an identifying Attribute and their continuations
  are withheld before they enter reports. DICOMweb reports withhold identifying
  UIDs and server-provided URI references and Warning header text.

### Added

- Opt-in convention profiles: `validate --conventions wg26,ihe-dpia,ihe-dpia-pyramid,ihe-dpia-jpeg,ihe-dpia-complete,interop`
  (`ValidationOptions::conventions`). `wg26` holds objects and sets to the
  DICOM WG-26 2026 connectathon requirements and the nine checks of
  `dciodvfy -profile WG26SP2025`. DPIA 1.5 exposes the Appendix B, pyramid,
  JPEG and acquisition completion checks separately. The pyramid option
  requires a shared WSI frame type. Previous draft selectors still work.
  `interop` lists advisories for what named
  viewers, archives and converters reject. Results are `convention-<profile>-<topic>`
  checks and advisories in the report's `conventions`, each citing its
  source, and never make validation fail. Conflicts between sources and DICOM
  are advisories. `requirements --json` lists them under `conventions`
  (`convention_catalog()`).
- `validate-json` and `dicomweb` run the convention profiles too, and
  `--fail-on-conventions` (`ValidationOptions::fail_on_conventions`) lets CI
  fail on a failed convention check; advisories never fail.
- `wsi-dicom validate-json` (`validate_dicom_json_path`) holds a DICOM JSON
  document, such as a saved Retrieve Metadata response, to PS3.18 Annex F and
  each Data Set to the checks of a file; checks that need Pixel Data, the
  encoded bytes or the File Meta Information say so, a check whose verdict
  depends on a Transfer Syntax the Metadata does not name is reported as
  undecidable, and `--fetch-bulkdata` retrieves BulkDataURI Values.
  `wsi-dicom dicomweb` (`check_dicomweb_server`) checks an origin server
  against PS3.18 for Retrieve Capabilities, Search, Metadata, Frames, Bulk
  Data, Rendered, Thumbnail and Instance retrieval, and Store only with
  `--allow-store <FILE>`, citing each section, reporting absent optional
  capabilities as unsupported, and validating the Metadata, Frames and
  Instance it retrieves. Requests have timeouts, size limits and a budget,
  follow same-origin redirects only, and take a bearer token from the
  environment variable `--bearer-token-env` names (HTTPS through rustls).
  The network stack is the optional `dicomweb` feature; release archives
  enable it. The 401 and 405 probes (an invalid credential and a TRACE
  request) run only with `--probe-error-responses`, and Store read-back fails
  only on what the server changed.
- Validation checks each VL WSI instance against the VL Whole Slide Microscopy
  Image IOD: Modules and Functional Groups, Attribute presence and conditions,
  Enumerated Values, VR and VM, Value formats, Sequence Item counts, and File
  Meta Information. `scripts/generate-iod-tables.py` generates the tables from
  the pinned DICOM DocBook, and CI checks that they are current.
- Seven more requirement families: `iod-value-sets` (Defined Context Groups and
  Templates of PS3.16 fail; Baseline and extensible departures are advisories),
  `wsi-image`, `attribute-relations`, `series-set` (consistency across the
  evaluated Instances), `pixel-attributes`, `codestream` (each encapsulated
  Frame is one complete JPEG, JPEG-LS, JPEG 2000, HTJ2K, JPEG XL or RLE
  codestream agreeing with the Image Pixel Attributes), and `encoding` (the
  Data Set as encoded in the file's bytes).
- `digital-signatures` recomputes each Digital Signature's MAC and verifies
  its RSA signature and Certified Timestamp (PS3.3 C.12.1.1.3, PS3.15 Annex C).
- The IOD checks cover the pathology objects, selected by SOP Class UID from
  PS3.4 Table B.5-1: VL Whole Slide Microscopy, Segmentation (including Label
  Map Segmentation), Parametric Map, Microscopy Bulk Simple Annotations, the
  Key Object Selection Document, and Basic Text, Enhanced, Comprehensive and
  Comprehensive 3D SR. A DICOMDIR is held to the Basic Directory IOD. Other
  SOP Classes are reported as having no IOD rules.
- Rules for each object: `segmentation`, `parametric-map` and
  `bulk-annotations` (Segment numbering and encodings, float pixel data and
  Real World Value Mapping, annotation geometry and winding),
  `structured-report` and `key-object-selection` (the content tree against
  each IOD's Relationship Content Constraints, Content Item values, evidence
  sequences, TID 2010 and declared Templates such as TID 1500), and
  `synchronization` (C.7.4.2). The WSI rules now validate every VL WSI
  configuration: LABEL, OVERVIEW and THUMBNAIL, TILED_SPARSE and 3D, several
  focal planes and optical paths, Extended Depth of Field and Concatenations.
  Set checks compare each object with the Instances it references in the
  validated directory.
- `deidentification` holds an object that claims de-identification (Patient
  Identity Removed YES) to PS3.15 2026e Annex E: the declared method codes and
  option consequences, Table E.1-1 actions at every depth, private and group
  0004 removal, Encrypted Attributes, consistency across a pyramid, Series and
  Study, and the DICOMDIR records over de-identified files.
- `file-set` validates a DICOMDIR File-set (PS3.10 chapter 8, PS3.3 Annex F):
  File IDs, record offsets and hierarchy, record keys against the referenced
  files, and unreferenced files. Discovery recognizes DICOM files by their
  `DICM` prefix as well as by a `.dcm` name.
- `wsi-dicom requirements [--json]` lists every normative statement of the
  pinned edition for those objects, the File-set and DICOMweb (PS3.3, PS3.5,
  PS3.10, PS3.15 Annex E and PS3.18), with a stable `id`, its `strength`
  (`shall`, or `should` for recommendations, which are only advisories), the
  IODs it applies to and how validation holds each to it; `RequirementEntry`
  gains `id`, `iods`, `iod_dispositions` and `strength`. No statement is left
  without a check or a stated reason.
- `convert` and `validate` take `--optional` (the default) and `--required`.
  `--optional` writes the associated images, TILED_SPARSE for absent tiles and
  the optional attributes the source fills truthfully; `validate --optional`
  lists the optional Modules each file has and lacks, with value set
  advisories.
- JPEG Lossless SV1 output (`--transfer-syntax jpeg-lossless-sv1`,
  `1.2.840.10008.1.2.4.70`) for 8- and 16-bit RGB and MONOCHROME2 frames,
  encoded on the CPU. `RequireDevice` is rejected.
- `jpeg_optimize_huffman` (`--jpeg-optimize-huffman`) writes re-encoded JPEG
  Baseline frames with per-frame optimal Huffman tables: same pixels, smaller
  frames. Passthrough and retiled frames keep their source bytes. Deterministic
  UIDs are unchanged unless the option is enabled.

### Removed

- Removed the optional `wsi-dicom-gui` application and its CI build job. The
  converter is provided through its CLI and Rust API.
- **Breaking:** validation no longer runs external codecs. The `djpeg`,
  `opj_decompress`, and HTJ2K decoder pixel-decode checks are gone, along with
  `ValidationOptions::{htj2k_decoder, max_pixel_frames}`,
  `DoctorOptions::htj2k_decoder`, the `--htj2k-decoder` and
  `--max-pixel-frames` flags, the GUI decoder field, and the
  `htj2k_decoder_template` fuzz target. Intrinsic checks and the DICOM
  conformance validators are unchanged. Persisted options that still carry the
  removed fields load as before.

### Fixed

- JPEG 2000 Lossless and HTJ2K Lossless now encode high-contrast patterns
  that previously exceeded the encoder's code-block bitplane count.
- Large NDPI levels now expose tiles beyond the first 4 GiB of JPEG data.
- Dimension Index Values of integer Attributes are compared exactly; only
  physical coordinates may vary within an index, bounded by the other indices
  or by the Imaged Volume Depth or pixel size.
- Several files with one SOP Instance UID pass when they are copies or
  re-encodings of one Instance, are an advisory when only metadata differs,
  and fail when the SOP Class or pixel data differ.
- Frame positions in the Slide Coordinate System are checked against the
  Total Pixel Matrix position, Pixel Spacing and Image Orientation (Slide).
- Unknown File Meta tags are ignored, as PS3.10 7.1 requires; SMPTE ST 2110
  Transfer Syntaxes are rejected in files; an RLE run header of -128 fails
  (PS3.5 G.3.1); a Certified Timestamp listing its TSA certificate twice
  verifies.

### Security

- The lockfile includes zstd 0.14.3, which fixes RUSTSEC-2026-0391,
  RUSTSEC-2026-0398, RUSTSEC-2026-0403 and RUSTSEC-2026-0410, and libz-sys
  1.1.33, which includes the fix for RUSTSEC-2026-0418.
- `wsi-dicom dicomweb` uses ureq 3.5.0 (ureq-proto 0.6.5). ureq-proto 0.5
  panicked on a status line with a code below 100, so a hostile server could
  abort the process.
- The error that refuses a DICOMweb URL carrying userinfo no longer repeats
  the userinfo, so credentials in the URL stay out of reports and logs.

## [0.8.0] - 2026-10-06

### Changed

- Raises the minimum supported Rust version and build toolchain to 1.99.0.

- Updates to J2K 0.12.0, wsi-rs 0.8.0, and annotations 0.1.4. CPU and Metal
  reads use the typed WSI APIs. JPEG sources retain canonical CPU decoding with
  required-device encoding through the existing host-input pipeline.

- Moved the GDC converter benchmark and format-coverage runner out of this repository.
  The published crate is unchanged.
- Size the automatic lossless route probe to at least four CPU encode waves in whole device
  chunks. The 16-frame probe timed one device submission against a fully parallel CPU wave and
  usually chose CPU encoding, about twice as slow as Metal encoding at level scale.
- Pipeline CPU-decoded Metal encoding: a decode thread prepares and uploads the next chunk while
  earlier chunks encode, with up to the configured GPU pipeline depth submitted.
- Plan lossless J2K and JPEG Baseline frames (raw reads and lossless JPEG retile probes) on the
  shared pool, and plan the next lossless row batch while the current one encodes.
- Let bounded CPU frame batches claim frames dynamically instead of in fixed chunks, so costly
  frames no longer idle the remaining workers.
- Write the pixel-data spool on a background thread, and write each prepared lossless instance
  while the next one encodes. Output bytes are unchanged.

### Fixed

- Preserve zero-filled transparent sparse holes as black DICOM padding; other
  non-opaque pixels still require an explicit composite policy.

## [0.7.5] - 2026-08-30

### Added

- Added the versioned 2026c v2 workbench catalog, catalog-bound format-coverage manifests, and
  deterministic synthetic negative-bench controls.
- Added schema-validated aggregate publication results and a path-free publication freeze for
  reproducible SVG, PNG, and DOCX generation.

### Changed

- Open each DICOM instance once for intrinsic validation and reuse captured facts for ordered
  corpus checks.
- Split conformance, negative-mutation, format-coverage, and manuscript responsibilities into
  focused modules with shared typed spacing, plane-position, digest, and bounded-process owners.
- Use `wsi-rs` as the owner of slide-candidate discovery and source micrometre calibration.

### Fixed

- Preserve unequal high-precision source axes without six-decimal round trips.
- Keep default tests independent of private evidence, remote hosts, and full retained corpora.
- Remove automatic private-inventory discovery and exclude operational paths and source identifiers
  from public publication inputs.

## [0.7.4] - 2026-08-25

### Release engineering

- Normalized the root lockfile to LF on every release runner so artifact
  metadata binds to one portable dependency-lock digest.
- Replaced the boolean-like registry output with explicit `published` and
  `unpublished` states and made every protected publication prerequisite
  fail-closed.
- Advanced the release so the registry crate checksum can be verified against
  the exact attested candidate produced from the tagged Git checkout.

## [0.7.3] - 2026-08-25

### Fixed

- Enabled the root `--version` flag required by release archive verification.
- Made the packaged self-test unit test independent of host-installed external
  validators; the separate strict release validation continues to run them.
- Used a Basic Offset Table for single-frame instances so older validators can
  read them; multi-frame instances retain Extended Offset Tables.
- Made the diagnostic self-test default to broadly supported JPEG 2000
  Lossless so older DICOM validators can inspect its transfer syntax.
- Kept the optional `validate_iods` validator optional in strict mode while
  continuing to require `dciodvfy` and `dcentvfy`.
- Included failed strict self-test records in publish workflow logs.

## [0.7.2] - 2026-08-25

Version `0.7.1` was an unpublished development baseline used for the reviewed
API comparison; its changes are carried forward below.

### Added

- Added first-class scanner calibration through a bounded, portable JSON
  registry. Matching requires exact, case-sensitive governed DICOM
  manufacturer, model, and serial metadata after outer-whitespace trimming;
  verified ICC bytes are retained in memory and local paths never enter DICOM
  output.
- Added `calibration inspect` and `calibration create`. Creation packages an
  existing vendor- or target-generated RGB input-device ICC profile and does
  not claim to derive calibration from an ordinary tissue slide.
- Added per-instance ICC SHA-256, calibration/profile ID, source, and conflict
  decision provenance. Effective profile digests participate in deterministic
  UID identity.
- Added stable `intrinsic-wsi-dicom-2026c-*` validation checks for ICC profiles,
  MONOCHROME2 presentation attributes, lossy declarations, specimen identity,
  dimension ordering, and set-level Specimen UID consistency. They run for VL
  WSI objects independently of external validators.
- Added optional governed Specimen UIDs and structured HL7 identifier issuers
  to `DicomMetadata`. FHIR `Specimen.identifier.system` maps to a universal URI
  issuer.
- Added a shared application workflow for metadata resolution, annotation
  preparation, export, validation, report persistence, progress, and
  stage-aware errors across CLI and GUI frontends.
- Added typed `SlideRouteCoverageRequest` and `CorpusRouteCoverageRequest`
  entry points while retaining `RouteCoverageRequest` as a compatibility
  wrapper.

### Changed

- This is a deliberate pre-1.0 API transition. `IccProfilePolicy` and
  `OmitIfMissing` were removed. Every `ExportRequest` and `Export` builder now
  requires one explicit `ColorManagement`; callers should migrate to
  `RequireSource`, a documented source/fallback choice, a calibration registry,
  or an explicit verified profile.
- Configured/source profile conflicts default to failure before staging or
  output creation. Callers may explicitly prefer the configured or source
  bytes; identical SHA-256 digests are recorded as a match.
- Upgraded the complete `j2k` codec family to 0.10 and `wsi-rs` to 0.6.0 from
  their crates.io releases so export, passthrough, transcode, and optional
  accelerator routes resolve one codec generation. Metal ownership now uses
  the shared `objc2-metal` API across the reader and exporter.
- Color output now requires a valid DICOM input-device ICC profile. Generated
  sRGB and Display P3 fallbacks identify as `scnr` and remain explicit research
  assumptions rather than scanner calibrations.
- Generated Specimen UIDs now include export identity and identifier issuer
  scope. Governed UIDs are preserved, fresh exports remain fresh, and
  deterministic exports remain repeatable.
- Source-aware `Export::run` now opens the source once and reuses the prepared
  slide for transfer-syntax selection and export.
- Export and profiling now consume one bounded route planner with explicit
  rejection and fallback decisions. Raw J2K inspection is shared per planning
  step, and validated options are normalized once into internal semantic,
  resource, execution, and GPU groups.
- CLI and GUI export paths now use the same application workflow; the GUI
  startup, state, mapping, worker, presenter, and view responsibilities are
  separated without changing the report contract.

### Fixed

- MONOCHROME2 WSI output now writes Presentation LUT Shape `IDENTITY`, Rescale
  Intercept `0`, and Rescale Slope `1` without emitting ICC data.
- Lossy compression history now survives lossless transcoding and retains
  ordered method/ratio stages independently of the final transfer syntax.
- Dimension Index Sequence and per-frame Dimension Index Values now use row
  then column, matching row-major frame production.
- Outputs produced before these fixes should be regenerated when they contain
  color or MONOCHROME2 pixels, previously lossy source pixels, or specimen
  identifiers whose issuer scope matters.

### Release engineering

- The protected release workflow can rehearse without publication and builds
  CPU-only CLI archives for Linux x86-64 GNU, macOS x86-64, macOS arm64, and
  Windows x86-64 MSVC. Archives contain the CLI, licenses, README, and version
  metadata alongside the exact crate candidate and `SHA256SUMS`.
- Release candidates receive per-artifact SPDX JSON SBOMs plus GitHub/Sigstore
  build-provenance and SBOM attestations from immutable action pins. The
  evidence manifest records the source commit, toolchain, feature set, lockfile
  digest, artifacts, validators, workflow identity, and approval state.
- crates.io OIDC remains confined to the protected publication job. A release
  stays draft until the published registry checksum is compared with the
  attested crate candidate and a human explicitly approves finalization.
- These attestations establish artifact origin; they do not turn the documented
  cargo-vet exemption baseline into audited dependency provenance.
- The standalone manifest now uses immutable HTTPS Git revisions for the
  unpublished compatible `wsi-rs` 0.6.0 and coherent J2K 0.10 family, while
  `wsi-dicom-annotations` remains an exact registry release. Main CI verifies
  locked metadata, standalone topology, and package contents without sibling
  checkouts. The protected publish workflow keeps packaging and extracted-crate
  tests release-blocking until registry sources replace the Git pins.
- Split the GDC benchmark harness into typed discovery, command, execution,
  preflight, validation, aggregation, reporting, and CLI modules while keeping
  the original script as a compatibility entry point.
- Added a CUDA-only require-device regression that performs real device encode
  and CPU round-trip validation. CUDA evidence builds document mandatory
  cuda-oxide PTX generation so a compile-only fallback cannot be mistaken for
  runtime support.

### Clinical limitations

- This release is not a clinical certification or deployment claim. Protected
  real-slide validation, PACS/viewer interoperability, GPU-hardware evidence,
  pathologist color assessment, clinical workflow validation, clean candidate
  CI, independent review, and explicit release approval remain required before
  clinical deployment.

### Security

- Hardened transaction recovery and persistent route-cache reads against
  symlink substitution, rejected duplicate recovery entries, and bounded the
  process-wide route cache.
- Added a workspace-wide RustSec audit gate and updated the vulnerable GUI
  transitive dependencies to patched releases.

### Changes carried forward from the unpublished 0.7.1 development baseline

#### Added

- Added bounded DICOM metadata preflight and write-time accounting. The default
  limits are 256 MiB per instance and 1 GiB per export; Rust callers can set
  `max_instance_metadata_bytes` / `max_total_metadata_bytes`, and the `convert`
  and `sustain-convert` commands expose `--max-instance-metadata-mib` /
  `--max-total-metadata-mib`.
- Added an intrinsic Pixel Data structure check to every validation run,
  independent of external tools and optional pixel decoding. It verifies frame
  count, native-versus-encapsulated representation, nonempty data, and bounded
  Basic/Extended Offset Table frame mapping.
- Added side-effect-free `DicomMetadata::validate_for_export` preflight for
  DICOM text, person-name structure, scalar delimiters and controls, and imaged
  volume depth.

#### Changed

- Per-frame functional groups are streamed as undefined-length sequences and
  items rather than assembled as one in-memory object list. Pixel Data frame
  offsets and lengths use a temporary disk-backed index that is replayed when
  patching the Extended Offset Tables.
- Non-ASCII metadata is emitted as UTF-8 with Specific Character Set
  `ISO_IR 192`; ASCII-only output does not add the declaration.
- Documented the exact flat-output transaction guarantee. Instances are staged
  together and promoted sequentially under a writer lock. The journal restores
  the prior generation after an ordinary commit failure and supports recovery
  after interruption, but concurrent readers are not given simultaneous
  generation visibility and can observe an in-progress promotion.

#### Fixed

- Corrected `imaged_volume_depth_mm`: Imaged Volume Depth is now an FL value in
  micrometers, while Slice Thickness remains a validated DS value in
  millimeters. Non-finite, non-positive, underflowing, and unrepresentable
  values are rejected before slide access or output staging.
- Outputs made by wsi-dicom 0.7.0 or earlier should be regenerated if they used
  imaged volume depth (including the 0.001 mm default) or non-ASCII metadata;
  those outputs may contain incorrect Imaged Volume Depth units or omit the
  required Specific Character Set declaration.

## [0.7.0] - 2026-07-14

### Changed

- Prepared the first public release after `0.2.0`. Versions `0.3.0` through
  `0.6.0` were unpublished development lines whose changes are consolidated
  into `0.7.0`.
- Generated UIDs are fresh by default; deterministic content/configuration
  identity is now an explicit opt-in.
- Instance filenames now include scene, series, level, Z, channel, and time.
- Export requests now stage the complete generation and use a journaled
  flat-file commit, restoring overwritten files if any commit step fails.

- Export metadata is now explicit. CLI, GUI, `Export`, and `ExportRequest::new`
  require either caller-provided metadata JSON/FHIR input or an explicit
  research-placeholder selection.
- Generated DICOM output refuses existing `.dcm` files by default. Set
  `ExportOptions::overwrite` or pass `--overwrite` to replace existing output.
- Validation and route-corpus walkers are bounded, refuse symlink traversal,
  and cap external validator output capture.
- FHIR Bundle metadata mapping now requires one `DiagnosticReport` anchor and
  maps only its referenced patient, specimen, and service request.
- Metal strip packing and tile composition now retain resident image ownership
  through command completion and reject unverified legacy raw-buffer tiles.

### Added

- Added cargo-vet scaffolding and CI enforcement, SHA-pinned GitHub Actions,
  verified Gitleaks downloads, fuzz smoke targets, and a Metal shader parameter
  layout regression test.

### Fixed

- Updated the exact `j2k` dependency set to `0.7.3`, whose corrected TLM
  descriptors make generated HTJ2K frames acceptable to conforming external
  decoders.
- Fixed Metal tile-composition source and destination addressing beyond 4 GiB
  with checked host-side spans and a 64-bit shader path, while retaining the
  validated 32-bit path for smaller compositions.
- Instance identity and paths now include scene, series, level, Z, channel, and
  time coordinates; synthetic multi-scene/multi-series export coverage prevents
  cross-instance collisions.
- External validation now assembles multi-fragment frames from Basic or Extended
  Offset Tables, verifies bounded decoder output geometry and payload size, and
  terminates timed-out process trees.
- Persistent route-cache and export-lock writes reject symlink destinations and
  use durable same-filesystem replacement.

### Removed

- Removed standalone `docs/*.md` files and consolidated public guidance into a
  shorter README.

### Changes carried forward from the unpublished 0.4 development line

### Added

- Added release-readiness packaging metadata and docs.rs feature coverage.
- Added CI coverage for Metal, GPU feature checks, benchmark internals, Python
  benchmark harness tests, scheduled advisory checks, and typo checks.
- Added pinned benchmark Python requirements for reproducible harness testing.
- Added focused `Export` builder setters for tile size, JPEG quality, ICC
  policy, backend/validation policy, source decode, decomposition levels, and
  GPU tuning knobs.
- Added `ExportPreset::options(tile_size, jpeg_quality)` for library-side
  preset option construction.

### Changed

- Used `0.3.0` through `0.6.0` only as unpublished in-repository development
  versions before consolidating the release at `0.7.0`.
- Pinned the coordinated `j2k` and `wsi-rs` dependency lines exactly so the
  pre-1.0 codec/reader graph cannot drift across incompatible APIs.
- Profile and route coverage metrics no longer report synthetic DICOM write
  duration for code paths that do not write DICOM files.
- Removed dead placeholder facade modules while preserving the public crate
  exports.
- Removed the duplicate `DicomExportConfig` wrapper; `ExportOptions` now
  serves as the serde-friendly export configuration type.
- Removed the duplicate `DicomValidationConfig` wrapper; `ValidationOptions`
  now serializes with `command_timeout_secs`.
- Grouped export metrics into route, direct JPEG-to-HTJ2K, GPU encode, and
  timing sub-structures while preserving the existing 93 flat JSON metric keys.
- Marked report and metric structs non-exhaustive and added defaults for report
  fixture construction.
- Merged route coverage and corpus coverage request configuration into
  `RouteCoverageRequest` with `RouteCoverageTarget` and replaced the
  duplicate progress enums with `RouteProgressSink`.
- Route profile and coverage requests now resolve source-aware transfer syntax
  defaults in the library unless `source_aware_transfer_syntax` is disabled.
- Removed `duration_as_reported_micros` from the public crate facade; it remains
  an internal report timing helper.
- The CLI now derives value parsing directly from the public library enums,
  removing mirror argument enums and surfacing enum documentation in help text.
- Consolidated repeated CLI encode flags behind one shared argument group and
  split command execution into focused subcommand handlers.
- Moved the large inline export test body into `src/export/tests/` while
  preserving the test list, and split the Metal auto-route cache into its own
  module.
- Split lossless JPEG 2000 route policy and planned-frame row construction
  into focused export submodules without changing the public API.
- Split the GUI export/validation option panel into focused rendering helpers.
- Shared the Python benchmark adapter in-process timing/error wrapper and
  removed the persistent highdicom JPEG 2000 temporary directory.
- Renamed stuttered public Rust API types to the shorter 0.4 names below;
  `DicomMetadata` intentionally keeps the domain term.

| Old name | New name |
| --- | --- |
| `WsiDicomError` | `Error` |
| `DicomExport` | `Export` |
| `DicomExportOptions` | `ExportOptions` |
| `DicomExportPreset` | `ExportPreset` |
| `DicomExportRequest` | `ExportRequest` |
| `DicomExportReport` | `ExportReport` |
| `DicomExportMetrics` | `ExportMetrics` |
| `DicomEncodedFrame` | `EncodedFrame` |
| `DicomInstanceReport` | `InstanceReport` |
| `DicomRouteProfileRequest` | `RouteProfileRequest` |
| `DicomRouteCoverageRequest` | `RouteCoverageRequest` |
| `DicomRouteProfileReport` | `RouteProfileReport` |
| `DicomRouteCoverageReport` | `RouteCoverageReport` |
| `DicomRouteCorpusCoverageFailure` | `RouteCorpusCoverageFailure` |
| `DicomRouteCorpusCoverageReport` | `RouteCorpusCoverageReport` |
| `DicomFrameSamples` | `FrameSamples` |
| `DicomJ2kFrameEncodeRequest` | `J2kFrameEncodeRequest` |
| `DicomValidationOptions` | `ValidationOptions` |
| `DicomValidationReport` | `ValidationReport` |
| `DicomValidationCheck` | `ValidationCheck` |
| `DicomValidationStatus` | `ValidationStatus` |
| `DicomDoctorOptions` | `DoctorOptions` |
| `DicomDoctorReport` | `DoctorReport` |
| `DicomDoctorTool` | `DoctorTool` |
| `DicomDoctorStatus` | `DoctorStatus` |
| `DicomSelfTestOptions` | `SelfTestOptions` |
| `DicomSelfTestReport` | `SelfTestReport` |

### Fixed

- Reworked the advanced request README example so it uses the public
  `ExportRequest::new` constructor instead of a non-exhaustive struct
  literal.
- Made source-checkout infrastructure tests skip cleanly from packaged
  tarballs where repository-only files are intentionally absent.
- Rejected VL WSI dimensions that exceed DICOM attribute ranges instead of
  silently narrowing them.
- Patched streamed extended offset tables using recorded element offsets
  instead of scanning serialized bytes.
- Drained validator child output while waiting for process exit to avoid pipe
  buffer deadlocks.
- Deduplicated transfer syntax UID routing and tightened JPEG error
  classification regression coverage.
- Propagated JPEG passthrough write-time source read errors instead of
  reclassifying them as route ineligibility.
- Made DICOM doctor probes execute lightweight tool commands and gated staged
  dicom3tools lookup behind debug builds or explicit opt-in.

### Changes carried forward from the unpublished 0.3 development line

### Added

- Added explicit ICC profile policy controls to the Rust API and `convert` /
  `sustain-convert` CLI commands: `strict`, `fallback-srgb`,
  `fallback-display-p3`, and `omit-if-missing`.
- Added per-instance ICC provenance reporting so manifests distinguish source
  metadata, embedded JPEG ICC, synthesized sRGB, synthesized Display P3, and
  omitted missing profiles.
- Added strict pre-1.0 release gates for missing docs, package-scoped coverage,
  public API compatibility checks, and CUDA/Metal feature builds.
- Added crate-owned `FrameSamples` for advanced per-frame encoding so the
  public API is not coupled to j2k sample enums.

### Changed

- Missing source ICC profiles now default to an explicitly reported synthesized
  sRGB ICC profile instead of an implicit writer fallback. Display P3 fallback
  is available only by opt-in policy.
- JPEG-backed HTJ2K export now rejects direct routes that would emit
  nonconformant VL WSI `YBR_FULL` output and falls back through decoded RGB/RCT
  for lossless HTJ2K.
- Release validation now uses the published crates.io dependency graph instead
  of local `[patch.crates-io]` overrides.
- Public option, metadata, validation, diagnostics, request, and error types
  are documented and marked non-exhaustive where future extension is expected.

## [0.2.0] - 2026-05-15

### Added

- Added the public `Export` builder for converting wsi-rs-readable
  whole-slide images into DICOM VL Whole Slide Microscopy output directories.
- Added source-aware default transfer syntax selection so eligible JPEG and
  JPEG 2000 source frames can be preserved without decode/re-encode.
- Added JPEG Baseline, JPEG 2000 Lossless, HTJ2K Lossless, and HTJ2K Lossless
  RPCL export paths, including per-frame route metrics and JSON-capable reports.
- Added profile, coverage, corpus coverage, and sustained-run CLI commands for
  route validation and throughput evidence.
- Added optional Metal/CUDA feature plumbing for JPEG 2000 encode acceleration
  and wsi-rs Metal tile decode integration on supported hosts.

### Changed

- Moved export behavior behind the `frames-sg/wsi-dicom` public repository and
  aligned dependencies with `wsi-rs` 0.3 and `j2k` 0.4.

## 0.1.0 - 2026-05-09

### Added

- Initial public DICOM VL Whole Slide Microscopy export crate and CLI.
- Added research-placeholder metadata support for early conversion workflows.
- Added DICOM object writing, deterministic UID/path construction, metadata
  validation, and JPEG 2000 / HTJ2K frame encoding primitives.
- Added passthrough-first planning for compatible compressed WSI source frames.

[Unreleased]: https://github.com/frames-sg/wsi-dicom/compare/v0.9.0...HEAD
[0.9.0]: https://github.com/frames-sg/wsi-dicom/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/frames-sg/wsi-dicom/compare/v0.7.5...v0.8.0
[0.7.5]: https://github.com/frames-sg/wsi-dicom/releases/tag/v0.7.5
[0.7.0]: https://github.com/frames-sg/wsi-dicom/compare/v0.2.0...v0.7.0
[0.2.0]: https://github.com/frames-sg/wsi-dicom/releases/tag/v0.2.0
