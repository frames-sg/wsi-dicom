use std::time::Instant;

use j2k::{J2kProgressionOrder, J2kToHtj2kOptions, J2kView};
use j2k_core::{Colorspace, CompressedPayloadKind};
use rayon::prelude::*;

use wsi_rs::{Compression, RawCompressedTile};

use super::ensure_consistent_pixel_profile;
use super::frame_region::FrameExtent;
use super::raw_tile::raw_tile_copies_as_frame;
use crate::error::Error;
use crate::options::{CodecValidation, NormalizedExportOptions, TransferSyntax};
use crate::report::ExportMetrics;
use crate::tile::PixelProfile;

pub(super) struct BatchOutcome {
    pub(super) codestream: Vec<u8>,
    pub(super) profile: PixelProfile,
    transcode_micros: u128,
}

#[derive(Clone)]
pub(super) struct Frame {
    data: Vec<u8>,
    profile: PixelProfile,
}

pub(super) fn transfer_syntax(transfer_syntax: TransferSyntax) -> bool {
    matches!(
        transfer_syntax,
        TransferSyntax::Htj2kLossless | TransferSyntax::Htj2kLosslessRpcl
    )
}

/// The raw codestream recoded as `frame`, when it is exactly one frame with
/// the tile where the frame needs it; see [`raw_tile_copies_as_frame`].
pub(super) fn frame(
    raw: RawCompressedTile,
    frame: FrameExtent,
    transfer_syntax: TransferSyntax,
    profile: Option<PixelProfile>,
) -> Option<Frame> {
    if !self::transfer_syntax(transfer_syntax)
        || raw.width() != frame.columns
        || raw.height() != frame.rows
        || !raw_tile_copies_as_frame(&raw, frame)
        || !matches!(
            raw.compression(),
            Compression::Jp2kRgb | Compression::Jp2kYcbcr
        )
    {
        return None;
    }
    Some(Frame {
        data: raw.into_data(),
        profile: profile?,
    })
}

/// Recodes the frames of `planned` that take the direct J2K route, indexed
/// like the plan.
///
/// The plan admits every reversible classic JPEG 2000 frame, but only the
/// recoder can tell whether a codestream's coding profile (its decomposition
/// levels, tiling and quantization) can be recoded from coefficients. A frame
/// it declines leaves the route here and has no recode: it is decoded and
/// re-encoded under the pixel re-encode policy, like a source the plan could
/// not route directly. So this runs before the batch is routed from the plan.
pub(super) fn recode_planned_batch(
    planned: &mut [super::LosslessJ2kPlannedFrame],
    options: &NormalizedExportOptions,
) -> Result<Vec<Option<Result<BatchOutcome, Error>>>, Error> {
    let transfer_syntax = options.semantics.transfer_syntax;
    let route_context = super::route_plan::RouteExecutionContext::new(
        transfer_syntax,
        options.execution.encode_backend,
    );
    let mut recoded = super::direct_batch::encode_selected_frames(
        planned,
        "J2K",
        |frame| {
            frame.route_decision(route_context).route
                == super::route_plan::PlannedFrameRoute::DirectJ2kToHtj2k
        },
        |frame| {
            frame.source_j2k.as_ref().ok_or_else(|| Error::Encode {
                message: "direct J2K route missing source J2K frame".into(),
            })
        },
        |frames| {
            encode_frame_refs_batch(frames, transfer_syntax, options.execution.codec_validation)
        },
    )?;
    for (frame, outcome) in planned.iter_mut().zip(&mut recoded) {
        if matches!(outcome, Some(Err(Error::Unsupported { .. }))) {
            frame.leave_direct_j2k_route(options.semantics.pixel_reencode, transfer_syntax)?;
            *outcome = None;
        }
    }
    Ok(recoded)
}

