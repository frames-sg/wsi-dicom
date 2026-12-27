use dicom_dictionary_std::uids;
use wsi_rs::Compression;

use crate::validation::unpadded;
use crate::{Error, TransferSyntax};

pub(crate) const JPEG_BASELINE_METHOD: &str = "ISO_10918_1";
pub(crate) const JPEG_2000_METHOD: &str = "ISO_15444_1";
pub(crate) const HTJ2K_METHOD: &str = "ISO_15444_15";
/// JPEG XR (ISO/IEC 29199-2). Not among the PS3.3 C.7.6.1.1.5.1 Defined
/// Terms; Defined Terms may be extended, and this follows their pattern.
pub(crate) const JPEG_XR_METHOD: &str = "ISO_29199_2";
pub(crate) const JPEG_LS_METHOD: &str = "ISO_14495_1";

/// Lossy Image Compression Method for pixels a source stored with
/// `compression`, or `None` for lossless storage, which includes whole PNG
/// and BMP files. JPEG 2000 and JPEG-LS can be lossless, but a reported codec
/// alone does not say so; they are recorded as lossy rather than risk
/// declaring lossy pixels lossless. A codec this crate does not know is an
/// error, for the same reason.
pub(crate) fn lossy_method_for_compression(
    compression: Compression,
) -> Result<Option<&'static str>, Error> {
    match compression {
        Compression::Jpeg => Ok(Some(JPEG_BASELINE_METHOD)),
        Compression::JpegXr => Ok(Some(JPEG_XR_METHOD)),
        Compression::Jp2kRgb | Compression::Jp2kYcbcr => Ok(Some(JPEG_2000_METHOD)),
        Compression::JpegLs => Ok(Some(JPEG_LS_METHOD)),
        lossless if is_general_purpose_lossless(lossless) => Ok(None),
        other => Err(Error::Metadata {
            reason: format!(
                "source codec {other:?} cannot be classified as lossless or lossy, so its compression history cannot be recorded"
            ),
        }),
    }
}

/// Storage without image coding, with general-purpose lossless coding, or as
/// a whole PNG or BMP file.
fn is_general_purpose_lossless(compression: Compression) -> bool {
    matches!(
        compression,
        Compression::None
            | Compression::Lzw
            | Compression::Deflate
            | Compression::Zstd
            | Compression::Rle
            | Compression::PackBits
            | Compression::Png
            | Compression::Bmp
    )
}

/// Whether pixels stored with `compression` can only be kept by a
/// compressed-domain route, so decoding them is a re-encode the
/// `pixel_reencode` policy governs. General-purpose lossless coding is not,
/// nor are PNG and BMP files, which are lossless and have no DICOM transfer
/// syntax to keep them in; a codec this crate does not know is treated as an
/// image codec.
pub(crate) fn is_image_codec(compression: Compression) -> bool {
    !is_general_purpose_lossless(compression)
}

pub(crate) fn method_for_lossy_transfer_syntax(uid: &str) -> Option<&'static str> {
    let uid = uid.trim_end_matches('\0');
    [
        (TransferSyntax::JpegBaseline8Bit, JPEG_BASELINE_METHOD),
        (TransferSyntax::Jpeg2000, JPEG_2000_METHOD),
        (TransferSyntax::Htj2k, HTJ2K_METHOD),
    ]
    .into_iter()
    .find_map(|(transfer_syntax, method)| (transfer_syntax.uid() == uid).then_some(method))
}

/// What a Transfer Syntax UID alone says of lossy compression of the Pixel
/// Data conveyed in it (PS3.5 8.2, 10 and Annex A).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransferSyntaxLoss {
    /// The syntax admits only lossy coding, so Pixel Data in it has undergone
    /// lossy compression.
    Lossy,
    /// The syntax admits lossless and lossy coding alike, and only the
    /// codestream shows which one produced it.
    CodestreamDecides,
}

