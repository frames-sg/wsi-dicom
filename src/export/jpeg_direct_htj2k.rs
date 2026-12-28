use std::time::Duration;

use j2k_transcode::{
    EncodeProgressionOrder, JpegTileBatchInput, JpegToHtj2kOptions, JpegToHtj2kTranscoder,
};

use wsi_rs::RawCompressedTile;

use super::frame_region::FrameExtent;
use super::{
    ensure_consistent_pixel_profile, pixel_profile_from_raw_jpeg_tile,
    raw_jpeg_matches_frame_geometry,
};
use crate::error::{allocation_error, Error};
use crate::options::{EncodeBackendPreference, JpegDirectHtj2kProfile, TransferSyntax};
use crate::report::ExportMetrics;
use crate::tile::PixelProfile;

pub(super) struct BatchOutcome {
    pub(super) codestream: Vec<u8>,
    pub(super) profile: PixelProfile,
    timings: Option<j2k_transcode::TranscodeTimingReport>,
    transcode_micros: u128,
}

#[derive(Clone)]
pub(super) struct Frame {
    pub(super) data: Vec<u8>,
    pub(super) profile: PixelProfile,
}

pub(super) fn transfer_syntax(transfer_syntax: TransferSyntax) -> bool {
    matches!(
        transfer_syntax,
        TransferSyntax::Htj2k | TransferSyntax::Htj2kLossless | TransferSyntax::Htj2kLosslessRpcl
    )
}

pub(super) fn raw_profile_is_unsupported_for_htj2k(raw: &RawCompressedTile) -> bool {
    raw.compression() == wsi_rs::Compression::Jpeg
        && pixel_profile_from_raw_jpeg_tile(raw)
            .map(htj2k_direct_pixel_profile)
            .is_ok_and(|profile| profile.photometric_interpretation == "YBR_FULL")
}

pub(super) fn frame_profile_is_unsupported(
    raw: &RawCompressedTile,
    frame: FrameExtent,
    transfer_syntax: TransferSyntax,
) -> bool {
    self::transfer_syntax(transfer_syntax)
        && raw_jpeg_matches_frame_geometry(raw, frame)
        && raw_profile_is_unsupported_for_htj2k(raw)
}

/// The raw JPEG transcoded as `frame`, when it encodes exactly that frame;
/// see [`raw_jpeg_matches_frame_geometry`].
pub(super) fn frame(
    raw: RawCompressedTile,
    frame: FrameExtent,
    transfer_syntax: TransferSyntax,
) -> Option<Frame> {
    if !self::transfer_syntax(transfer_syntax) || !raw_jpeg_matches_frame_geometry(&raw, frame) {
        return None;
    }
    let profile = htj2k_direct_pixel_profile(pixel_profile_from_raw_jpeg_tile(&raw).ok()?);
    if profile.photometric_interpretation == "YBR_FULL" {
        // VL Whole Slide Microscopy does not admit YBR_FULL for HTJ2K
        // transfer syntaxes. Fall back through decoded RGB so the writer emits
        // a conformant YBR_RCT profile instead of preserving JPEG chroma
        // subsampling in the HTJ2K codestream.
        return None;
    }
    Some(Frame {
        data: raw.into_data(),
        profile,
    })
}

fn htj2k_direct_pixel_profile(profile: PixelProfile) -> PixelProfile {
    if profile.components == 3 && profile.photometric_interpretation == "YBR_FULL_422" {
        PixelProfile {
            photometric_interpretation: "YBR_FULL",
            ..profile
        }
    } else {
        profile
    }
}