pub(super) fn record_success(
    metrics: &mut ExportMetrics,
    pixel_profile: &mut Option<PixelProfile>,
    direct: &BatchOutcome,
    mismatch_reason: &'static str,
) -> Result<(), Error> {
    ensure_consistent_pixel_profile(pixel_profile, direct.profile, mismatch_reason)?;
    metrics.record_pixel_profile(direct.profile);
    metrics.record_j2k_direct_htj2k_frame(direct.transcode_micros);
    Ok(())
}

fn encode_frame_refs_batch(
    frames: &[&Frame],
    transfer_syntax: TransferSyntax,
    codec_validation: CodecValidation,
) -> Result<Vec<Result<BatchOutcome, Error>>, Error> {
    let options = options(transfer_syntax, codec_validation)?;
    Ok(frames
        .par_iter()
        .map(|frame| {
            let started = Instant::now();
            let recoded =
                j2k::recode_j2k_to_htj2k_lossless(&frame.data, options).map_err(to_wsi_error)?;
            let profile = recoded_profile(&recoded.bytes, frame.profile)?;
            Ok(BatchOutcome {
                codestream: recoded.bytes,
                profile,
                transcode_micros: started.elapsed().as_micros(),
            })
        })
        .collect())
}

/// Describes the recoded codestream rather than the source frame.
///
/// Validate the component transform from the produced codestream before it
/// contributes to the instance-wide profile check.
fn recoded_profile(codestream: &[u8], source: PixelProfile) -> Result<PixelProfile, Error> {
    let view = J2kView::parse(codestream).map_err(|err| Error::Encode {
        message: format!("direct J2K to HTJ2K recode produced an invalid codestream: {err}"),
    })?;
    let photometric_interpretation = match (source.components, view.info().colorspace) {
        (1, Colorspace::Grayscale | Colorspace::SGray) => "MONOCHROME2",
        (3, Colorspace::Rgb | Colorspace::SRgb) => "RGB",
        (3, Colorspace::Rct) => "YBR_RCT",
        (components, colorspace) => {
            return Err(Error::Encode {
                message: format!(
                    "direct J2K to HTJ2K recode produced unsupported {components}-component colorspace {colorspace:?}"
                ),
            });
        }
    };
    Ok(PixelProfile {
        photometric_interpretation,
        ..source
    })
}

fn options(
    transfer_syntax: TransferSyntax,
    codec_validation: CodecValidation,
) -> Result<J2kToHtj2kOptions, Error> {
    if !self::transfer_syntax(transfer_syntax) {
        return Err(Error::Unsupported {
            reason: "direct J2K to HTJ2K recode requires an HTJ2K lossless transfer syntax".into(),
        });
    }
    let progression = if transfer_syntax == TransferSyntax::Htj2kLosslessRpcl {
        J2kProgressionOrder::Rpcl
    } else {
        J2kProgressionOrder::Lrcp
    };
    Ok(J2kToHtj2kOptions::new(
        CompressedPayloadKind::Jpeg2000Codestream,
        progression,
        codec_validation.to_j2k_validation(),
    )
    .with_coefficient_only())
}

/// `Unsupported` is how the coefficient-only recoder declines a source it
/// would have to decode; every other error is a failed recode.
fn to_wsi_error(source: j2k::J2kError) -> Error {
    let message = format!("direct J2K to HTJ2K recode failed: {source}");
    match source {
        j2k::J2kError::Unsupported(_) => Error::Unsupported { reason: message },
        _ => Error::Encode { message },
    }
}

#[cfg(test)]
mod tests {
    use j2k::J2kLosslessSamples;
    use wsi_dicom_core::tags;

    use crate::encode::encode_dicom_lossless;
    use crate::metadata::MetadataSource;
    use crate::options::{EncodeBackendPreference, ExportOptions};
    use crate::request::ExportRequest;
    use crate::test_support::{
        assert_htj2k_rpcl_codestream, decode_j2k_frame_for_test,
        dicom_fragment_payload_without_padding, write_tiled_jp2k_rgb_tiff,
    };

    use super::super::export_dicom;
    use super::*;

