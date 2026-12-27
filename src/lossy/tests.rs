use super::*;

#[test]
fn packbits_png_and_bmp_sources_are_lossless_general_purpose_storage() {
    for compression in [Compression::PackBits, Compression::Png, Compression::Bmp] {
        assert_eq!(lossy_method_for_compression(compression).unwrap(), None);
        assert!(!is_image_codec(compression), "{compression:?}");
    }
    for compression in [Compression::Jpeg, Compression::JpegXr, Compression::Jp2kRgb] {
        assert!(is_image_codec(compression), "{compression:?}");
    }
    assert!(is_image_codec(Compression::Other(34_712)));
}

#[test]
fn lossy_transfer_syntaxes_name_their_compression_method() {
    for (uid, method) in [
        ("1.2.840.10008.1.2.4.50", Some(JPEG_BASELINE_METHOD)),
        ("1.2.840.10008.1.2.4.91", Some(JPEG_2000_METHOD)),
        ("1.2.840.10008.1.2.4.203", Some(HTJ2K_METHOD)),
        ("1.2.840.10008.1.2.4.50\0", Some(JPEG_BASELINE_METHOD)),
        ("1.2.840.10008.1.2.4.90", None),
        ("1.2.840.10008.1.2.4.201", None),
        ("1.2.840.10008.1.2.4.202", None),
        ("1.2.840.10008.1.2.4.70", None),
        ("1.2.840.10008.1.2.1", None),
        ("", None),
    ] {
        assert_eq!(method_for_lossy_transfer_syntax(uid), method, "{uid:?}");
    }
}

#[test]
fn declared_history_rejects_invalid_dicom_method_and_ratio_values() {
    let mut history = LossyCompressionHistory::default();

    assert!(history.push_declared("lowercase", 2.0).is_err());
    assert!(history
        .push_declared("METHOD_NAME_LONGER_THAN_16", 2.0)
        .is_err());
    assert!(history.push_declared(JPEG_BASELINE_METHOD, 0.0).is_err());
    history.push_declared(JPEG_BASELINE_METHOD, 2.0).unwrap();
}