/// How Transfer Syntax `uid`, with or without its padding, bears on lossy
/// compression. `None` for a syntax that conveys the Pixel Data uncompressed
/// or admits only lossless coding, for the JPIP Referenced syntaxes, which
/// convey no Pixel Data (PS3.5 A.6, A.7, A.11 and A.12), and for a UID PS3.6
/// Table A-1 does not register as a Transfer Syntax: an unknown or private
/// syntax gets none of the allowances made for lossy Pixel Data.
///
/// Unlike [`method_for_lossy_transfer_syntax`], which names the method of the
/// syntaxes the exporter writes, this covers every Transfer Syntax of PS3.6.
pub(crate) fn transfer_syntax_loss(uid: &str) -> Option<TransferSyntaxLoss> {
    use TransferSyntaxLoss::{CodestreamDecides, Lossy};

    Some(match unpadded(uid) {
        // PS3.5 10.3 names Process 1 and Process 4 the defaults "for Lossy
        // JPEG Image Compression"; Table F.1-1 lists Processes 1, 2 and 4 as
        // lossy (DCT).
        uids::JPEG_BASELINE8_BIT | uids::JPEG_EXTENDED12_BIT => Lossy,
        // The retired DCT processes of PS3.6 Table A-1: Extended (3 & 5),
        // Spectral Selection (6 to 9) and Full Progression (10 to 13),
        // Non-Hierarchical, then the same Hierarchical (16 to 27). "The lossy
        // coding is based on the discrete cosine transform" (PS3.5 F.1). The
        // retired lossless processes, 15, 28 and 29 (.58, .65 and .66), are
        // not among them. Written out because the dictionary's constants for
        // retired UIDs are deprecated.
        "1.2.840.10008.1.2.4.52"
        | "1.2.840.10008.1.2.4.53"
        | "1.2.840.10008.1.2.4.54"
        | "1.2.840.10008.1.2.4.55"
        | "1.2.840.10008.1.2.4.56"
        | "1.2.840.10008.1.2.4.59"
        | "1.2.840.10008.1.2.4.60"
        | "1.2.840.10008.1.2.4.61"
        | "1.2.840.10008.1.2.4.62"
        | "1.2.840.10008.1.2.4.63"
        | "1.2.840.10008.1.2.4.64" => Lossy,
        // PS3.5 A.4.3: the near-lossless mode "can, at the discretion of the
        // encoder, be used to compress images with an error constrained to a
        // value of zero, resulting in no loss of information".
        uids::JPEGLS_NEAR_LOSSLESS => CodestreamDecides,
        // PS3.5 A.4.4: each "specifies the use of either" the lossless
        // (reversible) or the lossy (irreversible) mode, of JPEG 2000 Part 1,
        // of its Part 2 multiple component extensions and of HTJ2K; "since
        // it may have been lossy compressed", Pixel Data received in them
        // keeps the waiver of PS3.5 10.1 (10.6 and 10.18).
        uids::JPEG2000 | uids::JPEG2000MC | uids::HTJ2K => CodestreamDecides,
        // PS3.5 8.2.5 and 8.2.6: "MPEG2 compression is inherently lossy".
        uids::MPEG2MPML | uids::MPEG2MPMLF | uids::MPEG2MPHL | uids::MPEG2MPHLF => Lossy,
        // PS3.5 8.2.7 and 8.2.8: "MPEG-4 AVC/H.264 compression / High Profile
        // compression is inherently lossy"; 8.2.9 gives the Stereo High
        // Profile the properties of 8.2.8.
        uids::MPEG4HP41
        | uids::MPEG4HP41F
        | uids::MPEG4HP41BD
        | uids::MPEG4HP41BDF
        | uids::MPEG4HP422D
        | uids::MPEG4HP422DF
        | uids::MPEG4HP423D
        | uids::MPEG4HP423DF
        | uids::MPEG4HP42STEREO
        | uids::MPEG4HP42STEREOF => Lossy,
        // PS3.5 8.2.10 and 8.2.11 do not call HEVC/H.265 inherently lossy as
        // 8.2.5 to 8.2.8 do MPEG2 and AVC, and PS3.3 C.7.6.1.1.5.1 names its
        // method "HEVC/H.265 Lossy Compression" where it names theirs "MPEG2
        // Compression" and "MPEG-4 AVC/H.264 Compression": the Main and Main
        // 10 profiles of ITU-T H.265 let a coding unit bypass transform and
        // quantization (cu_transquant_bypass_flag), which codes it without
        // loss.
        uids::HEVCMP51 | uids::HEVCM10P51 => CodestreamDecides,
        // PS3.5 8.2.15: it "preserves the bits of the (lossy) JPEG encoding".
        uids::JPEGXLJPEG_RECOMPRESSION => Lossy,
        // PS3.5 8.2.15: "a potentially lossy compression of the original
        // image"; A.4.12: "any compression method in JPEG XL, including the
        // lossy, lossless or JPEG recompression mode".
        uids::JPEGXL => CodestreamDecides,
        _ => return None,
    })
}