    #[test]
    fn export_htj2k_from_native_j2k_tiles_uses_direct_coefficient_recode() {
        let tmp = tempfile::tempdir().unwrap();
        let width = 64;
        let height = 64;
        let bytes: Vec<u8> = (0..width * height * 3)
            .map(|value| ((value * 37 + 11) & 0xFF) as u8)
            .collect();
        let samples =
            J2kLosslessSamples::new(&bytes, width, height, 3, 8, false).expect("valid samples");
        let codestream = encode_dicom_lossless(
            samples,
            TransferSyntax::Jpeg2000Lossless,
            EncodeBackendPreference::CpuOnly,
            CodecValidation::Disabled,
        )
        .unwrap();
        let source = tmp.path().join("source.svs");
        write_tiled_jp2k_rgb_tiff(
            &source,
            width,
            height,
            width,
            height,
            std::slice::from_ref(&codestream),
        );

        let report = export_dicom(ExportRequest {
            source_path: source,
            output_dir: tmp.path().join("out"),
            options: ExportOptions {
                tile_size: width,
                transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
                encode_backend: EncodeBackendPreference::RequireDevice,
                codec_validation: CodecValidation::Disabled,
                source_device_decode: true,
                ..ExportOptions::default()
            },
            color_management: crate::ColorManagement::SourceOrSrgb,
            metadata: MetadataSource::ResearchPlaceholder,
            level_filter: None,
        })
        .unwrap();

        assert_eq!(report.metrics.routes.total_frames, 1);
        assert_eq!(report.metrics.routes.j2k_direct_htj2k_frames, 1);
        assert_eq!(report.metrics.routes.j2k_passthrough_frames, 0);
        assert_eq!(report.metrics.routes.cpu_input_frames, 0);
        assert_eq!(report.metrics.routes.gpu_input_decode_frames, 0);
        assert_eq!(report.metrics.routes.gpu_encode_frames, 0);
        assert_eq!(report.metrics.routes.cpu_fallback_frames, 0);

        let object = wsi_dicom_core::open_file(&report.instances[0].path).unwrap();
        assert_eq!(
            object.meta().transfer_syntax_uid.trim_end_matches('\0'),
            TransferSyntax::Htj2kLosslessRpcl.uid()
        );
        let fragments = object
            .element(tags::PIXEL_DATA)
            .unwrap()
            .value()
            .fragments()
            .unwrap();
        assert_eq!(fragments.len(), 1);
        let payload = dicom_fragment_payload_without_padding(&fragments[0]);
        assert_ne!(payload, codestream);
        assert_htj2k_rpcl_codestream(payload);
        assert_eq!(
            decode_j2k_frame_for_test(payload, width, height, 3, 8),
            bytes
        );
    }

    #[test]
    fn rct_source_requiring_pixel_reencoding_is_rejected() {
        let bytes: Vec<u8> = (0..32_u32 * 32)
            .flat_map(|i| [(i % 251) as u8, (i * 7 % 253) as u8, (i * 13 % 241) as u8])
            .collect();
        let samples = j2k::J2kLosslessSamples::new(&bytes, 32, 32, 3, 8, false).unwrap();
        let source = crate::encode::encode_dicom_lossless(
            samples,
            TransferSyntax::Jpeg2000Lossless,
            crate::options::EncodeBackendPreference::CpuOnly,
            CodecValidation::RoundTrip,
        )
        .unwrap();
        assert_eq!(
            J2kView::parse(&source).unwrap().info().colorspace,
            Colorspace::Rct
        );
        let frame = Frame {
            data: source,
            profile: PixelProfile {
                components: 3,
                bits_allocated: 8,
                photometric_interpretation: "YBR_RCT",
            },
        };

        let error = encode_frame_refs_batch(
            &[&frame],
            TransferSyntax::Htj2kLosslessRpcl,
            CodecValidation::RoundTrip,
        )
        .unwrap()
        .pop()
        .unwrap()
        .err()
        .expect("unsupported coefficient extraction must not re-encode pixels");
        assert!(error.to_string().contains("pixel-domain re-encoding"));
    }
}
