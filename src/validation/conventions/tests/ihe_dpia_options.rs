//! File and set regressions for the DPIA 1.5 options.

use dicom_core::value::PixelFragmentSequence;
use dicom_core::{DataElement, VR};
use dicom_dictionary_std::{tags, uids};

use super::fixture::{item, sq, text, Image};
use super::*;
use crate::validation::conventions::ihe_dpia_options as profile;

const P: &[ConventionProfile] = &[
    ConventionProfile::IheDpiaPyramid,
    ConventionProfile::IheDpiaComplete,
];
const JPEG: &[ConventionProfile] = &[ConventionProfile::IheDpiaJpeg];
/// The conflict note every completion KOS of the edition carries.
pub(super) const KOS_NOTE: &str = "convention-ihe-dpia-complete-specimen-standard-extended";

#[test]
fn a_monochrome_image_is_outside_the_true_color_option() {
    let scan = Scan::conformant(70).edit(VOLUME_3, |object| {
        object.put(text(
            tags::PHOTOMETRIC_INTERPRETATION,
            VR::CS,
            "MONOCHROME2",
        ));
    });
    assert_outcome(
        "options-monochrome",
        &scan,
        P,
        &["convention-ihe-dpia-pyramid-true-color"],
        &[KOS_NOTE],
    );
}

#[test]
fn the_option_requires_a_pyramid_tiled_full_and_one_z_plane() {
    let single = Scan::conformant(71).without(VOLUME_2).without(VOLUME_3);
    assert_outcome(
        "options-single-layer",
        &single,
        P,
        &["convention-ihe-dpia-pyramid-layers"],
        &[KOS_NOTE],
    );
    let per_frame = Scan::conformant(72).edit(VOLUME_2, |object| {
        object.put(sq(
            tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![item(Vec::new())],
        ));
    });
    assert_outcome(
        "options-per-frame",
        &per_frame,
        P,
        &["convention-ihe-dpia-pyramid-tiled-full"],
        &[KOS_NOTE],
    );
    // Unlike the connectathon check, DPIA requires the focal plane count.
    let no_planes = Scan::conformant(73).edit(VOLUME_2, |object| {
        object.remove_element(tags::TOTAL_PIXEL_MATRIX_FOCAL_PLANES);
    });
    let report = assert_outcome(
        "options-no-focal-planes",
        &no_planes,
        P,
        &["convention-ihe-dpia-pyramid-single-z-plane"],
        &[KOS_NOTE],
    );
    assert!(
        failure_message(&report, "convention-ihe-dpia-pyramid-single-z-plane")
            .contains("Total Pixel Matrix Focal Planes absent")
    );
    let two_pyramids = Scan::conformant(74).edit(VOLUME_3, |object| {
        object.put(text(
            tags::PYRAMID_UID,
            VR::UI,
            "1.2.826.0.1.3680043.10.999.8.74.99",
        ));
    });
    let report = assert_outcome(
        "options-two-pyramids",
        &two_pyramids,
        P,
        &[
            "convention-ihe-dpia-pyramid-single-z-plane",
            "convention-ihe-dpia-pyramid-identity",
        ],
        &[KOS_NOTE],
    );
    let uids = "(value withheld: identifying; 33 characters), (value withheld: identifying; 34 characters)";
    assert_eq!(
        finding(&report, &profile::SINGLE_Z_PLANE),
        format!("the Series holds 2 pyramids (Pyramid UIDs {uids})")
    );
    assert_eq!(
        finding(&report, &profile::PYRAMID_IDENTITY),
        format!("the pyramid images have different Pyramid UIDs ({uids})")
    );
    let two_depths = Scan::conformant(86).edit(VOLUME_2, |object| {
        object.put(sq(
            tags::TOTAL_PIXEL_MATRIX_ORIGIN_SEQUENCE,
            vec![item(vec![
                text(tags::X_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, VR::DS, "20"),
                text(tags::Y_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, VR::DS, "10"),
                text(tags::Z_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, VR::DS, "2.5"),
            ])],
        ));
    });
    let report = assert_outcome(
        "options-two-depths",
        &two_depths,
        P,
        &["convention-ihe-dpia-pyramid-single-z-plane"],
        &[KOS_NOTE],
    );
    assert_eq!(
        finding(&report, &profile::SINGLE_Z_PLANE),
        "the pyramid images have different Total Pixel Matrix Origin Z Offsets (2.5, absent)"
    );
}

#[test]
fn pyramid_images_share_the_frame_of_reference() {
    let scan = Scan::conformant(75).edit(VOLUME_2, |object| {
        object.put(text(
            tags::FRAME_OF_REFERENCE_UID,
            VR::UI,
            "1.2.826.0.1.3680043.10.999.8.75.99",
        ));
    });
    assert_outcome(
        "options-frame-of-reference",
        &scan,
        P,
        &["convention-ihe-dpia-pyramid-identity"],
        &[KOS_NOTE],
    );
}