/// Whether Pixel Data in Transfer Syntax `uid` is, or may be, lossy
/// compressed. The UID is all that is known of Pixel Data another system
/// holds, and the allowances for one that "has only access to the pixel data
/// in lossy compressed form" (PS3.18 8.7.3.1, 8.7.3.3 and 8.7.3.4) extend to
/// a syntax in which it "may have been lossy compressed" (PS3.5 10.6 and
/// 10.18). False for an unknown or private UID.
pub(crate) fn transfer_syntax_may_be_lossy(uid: &str) -> bool {
    transfer_syntax_loss(uid).is_some()
}

pub(crate) fn uncompressed_pixel_bytes(
    width: u64,
    height: u64,
    components: u64,
    bits_allocated: u16,
) -> Result<u64, Error> {
    let bytes_per_sample = u64::from(bits_allocated).div_ceil(8);
    width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(components))
        .and_then(|samples| samples.checked_mul(bytes_per_sample))
        .ok_or_else(|| Error::Metadata {
            reason: "lossy compression uncompressed byte count overflow".into(),
        })
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct LossyCompressionHistory {
    stages: Vec<LossyCompressionStage>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LossyCompressionStage {
    method: String,
    ratio: f64,
}

impl LossyCompressionHistory {
    pub(crate) fn from_byte_counts(
        method: impl Into<String>,
        uncompressed_bytes: u64,
        compressed_bytes: u64,
    ) -> Result<Self, Error> {
        let mut history = Self::default();
        history.push_byte_counts(method, uncompressed_bytes, compressed_bytes)?;
        Ok(history)
    }

    pub(crate) fn push_byte_counts(
        &mut self,
        method: impl Into<String>,
        uncompressed_bytes: u64,
        compressed_bytes: u64,
    ) -> Result<(), Error> {
        if compressed_bytes == 0 {
            return Err(Error::Metadata {
                reason:
                    "lossy compression history cannot estimate a ratio from zero compressed bytes"
                        .into(),
            });
        }
        self.push_declared(method, uncompressed_bytes as f64 / compressed_bytes as f64)
    }

    pub(crate) fn push_declared(
        &mut self,
        method: impl Into<String>,
        ratio: f64,
    ) -> Result<(), Error> {
        let method = method.into();
        if method.is_empty()
            || method.len() > 16
            || !method.bytes().all(|byte| {
                byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_' || byte == b' '
            })
        {
            return Err(Error::Metadata {
                reason: "lossy compression history method must be a valid scalar DICOM CS value"
                    .into(),
            });
        }
        if !ratio.is_finite() || ratio <= 0.0 {
            return Err(Error::Metadata {
                reason: "lossy compression history ratio must be finite and greater than zero"
                    .into(),
            });
        }
        self.stages.push(LossyCompressionStage { method, ratio });
        Ok(())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.stages.is_empty()
    }

    pub(crate) fn stages(&self) -> &[LossyCompressionStage] {
        &self.stages
    }

    pub(crate) fn append(&mut self, mut subsequent: Self) {
        self.stages.append(&mut subsequent.stages);
    }
}

impl LossyCompressionStage {
    pub(crate) fn method(&self) -> &str {
        &self.method
    }

    pub(crate) fn ratio(&self) -> f64 {
        self.ratio
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LossyCompressionByteCounts {
    method: &'static str,
    uncompressed_bytes: u64,
    compressed_bytes: u64,
}

impl LossyCompressionByteCounts {
    pub(crate) fn new(
        method: &'static str,
        uncompressed_bytes: u64,
        compressed_bytes: u64,
    ) -> Result<Self, Error> {
        if compressed_bytes == 0 {
            return Err(Error::Metadata {
                reason:
                    "lossy compression history cannot estimate a ratio from zero compressed bytes"
                        .into(),
            });
        }
        Ok(Self {
            method,
            uncompressed_bytes,
            compressed_bytes,
        })
    }

    pub(crate) fn from_raw_tile(
        method: &'static str,
        raw: &wsi_rs::RawCompressedTile,
    ) -> Result<Self, Error> {
        let uncompressed_bytes = uncompressed_pixel_bytes(
            u64::from(raw.width()),
            u64::from(raw.height()),
            u64::from(raw.samples_per_pixel()),
            raw.bits_allocated(),
        )?;
        let compressed_bytes = u64::try_from(raw.data().len()).map_err(|_| Error::Metadata {
            reason: "lossy compressed tile byte count exceeds u64".into(),
        })?;
        Self::new(method, uncompressed_bytes, compressed_bytes)
    }
}

#[derive(Debug, Default)]
pub(crate) struct LossyCompressionAccumulator {
    stages: Vec<LossyCompressionByteCounts>,
}

impl LossyCompressionAccumulator {
    pub(crate) fn observe(&mut self, observed: &LossyCompressionByteCounts) -> Result<(), Error> {
        if let Some(stage) = self
            .stages
            .iter_mut()
            .find(|stage| stage.method == observed.method)
        {
            stage.uncompressed_bytes = stage
                .uncompressed_bytes
                .checked_add(observed.uncompressed_bytes)
                .ok_or_else(|| Error::Metadata {
                    reason: "lossy uncompressed byte count overflow".into(),
                })?;
            stage.compressed_bytes = stage
                .compressed_bytes
                .checked_add(observed.compressed_bytes)
                .ok_or_else(|| Error::Metadata {
                    reason: "lossy compressed byte count overflow".into(),
                })?;
        } else {
            self.stages.push(observed.clone());
        }
        Ok(())
    }

    pub(crate) fn observe_bytes(
        &mut self,
        method: &'static str,
        uncompressed_bytes: u64,
        compressed_bytes: u64,
    ) -> Result<(), Error> {
        self.observe(&LossyCompressionByteCounts::new(
            method,
            uncompressed_bytes,
            compressed_bytes,
        )?)
    }

    pub(crate) fn observe_encoded_frame(
        &mut self,
        method: &'static str,
        uncompressed_bytes: u64,
        encoded: &[u8],
    ) -> Result<(), Error> {
        let compressed_bytes = u64::try_from(encoded.len()).map_err(|_| Error::Metadata {
            reason: "lossy encoded frame byte count exceeds u64".into(),
        })?;
        self.observe_bytes(method, uncompressed_bytes, compressed_bytes)
    }

    pub(crate) fn into_history(self) -> Result<LossyCompressionHistory, Error> {
        let mut history = LossyCompressionHistory::default();
        for stage in self.stages {
            history.push_byte_counts(
                stage.method,
                stage.uncompressed_bytes,
                stage.compressed_bytes,
            )?;
        }
        Ok(history)
    }
}

#[cfg(test)]
#[path = "lossy/tests.rs"]
mod tests;
