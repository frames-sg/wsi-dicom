//! The checks of each IOD family beside VL WSI: the fixture of each IOD
//! passes its family's check, and breaking one requirement fails it.

use super::*;
use dicom_core::value::{PixelFragmentSequence, Value};
use dicom_object::DefaultDicomObject;

mod bulk_annotations;
mod parametric_map;
mod segmentation;
mod set_checks;
mod synchronization;

const SEGMENTATION: &str = "intrinsic-wsi-dicom-segmentation";
const PARAMETRIC_MAP: &str = "intrinsic-wsi-dicom-parametric-map";
const BULK_ANNOTATIONS: &str = "intrinsic-wsi-dicom-bulk-annotations";
const SYNCHRONIZATION: &str = "intrinsic-wsi-dicom-synchronization";

/// The per-object check `rule` of fixture `name` after `edit`, validated
/// from a file.
fn family_check(
    name: &str,
    rule: &str,
    edit: impl FnOnce(&mut InMemDicomObject),
) -> ValidationCheck {
    let tmp = tempfile::tempdir().unwrap();
    let path = broken(tmp.path(), name, "family", edit);
    iod_report(&path, ValidationProfile::General)
        .checks
        .into_iter()
        .find(|check| check.name == rule && check.path.is_some())
        .unwrap_or_else(|| panic!("no {rule} check of {name}"))
}

#[track_caller]
fn assert_family_passes(name: &str, rule: &str, edit: impl FnOnce(&mut InMemDicomObject)) {
    let check = family_check(name, rule, edit);
    assert_eq!(
        check.status,
        ValidationStatus::Passed,
        "{name} {rule}: {}",
        check.message
    );
}

#[track_caller]
fn assert_family_fails(
    name: &str,
    rule: &str,
    expected: &str,
    edit: impl FnOnce(&mut InMemDicomObject),
) {
    let check = family_check(name, rule, edit);
    assert_eq!(
        check.status,
        ValidationStatus::Failed,
        "{name} {rule}: {}",
        check.message
    );
    assert!(
        check.message.contains(expected),
        "{name} {rule} message lacks {expected:?}: {}",
        check.message
    );
}

/// Fixture `name` after `edit`, with File Meta Information naming `syntax`.
fn in_syntax(
    name: &str,
    syntax: &str,
    edit: impl FnOnce(&mut InMemDicomObject),
) -> DefaultDicomObject {
    let mut object = fixture(name);
    edit(&mut object);
    object
        .with_meta(FileMetaTableBuilder::new().transfer_syntax(syntax))
        .expect("file meta")
}

/// Encapsulated Pixel Data of one Fragment per Frame.
fn encapsulated(frames: Vec<Vec<u8>>) -> InMemElement {
    DataElement::new(
        tags::PIXEL_DATA,
        VR::OB,
        Value::PixelSequence(PixelFragmentSequence::new(Vec::<u32>::new(), frames)),
    )
}

#[track_caller]
fn assert_status(check: Option<ValidationCheck>, status: ValidationStatus, expected: &str) {
    let check = check.expect("the family check runs on the object");
    assert_eq!(check.status, status, "{}", check.message);
    assert!(
        check.message.contains(expected),
        "message lacks {expected:?}: {}",
        check.message
    );
}

#[test]
fn each_family_check_runs_on_its_iods_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let families = [
        ("annotations", BULK_ANNOTATIONS),
        ("segmentation", SEGMENTATION),
        ("parametric-map", PARAMETRIC_MAP),
    ];
    for (name, rule) in families {
        let path = write(tmp.path(), name, fixture(name), |_| {});
        let report = iod_report(&path, ValidationProfile::General);
        for (_, other) in families {
            let ran: Vec<&ValidationCheck> = report
                .checks
                .iter()
                .filter(|check| check.name == other && check.path.is_some())
                .collect();
            if other == rule {
                assert_eq!(ran.len(), 1, "{name}: {other} {ran:?}");
                assert_eq!(
                    ran[0].status,
                    ValidationStatus::Passed,
                    "{name}: {}",
                    ran[0].message
                );
            } else {
                assert!(ran.is_empty(), "{other} ran on {name}");
            }
        }
    }
    let wsi = export_valid_color_wsi_for_validation(tmp.path(), "wsi");
    let report = iod_report(&wsi, ValidationProfile::General);
    for (_, rule) in families {
        assert!(
            report.checks.iter().all(|check| check.name != rule),
            "{rule} ran on VL WSI"
        );
    }
}