#[test]
fn one_scan_has_one_acquisition_uid() {
    let scan = Scan::conformant(76).edit(OVERVIEW, |object| {
        object.put(text(
            tags::ACQUISITION_UID,
            VR::UI,
            "1.2.826.0.1.3680043.10.999.8.76.99",
        ));
    });
    assert_outcome(
        "options-two-acquisitions",
        &scan,
        P,
        &["convention-ihe-dpia-pyramid-one-series-per-scan"],
        &[KOS_NOTE],
    );
}

#[test]
fn concatenation_members_are_not_permitted() {
    let scan = Scan::conformant(77).edit(VOLUME_1, |object| {
        object.put(DataElement::new(
            tags::CONCATENATION_FRAME_OFFSET_NUMBER,
            VR::UL,
            dicom_core::PrimitiveValue::from(0u32),
        ));
    });
    assert_outcome(
        "options-concatenation",
        &scan,
        P,
        &["convention-ihe-dpia-pyramid-no-concatenation"],
        &[KOS_NOTE],
    );
}

#[test]
fn encapsulated_pixel_data_needs_an_offset_table() {
    let scan = Scan::conformant(78).edit(VOLUME_1, |object| {
        let fragments = object
            .element(tags::PIXEL_DATA)
            .expect("Pixel Data")
            .value()
            .fragments()
            .expect("fragments")
            .to_vec();
        object.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OB,
            PixelFragmentSequence::new(Vec::<u32>::new(), fragments),
        ));
    });
    let report = assert_outcome(
        "options-no-offset-table",
        &scan,
        P,
        &["convention-ihe-dpia-pyramid-offset-table"],
        &[KOS_NOTE],
    );
    assert!(
        failure_message(&report, "convention-ihe-dpia-pyramid-offset-table")
            .contains("DPIA Rev. 1.5")
    );
}

#[test]
fn the_jpeg_option_requires_baseline_jpeg_layers() {
    let mut scan = Scan::conformant(79);
    let lossless = Image {
        syntax: uids::JPEG2000_LOSSLESS,
        ..Image::volume(3, 8, 0.002)
    }
    .object(&scan.slide);
    scan = scan.with(VOLUME_3, lossless);
    let report = assert_outcome(
        "options-jpeg-lossless-layer",
        &scan,
        JPEG,
        &["convention-ihe-dpia-jpeg-baseline"],
        &[],
    );
    assert!(
        failure_message(&report, "convention-ihe-dpia-jpeg-baseline")
            .contains(uids::JPEG2000_LOSSLESS)
    );
    // The True Color option alone does not constrain the Transfer Syntax.
    assert_outcome("options-lossless-layer", &scan, P, &[], &[KOS_NOTE]);
}

/// A code is the code it names whichever of Code Value, Long Code Value and
/// URN Code Value carries its identifier; which of them should is the IOD
/// checks' finding (PS3.3 8.1). A completion document titled in Long Code
/// Value is still the completion document, so its checks run.
#[test]
fn a_completion_document_is_recognised_in_any_code_value_attribute() {
    let long_coded = Scan::conformant(87).edit(COMPLETION, |object| {
        object.put(sq(
            tags::CONCEPT_NAME_CODE_SEQUENCE,
            vec![item(vec![
                text(tags::LONG_CODE_VALUE, VR::UC, "113034"),
                text(tags::CODING_SCHEME_DESIGNATOR, VR::SH, "DCM"),
                text(tags::CODE_MEANING, VR::LO, "Complete Acquisition Content"),
            ])],
        ));
    });
    let outcome = |name: &str, scan: &Scan| {
        let dir = FixtureDir::new(name);
        let report = report(&scan.write(&dir.path), P);
        (
            names_with(&report, ValidationStatus::Failed),
            names_with(&report, ValidationStatus::Skipped),
            advised(&report),
        )
    };
    assert_eq!(
        outcome("options-long-coded-completion", &long_coded),
        outcome("options-short-coded-completion", &Scan::conformant(88))
    );
}