pub(super) fn record_route_success(
    metrics: &mut ExportMetrics,
    pixel_profile: &mut Option<PixelProfile>,
    direct: &BatchOutcome,
    profile: JpegDirectHtj2kProfile,
    source_jpeg_retiled: bool,
    source_jpeg_retile_duration: Duration,
    mismatch_reason: &'static str,
) -> Result<(), Error> {
    ensure_consistent_pixel_profile(pixel_profile, direct.profile, mismatch_reason)?;
    metrics.record_pixel_profile(direct.profile);
    if profile == JpegDirectHtj2kProfile::Lossless53 {
        metrics.record_jpeg_direct_htj2k_53_frame(direct.transcode_micros);
    } else {
        metrics.record_jpeg_direct_htj2k_97_frame(direct.transcode_micros);
    }
    if let Some(timings) = direct.timings {
        metrics.record_jpeg_direct_htj2k_timings(timings);
    }
    if source_jpeg_retiled && profile == JpegDirectHtj2kProfile::Lossless53 {
        metrics.record_jpeg_retile_to_htj2k_53_frame(source_jpeg_retile_duration);
    }
    Ok(())
}

pub(super) fn encode_planned_batch_with_encoder(
    planned: &[super::LosslessJ2kPlannedFrame],
    encoder: &mut BatchEncoder,
    route_context: super::route_plan::RouteExecutionContext,
) -> Result<Vec<Option<Result<BatchOutcome, Error>>>, Error> {
    super::direct_batch::encode_selected_frames(
        planned,
        "JPEG",
        |frame| {
            frame.route_decision(route_context).route
                == super::route_plan::PlannedFrameRoute::DirectJpegToHtj2k
        },
        |frame| {
            frame.source_jpeg.as_ref().ok_or_else(|| Error::Encode {
                message: "direct JPEG route missing source JPEG frame".into(),
            })
        },
        |frames| encoder.encode_frame_refs_batch(frames),
    )
}

#[cfg(test)]
fn encode_frames_batch(
    frames: &[Frame],
    transfer_syntax: TransferSyntax,
    profile: JpegDirectHtj2kProfile,
    backend: EncodeBackendPreference,
) -> Result<Vec<Result<BatchOutcome, Error>>, Error> {
    let frame_refs = frames.iter().collect::<Vec<_>>();
    BatchEncoder::new(transfer_syntax, profile, backend)?.encode_frame_refs_batch(&frame_refs)
}

pub(super) struct BatchEncoder {
    backend: EncodeBackendPreference,
    options: JpegToHtj2kOptions,
    transcoder: JpegToHtj2kTranscoder,
    #[cfg(all(feature = "metal", target_os = "macos"))]
    metal_accelerator: Option<j2k_transcode_metal::MetalDctToWaveletStageAccelerator>,
    #[cfg(all(feature = "metal", target_os = "macos"))]
    metal_encode_accelerator: Option<j2k_metal::MetalEncodeStageAccelerator>,
}

impl BatchEncoder {
    pub(super) fn new(
        transfer_syntax: TransferSyntax,
        profile: JpegDirectHtj2kProfile,
        backend: EncodeBackendPreference,
    ) -> Result<Self, Error> {
        Ok(Self {
            backend,
            options: options_for_profile(transfer_syntax, profile)?,
            transcoder: JpegToHtj2kTranscoder::default(),
            #[cfg(all(feature = "metal", target_os = "macos"))]
            metal_accelerator: None,
            #[cfg(all(feature = "metal", target_os = "macos"))]
            metal_encode_accelerator: None,
        })
    }

