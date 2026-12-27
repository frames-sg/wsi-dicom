<!-- SPDX-License-Identifier: AGPL-3.0-only -->

# wsi-dicom

[![CI](https://github.com/frames-sg/wsi-dicom/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/frames-sg/wsi-dicom/actions/workflows/ci.yml?query=branch%3Amain)

[Project website](https://frames-sg.com/dicom-whole-slide-conversion/) ·
[API documentation](https://docs.rs/wsi-dicom)

`wsi-dicom` provides a Rust API and CLI for converting files opened by `wsi-rs` into DICOM VL
Whole Slide Microscopy instances.

`wsi-rs` opens slides such as SVS and NDPI.
[J2K](https://frames-sg.com/j2k/rust-jpeg2000-codec/) handles JPEG, JPEG 2000,
and HTJ2K. `wsi-dicom` validates metadata, selects the transfer syntax, writes
instances, and reports errors. For QuPath and GeoJSON, `wsi-dicom-annotations`
maps terminology and produces DICOM ANN, SEG, and SR objects.

DICOM parsing and serialization use [dicom-rs](https://github.com/Enet4/dicom-rs).
ICC validation uses `moxcms`. The reader uses `j2k-tilecodec` for LZW, DEFLATE,
Zstd, PackBits and DICOM RLE. `wsi-rs` reads CZI natively and uses the `image`
crate for PNG/BMP decoding, public RGB/RGBA display buffers, and image saving.

## Install

Install the [latest published release](https://crates.io/crates/wsi-dicom) with:

```sh
cargo install wsi-dicom
```

Use the Rust API:

```toml
[dependencies]
wsi-dicom = "0.9.0"
```

GPU support is opt-in:

```toml
[dependencies]
wsi-dicom = { version = "0.9.0", features = ["metal"] } # macOS
# or
wsi-dicom = { version = "0.9.0", features = ["cuda"] } # CUDA-capable Linux
```

This source tree requires Rust 1.99.0. It uses J2K 0.15.1, wsi-rs 0.9.3
and wsi-dicom-annotations 0.2.2 from crates.io. The workspace lockfile
pins the shared DICOM libraries to the Frames fork.

```sh
cargo build --release --locked
```

The commands and APIs below describe 0.9.0. See the [0.8.0 API](https://docs.rs/wsi-dicom/0.8.0) for the previous release.

The exporter omits frames marked absent by the source and writes
`TILED_SPARSE` with explicit frame positions. It retains acquired black tiles
and pads gaps in partially covered frames with black. Other non-opaque pixels
need an explicit composite policy.

Validation reports the `dciodvfy` Number of Frames error for sparse output
unchanged. That tool applies the `TILED_FULL` formula to `TILED_SPARSE`.

Feature flags:

| Feature | Effect |
| --- | --- |
| `default` | CPU-only DICOM export. |
| `cuda` | Enables CUDA JPEG 2000 encode acceleration and propagates the wsi-rs CUDA feature. Direct JPEG-to-HTJ2K CUDA transcode is not exposed. |
| `metal` | Enables Metal JPEG 2000 encode acceleration on macOS, Metal codestream validation decode, and wsi-rs Metal tile decode plumbing. |

For CUDA releases and hardware validation, install `libclang` and require
cuda-oxide to build PTX for the target GPU. This example targets `sm_89` on an
RTX 4070.

```sh
J2K_CUDA_OXIDE_ARCH=sm_89 J2K_REQUIRE_CUDA_OXIDE_BUILD=1 \
  cargo test --features cuda --lib --locked
```

Set `LIBCLANG_PATH` if the system cannot find `libclang`. At runtime,
`--backend require-device` rejects CPU encoding when CUDA is unavailable.

For local maximum CPU throughput:

```sh
RUSTFLAGS="-C target-cpu=native" cargo build --release
```

## Quickstart

Always provide metadata JSON/FHIR input or explicitly select research
placeholder metadata.

```sh
wsi-dicom convert slide.ndpi --out dicom-out --research-placeholder \
  --icc source-or-srgb
```

If the reader cannot supply physical calibration, give the verified level-zero
spacing in DICOM row, column order. Both values must be positive and agree
with any source calibration.

```sh
wsi-dicom convert slide.vsi --out dicom-out --research-placeholder \
  --source-pixel-spacing-mm 0.00034605325860336383,0.0003460559834973875
```

To convert annotations with a slide, export QuPath objects as GeoJSON and map
each class name to a DICOM coded concept.

```sh
wsi-dicom convert slide.ndpi --out dicom-out --research-placeholder \
  --qupath-annotations slide.geojson \
  --annotation-mapping examples/qupath-neoplasm-mapping-v1.json \
  --annotation-target ann --annotation-target seg
```

Use the exact GeoJSON class names as keys in your copy of the mapping. The
converter never guesses terminology or adds classes to a global profile.

| Coordinate space | Input coordinates |
| --- | --- |
| `level0-pixels` (default) | Full-resolution QuPath image |
| `source-pixels` | Generated DICOM image grid |
| `slide-mm` | Physical slide position in millimeters |

`dicom-out/annotations/` contains a manifest and one verified sidecar per
target. Use ANN for points and simple polygons, SEG for rasterized regions,
and SR for mapped measurements. Lossy conversion or omission requires
`--allow-lossy-annotations`. The exporter finishes the WSI instances first, so
they remain valid if annotations fail.

Choose either `--metadata metadata.json` or `--research-placeholder`. Existing
`.dcm` files are protected unless you pass `--overwrite`.

The exporter stages the full set in a sibling directory, then moves files one
at a time under a writer lock. **Readers may briefly see a mixed set or a
missing file.** On a reported commit failure, the exporter removes new files
and restores overwritten ones. The next export recovers interrupted
transactions. If rollback fails, the journal and backups remain for recovery.

Metadata validation precedes slide access and staging. Scalar text rejects
control characters and DICOM value delimiters. Non-ASCII text uses UTF-8
(`ISO_IR 192`). Supply `imaged_volume_depth_mm` in millimeters. The writer
converts it to micrometers for Imaged Volume Depth (FL) and keeps millimeters
for Slice Thickness (DS).

> [!IMPORTANT]
> Regenerate output produced by wsi-dicom 0.7.0 or earlier if it used imaged
> volume depth (including the 0.001 mm default) or non-ASCII metadata. Those
> versions could write the depth with the wrong Imaged Volume Depth units or
> omit the required Specific Character Set declaration.

Per-frame functional groups and extended offset tables default to 256 MiB per
instance and 1 GiB per export. For large trusted inputs, `convert` and
`sustain-convert` accept higher limits.

```sh
wsi-dicom convert slide.ndpi --out dicom-out --metadata metadata.json \
  --max-instance-metadata-mib 512 --max-total-metadata-mib 2048
```

In Rust, set `ExportOptions::max_instance_metadata_bytes` and
`ExportOptions::max_total_metadata_bytes` or use the corresponding `Export`
methods. The writer checks both limits up front and enforces the per-instance
limit while streaming.

Generated DICOM UIDs are fresh for each conversion. Reproducible pipelines may
opt into full source-content/configuration identity with
`--uid-policy deterministic`; this hashes the complete source and is therefore
more expensive on large slides. The deterministic identity also includes the
SHA-256 digest of the effective ICC profile for each generated instance. It
covers the WSI instances only: the objects under `annotations/` get fresh UIDs
and creation times on every run, because `wsi-dicom-annotations` 0.2.2 assigns
them itself.

`DicomMetadata::specimen_uid` preserves a supplied Specimen UID. Otherwise,
the exporter derives it from the export identity, specimen identifier, and
structured issuer. This separates equal local identifiers from different
issuers. Fresh exports get new UIDs and deterministic exports repeat them.
FHIR `Specimen.identifier.system` becomes a universal issuer of type `URI`.

## Scanner calibration

The Rust API requires a color policy. The CLI defaults to `--icc
source-or-srgb` for research. For calibrated workflows, require the source
profile (`--icc require-source`), select a calibration registry, or supply an
explicit profile. A registry and an explicit profile are mutually exclusive.

```sh
wsi-dicom convert slide.ndpi --out dicom-out --metadata metadata.json \
  --icc-calibration-registry calibration/registry.json \
  --icc-conflict fail

wsi-dicom convert slide.ndpi --out dicom-out --metadata metadata.json \
  --icc-profile vendor-profile.icc --icc-profile-id lab-at2-2026q3 \
  --icc-conflict prefer-configured
```

Portable registries use schema version 1:

```json
{
  "schema_version": 1,
  "calibrations": [
    {
      "id": "lab-at2-sn123-2026q3",
      "scanner": {
        "manufacturer": "Leica Biosystems",
        "model_name": "Aperio AT2",
        "device_serial_number": "SN123"
      },
      "icc_profile": "profiles/profile.icc",
      "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    }
  ]
}
```

Scanner matching requires manufacturer, model name, and serial number. After
trimming outer whitespace, the comparison is exact and case-sensitive.
Filenames and raw vendor properties play no role.

A registry may contain up to 256 entries in 1 MiB of JSON. Each RGB
input-device ICC profile is limited to 16 MiB. Relative paths start at the
registry directory. Unknown fields, duplicate IDs or scanner tuples, invalid
hashes or profiles, unsafe paths, missing files, and checksum mismatches stop
the export. Only verified profile bytes enter conversion state and DICOM
output.

If source and configured ICC digests differ, `--icc-conflict fail` stops
before staging. `prefer-configured` and `prefer-source` select the
corresponding bytes. Equal digests match. Instance reports include the
effective SHA-256 digest, profile or calibration ID, source, and conflict
decision. MONOCHROME2 omits ICC data and reports calibration as inapplicable.

Inspect an existing profile or package it into a local portable bundle:

```sh
wsi-dicom calibration inspect --icc vendor-profile.icc
wsi-dicom calibration create --icc vendor-profile.icc \
  --id lab-at2-sn123-2026q3 \
  --manufacturer "Leica Biosystems" --model "Aperio AT2" --serial SN123 \
  --out calibration
```

`calibration create` packages a validated vendor or target profile. An
ordinary tissue slide cannot establish scanner calibration. Both CLI and Rust
callers can select profiles.

The default conversion preset is `lossless-review`, which emits HTJ2K Lossless
RPCL. For explicit JPEG Baseline output:

```sh
wsi-dicom convert slide.ndpi --out dicom-fast --research-placeholder \
  --icc source-or-srgb --preset fast-jpeg
```

Useful operational commands:

```sh
wsi-dicom doctor --strict --json
wsi-dicom self-test --json --out self-test-evidence --keep-output
wsi-dicom validate dicom-out --strict --json
wsi-dicom coverage slide.ndpi --json
wsi-dicom requirements --json
```

## File and directory validation

`validate` checks the file before invoking optional validators. It runs no
external pixel codec. The external checks use dicom3tools (`dciodvfy` and
`dcentvfy`), `validate_iods`, and, with an IOD file, `dcmvalidate`. Missing
tools count as skipped unless you pass `--strict`.

| Check | What it covers |
| --- | --- |
| Pixel Data structure | Frame count, transfer syntax, native or encapsulated representation, nonempty data, native length, and bounded frame mapping through Basic or Extended Offset Tables. |
| `encoding` | Element order, uniqueness, VR, reserved bytes, Value Lengths, trailing bytes, Pixel Data VR, Fragment lengths and delimiters, Group Lengths, Private Creators and blocks, character sets, text repertoire, Person Name groups, and deflated Data Sets. |
| `digital-signatures` | Recomputes each MAC and verifies RSA signatures and Certified Timestamps. Certificate trust is outside this check. |

VL Whole Slide Microscopy objects also receive `intrinsic-wsi-dicom-*` checks
for ICC profiles, monochrome presentation, lossy declarations, specimen
identity, and dimension indices and ordering.

- `wsi-image` checks four-valued Image and Frame Type, Specimen Label in Image, Tiles Overlap, Imaged Volume Depth, slide-corner coordinates, optical paths, lossy derivation, spacing, and regular tiling.
- `pixel-attributes` checks Pixel Padding, Pixel Aspect Ratio, Icon Images, and palettes.
- `codestream` compares each encapsulated frame header with the declared pixel attributes and transfer syntax. It reads JPEG, JPEG-LS, JPEG 2000, HTJ2K, JPEG XL, and RLE headers without decoding pixels.
- `attribute-relations` checks selectors, Context Identifiers, referenced frames, identification Items and names, calibration dates, orientation and laterality, specimen preparation order, ICC primaries against Color Space, signed elements, Original Attributes, measurements, and referenced SOP Classes.

Directories add Specimen UID consistency and `series-set` checks. These cover
Frames of Reference per Series and slide, UID roles, Instance Numbers,
Concatenations, Dimension Organization UIDs, localizers, Specimen Identifiers
within a Study, Frame Extraction history, and patient groups. Directory
validation limits file count, depth, time, and captured subprocess output. It
refuses symlinks.

### IOD checks

The validator generates rules from PS3.3 A.32.8 and its module and macro
tables, the PS3.6 dictionary, and PS3.10 file metadata.

| Rule | Checks |
| --- | --- |
| `iod-modules` | Module and functional group usage |
| `iod-attribute-presence` | Types 1, 1C, 2 and 2C, including conditions inside Sequence Items |
| `iod-enumerated-values`, `iod-vr-vm`, `iod-value-format` | Enumerations, VR, VM, and PS3.5 §6.2 formats |
| `iod-sequence-items` | Item counts, including Per-Frame Functional Groups and empty Type 3 Sequences |
| `iod-value-sets` | PS3.16 Context Groups and Templates |
| `file-meta` | File metadata, including Presentation Addresses |

A code outside a Defined non-extensible group or a tree outside a Defined
Template fails. Baseline group or template deviations are advisory, as are
codes outside a Defined extensible group without a declared extension (Context
Group Extension Flag other than `Y`). Conditions that require facts
unavailable in the object are undeterminable.

By default, `--optional` lists optional modules, groups, and attributes as
`present` or `absent` per object, plus `advisories` for suggested codes and
templates. These entries never fail validation. Use `--required` to omit them.

SOP Class UID selects the IOD (PS3.4 Table B.5-1). Supported classes include
VL Whole Slide Microscopy Image, Segmentation and Label Map Segmentation,
Parametric Map, Microscopy Bulk Simple Annotations, Key Object Selection
Document, and Basic Text, Enhanced, Comprehensive, and Comprehensive 3D SR.
DICOMDIR uses the Basic Directory IOD. Other SOP Classes report no applicable
IOD rules.

### Requirements catalog

`wsi-dicom requirements` lists PS3.3, PS3.5, PS3.10, PS3.15 Annex E, and
PS3.18 statements for supported objects, File-sets, and DICOMweb. Each entry
identifies its strength, applicable IODs, and enforcement by a generated table
or intrinsic check. It also identifies pending checks or why a statement lies
outside scope. Recommendations (`should`) are advisory.

Use `--json` for `wsi-dicom-requirements-v1` or call
`wsi_dicom::requirement_catalog()`. Run `scripts/generate-iod-tables.py
--check` to compare tables, dictionary, catalog, and value sets with the
pinned DocBook sources.

MPEG2 checks cover declared pixel attributes and encapsulation only. JPIP Data
Set byte order lies outside scope because Part 10 cannot store JPIP and JSON
carries no Data Set encoding. Validation cannot infer compression history that
predates the object.

Diagnostics withhold identifying values such as Study, Series, and Instance
UIDs under PS3.15 Table E.1-1. SOP Class and Transfer Syntax UIDs remain
visible. The filter suppresses external-validator lines naming identifying
attributes and their continuations. DICOMweb reports also omit server-supplied
URIs and Warning text.

**Paths, command arguments, and unrecognized external text can still identify
people.**

## DICOM JSON

`wsi-dicom validate-json metadata.json` checks the JSON model (PS3.18 Annex F)
and validates each Data Set. Checks requiring unavailable Pixel Data, PS3.5
encoding, or file metadata report that limitation.

If the transfer syntax is missing, dependent checks try each syntax in PS3.18
Table 8.7.3-2. Disagreement makes the result undecidable. Specify
`--transfer-syntax` to resolve it. For JPIP Referenced syntax, the validator
checks the Provider URL and absence of inline Pixel Data. Use
`--fetch-bulkdata` to retrieve BulkDataURI values.

## DICOMweb

`wsi-dicom dicomweb https://host/dicomweb [--study UID]` checks the
transactions a slide viewer uses. Both this command and `--fetch-bulkdata`
require the `dicomweb` feature, included in release archives. For a source
install, use `cargo install wsi-dicom --features dicomweb`.

- Retrieve Capabilities and search Studies, Series, and Instances with matching, `includefield`, and paging.
- Retrieve Series and Instance Metadata in JSON and XML, Frames in original and uncompressed media types, Bulk Data, Rendered Frames, Thumbnails, and Instances.
- Check negotiation, character sets, default transfer syntaxes, rendering and matching parameters, required search resources, Range, response messages, and headers.

Each check cites PS3.18. Missing optional capabilities are `unsupported` and
unmet recommendations are advisory. Retrieved Metadata, Frames, and Instances
receive the applicable file checks.

Requests have timeouts, size limits, and a total budget. Redirects and the
bearer token from `--bearer-token-env` stay on the base URL's origin. Two
operations require explicit flags.

- `--allow-store <FILE>` enables Store. Only checks the original passes can fail on the stored copy.
- `--probe-error-responses` tests 401 and 405 responses with an invalid bearer token and TRACE. Both requests can trigger server alerts.

## Convention profiles

Use `validate --conventions` to report partner and viewer requirements
separately from DICOM conformance. Separate profiles with commas or repeat the
flag.

```sh
wsi-dicom validate slide-dir --conventions wg26,ihe-dpia --conventions interop --json
```

| Profile | What it checks | Source |
|---|---|---|
| `wg26` | the nine checks `dciodvfy -profile WG26SP2025` adds (TILED_FULL, one focal plane, no Concatenation UID, Specimen Type, Specimen Preparation and Primary Anatomic Structure present, 2D annotations; missing Acquisition UID and Pyramid UID are warnings, as in dciodvfy), and the connectathon requirements: one Series per scan, a LABEL or OVERVIEW image with Barcode Value, true color brightfield, baseline JPEG or JPEG 2000 (the top layer, LABEL and OVERVIEW may be uncompressed), a pyramid, TILED_FULL without Per-Frame Functional Groups, one Z-plane, no Concatenations and one instance per layer, the ICC Profile in the single Optical Path Item, coded fixation, embedding and staining, SNOMED CT Specimen Type, and annotations sharing the images' patient | DICOM WG-26 Digital Pathology Connectathon Technical Requirements 2026 (2026/07/31); dicom3tools 1.00.snapshot.20260927113651 `libsrc/standard/module/vl.tpl:700-719, 1614-1616` |
| `ihe-dpia` | Appendix B: Request Attributes Accession Number, Issuer and Study Instance UID equal the top level; collection, fixation, embedding and staining steps with their codes, the Specimen Identifier and Issuer in every step, in chronological order; a coded Specimen Type; Patient's Sex from PID-8; one Accession Number per Study | IHE PaLM DPIA Rev. 1.5 (Trial Implementation, 2026-11-19) |
| `ihe-dpia-pyramid` | True color, multiple resolutions, TILED_FULL, shared WSI frame type, one Z-plane and Series per scan, consistent pyramid identifiers, no concatenation and an offset table for encapsulated pixels | DPIA 1.5 §3.U.4.1.2.2 |
| `ihe-dpia-jpeg` | Baseline JPEG pyramid layers | DPIA 1.5 §X.2.2 |
| `ihe-dpia-complete` | A completion KOS references whole images of the scan from a new Series and matches the images' identity | DPIA 1.5 §3.L.4.1.2 |
| `interop` | advisories only: what dicom-microscopy-viewer 0.49.5, OpenSlide 4.0.1, Slim 0.46.10, the Orthanc WSI plugin 4.0, wsidicom 0.36.1, highdicom 0.28.2, the IDC index, the Google Cloud Healthcare API and dciodvfy's base checks reject or warn about | each advisory names the tool, version and source lines |

The [DPIA 1.5 supplement](https://www.ihe.net/uploadedFiles/Documents/PaLM/IHE_PaLM_Suppl_DPIA.pdf)
defines these options separately. The legacy `ihe-dpia-draft` selector expands to
`ihe-dpia-pyramid,ihe-dpia-complete`. The old `ihe-dpia-draft-jpeg` selects
`ihe-dpia-jpeg`. Reports use the current names. These checks examine the supplied
objects and references. They cannot establish workflow or display conformance.

`--fail-on-conventions` makes failed convention checks fail validation.
Advisories never fail it. `validate-json` and `dicomweb` also accept both
flags. On Series Metadata, checks that need unavailable Transfer Syntax or
encoded Pixel Data are skipped.

JSON reports include `conventions` only when you select profiles. It contains
`profiles`, `checks` per applicable object or Series, and applicable
`advisories`. Each entry has a `convention-<profile>-<topic>` name and a
`source`. A check reports `passed`, `failed`, or `skipped` with a reason. Text
output shows counts, failed and skipped checks, and advisories.

List conventions with `wsi-dicom requirements --json` or
`wsi_dicom::convention_catalog()`. In Rust, use
`ValidationOptions::conventions` and `ValidationOptions::fail_on_conventions`.

Object checks exclude the connectathon's event-specific Patient's Name scheme
(`26CN^...`) and requirements that need DIMSE, DICOMweb, or HL7 transactions.

### Conflicts between sources

Normative DICOM text takes precedence. The affected profile reports conflicts
as advisories.

| Conflict | Position | Advisory |
|---|---|---|
| DPIA maps order numbers into the Request Attributes Sequence, which the Request Attributes Macro does not define | the DICOM checks decide conformance; `ihe-dpia` does not require the order numbers | `convention-ihe-dpia-order-numbers-standard-extended` |
| DPIA 1.5 requires Specimen information in the completion KOS; the KOS IOD has no Specimen Module until CP-2656 | Patient and Study identity are required; Specimen Attributes are compared only where present | `convention-ihe-dpia-complete-specimen-standard-extended` |
| DPIA's SPM-4 uses HL7 Table 0487; the Specimen Type Code Sequence's Baseline CID 8103 and the connectathon use SNOMED CT | `wg26` requires SCT; `ihe-dpia` accepts any coded type and notes other schemes | `convention-ihe-dpia-specimen-type-coding` |
| PS3.17 NN.6.2 describes preparation steps newest first; PS3.3 C.7.6.22.1.3 requires ascending chronological order | PS3.3: steps out of order fail `convention-ihe-dpia-step-order` | `convention-ihe-dpia-preparation-order-conflict` |
| The PS3.3 A.1.2.30 Note puts LABEL and OVERVIEW images in a pyramid's Series only if they share its Frame of Reference; Table A.32.8-1 (CP-2406) does not require one for them | Table A.32.8-1: no DICOM or convention failure | `convention-interop-associated-frame-of-reference` |
| PS3.15 Table E.3.4-1 (Clean Structured Content) removes the step Specimen Identifier and Issuer that TID 8001 and DPIA put in every step | for an object declaring Patient Identity Removed YES with (113104, DCM), the step identifier check is skipped | `convention-ihe-dpia-deidentified-step-identifiers` |
| Philips writes Photometric Interpretation XYB for JPEG XL; C.8.12.4.1.5 does not list it for VL WSI | the Enumerated Values: DICOM validation fails it | `convention-interop-xyb-photometric` |

### DICOM edition

Validation uses DICOM 2026e. The validator reads the Image Storage SOP Class
designation from PS3.6 Table A-1, including Segmentation and Parametric Map.
It checks that Total Number of Frames in Concatenation, when present, is
positive and that conceptual volume constituents are numbered in sequence.

The weekly edition check fails when a newer edition is published.

### Proposals outside the pinned edition

- November 2026 voting packet: CP-2628 (WSI scan quality KOS titles), CP-2633
  (more WSI QC segmentation properties), CP-2625 (de-identification of overlay
  attributes), CP-2632 (de-identification of retrieval URIs).
- Assigned: CP-2656 (Specimen Module in SR and KOS IODs).
- Public Comment: Supplement 255 (Microscopy Bulk Enhanced Annotations) and
  Supplement 248 (DICOMweb Send).

## Rust API

Use the builder API for normal exports:

```rust
use wsi_dicom::{ColorManagement, Export};

let report = Export::from_slide("slide.ndpi")
    .to_directory("out")
    .with_research_placeholder_metadata()
    .tile_size(512)
    .jpeg_quality(90)
    .color_management(ColorManagement::SourceOrSrgb)
    .run()?;
```

Use `run_export_workflow` with `ExportWorkflowRequest` for metadata,
annotations, optional validation, reports, and progress events. For route
analysis, choose `SlideRouteCoverageRequest` or `CorpusRouteCoverageRequest`.
`RouteCoverageRequest` remains for compatibility.

Use request types when an integration needs full control:

```rust
use wsi_dicom::{
    export_dicom, ColorManagement, ExportOptions, ExportRequest,
    JpegDirectHtj2kProfile, MetadataSource, TransferSyntax,
};

let mut options = ExportOptions::lossless_review();
options.transfer_syntax = TransferSyntax::Htj2k;
options.jpeg_direct_htj2k_profile = JpegDirectHtj2kProfile::Lossy97Balanced;
let request = ExportRequest::new(
    "slide.ndpi".into(),
    "out".into(),
    options,
    ColorManagement::SourceOrSrgb,
    MetadataSource::ResearchPlaceholder,
)?;

let report = export_dicom(request)?;
```

For composed tile samples:

```rust
use wsi_dicom::{
    encode_dicom_j2k_frame, CodecValidation, EncodeBackendPreference,
    FrameSamples, J2kFrameEncodeRequest, TransferSyntax,
};

let pixels = vec![0_u8; 512 * 512 * 3];
let samples = FrameSamples::new(&pixels, 512, 512, 3, 8, false)?;
let frame = encode_dicom_j2k_frame(J2kFrameEncodeRequest::new(
    samples,
    TransferSyntax::Htj2kLosslessRpcl,
    EncodeBackendPreference::CpuOnly,
    CodecValidation::RoundTrip,
))?;
```

## Behavior Notes

- Every color optical path carries a validated DICOM input-device ICC profile.
  Source profiles are preserved by the source/fallback modes. A synthesized
  sRGB or Display P3 input profile is an explicit color-space assumption, not
  scanner calibration. Configured/source conflicts are resolved only through
  the selected `IccConflictPolicy`.
- ICC is not applicable to MONOCHROME2 output, which instead carries
  Presentation LUT Shape `IDENTITY`, Rescale Intercept `0`, and Rescale Slope
  `1`.
- Lossy compression history is independent of the final transfer syntax. A
  lossless transcode does not erase prior lossy JPEG/JPEG 2000/HTJ2K stages.
  A DICOM source's history comes from the SOP Instances that supply each level
  or associated image. When a level spans several Instances, they must declare
  the same methods; each ratio is combined over them, weighted by decoded size.
  An Instance that declares nothing takes the codec and sizes its transfer
  syntax implies.
  For non-DICOM sources the stage is measured from the source tiles: JPEG tiles
  are lossy, and JPEG 2000 tiles are lossy when their codestream is
  irreversible. Levels without readable compressed tiles (Zeiss CZI) use the
  codec and stored size the reader reports, with the ratio of decoded to stored
  bytes. JPEG XR and JPEG-LS are recorded as lossy, because no reader reports
  whether a lossless mode was used. JPEG XR uses the method `ISO_29199_2`, which extends
  the Defined Terms. A lossy codec without stored sizes, or a codec that cannot
  be classified, fails the export.
- Resampled levels reference the level-zero instance of their plane, when it is
  part of the same export, through Source Image Sequence, Referenced Series
  Sequence and a shared Derivation Image functional group (DCM 113085 "Spatial
  resampling").
- JPEG Baseline output copies compatible native JPEG frames or retiles them
  without pixel re-encoding. Padded TIFF edge tiles and DICOM edge frames are
  copied whole into full-size edge frames. A tile cut from a larger stored
  image, or starting inside its encoded image (a JPEG crop from an earlier MCU
  boundary), is decoded instead, as is a MONOCHROME1 frame. A JPEG whose
  container declares RGB but whose bitstream identifies RGB only by component
  identifiers 0, 1, 2 (Aperio) gains an Adobe APP14 transform-0 marker, so
  bitstream-only decoders read the same RGB samples; its entropy-coded data is
  unchanged.
- JPEG 2000 and HTJ2K passthrough preserve compatible source codestreams,
  including ICT/9/7, regardless of the source container extension. Incompatible
  edges and mixed color profiles fail before the instance is published.
- DICOM source conversion supports one optical path per output pixel matrix and
  one focal plane. A source with multiple optical paths in one instance, or
  different optical paths across parts of one level, produces an export error.
  General DICOM validation also supports multi-path and multi-plane instances.
- Direct J2K-to-HTJ2K conversion requires coefficient-preserving recoding.
  Compressed-domain routes are always tried first. `pixel_reencode`
  (`--pixel-reencode`) governs frames they reject: `lossless` (the default)
  decodes and re-encodes them only into lossless transfer syntaxes, which adds
  no loss; `any` also permits a lossy JPEG Baseline re-encode, which adds a
  lossy generation; `never` fails instead. Re-encoded frames keep the source's
  lossy history and are counted as `source_reencoded` in the summary
  (`compressed_source_reencoded_frames` in reports). Lossy JPEG 2000 and HTJ2K
  output have no pixel re-encoding route.
- `--optional` (the default) writes the optional instances, encodings and
  attributes of the VL WSI IOD that the source supports: the associated images
  below, `TILED_SPARSE` for absent frames, and attributes it can fill
  truthfully (Tiles Overlap `NONE`, Quality Control Image `NO`, Recognizable
  Visual Features `YES` for label and overview and `NO` for pyramid levels,
  Series Date and Time, Color Space `SRGB` with the synthesized sRGB profile,
  Objective Lens Power from the source's `openslide.objective-power` on pyramid
  levels and thumbnails, a black Recommended Absent Pixel CIELab Value for
  `TILED_SPARSE`). `--required`
  (`Export::conformance(ConformanceLevel::Required)`) writes only the pyramid
  levels, `TILED_FULL` with absent frames padded and without a Per-Frame
  Functional Groups Sequence, and leaves out the optional descriptive
  attributes (Multi-Resolution Pyramid module, Acquisition Date and Time,
  Representative Frame Number, Dimension Index Sequence, shared Optical Path
  Identification, Illumination Wave Length, specimen and optical path
  descriptions, General Reference links). It keeps what the encoding depends
  on: Dimension Organization Type, offset tables and the Derivation Image
  functional group of resampled levels.
- Associated images are written by default as single-frame instances in the
  Series of the first plane: the label (`associated-label.dcm`,
  ORIGINAL\PRIMARY\LABEL\NONE, with an empty Slide Label module), the overview
  or macro (`associated-overview.dcm`, OVERVIEW) and the thumbnail
  (`associated-thumbnail.dcm`, DERIVED\PRIMARY\THUMBNAIL\RESAMPLED, which
  references level zero and has level-zero spacing scaled to its size). Label
  and overview declare Specimen Label in Image and Burned In Annotation YES and
  carry no Frame of Reference or Pixel Spacing. None join the
  Multi-Resolution Pyramid. The label and the overview, which shows at least
  part of the label, can identify the patient: leave them out with
  `--exclude-associated label,overview` (`all` leaves out every associated
  image) or `Export::exclude_associated`. A level-filtered or `--required`
  export writes no associated images.
- Associated images have no compressed-domain route, so their pixels are always
  encoded: in the requested transfer syntax when it is lossless, otherwise in
  its lossless sibling (JPEG Lossless SV1, JPEG 2000 Lossless, HTJ2K Lossless).
  `pixel_reencode=any` keeps a JPEG Baseline request lossy; `never` refuses
  associated images stored with an image codec (JPEG, JPEG 2000, JPEG XR,
  JPEG-LS). It accepts uncompressed images and images stored with LZW, Deflate,
  Zstandard, PackBits or RLE. Their lossy history
  comes from their own DICOM Instance when applicable, or from the codec, mode,
  and size the reader reports. Labels and overviews take only their
  own embedded ICC profile, because the slide profile and scanner calibrations
  describe the scan; without one they get the policy's synthesized profile, and
  `RequireSource` fails. Thumbnails resolve ICC like level zero. Associated
  images with no matching flavour, or whose reader does not report how they are
  stored, are skipped and listed in `skipped_associated_images` and on stderr.
- CPU encoding remains available as the primary route for pixel inputs. Auto
  may choose a backend before execution; failures after device submission are
  returned rather than retried on the CPU. A selected device encode must complete
  its required stages on the device.
- Mixed JPEG exports retain only encoded/retiled exceptions in the payload
  spool and reread unchanged source frames when writing. Keep source datasets
  unchanged during conversion. Length, geometry, profile and file metadata
  checks detect ordinary changes; they do not provide a source snapshot.
- Route profile and coverage JSON reports expose available frame counts,
  sampled frame percentages, route counters, pixel profiles, and GPU counters.
  Profile and automatic-probe lookahead stay within the requested frame budget.
  Automatic route probes continue across short rows within the frame budget.
  CPU-input candidates share a warm-up batch; when enough later frames are
  available, selection uses their steady batch time and retains the warmed
  encoder. Cached decisions include execution settings, CPU pool size, Metal
  device identity and the probe revision. Short probes can still be noisy.
- Per-frame functional groups use streamed undefined-length sequences and items
  instead of an in-memory item list. Frame offsets and lengths are kept in a
  temporary disk-backed index and replayed when patching Extended Offset Tables.
- Output names encode scene, series, level, Z, channel, and time coordinates;
  consumers must use report paths rather than assuming the pre-0.7 name shape.
- Passing validators is release evidence, not formal DICOM certification.

WholeLevel JPEG preflight reads native headers for the current batch or
bounded profile sample. Authorizing pixel reconstruction requires no
full-slide scan.

CPU preparation runs in bounded batches and shares unchanged U8 storage.
JPEG Baseline reconstruction reads aligned native tiles together and composes
partial edge frames through the region reader. Direct JPEG-to-HTJ2K export
splits a batch when J2K reports that it exceeds its workspace limit. The 9/7
path uses J2K's canonical binary32 transform. Both lossy 9/7 output and
re-encoded Baseline JPEG frames can differ from the corresponding 0.13 output.

GPU source caching accounts for unique retained allocations, with a 128 MiB cache
limit, and the instance writer accepts at most one queued prepared instance. The
pixel-data spool is written on a background thread through a 32-frame queue.
These are local bounds: source-reader caches, codec scratch and in-flight GPU
work also contribute to process memory. The reader owns a separate JP2K CPU
pool, so `RAYON_NUM_THREADS` is not a process-wide thread limit.

> [!IMPORTANT]
> Regenerate color, MONOCHROME2, previously lossy, or multi-institution
> specimen output produced by version 0.7.1 or earlier. Older objects
> can contain a display-class fallback ICC profile, omit required monochrome
> presentation attributes, erase lossy history after lossless transcoding, or
> derive the same Specimen UID for identifiers governed by different issuers.

## Development

Core checks:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --no-default-features --all-targets --locked -- -D warnings
cargo test --workspace --no-default-features --all-targets --locked
```

The ignored fixture checks are explicit real-slide runs. Set
`WSI_DICOM_NDPI_FIXTURE` to the HE.ndpi fixture with a synthetic overview,
a full JPEG passthrough level, and a physical WholeLevel pyramid level with
partial edge tiles, at least three tile rows and columns, and at most 256
512-pixel frames. Set `WSI_DICOM_APERIO_JP2K_FIXTURE` to the
Aperio JPEG 2000 fixture with a 256-pixel source grid, the problem region at
level-zero `(12288, 6144)`, and an irreversible level 2. Missing fixture files,
incompatible layouts, and missing required Metal hardware fail the tests.
These runs keep raw inputs unchanged and use temporary output unless an
explicit output directory is supplied.

Run the three CPU fixture checks after changes to real-slide export or
reconstruction:

```sh
WSI_DICOM_NDPI_FIXTURE=/absolute/path/HE.ndpi \
WSI_DICOM_APERIO_JP2K_FIXTURE=/absolute/path/aperio-jp2k.svs \
  cargo test -p wsi-dicom --lib --no-default-features --locked \
  export::tests::fixture_tests -- --ignored --nocapture
```

Run all nine retained fixture checks on a Mac with Metal after changes to
source reconstruction, device encoding, or composition:

```sh
WSI_DICOM_NDPI_FIXTURE=/absolute/path/HE.ndpi \
WSI_DICOM_APERIO_JP2K_FIXTURE=/absolute/path/aperio-jp2k.svs \
  cargo test -p wsi-dicom --lib --features metal --locked \
  export::tests::fixture_tests -- --ignored --nocapture
```

| Explicit fixture check | Backend |
| --- | --- |
| `export_dicom_can_export_source_synthetic_downsample_level` | CPU or Metal build, CPU encode |
| `export_dicom_requires_device_encode_for_synthetic_level_with_cpu_source_input` | Metal |
| `ndpi_default_htj2k_export_rejects_implicit_color_reencoding` | CPU reconstruction, Metal encode |
| `ndpi_edge_tile_device_encode_round_trips_all_lossless_j2k_profiles` | Metal |
| `ndpi_fixture_exports_full_jpeg_baseline_passthrough_instance` | CPU or Metal build, passthrough |
| `aperio_jp2k_device_encoded_256_htj2k_rpcl_tile_matches_cpu` | Metal encode, policy-selected input |
| `lossy_jp2k_input_preserves_canonical_cpu_pixels_for_lossless_export` | CPU reconstruction, Metal encode |
| `aperio_jp2k_device_encoded_composed_512_htj2k_rpcl_tile_matches_cpu` | Metal encode, policy-selected input |
| `real_aperio_jp2k_problem_tile_round_trips` | CPU or Metal build, CPU encode |

The generated NDPI route and reversible JPEG 2000 Metal-input regressions run
in the normal CPU and Metal suites respectively. The Metal address-width
performance gate remains an explicit release-mode run. Run it on an otherwise
idle Mac with Metal after changes to the composition kernels; it compares
three rotated samples against the reference kernel and enforces the 5% limit:

```sh
cargo test -p wsi-dicom --lib --features metal --release --locked \
  metal_compose_selected_u32_stays_within_five_percent_of_reference \
  -- --ignored --nocapture
```

Pre-1.0 release gates:

```sh
cargo xtask docs-strict
cargo xtask coverage
cargo xtask semver
cargo publish --dry-run
```

Before any release candidate that changes or advertises export routes,
performance, conformance, or accelerator behavior, run these gates against
published dependencies and a representative real-slide corpus covering the
affected routes, metadata modes, color-management policies, validator checks,
and GPU backends.

## Stability

Prefer the builder API and constructors over struct literals for lower-level
requests, reports, validation, and profiling. The pre-1.0 API changed in
0.7.4. Replace `IccProfilePolicy` with `ColorManagement` in
`ExportRequest::new`, or call `.color_management(...)` on `Export`.

## License

Version 0.9.0 is available under the
[GNU Affero General Public License version 3 only](LICENSE-AGPL)
(`AGPL-3.0-only`), or under a separate [commercial license](COMMERCIAL-LICENSE.md)
from Frames. Commercial use is permitted under the AGPL without purchasing a
commercial license when its terms are followed.

Published releases through 0.8.0 retain their original MIT/Apache-2.0 licenses.
Existing permissive grants and separately licensed material are preserved; see
[LICENSE](LICENSE). J2K and wsi-rs retain their own licenses.