#[test]
fn completion_checks_are_skipped_without_a_completion_document() {
    let scan = Scan::conformant(80).without(COMPLETION);
    let report = assert_outcome("options-no-completion", &scan, P, &[], &[]);
    assert_eq!(
        names_with(&report, ValidationStatus::Skipped),
        [
            "convention-ihe-dpia-complete-identity",
            "convention-ihe-dpia-complete-references",
            "convention-ihe-dpia-complete-series",
            "convention-ihe-dpia-complete-whole-images",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    );
}

#[test]
fn the_completion_document_lists_whole_images_of_the_scan() {
    let selected = Scan::conformant(81).edit(COMPLETION, |object| {
        let mut content = object.take(tags::CONTENT_SEQUENCE).expect("content");
        let image = &mut content.items_mut().expect("items")[0];
        let mut references = image
            .take(tags::REFERENCED_SOP_SEQUENCE)
            .expect("references");
        references.items_mut().expect("items")[0].put(text(
            tags::REFERENCED_FRAME_NUMBER,
            VR::IS,
            "1",
        ));
        image.put(references);
        object.put(content);
    });
    assert_outcome(
        "options-completion-frames",
        &selected,
        P,
        &["convention-ihe-dpia-complete-whole-images"],
        &[KOS_NOTE],
    );

    let mut incomplete = Scan::conformant(82);
    let images = fixture::images();
    let partial = fixture::completion(&incomplete.slide, &images[..4]);
    incomplete = incomplete.with(COMPLETION, partial);
    let report = assert_outcome(
        "options-completion-incomplete",
        &incomplete,
        P,
        &["convention-ihe-dpia-complete-references"],
        &[KOS_NOTE],
    );
    assert!(
        failure_message(&report, "convention-ihe-dpia-complete-references")
            .contains("overview.dcm")
    );
}

#[test]
fn the_completion_document_is_a_new_series_with_the_images_identity() {
    let series = Scan::conformant(83);
    let image_series = series.slide.series.clone();
    let same_series = series.edit(COMPLETION, |object| {
        object.put(text(tags::SERIES_INSTANCE_UID, VR::UI, &image_series));
    });
    assert_outcome(
        "options-completion-series",
        &same_series,
        P,
        &["convention-ihe-dpia-complete-series"],
        &[KOS_NOTE],
    );
    let other_patient = Scan::conformant(84).edit(COMPLETION, |object| {
        object.put(text(tags::PATIENT_ID, VR::LO, "SOMEONE-ELSE"));
        object.put(text(tags::CONTAINER_IDENTIFIER, VR::LO, "SLIDE-9"));
    });
    let report = assert_outcome(
        "options-completion-identity",
        &other_patient,
        P,
        &["convention-ihe-dpia-complete-identity"],
        &[KOS_NOTE],
    );
    let message = failure_message(&report, "convention-ihe-dpia-complete-identity");
    // The differing Patient ID and Container Identifier are named, their
    // Values withheld (PS3.15 Table E.1-1).
    assert!(
        message.contains("Patient ID is (value withheld: identifying; 12 characters) in the KOS")
            && message
                .contains("Container Identifier is (value withheld: identifying; 7 characters)"),
        "{message}"
    );
    assert!(
        !message.contains("SOMEONE-ELSE") && !message.contains("SLIDE-9"),
        "{message}"
    );
    // Each referenced image in set order, each Attribute in the rule's order.
    let expected: Vec<String> = [LABEL, OVERVIEW, VOLUME_1, VOLUME_2, VOLUME_3]
        .into_iter()
        .map(|image| {
            let path = shown_path(&report, image);
            format!(
                "Patient ID is (value withheld: identifying; 12 characters) in the KOS, but (value withheld: identifying; 7 characters) in {path}, first differing at character 1; Container Identifier is (value withheld: identifying; 7 characters) in the KOS, but (value withheld: identifying; 7 characters) in {path}, first differing at character 7"
            )
        })
        .collect();
    assert_eq!(
        finding(&report, &profile::COMPLETION_IDENTITY),
        expected.join("; ")
    );
    // Without Specimen Attributes the KOS still passes; the conflict is noted.
    let no_specimen = Scan::conformant(85).edit(COMPLETION, |object| {
        object.remove_element(tags::CONTAINER_IDENTIFIER);
        object.remove_element(tags::SPECIMEN_DESCRIPTION_SEQUENCE);
    });
    let report = assert_outcome(
        "options-completion-no-specimen",
        &no_specimen,
        P,
        &[],
        &[KOS_NOTE],
    );
    assert!(advisory_message(&report, KOS_NOTE).contains("has no Specimen Attributes"));
}

#[test]
fn the_pyramid_requires_a_shared_frame_type() {
    let scan = Scan::conformant(97).edit(VOLUME_3, |object| {
        object.put(sq(
            tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![item(Vec::new())],
        ));
    });
    assert_outcome(
        "missing-shared-frame-type",
        &scan,
        P,
        &["convention-ihe-dpia-pyramid-shared-frame-type"],
        &[KOS_NOTE],
    );
}

#[test]
fn acquisition_complete_and_pyramid_checks_are_independent() {
    let scan = Scan::conformant(98).without(VOLUME_2).without(VOLUME_3);
    let dir = FixtureDir::new("separate-options");
    let path = scan.write(&dir.path);
    for option in [
        ConventionProfile::IheDpiaComplete,
        ConventionProfile::IheDpiaPyramid,
    ] {
        let result = report(&path, &[option]);
        let checks = &result.conventions.checks;
        assert!(!checks.is_empty());
        assert!(checks.iter().all(|check| check.profile == option));
    }
}