    fn encode_frame_refs_batch(
        &mut self,
        frames: &[&Frame],
    ) -> Result<Vec<Result<BatchOutcome, Error>>, Error> {
        if frames.is_empty() {
            return Ok(Vec::new());
        }
        let mut inputs = Vec::new();
        inputs
            .try_reserve_exact(frames.len())
            .map_err(allocation_error(
                "direct JPEG transcode input batch exceeds available memory",
            ))?;
        inputs.extend(frames.iter().map(|frame| JpegTileBatchInput {
            bytes: frame.data.as_slice(),
        }));
        #[cfg(not(all(feature = "metal", target_os = "macos")))]
        if self.backend == EncodeBackendPreference::RequireDevice {
            return Err(Error::Unsupported {
                reason:
                    "direct JPEG to HTJ2K device acceleration requires the metal feature on macOS"
                        .into(),
            });
        }
        let mut outcomes = Vec::new();
        outcomes
            .try_reserve_exact(frames.len())
            .map_err(allocation_error(
                "direct JPEG transcode output batch exceeds available memory",
            ))?;
        process_transcode_batches(
            &inputs,
            |batch_inputs| self.transcode_batch_attempt(batch_inputs),
            |start, batch| {
                let end = start
                    .checked_add(batch.tiles.len())
                    .ok_or_else(|| Error::Encode {
                        message: "direct JPEG transcode output range overflow".into(),
                    })?;
                let batch_frames = frames.get(start..end).ok_or_else(|| Error::Encode {
                    message: "direct JPEG transcode output range exceeds requested frames".into(),
                })?;
                let batch_timings = batch.report.timings;
                let mut timing_recorded = false;
                let transform_share = if batch.report.successful_tiles > 0 {
                    batch.report.transform_us / batch.report.successful_tiles as u128
                } else {
                    0
                };
                for (encoded, frame) in batch.tiles.into_iter().zip(batch_frames) {
                    outcomes.push(encoded.map_or_else(
                        |err| Err(to_wsi_error(err)),
                        |encoded| {
                            let timings = (!timing_recorded).then_some(batch_timings);
                            timing_recorded = true;
                            let transcode_micros = encoded
                                .report
                                .extract_us
                                .saturating_add(encoded.report.transform_us)
                                .saturating_add(transform_share)
                                .saturating_add(encoded.report.encode_us);
                            Ok(BatchOutcome {
                                codestream: encoded.codestream,
                                profile: htj2k_direct_pixel_profile(frame.profile),
                                timings,
                                transcode_micros,
                            })
                        },
                    ));
                }
                Ok(())
            },
        )?;
        Ok(outcomes)
    }

    fn transcode_batch_attempt(
        &mut self,
        inputs: &[JpegTileBatchInput<'_>],
    ) -> Result<j2k_transcode::EncodedTranscodeBatch, j2k_transcode::JpegToHtj2kError> {
        if self.backend == EncodeBackendPreference::CpuOnly {
            return self.transcoder.transcode_batch(inputs, &self.options);
        }

        #[cfg(all(feature = "metal", target_os = "macos"))]
        {
            let accelerator = self
                .metal_accelerator
                .get_or_insert_with(|| match self.backend {
                    EncodeBackendPreference::RequireDevice => {
                        j2k_transcode_metal::MetalDctToWaveletStageAccelerator::new_explicit()
                    }
                    EncodeBackendPreference::Auto | EncodeBackendPreference::PreferDevice => {
                        j2k_transcode_metal::MetalDctToWaveletStageAccelerator::for_auto()
                    }
                    EncodeBackendPreference::CpuOnly => {
                        unreachable!("CpuOnly backend returned before Metal accelerator setup")
                    }
                });
            let encode_accelerator = self.metal_encode_accelerator.get_or_insert_with(
                j2k_metal::MetalEncodeStageAccelerator::for_ht_code_block_encode,
            );
            self.transcoder.transcode_batch_with_accelerators(
                inputs,
                &self.options,
                accelerator,
                encode_accelerator,
            )
        }

        #[cfg(not(all(feature = "metal", target_os = "macos")))]
        {
            debug_assert_ne!(self.backend, EncodeBackendPreference::RequireDevice);
            self.transcoder.transcode_batch(inputs, &self.options)
        }
    }
}

fn process_transcode_batches<'a>(
    inputs: &'a [JpegTileBatchInput<'a>],
    mut attempt: impl FnMut(
        &'a [JpegTileBatchInput<'a>],
    ) -> Result<
        j2k_transcode::EncodedTranscodeBatch,
        j2k_transcode::JpegToHtj2kError,
    >,
    mut append: impl FnMut(usize, j2k_transcode::EncodedTranscodeBatch) -> Result<(), Error>,
) -> Result<(), Error> {
    if inputs.is_empty() {
        return Ok(());
    }
    let stack_capacity = usize::BITS as usize - inputs.len().leading_zeros() as usize;
    let mut pending = Vec::new();
    pending
        .try_reserve_exact(stack_capacity)
        .map_err(allocation_error(
            "direct JPEG transcode retry plan exceeds available memory",
        ))?;
    pending.push((0, inputs));

    while let Some((start, batch_inputs)) = pending.pop() {
        match attempt(batch_inputs) {
            Ok(batch) => {
                if batch.tiles.len() != batch_inputs.len()
                    || batch.report.tile_count != batch_inputs.len()
                {
                    return Err(Error::Encode {
                        message: format!(
                            "direct JPEG transcode returned {} tile(s) for {} input(s)",
                            batch.tiles.len(),
                            batch_inputs.len()
                        ),
                    });
                }
                append(start, batch)?;
            }
            Err(j2k_transcode::JpegToHtj2kError::MemoryCapExceeded { requested, cap })
                if batch_inputs.len() > 1 && requested > cap =>
            {
                let middle = batch_inputs.len() / 2;
                let (left, right) = batch_inputs.split_at(middle);
                // LIFO order appends every successful group in input order.
                pending.push((start + middle, right));
                pending.push((start, left));
            }
            Err(error) => return Err(to_wsi_error(error)),
        }
    }
    Ok(())
}