/// One selection decides the SOP Class an object is validated as: the Data
/// Set's SOP Class UID when it names a SOP Class of an IOD, else the File
/// Meta Information's Media Storage SOP Class UID. The IOD checks, the rule
/// dispatch and every family check follow it, so none of them holds an
/// object to another IOD than the rest when the two UIDs differ.
#[test]
fn every_check_validates_an_object_as_one_sop_class() {
    use crate::validation as checks;
    use crate::validation::iod::{run_iod_checks_on, validated_sop_class, Unavailable};

    const KEY_OBJECT_SELECTION: &str = "intrinsic-wsi-dicom-key-object-selection";
    const STRUCTURED_REPORT: &str = "intrinsic-wsi-dicom-structured-report";
    const COMPUTED_TOMOGRAPHY: &str = "1.2.840.10008.5.1.4.1.1.2";
    // Each SOP Class of PS3.4 Table B.5-1 the validator holds, the PS3.3
    // section of its IOD and the family checks of that IOD.
    let classes: [(&str, &str, &[&str]); 10] = [
        (crate::VL_WSI_SOP_CLASS_UID, "A.32.8", &[]),
        ("1.2.840.10008.5.1.4.1.1.91.1", "A.87", &[BULK_ANNOTATIONS]),
        ("1.2.840.10008.5.1.4.1.1.66.4", "A.51", &[SEGMENTATION]),
        ("1.2.840.10008.5.1.4.1.1.66.7", "A.51", &[SEGMENTATION]),
        (
            "1.2.840.10008.5.1.4.1.1.30",
            "A.75",
            &[PARAMETRIC_MAP, SYNCHRONIZATION],
        ),
        (
            "1.2.840.10008.5.1.4.1.1.88.59",
            "A.35.4",
            &[KEY_OBJECT_SELECTION],
        ),
        (
            "1.2.840.10008.5.1.4.1.1.88.11",
            "A.35.1",
            &[STRUCTURED_REPORT],
        ),
        (
            "1.2.840.10008.5.1.4.1.1.88.22",
            "A.35.2",
            &[STRUCTURED_REPORT, SYNCHRONIZATION],
        ),
        (
            "1.2.840.10008.5.1.4.1.1.88.33",
            "A.35.3",
            &[STRUCTURED_REPORT, SYNCHRONIZATION],
        ),
        (
            "1.2.840.10008.5.1.4.1.1.88.34",
            "A.35.13",
            &[STRUCTURED_REPORT, SYNCHRONIZATION],
        ),
    ];
    // An object whose Data Set holds SOP Class UID Values `data_set` and
    // whose File Meta Information names `meta`.
    let object = |data_set: &[&str], meta: &str| {
        let mut root = InMemDicomObject::new_empty();
        if !data_set.is_empty() {
            root.put(DataElement::new(
                tags::SOP_CLASS_UID,
                VR::UI,
                PrimitiveValue::Strs(data_set.iter().map(|uid| uid.to_string()).collect()),
            ));
        }
        // `with_meta` would name the Data Set's SOP Class instead.
        root.with_exact_meta(
            FileMetaTableBuilder::new()
                .media_storage_sop_class_uid(meta)
                .media_storage_sop_instance_uid("1.2.826.0.1.3680043.10.999.901")
                .transfer_syntax(EXPLICIT_VR_LITTLE_ENDIAN)
                .build()
                .expect("file meta"),
        )
    };
    let label = Path::new("object.dcm");
    let unavailable = Unavailable {
        file_meta: Some("built in memory".into()),
        pixel_data: true,
    };
    let validated_as = |object: &DefaultDicomObject, expected: Option<&str>, case: &str| {
        assert_eq!(validated_sop_class(object), expected, "{case}");
        let expected = expected.map(|uid| {
            classes
                .iter()
                .find(|(class, _, _)| *class == uid)
                .unwrap_or_else(|| panic!("{uid} is not a held SOP Class"))
        });
        assert_eq!(
            checks::wsi_conformance::iod_of(object),
            expected.map(|(_, section, _)| *section),
            "{case}: the rule dispatch"
        );
        let iod_checks = run_iod_checks_on(
            label,
            object,
            &unavailable,
            crate::ConformanceLevel::Required,
        )
        .0;
        match expected {
            Some((_, section, _)) => assert!(
                iod_checks[0].message.contains(&format!(" {section} Table")),
                "{case}: the IOD checks: {}",
                iod_checks[0].message
            ),
            None => assert_eq!(iod_checks.len(), 1, "{case}: {iod_checks:?}"),
        }
        let mut ran: Vec<String> = [
            checks::bulk_annotations::run_bulk_annotations_check(label, object),
            checks::segmentation::run_segmentation_check(label, object, None),
            checks::parametric_map::run_parametric_map_check(label, object, None),
            checks::structured_report::run_structured_report_check(label, object),
            checks::structured_report::run_key_object_selection_check(label, object),
            checks::image_semantics::run_synchronization_check(label, object),
        ]
        .into_iter()
        .flatten()
        .map(|check| check.name)
        .collect();
        ran.sort();
        let mut families: Vec<String> = expected
            .map(|(_, _, families)| families.iter().map(|rule| rule.to_string()).collect())
            .unwrap_or_default();
        families.sort();
        assert_eq!(ran, families, "{case}: the family checks");
    };
    for (data_set, _, _) in classes {
        for (meta, _, _) in classes {
            // The Data Set's SOP Class, whatever the File Meta Information names.
            validated_as(
                &object(&[data_set], meta),
                Some(data_set),
                &format!("Data Set {data_set}, File Meta {meta}"),
            );
        }
        validated_as(
            &object(&[data_set], COMPUTED_TOMOGRAPHY),
            Some(data_set),
            &format!("Data Set {data_set}, File Meta of another SOP Class"),
        );
    }
    for (meta, _, _) in classes {
        // The File Meta Information's, where the Data Set names no SOP Class
        // of an IOD: none at all, another one, or a Value that is no UID of
        // one (SOP Class UID has one Value, padded at its end alone).
        let leading_space = format!(" {}", crate::VL_WSI_SOP_CLASS_UID);
        for (data_set, case) in [
            (&[][..], "no SOP Class UID"),
            (&[COMPUTED_TOMOGRAPHY][..], "another SOP Class"),
            (&[leading_space.as_str()][..], "a leading space"),
            (
                &[crate::VL_WSI_SOP_CLASS_UID, "1.2.840.10008.5.1.4.1.1.66.4"][..],
                "two Values",
            ),
        ] {
            validated_as(
                &object(data_set, meta),
                Some(meta),
                &format!("Data Set with {case}, File Meta {meta}"),
            );
        }
    }
    for data_set in [&[][..], &[COMPUTED_TOMOGRAPHY][..]] {
        validated_as(
            &object(data_set, COMPUTED_TOMOGRAPHY),
            None,
            &format!("Data Set {data_set:?}, File Meta of another SOP Class"),
        );
    }
}