/// Every Transfer Syntax of PS3.6 Table A-1 (2026e), with what its UID says
/// of lossy compression. The table is written out here, apart from the
/// classification, so that a syntax moved or dropped there fails.
const TRANSFER_SYNTAXES: &[(&str, Option<TransferSyntaxLoss>)] = {
    use TransferSyntaxLoss::{CodestreamDecides, Lossy};
    &[
        ("1.2.840.10008.1.2", None),
        ("1.2.840.10008.1.2.1", None),
        ("1.2.840.10008.1.2.1.98", None),
        ("1.2.840.10008.1.2.1.99", None),
        ("1.2.840.10008.1.2.2", None),
        // JPEG: the DCT processes are lossy, the DPCM ones lossless.
        ("1.2.840.10008.1.2.4.50", Some(Lossy)),
        ("1.2.840.10008.1.2.4.51", Some(Lossy)),
        ("1.2.840.10008.1.2.4.52", Some(Lossy)),
        ("1.2.840.10008.1.2.4.53", Some(Lossy)),
        ("1.2.840.10008.1.2.4.54", Some(Lossy)),
        ("1.2.840.10008.1.2.4.55", Some(Lossy)),
        ("1.2.840.10008.1.2.4.56", Some(Lossy)),
        ("1.2.840.10008.1.2.4.57", None),
        ("1.2.840.10008.1.2.4.58", None),
        ("1.2.840.10008.1.2.4.59", Some(Lossy)),
        ("1.2.840.10008.1.2.4.60", Some(Lossy)),
        ("1.2.840.10008.1.2.4.61", Some(Lossy)),
        ("1.2.840.10008.1.2.4.62", Some(Lossy)),
        ("1.2.840.10008.1.2.4.63", Some(Lossy)),
        ("1.2.840.10008.1.2.4.64", Some(Lossy)),
        ("1.2.840.10008.1.2.4.65", None),
        ("1.2.840.10008.1.2.4.66", None),
        ("1.2.840.10008.1.2.4.70", None),
        // JPEG-LS.
        ("1.2.840.10008.1.2.4.80", None),
        ("1.2.840.10008.1.2.4.81", Some(CodestreamDecides)),
        // JPEG 2000 Part 1 and Part 2, then JPIP Referenced.
        ("1.2.840.10008.1.2.4.90", None),
        ("1.2.840.10008.1.2.4.91", Some(CodestreamDecides)),
        ("1.2.840.10008.1.2.4.92", None),
        ("1.2.840.10008.1.2.4.93", Some(CodestreamDecides)),
        ("1.2.840.10008.1.2.4.94", None),
        ("1.2.840.10008.1.2.4.95", None),
        // MPEG2, MPEG-4 AVC/H.264 and HEVC/H.265.
        ("1.2.840.10008.1.2.4.100", Some(Lossy)),
        ("1.2.840.10008.1.2.4.100.1", Some(Lossy)),
        ("1.2.840.10008.1.2.4.101", Some(Lossy)),
        ("1.2.840.10008.1.2.4.101.1", Some(Lossy)),
        ("1.2.840.10008.1.2.4.102", Some(Lossy)),
        ("1.2.840.10008.1.2.4.102.1", Some(Lossy)),
        ("1.2.840.10008.1.2.4.103", Some(Lossy)),
        ("1.2.840.10008.1.2.4.103.1", Some(Lossy)),
        ("1.2.840.10008.1.2.4.104", Some(Lossy)),
        ("1.2.840.10008.1.2.4.104.1", Some(Lossy)),
        ("1.2.840.10008.1.2.4.105", Some(Lossy)),
        ("1.2.840.10008.1.2.4.105.1", Some(Lossy)),
        ("1.2.840.10008.1.2.4.106", Some(Lossy)),
        ("1.2.840.10008.1.2.4.106.1", Some(Lossy)),
        ("1.2.840.10008.1.2.4.107", Some(CodestreamDecides)),
        ("1.2.840.10008.1.2.4.108", Some(CodestreamDecides)),
        // JPEG XL.
        ("1.2.840.10008.1.2.4.110", None),
        ("1.2.840.10008.1.2.4.111", Some(Lossy)),
        ("1.2.840.10008.1.2.4.112", Some(CodestreamDecides)),
        // HTJ2K, then JPIP HTJ2K Referenced.
        ("1.2.840.10008.1.2.4.201", None),
        ("1.2.840.10008.1.2.4.202", None),
        ("1.2.840.10008.1.2.4.203", Some(CodestreamDecides)),
        ("1.2.840.10008.1.2.4.204", None),
        ("1.2.840.10008.1.2.4.205", None),
        ("1.2.840.10008.1.2.5", None),
        ("1.2.840.10008.1.2.6.1", None),
        ("1.2.840.10008.1.2.6.2", None),
        ("1.2.840.10008.1.2.7.1", None),
        ("1.2.840.10008.1.2.7.2", None),
        ("1.2.840.10008.1.2.7.3", None),
        ("1.2.840.10008.1.2.8.1", None),
        ("1.2.840.10008.1.20", None),
    ]
};

#[test]
fn every_registered_transfer_syntax_is_classified_as_lossy_possibly_lossy_or_neither() {
    for &(uid, loss) in TRANSFER_SYNTAXES {
        assert_eq!(transfer_syntax_loss(uid), loss, "{uid}");
        assert_eq!(transfer_syntax_may_be_lossy(uid), loss.is_some(), "{uid}");
        // A UID of odd length is padded with one NULL (PS3.5 9.1); a SPACE
        // is tolerated as elsewhere in the crate.
        for padding in ["\0", " "] {
            let padded = format!("{uid}{padding}");
            assert_eq!(transfer_syntax_loss(&padded), loss, "{padded:?}");
        }
    }
}

#[test]
fn an_unknown_or_private_transfer_syntax_is_not_taken_for_lossy() {
    for uid in [
        "",
        "1.2.840.10008.1.2.4",
        "1.2.840.10008.1.2.4.5",
        "1.2.840.10008.1.2.4.500",
        "1.2.840.10008.1.2.4.999",
        "1.2.826.0.1.3680043.10.999.1",
        "2.25.1",
        " 1.2.840.10008.1.2.4.50",
        "not a UID",
    ] {
        assert_eq!(transfer_syntax_loss(uid), None, "{uid:?}");
        assert!(!transfer_syntax_may_be_lossy(uid), "{uid:?}");
    }
}

/// The classification covers the export's own lookup: every syntax the
/// exporter names a lossy method for may be lossy, and none it writes as
/// lossless is.
#[test]
fn the_classification_agrees_with_the_syntaxes_the_exporter_writes() {
    for transfer_syntax in TransferSyntax::ALL {
        let uid = transfer_syntax.uid();
        assert_eq!(
            transfer_syntax_may_be_lossy(uid),
            method_for_lossy_transfer_syntax(uid).is_some(),
            "{uid}"
        );
        assert_eq!(
            transfer_syntax_may_be_lossy(uid),
            !transfer_syntax.is_lossless(),
            "{uid}"
        );
    }
}