fn options_for_profile(
    transfer_syntax: TransferSyntax,
    profile: JpegDirectHtj2kProfile,
) -> Result<JpegToHtj2kOptions, Error> {
    match profile {
        JpegDirectHtj2kProfile::Lossless53 => options_53(transfer_syntax),
        JpegDirectHtj2kProfile::Lossy97
        | JpegDirectHtj2kProfile::Lossy97Near
        | JpegDirectHtj2kProfile::Lossy97Balanced
        | JpegDirectHtj2kProfile::Lossy97Aggressive
        | JpegDirectHtj2kProfile::Lossy97Preview
        | JpegDirectHtj2kProfile::Lossy97Thumbnail => options_97(transfer_syntax, profile),
    }
}

fn options_53(transfer_syntax: TransferSyntax) -> Result<JpegToHtj2kOptions, Error> {
    if !self::transfer_syntax(transfer_syntax) {
        return Err(Error::Unsupported {
            reason: "direct JPEG to HTJ2K requires an HTJ2K lossless transfer syntax".into(),
        });
    }
    if !matches!(
        transfer_syntax,
        TransferSyntax::Htj2kLossless | TransferSyntax::Htj2kLosslessRpcl
    ) {
        return Err(Error::Unsupported {
            reason: "direct JPEG to HTJ2K 5/3 requires an HTJ2K lossless transfer syntax".into(),
        });
    }
    let mut options = JpegToHtj2kOptions::lossless_53();
    if transfer_syntax == TransferSyntax::Htj2kLosslessRpcl {
        options.encode_options.progression_order = EncodeProgressionOrder::Rpcl;
        options.encode_options.write_tlm = true;
    }
    Ok(options)
}

fn options_97(
    transfer_syntax: TransferSyntax,
    profile: JpegDirectHtj2kProfile,
) -> Result<JpegToHtj2kOptions, Error> {
    if transfer_syntax != TransferSyntax::Htj2k {
        return Err(Error::Unsupported {
            reason: "direct JPEG to HTJ2K 9/7 requires the general HTJ2K transfer syntax".into(),
        });
    }
    let mut options = JpegToHtj2kOptions::lossy_97();
    options.encode_options.irreversible_quantization_scale = profile
        .irreversible_quantization_scale()
        .ok_or_else(|| Error::Unsupported {
            reason: "direct JPEG to HTJ2K 9/7 requires an irreversible 9/7 profile".into(),
        })?;
    Ok(options)
}

fn to_wsi_error(source: j2k_transcode::JpegToHtj2kError) -> Error {
    Error::Encode {
        message: format!("direct JPEG to HTJ2K transcode failed: {source}"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{export_dicom, profile_dicom_routes};
    use super::*;
    use crate::api::Export;
    use crate::metadata::MetadataSource;
    use crate::options::{
        CodecValidation, EncodeBackendPreference, ExportOptions, JpegDirectHtj2kProfile,
        PixelReencodePolicy,
    };
    use crate::request::{ExportRequest, RouteProfileRequest};
    use crate::test_support::{encode_test_gray_jpeg, encode_test_jpeg, write_tiled_jpeg_tiff};

    #[test]
    fn options_for_97_profiles_set_expected_quantization_scales() {
        for (profile, scale) in [
            (JpegDirectHtj2kProfile::Lossy97Near, 2.0_f32),
            (JpegDirectHtj2kProfile::Lossy97, 5.0_f32),
            (JpegDirectHtj2kProfile::Lossy97Balanced, 5.0_f32),
            (JpegDirectHtj2kProfile::Lossy97Aggressive, 10.0_f32),
            (JpegDirectHtj2kProfile::Lossy97Preview, 20.0_f32),
            (JpegDirectHtj2kProfile::Lossy97Thumbnail, 50.0_f32),
        ] {
            let options = options_for_profile(TransferSyntax::Htj2k, profile).unwrap();
            assert_eq!(
                options
                    .encode_options
                    .irreversible_quantization_scale
                    .to_bits(),
                scale.to_bits()
            );
        }
    }

    #[test]
    fn direct_97_cpu_batch_matches_canonical_j2k_transcode() {
        let frames = [[160, 20, 40], [20, 160, 40]]
            .into_iter()
            .map(|rgb| Frame {
                data: encode_test_jpeg(32, 32, rgb),
                profile: PixelProfile {
                    components: 3,
                    bits_allocated: 8,
                    photometric_interpretation: "RGB",
                },
            })
            .collect::<Vec<_>>();
        let options = options_for_profile(
            TransferSyntax::Htj2k,
            JpegDirectHtj2kProfile::Lossy97Balanced,
        )
        .unwrap();
        let expected = frames
            .iter()
            .map(|frame| {
                j2k_transcode::jpeg_to_htj2k(&frame.data, &options)
                    .unwrap()
                    .codestream
            })
            .collect::<Vec<_>>();

        let actual = encode_frames_batch(
            &frames,
            TransferSyntax::Htj2k,
            JpegDirectHtj2kProfile::Lossy97Balanced,
            EncodeBackendPreference::CpuOnly,
        )
        .unwrap();

        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert_eq!(actual.unwrap().codestream, expected);
        }
    }

    #[test]
    fn direct_97_splits_a_typed_aggregate_workspace_refusal() {
        let frames = (0..8)
            .map(|index| Frame {
                data: encode_test_gray_jpeg(32, 32, 32 + index * 16),
                profile: PixelProfile {
                    components: 1,
                    bits_allocated: 8,
                    photometric_interpretation: "MONOCHROME2",
                },
            })
            .collect::<Vec<_>>();
        let options = options_for_profile(
            TransferSyntax::Htj2k,
            JpegDirectHtj2kProfile::Lossy97Balanced,
        )
        .unwrap();
        let inputs = frames
            .iter()
            .map(|frame| JpegTileBatchInput { bytes: &frame.data })
            .collect::<Vec<_>>();
        let expected = frames
            .iter()
            .map(|frame| {
                j2k_transcode::jpeg_to_htj2k(&frame.data, &options)
                    .unwrap()
                    .codestream
            })
            .collect::<Vec<_>>();

        let mut transcoder = JpegToHtj2kTranscoder::default();
        let mut attempts = 0;
        let mut actual = Vec::new();
        process_transcode_batches(
            &inputs,
            |batch_inputs| {
                attempts += 1;
                if batch_inputs.len() > 2 {
                    return Err(j2k_transcode::JpegToHtj2kError::MemoryCapExceeded {
                        requested: 2,
                        cap: 1,
                    });
                }
                transcoder.transcode_batch(batch_inputs, &options)
            },
            |_, batch| {
                actual.extend(
                    batch
                        .tiles
                        .into_iter()
                        .map(|outcome| outcome.unwrap().codestream),
                );
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(attempts, 7, "each refused group must split only once");
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert_eq!(actual, expected);
        }

        let mut single_attempts = 0;
        let single = process_transcode_batches(
            &inputs[..1],
            |_| {
                single_attempts += 1;
                Err(j2k_transcode::JpegToHtj2kError::MemoryCapExceeded {
                    requested: 2,
                    cap: 1,
                })
            },
            |_, _| Ok(()),
        );
        assert!(single.is_err());
        assert_eq!(single_attempts, 1, "a single-frame cap must not retry");
    }

    #[test]
    fn export_htj2k_rejects_native_color_jpeg_reencoding() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.svs");
        let out = tmp.path().join("out");
        let jpeg_a = encode_test_jpeg(8, 8, [160, 20, 40]);
        let jpeg_b = encode_test_jpeg(8, 8, [20, 160, 40]);
        write_tiled_jpeg_tiff(&source, 16, 8, 8, 8, &[jpeg_a, jpeg_b]);

        let error = export_dicom(ExportRequest {
            source_path: source,
            output_dir: out,
            options: ExportOptions {
                tile_size: 8,
                transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
                encode_backend: EncodeBackendPreference::CpuOnly,
                codec_validation: CodecValidation::Disabled,
                source_device_decode: false,
                pixel_reencode: PixelReencodePolicy::Never,
                ..ExportOptions::default()
            },
            color_management: crate::ColorManagement::SourceOrSrgb,
            metadata: MetadataSource::ResearchPlaceholder,
            level_filter: None,
        })
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("pixel re-encoding fallback is disabled"),
            "{error}"
        );
        assert!(error.contains("ProfileUnsupported"), "{error}");
    }

    #[test]
    fn export_general_htj2k_from_native_jpeg_tiles_rejects_nonconformant_direct_97() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.svs");
        let out = tmp.path().join("out");
        let jpeg_a = encode_test_jpeg(8, 8, [160, 20, 40]);
        let jpeg_b = encode_test_jpeg(8, 8, [20, 160, 40]);
        write_tiled_jpeg_tiff(&source, 16, 8, 8, 8, &[jpeg_a, jpeg_b]);

        let err = export_dicom(ExportRequest {
            source_path: source,
            output_dir: out,
            options: ExportOptions {
                tile_size: 8,
                transfer_syntax: TransferSyntax::Htj2k,
                jpeg_direct_htj2k_profile: JpegDirectHtj2kProfile::Lossy97,
                encode_backend: EncodeBackendPreference::CpuOnly,
                codec_validation: CodecValidation::Disabled,
                source_device_decode: false,
                ..ExportOptions::default()
            },
            color_management: crate::ColorManagement::SourceOrSrgb,
            metadata: MetadataSource::ResearchPlaceholder,
            level_filter: None,
        })
        .expect_err("YBR_FULL direct HTJ2K should not be emitted for VL WSI");

        assert!(err
            .to_string()
            .contains("pixel re-encoding fallback is disabled"));
    }

    #[test]
    fn source_aware_jpeg_backed_export_defaults_to_jpeg_passthrough() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.svs");
        let out = tmp.path().join("out");
        let jpeg_a = encode_test_jpeg(8, 8, [160, 20, 40]);
        let jpeg_b = encode_test_jpeg(8, 8, [20, 160, 40]);
        write_tiled_jpeg_tiff(&source, 16, 8, 8, 8, &[jpeg_a, jpeg_b]);

        let report = Export::from_slide(&source)
            .to_directory(&out)
            .with_research_placeholder_metadata()
            .with_options(ExportOptions {
                tile_size: 8,
                transfer_syntax: TransferSyntax::JpegBaseline8Bit,
                encode_backend: EncodeBackendPreference::CpuOnly,
                codec_validation: CodecValidation::Disabled,
                source_device_decode: false,
                ..ExportOptions::default()
            })
            .color_management(crate::ColorManagement::SourceOrSrgb)
            .source_aware_transfer_syntax()
            .run()
            .unwrap();

        assert_eq!(report.metrics.routes.total_frames, 2);
        assert_eq!(
            report.metrics.jpeg_direct_htj2k.jpeg_direct_htj2k_53_frames,
            0
        );
        assert_eq!(report.metrics.routes.jpeg_passthrough_frames, 2);
        assert_eq!(report.metrics.routes.jpeg_decode_fallback_frames, 0);
        let object = wsi_dicom_core::open_file(&report.instances[0].path).unwrap();
        assert_eq!(
            object.meta().transfer_syntax_uid.trim_end_matches('\0'),
            TransferSyntax::JpegBaseline8Bit.uid()
        );
    }

    #[test]
    fn profile_dicom_routes_rejects_color_jpeg_reencoding() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg_a = encode_test_jpeg(8, 8, [160, 20, 40]);
        let jpeg_b = encode_test_jpeg(8, 8, [20, 160, 40]);
        let source = tmp.path().join("source.svs");
        write_tiled_jpeg_tiff(&source, 16, 8, 8, 8, &[jpeg_a, jpeg_b]);
        let encode_backend = if cfg!(all(feature = "metal", target_os = "macos")) {
            EncodeBackendPreference::RequireDevice
        } else {
            EncodeBackendPreference::CpuOnly
        };

        let error = profile_dicom_routes(RouteProfileRequest {
            source_path: source,
            options: ExportOptions {
                tile_size: 8,
                transfer_syntax: TransferSyntax::Htj2kLossless,
                encode_backend,
                codec_validation: CodecValidation::Disabled,
                source_device_decode: false,
                pixel_reencode: PixelReencodePolicy::Never,
                ..ExportOptions::default()
            },
            source_aware_transfer_syntax: false,
            level: 0,
            max_frames: 2,
        })
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("pixel re-encoding fallback is disabled"),
            "{error}"
        );
        assert!(error.contains("ProfileUnsupported"), "{error}");
    }

    #[test]
    #[cfg(all(feature = "metal", target_os = "macos"))]
    fn direct_97_require_device_uses_metal_ht_blocks_but_cpu_packetization() {
        let jpeg_a = encode_test_jpeg(8, 8, [160, 20, 40]);
        let jpeg_b = encode_test_jpeg(8, 8, [20, 160, 40]);
        let frames = vec![
            Frame {
                data: jpeg_a,
                profile: PixelProfile {
                    components: 3,
                    bits_allocated: 8,
                    photometric_interpretation: "YBR_FULL_422",
                },
            },
            Frame {
                data: jpeg_b,
                profile: PixelProfile {
                    components: 3,
                    bits_allocated: 8,
                    photometric_interpretation: "YBR_FULL_422",
                },
            },
        ];

        let batch = encode_frames_batch(
            &frames,
            TransferSyntax::Htj2k,
            JpegDirectHtj2kProfile::Lossy97,
            EncodeBackendPreference::RequireDevice,
        )
        .unwrap();

        assert_eq!(batch.len(), 2);
        let timings = batch[0]
            .as_ref()
            .expect("9/7 direct transcode should succeed")
            .timings
            .expect("first successful frame records batch timings");
        assert!(timings.accelerator_dispatches > 0);
        assert!(timings.htj2k_encode_ht_code_block_dispatches > 0);
        assert_eq!(timings.htj2k_encode_packetization_dispatches, 0);
    }
}
