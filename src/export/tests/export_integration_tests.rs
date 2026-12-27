use super::*;

#[test]
fn dicom_export_request_accepts_explicit_research_placeholder_metadata() {
    let request = ExportRequest::new(
        PathBuf::from("source.svs"),
        PathBuf::from("out"),
        ExportOptions::default(),
        ColorManagement::SourceOrSrgb,
        MetadataSource::ResearchPlaceholder,
    )
    .unwrap();

    assert!(matches!(
        request.metadata,
        MetadataSource::ResearchPlaceholder
    ));
}

#[test]
fn missing_pixel_spacing_is_rejected_before_frame_export() {
    let err = require_pixel_spacing_mm(None).unwrap_err();

    assert!(
        err.to_string().contains("pixel spacing"),
        "unexpected error: {err}"
    );
}

#[test]
fn fhir_bundle_maps_patient_specimen_service_request_and_report() {
    let bundle = serde_json::json!({
        "resourceType": "Bundle",
        "entry": [
            {
                "resource": {
                    "resourceType": "Patient",
                    "id": "pat-1",
                    "identifier": [{"value": "MRN123"}],
                    "name": [{"family": "Doe", "given": ["Jane", "Q"]}]
                }
            },
            {
                "resource": {
                    "resourceType": "Specimen",
                    "id": "spec-1",
                    "identifier": [{
                        "system": "https://hospital.example/specimens",
                        "value": "S-42"
                    }],
                    "type": {"text": "colon biopsy"}
                }
            },
            {
                "resource": {
                    "resourceType": "ServiceRequest",
                    "id": "sr-1",
                    "identifier": [{"value": "ORDER-7"}],
                    "code": {"text": "Surgical pathology"}
                }
            },
            {
                "resource": {
                    "resourceType": "DiagnosticReport",
                    "identifier": [{"value": "DR-9"}],
                    "code": {"text": "Final pathology report"},
                    "subject": {"reference": "Patient/pat-1"},
                    "specimen": [{"reference": "Specimen/spec-1"}],
                    "basedOn": [{"reference": "ServiceRequest/sr-1"}]
                }
            }
        ]
    });

    let metadata = DicomMetadata::from_fhir_r4_bundle(&bundle).unwrap();

    assert_eq!(metadata.patient_id.as_deref(), Some("MRN123"));
    assert_eq!(metadata.patient_name.as_deref(), Some("Doe^Jane Q"));
    assert_eq!(metadata.specimen_identifier.as_deref(), Some("S-42"));
    let issuer = metadata.specimen_identifier_issuer.as_ref().unwrap();
    assert_eq!(
        issuer.universal_entity_id.as_deref(),
        Some("https://hospital.example/specimens")
    );
    assert_eq!(
        issuer.universal_entity_id_type,
        Some(crate::UniversalEntityIdType::Uri)
    );
    assert_eq!(metadata.accession_number.as_deref(), Some("ORDER-7"));
    assert_eq!(
        metadata.study_description.as_deref(),
        Some("Final pathology report")
    );
}

#[test]
fn export_dicom_writes_jpeg2000_lossless_vl_wsi_instances() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    let out = tmp.path().join("out");
    write_source_dicom(&source);

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: out.clone(),
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::Jpeg2000Lossless,
            encode_backend: EncodeBackendPreference::PreferDevice,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    assert_eq!(report.instances.len(), 1);
    assert_eq!(report.instances[0].frame_count, 2);
    assert_eq!(report.instances[0].metrics.routes.total_frames, 2);
    assert_eq!(report.instances[0].metrics.routes.cpu_input_frames, 2);
    assert_eq!(
        report.instances[0].metrics.routes.gpu_input_decode_frames,
        0
    );
    assert_eq!(report.metrics.routes.total_frames, 2);
    assert_eq!(report.metrics.routes.cpu_input_frames, 2);
    assert_eq!(report.metrics.routes.gpu_input_decode_frames, 0);
    assert!(report.metrics.timings.input_decode_micros > 0);
    assert!(report.metrics.timings.encode_micros > 0);
    assert!(report.metrics.timings.write_micros > 0);
    assert!(report.metrics.timings.compose_micros > 0);
    if report.metrics.routes.gpu_validation_frames == 0 {
        assert_eq!(report.metrics.timings.validation_micros, 0);
    } else {
        assert!(report.metrics.timings.validation_micros > 0);
    }
    assert_eq!(
        report.instances[0].transfer_syntax_uid,
        TransferSyntax::Jpeg2000Lossless.uid()
    );
    assert!(report.instances[0].path.starts_with(&out));

    let object = dicom_object::open_file(&report.instances[0].path).unwrap();
    assert_eq!(
        object.meta().transfer_syntax,
        TransferSyntax::Jpeg2000Lossless.uid()
    );
    assert_eq!(
        object
            .meta()
            .media_storage_sop_class_uid
            .trim_end_matches('\0'),
        uids::VL_WHOLE_SLIDE_MICROSCOPY_IMAGE_STORAGE
    );
    assert_eq!(
        object
            .element(tags::LOSSY_IMAGE_COMPRESSION)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "00"
    );
    assert!(object
        .element(tags::LOSSY_IMAGE_COMPRESSION_METHOD)
        .is_err());
    assert!(object.element(tags::LOSSY_IMAGE_COMPRESSION_RATIO).is_err());
    assert_eq!(
        object
            .element(tags::SOP_CLASS_UID)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        uids::VL_WHOLE_SLIDE_MICROSCOPY_IMAGE_STORAGE
    );
    assert_eq!(
        object
            .element(tags::DIMENSION_ORGANIZATION_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "TILED_FULL"
    );
    assert!(object.element(tags::PYRAMID_UID).is_ok());
    assert_eq!(object.element(tags::PYRAMID_UID).unwrap().vr(), VR::UI);
    assert_eq!(object.element(tags::PYRAMID_LABEL).unwrap().vr(), VR::LO);
    assert_eq!(
        object.element(tags::FRAME_OF_REFERENCE_UID).unwrap().vr(),
        VR::UI
    );
    assert_eq!(
        object
            .element(tags::NUMBER_OF_FRAMES)
            .unwrap()
            .to_int::<u32>()
            .unwrap(),
        2
    );
    assert_eq!(
        object
            .element(tags::TOTAL_PIXEL_MATRIX_COLUMNS)
            .unwrap()
            .to_int::<u32>()
            .unwrap(),
        3
    );
    assert_eq!(
        object
            .element(tags::TOTAL_PIXEL_MATRIX_ROWS)
            .unwrap()
            .to_int::<u32>()
            .unwrap(),
        2
    );
    assert_eq!(object.element(tags::SERIES_NUMBER).unwrap().vr(), VR::IS);
    assert_eq!(object.element(tags::INSTANCE_NUMBER).unwrap().vr(), VR::IS);
    assert_eq!(
        object
            .element(tags::ACQUISITION_DATE)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "19700101"
    );
    assert_eq!(
        object
            .element(tags::ACQUISITION_TIME)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "000000"
    );
    assert_eq!(
        object.element(tags::NUMBER_OF_OPTICAL_PATHS).unwrap().vr(),
        VR::UL
    );
    assert!(object.element(tags::EXTENDED_OFFSET_TABLE).is_ok());
    assert!(object.element(tags::EXTENDED_OFFSET_TABLE_LENGTHS).is_ok());
    assert_eq!(
        object
            .element(tags::PIXEL_DATA)
            .unwrap()
            .value()
            .fragments()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn grayscale_export_writes_the_monochrome2_conformance_attributes() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("grayscale-source.tif");
    let jpeg = encode_test_gray_jpeg(8, 8, 128);
    write_tiled_grayscale_jpeg_tiff(&source, 8, 8, 8, 8, &[jpeg]);
    let registry_path = tmp.path().join("empty-registry.json");
    std::fs::write(&registry_path, br#"{"schema_version":1,"calibrations":[]}"#).unwrap();
    let registry = crate::IccCalibrationRegistry::from_file(&registry_path).unwrap();

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: tmp.path().join("out"),
        options: ExportOptions {
            tile_size: 8,
            transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
            encode_backend: EncodeBackendPreference::CpuOnly,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::Calibration {
            registry,
            conflict: crate::IccConflictPolicy::Fail,
        },
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    assert_eq!(
        report.instances[0].icc_profile_source,
        IccProfileSource::NotApplicableMonochrome
    );
    assert_eq!(
        report.instances[0].icc_conflict_decision,
        crate::IccConflictDecision::NotApplicableMonochrome
    );
    assert!(report.instances[0].icc_profile_sha256.is_none());
    assert!(report.instances[0].icc_calibration_id.is_none());
    let object = dicom_object::open_file(&report.instances[0].path).unwrap();
    assert_eq!(
        object
            .element(tags::PHOTOMETRIC_INTERPRETATION)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "MONOCHROME2"
    );
    assert_eq!(
        object
            .element(tags::PRESENTATION_LUT_SHAPE)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "IDENTITY"
    );
    assert_eq!(
        object
            .element(tags::RESCALE_INTERCEPT)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "0"
    );
    assert_eq!(
        object
            .element(tags::RESCALE_SLOPE)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "1"
    );
    let optical_path = object
        .element(tags::OPTICAL_PATH_SEQUENCE)
        .unwrap()
        .items()
        .unwrap();
    assert!(optical_path[0].element(tags::ICC_PROFILE).is_err());
}

#[test]
fn export_rejects_multiple_source_optical_paths_without_publishing_an_instance() {
    use dicom_core::{value::DataSetSequence, DataElement, VR};
    use dicom_object::InMemDicomObject;

    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    write_source_dicom(&source);
    let mut object = dicom_object::open_file(&source).unwrap();
    let paths: Vec<InMemDicomObject> = ["A", "B"]
        .into_iter()
        .map(|id| {
            InMemDicomObject::from_element_iter([DataElement::new(
                tags::OPTICAL_PATH_IDENTIFIER,
                VR::SH,
                id,
            )])
        })
        .collect();
    object.put(DataElement::new(
        tags::OPTICAL_PATH_SEQUENCE,
        VR::SQ,
        DataSetSequence::from(paths),
    ));
    object.write_to_file(&source).unwrap();
    let out = tmp.path().join("out");
    let error = export_dicom(ExportRequest {
        source_path: source,
        output_dir: out.clone(),
        options: ExportOptions {
            tile_size: 2,
            encode_backend: EncodeBackendPreference::CpuOnly,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("optical paths"), "{error}");
    assert!(
        !out.exists()
            || std::fs::read_dir(out).unwrap().all(|entry| entry
                .unwrap()
                .path()
                .extension()
                .is_none_or(|ext| ext != "dcm"))
    );
}

#[test]
fn lossless_export_preserves_declared_source_lossy_history() {
    let tmp = tempfile::tempdir().unwrap();
    let raw_source = tmp.path().join("raw-source.dcm");
    let source = tmp.path().join("lossy-history-source.dcm");
    write_source_dicom(&raw_source);
    let mut source_object = dicom_object::open_file(&raw_source).unwrap();
    declare_lossy_history_for_test(&mut source_object, "ISO_10918_1\\ISO_15444_1", "8.5\\3.25");
    source_object.write_to_file(&source).unwrap();

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: tmp.path().join("out"),
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::Jpeg2000Lossless,
            encode_backend: EncodeBackendPreference::CpuOnly,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    let output = dicom_object::open_file(&report.instances[0].path).unwrap();
    assert_eq!(
        output
            .element(tags::LOSSY_IMAGE_COMPRESSION)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "01"
    );
    assert_eq!(
        output
            .element(tags::LOSSY_IMAGE_COMPRESSION_METHOD)
            .unwrap()
            .to_multi_str()
            .unwrap()
            .as_ref(),
        ["ISO_10918_1", "ISO_15444_1"]
    );
    assert_eq!(
        output
            .element(tags::LOSSY_IMAGE_COMPRESSION_RATIO)
            .unwrap()
            .to_multi_float64()
            .unwrap(),
        vec![8.5, 3.25]
    );
}

#[test]
fn folder_export_preserves_lossy_history_for_the_matching_level_only() {
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("source");
    std::fs::create_dir_all(&source_dir).unwrap();
    let source_level0 = source_dir.join("level0.dcm");
    let source_level1 = source_dir.join("level1.dcm");
    write_source_dicom_with_dimensions(&source_level0, "1.2.826.0.1.3680043.10.999.901", 4, 4);
    write_source_dicom_with_dimensions(&source_level1, "1.2.826.0.1.3680043.10.999.902", 2, 2);
    let mut lossy_level = dicom_object::open_file(&source_level0).unwrap();
    declare_lossy_history_for_test(&mut lossy_level, "ISO_10918_1", "8.5");
    lossy_level.write_to_file(&source_level0).unwrap();

    let report = export_dicom(ExportRequest {
        source_path: source_dir,
        output_dir: tmp.path().join("out"),
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::Jpeg2000Lossless,
            encode_backend: EncodeBackendPreference::CpuOnly,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    assert_eq!(report.instances.len(), 2);
    let level0 = dicom_object::open_file(&report.instances[0].path).unwrap();
    let level1 = dicom_object::open_file(&report.instances[1].path).unwrap();
    assert_eq!(text(&level0, tags::LOSSY_IMAGE_COMPRESSION), "01");
    assert_eq!(
        text(&level0, tags::LOSSY_IMAGE_COMPRESSION_METHOD),
        "ISO_10918_1"
    );
    assert_eq!(
        level0
            .element(tags::LOSSY_IMAGE_COMPRESSION_RATIO)
            .unwrap()
            .to_float64()
            .unwrap(),
        8.5
    );
    assert_eq!(text(&level1, tags::LOSSY_IMAGE_COMPRESSION), "00");
    assert!(level1
        .element(tags::LOSSY_IMAGE_COMPRESSION_METHOD)
        .is_err());
    assert!(level1.element(tags::LOSSY_IMAGE_COMPRESSION_RATIO).is_err());
}

#[test]
fn unicode_metadata_and_corrected_depth_round_trip_through_a_dicom_file() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    write_source_dicom(&source);
    let mut metadata = DicomMetadata::research_placeholder();
    metadata.patient_name = Some("山田^太郎".into());
    metadata.study_description = Some("Café 病理 e\u{301}".into());
    metadata.imaged_volume_depth_mm = Some(0.001);

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: tmp.path().join("out"),
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::Jpeg2000Lossless,
            encode_backend: EncodeBackendPreference::CpuOnly,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::Strict(Box::new(metadata)),
        level_filter: None,
    })
    .unwrap();

    let object = dicom_object::open_file(&report.instances[0].path).unwrap();
    assert_eq!(
        object
            .element(tags::SPECIFIC_CHARACTER_SET)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "ISO_IR 192"
    );
    assert_eq!(
        object
            .element(tags::PATIENT_NAME)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "山田^太郎"
    );
    assert_eq!(
        object
            .element(tags::STUDY_DESCRIPTION)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "Café 病理 e\u{301}"
    );
    assert_eq!(
        object
            .element(tags::IMAGED_VOLUME_DEPTH)
            .unwrap()
            .to_float32()
            .unwrap(),
        1.0
    );
    let shared = object
        .element(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
        .unwrap()
        .items()
        .unwrap();
    let pixel_measures = shared[0]
        .element(tags::PIXEL_MEASURES_SEQUENCE)
        .unwrap()
        .items()
        .unwrap();
    assert_eq!(
        pixel_measures[0]
            .element(tags::SLICE_THICKNESS)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "0.001"
    );

    run_dicom_validators_for_test(&report.instances[0].path);
}

#[test]
fn export_metadata_budget_preflight_accepts_exact_and_rejects_one_byte_less() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    write_source_dicom(&source);
    let slide = Slide::open(&source).unwrap();
    let request = ExportRequest {
        source_path: source.clone(),
        output_dir: tmp.path().join("estimate"),
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::Jpeg2000Lossless,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    };
    let jobs = dicom_export_instance_jobs(&slide, &request).unwrap();
    let options = NormalizedExportOptions::new(&request.options).unwrap();
    let (frame_count, frame_grid) = metadata_frame_plan(&slide, &options, &jobs[0]).unwrap();
    let spacing =
        require_pixel_spacing_mm(level_pixel_spacing_mm(&slide, jobs[0].level, None).unwrap())
            .unwrap();
    let estimate = PerFrameFunctionalGroupsPlan::new(frame_count, frame_grid, spacing.0, spacing.1)
        .unwrap()
        .encoded_len()
        .unwrap()
        + extended_offset_table_metadata_bytes(frame_count).unwrap();
    drop(slide);

    let exact_out = tmp.path().join("exact");
    let exact = export_dicom(ExportRequest {
        output_dir: exact_out,
        options: ExportOptions {
            max_instance_metadata_bytes: estimate,
            max_total_metadata_bytes: estimate,
            tile_size: 2,
            transfer_syntax: TransferSyntax::Jpeg2000Lossless,
            ..ExportOptions::default()
        },
        ..request.clone()
    });
    assert!(exact.is_ok(), "exact metadata budget failed: {exact:?}");

    let rejected_out = tmp.path().join("rejected");
    let error = export_dicom(ExportRequest {
        output_dir: rejected_out.clone(),
        options: ExportOptions {
            max_instance_metadata_bytes: estimate - 1,
            max_total_metadata_bytes: estimate,
            tile_size: 2,
            transfer_syntax: TransferSyntax::Jpeg2000Lossless,
            ..ExportOptions::default()
        },
        ..request
    })
    .unwrap_err();
    assert!(error.to_string().contains("max_instance_metadata_bytes"));
    assert!(
        !rejected_out.exists()
            || std::fs::read_dir(rejected_out).unwrap().all(|entry| entry
                .unwrap()
                .path()
                .extension()
                .is_none_or(|ext| ext != "dcm"))
    );
}

#[test]
fn export_dicom_refuses_existing_output_unless_overwrite_is_enabled() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    let out = tmp.path().join("out");
    write_source_dicom(&source);

    let request = ExportRequest {
        source_path: source.clone(),
        output_dir: out.clone(),
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::Jpeg2000Lossless,
            encode_backend: EncodeBackendPreference::CpuOnly,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    };
    export_dicom(request.clone()).unwrap();

    let err = export_dicom(request.clone()).unwrap_err();
    assert!(
        err.to_string().contains("AlreadyExists") || err.to_string().contains("exists"),
        "unexpected error: {err}"
    );

    let mut overwrite_request = request;
    overwrite_request.options.overwrite = true;
    let report = export_dicom(overwrite_request).unwrap();
    assert_eq!(report.instances.len(), 1);
}

#[test]
fn external_dicom_validators_accept_jpeg_baseline_passthrough_when_available() {
    let tmp = tempfile::tempdir().unwrap();
    let jpeg = encode_test_jpeg(8, 8, [160, 20, 40]);
    let source = tmp.path().join("source.svs");
    write_tiled_jpeg_tiff(&source, 8, 8, 8, 8, std::slice::from_ref(&jpeg));

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: tmp.path().join("out"),
        options: ExportOptions {
            tile_size: 8,
            transfer_syntax: TransferSyntax::JpegBaseline8Bit,
            encode_backend: EncodeBackendPreference::CpuOnly,
            codec_validation: CodecValidation::Disabled,
            source_device_decode: false,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    run_dicom_validators_for_test(&report.instances[0].path);
}

#[test]
fn external_dicom_validators_accept_general_j2k_passthrough_when_available() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.svs");
    write_general_j2k_ycbcr_passthrough_tiff_for_test(&source, 17);

    let report = export_general_j2k_passthrough_for_test(source, tmp.path().join("out"));

    run_dicom_validators_for_test(&report.instances[0].path);
}

#[test]
fn external_dicom_validators_accept_htj2k_rpcl_when_available() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    let out = tmp.path().join("out");
    write_source_dicom_with_pixels(
        &source,
        "1.2.826.0.1.3680043.10.999.94",
        3,
        2,
        vec![
            255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0, 0, 255, 255, 255, 0, 255,
        ],
    );

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: out,
        options: ExportOptions {
            tile_size: 3,
            transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
            encode_backend: EncodeBackendPreference::CpuOnly,
            codec_validation: CodecValidation::Disabled,
            source_device_decode: false,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    run_htj2k_dicom_validators_for_test(&report.instances[0].path);
}

#[test]
fn export_dicom_writes_htj2k_lossless_vl_wsi_instances() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    let out = tmp.path().join("out");
    write_source_dicom(&source);

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: out.clone(),
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::Htj2kLossless,
            encode_backend: EncodeBackendPreference::CpuOnly,
            codec_validation: CodecValidation::Disabled,
            source_device_decode: false,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    assert_eq!(report.instances.len(), 1);
    assert_eq!(report.metrics.routes.total_frames, 2);
    assert_eq!(report.metrics.routes.cpu_input_frames, 2);
    assert_eq!(report.metrics.routes.gpu_input_decode_frames, 0);
    assert_eq!(report.metrics.routes.gpu_encode_frames, 0);
    assert_eq!(report.metrics.routes.gpu_validation_frames, 0);
    assert_eq!(
        report.instances[0].transfer_syntax_uid,
        TransferSyntax::Htj2kLossless.uid()
    );

    let object = dicom_object::open_file(&report.instances[0].path).unwrap();
    assert_eq!(
        object.meta().transfer_syntax.trim_end_matches('\0'),
        TransferSyntax::Htj2kLossless.uid()
    );
    assert_eq!(
        object
            .element(tags::PHOTOMETRIC_INTERPRETATION)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "YBR_RCT"
    );
    assert_eq!(
        object
            .element(tags::PIXEL_DATA)
            .unwrap()
            .value()
            .fragments()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn export_dicom_tags_sibling_levels_as_one_pyramid_series() {
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("source");
    std::fs::create_dir_all(&source_dir).unwrap();
    let source_level0 = source_dir.join("level0.dcm");
    let source_level1 = source_dir.join("level1.dcm");
    let out = tmp.path().join("out");
    write_source_dicom_with_dimensions(&source_level0, "1.2.826.0.1.3680043.10.999.11", 4, 4);
    write_source_dicom_with_dimensions(&source_level1, "1.2.826.0.1.3680043.10.999.12", 2, 2);

    let report = export_dicom(ExportRequest {
        source_path: source_level0,
        output_dir: out,
        options: ExportOptions {
            tile_size: 2,
            encode_backend: EncodeBackendPreference::CpuOnly,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    assert_eq!(report.instances.len(), 2);

    let level0 = dicom_object::open_file(&report.instances[0].path).unwrap();
    let level1 = dicom_object::open_file(&report.instances[1].path).unwrap();
    let series_uid = level0
        .element(tags::SERIES_INSTANCE_UID)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        level1
            .element(tags::SERIES_INSTANCE_UID)
            .unwrap()
            .to_str()
            .unwrap(),
        series_uid
    );
    let pyramid_uid = level0.element(tags::PYRAMID_UID).unwrap().to_str().unwrap();
    assert_eq!(
        level1.element(tags::PYRAMID_UID).unwrap().to_str().unwrap(),
        pyramid_uid
    );
    let frame_of_reference_uid = level0
        .element(tags::FRAME_OF_REFERENCE_UID)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        level1
            .element(tags::FRAME_OF_REFERENCE_UID)
            .unwrap()
            .to_str()
            .unwrap(),
        frame_of_reference_uid
    );
    let level0_specimen_uid = level0
        .element(tags::SPECIMEN_DESCRIPTION_SEQUENCE)
        .unwrap()
        .items()
        .unwrap()[0]
        .element(tags::SPECIMEN_UID)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        level1
            .element(tags::SPECIMEN_DESCRIPTION_SEQUENCE)
            .unwrap()
            .items()
            .unwrap()[0]
            .element(tags::SPECIMEN_UID)
            .unwrap()
            .to_str()
            .unwrap(),
        level0_specimen_uid
    );
    assert_eq!(
        level0
            .element(tags::IMAGE_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "ORIGINAL\\PRIMARY\\VOLUME\\NONE"
    );
    assert_eq!(
        level1
            .element(tags::IMAGE_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "DERIVED\\PRIMARY\\VOLUME\\RESAMPLED"
    );
    assert_eq!(
        level0
            .element(tags::INSTANCE_NUMBER)
            .unwrap()
            .to_int::<u32>()
            .unwrap(),
        1
    );
    assert_eq!(
        level1
            .element(tags::INSTANCE_NUMBER)
            .unwrap()
            .to_int::<u32>()
            .unwrap(),
        2
    );

    let slide = Slide::open(&report.instances[0].path).unwrap();
    let levels = &slide.dataset().scenes[0].series[0].levels;
    assert_eq!(levels.len(), 2);
    assert_eq!(levels[0].dimensions, (4, 4));
    assert_eq!(levels[1].dimensions, (2, 2));
}

#[test]
fn export_dicom_can_limit_to_single_pyramid_level() {
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("source");
    std::fs::create_dir_all(&source_dir).unwrap();
    let source_level0 = source_dir.join("level0.dcm");
    let source_level1 = source_dir.join("level1.dcm");
    write_source_dicom_with_dimensions(&source_level0, "1.2.826.0.1.3680043.10.999.21", 4, 4);
    write_source_dicom_with_dimensions(&source_level1, "1.2.826.0.1.3680043.10.999.22", 2, 2);

    let report = export_dicom(ExportRequest {
        source_path: source_level0,
        output_dir: tmp.path().join("out"),
        options: ExportOptions {
            tile_size: 2,
            encode_backend: EncodeBackendPreference::CpuOnly,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: Some(1),
    })
    .unwrap();

    assert_eq!(report.instances.len(), 1);
    assert_eq!(report.instances[0].level, 1);
    assert_eq!(report.instances[0].frame_count, 1);

    let object = dicom_object::open_file(&report.instances[0].path).unwrap();
    assert_eq!(
        object
            .element(tags::TOTAL_PIXEL_MATRIX_COLUMNS)
            .unwrap()
            .to_int::<u32>()
            .unwrap(),
        2
    );
    assert_eq!(
        object
            .element(tags::IMAGE_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "DERIVED\\PRIMARY\\VOLUME\\RESAMPLED"
    );
}

#[test]
fn export_dicom_jpeg_baseline_reencodes_non_passthrough_source() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    write_source_dicom(&source);

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: tmp.path().join("out"),
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::JpegBaseline8Bit,
            encode_backend: EncodeBackendPreference::CpuOnly,
            codec_validation: CodecValidation::Disabled,
            source_device_decode: false,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    assert_eq!(report.instances.len(), 1);
    assert_eq!(report.instances[0].frame_count, 2);
    assert_eq!(report.metrics.routes.total_frames, 2);
    assert_eq!(report.metrics.routes.cpu_input_frames, 2);
    assert_eq!(report.metrics.routes.gpu_encode_frames, 0);
    assert_eq!(report.metrics.route_passthrough_frames(), 0);
    assert_eq!(report.metrics.routes.gpu_transcode_frames, 0);
    assert_eq!(report.metrics.routes.cpu_fallback_frames, 2);
    assert_eq!(report.metrics.route_unclassified_frames(), 0);

    let object = dicom_object::open_file(&report.instances[0].path).unwrap();
    assert_eq!(
        object.meta().transfer_syntax.trim_end_matches('\0'),
        TransferSyntax::JpegBaseline8Bit.uid()
    );
    assert_eq!(
        object
            .element(tags::PHOTOMETRIC_INTERPRETATION)
            .unwrap()
            .to_str()
            .unwrap()
            .as_ref(),
        "YBR_FULL_422"
    );
    let fragments = object
        .element(tags::PIXEL_DATA)
        .unwrap()
        .value()
        .fragments()
        .unwrap();
    assert_eq!(fragments.len(), 2);
    for fragment in fragments {
        let fragment = dicom_fragment_jpeg_payload(fragment);
        assert!(fragment.starts_with(&[0xFF, 0xD8]));
        assert!(fragment.ends_with(&[0xFF, 0xD9]));
        let decoder = j2k_jpeg::Decoder::new(fragment).unwrap();
        let (_rgb, outcome) = decoder
            .decode_request(j2k_jpeg::DecodeRequest::full(j2k_jpeg::PixelFormat::Rgb8))
            .unwrap();
        assert_eq!((outcome.decoded.w, outcome.decoded.h), (2, 2));
    }
}

#[test]
fn jpeg_baseline_fallback_frame_decodes_to_source_pixels() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.dcm");
    let out = tmp.path().join("out");
    let expected_pixel = [64u8, 128, 192];
    let expected = vec![expected_pixel; 4]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    write_source_dicom_with_pixels(
        &source,
        "1.2.826.0.1.3680043.10.999.92",
        2,
        2,
        expected.clone(),
    );

    let report = export_dicom(ExportRequest {
        source_path: source,
        output_dir: out,
        options: ExportOptions {
            tile_size: 2,
            transfer_syntax: TransferSyntax::JpegBaseline8Bit,
            encode_backend: EncodeBackendPreference::CpuOnly,
            codec_validation: CodecValidation::Disabled,
            source_device_decode: false,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();
    assert_eq!(report.metrics.routes.jpeg_decode_fallback_frames, 1);
    let object = dicom_object::open_file(&report.instances[0].path).unwrap();
    let fragments = object
        .element(tags::PIXEL_DATA)
        .unwrap()
        .value()
        .fragments()
        .unwrap();
    assert_eq!(fragments.len(), 1);

    let (decoded, _) = j2k_jpeg::Decoder::new(dicom_fragment_jpeg_payload(&fragments[0]))
        .unwrap()
        .decode_request(j2k_jpeg::DecodeRequest::full(j2k_jpeg::PixelFormat::Rgb8))
        .unwrap();

    assert_eq!(decoded.as_slice().len(), expected.len());
    for (actual, expected) in decoded.as_slice().iter().zip(expected.iter()) {
        assert!(actual.abs_diff(*expected) <= 12);
    }
}

#[test]
fn jpeg_baseline_whole_level_pathological_strip_uses_requested_tile_geometry() {
    let level = wsi_rs::Level::new(
        (130, 31),
        1.0,
        TileLayout::WholeLevel {
            width: 130,
            height: 31,
            virtual_tile_width: 64,
            virtual_tile_height: 8,
        },
    );

    let geometry = jpeg_baseline_frame_geometry(&level, 512).unwrap();

    assert_eq!(geometry.frame_columns, 512);
    assert_eq!(geometry.frame_rows, 512);
    assert_eq!(geometry.tiles_across, 1);
    assert_eq!(geometry.tiles_down, 1);
}

#[test]
fn jpeg_baseline_regular_fallback_uses_requested_tile_geometry() {
    let level = wsi_rs::Level::new(
        (17, 9),
        1.0,
        TileLayout::Regular {
            tile_width: 8,
            tile_height: 8,
            tiles_across: 3,
            tiles_down: 2,
        },
    );

    let geometry = jpeg_baseline_frame_geometry(&level, 16).unwrap();

    assert_eq!(geometry.frame_columns, 16);
    assert_eq!(geometry.frame_rows, 16);
    assert_eq!(geometry.tiles_across, 2);
    assert_eq!(geometry.tiles_down, 1);
}

#[test]
fn jpeg_baseline_raw_passthrough_requires_jpeg_compression_and_matching_geometry() {
    let raw_j2k = RawCompressedTile::builder(Compression::Jp2kRgb)
        .dimensions(512, 512)
        .bits_allocated(8)
        .samples_per_pixel(3)
        .photometric_interpretation(EncodedTilePhotometricInterpretation::Rgb)
        .data(vec![0xFF, 0x4F])
        .build()
        .unwrap();
    let jpeg_tile = |logical_width| {
        RawCompressedTile::builder(Compression::Jpeg)
            .dimensions(logical_width, 512)
            .bits_allocated(8)
            .samples_per_pixel(3)
            .photometric_interpretation(EncodedTilePhotometricInterpretation::YbrFull422)
            .data(encode_test_jpeg(512, 512, [90, 120, 150]))
            .build()
            .unwrap()
    };
    let raw_jpeg = jpeg_tile(512);
    // A right-edge tile reports its logical width inside a full encoded tile.
    let padded_edge = jpeg_tile(100);

    let interior = FrameExtent::interior(512, 512);
    // The right-edge frame of a 612-column matrix holds 100 matrix columns.
    let right_edge = FrameExtent::at(1, 0, 512, 512, 612, 512);
    assert!(!raw_jpeg_matches_frame_geometry(&raw_j2k, interior));
    assert!(raw_jpeg_matches_frame_geometry(&raw_jpeg, interior));
    assert!(!raw_jpeg_matches_frame_geometry(
        &raw_jpeg,
        FrameExtent::interior(256, 512)
    ));
    assert!(raw_jpeg_matches_frame_geometry(&padded_edge, right_edge));
    assert!(!raw_jpeg_matches_frame_geometry(
        &padded_edge,
        FrameExtent::at(1, 0, 100, 512, 200, 512)
    ));
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn prefer_device_htj2k_rpcl_export_writes_gpu_and_cpu_lane_instances_in_level_order() {
    if j2k_metal_support::system_default_device().is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("source");
    std::fs::create_dir_all(&source_dir).unwrap();
    let level0 = source_dir.join("level0.dcm");
    // 144 frames exceed the CPU lane's limit of 128 and 36 frames do not.
    write_source_dicom_with_dimensions(&level0, "1.2.826.0.1.3680043.10.999.91", 96, 96);
    write_source_dicom_with_dimensions(
        &source_dir.join("level1.dcm"),
        "1.2.826.0.1.3680043.10.999.92",
        48,
        48,
    );

    let report = export_dicom(ExportRequest {
        source_path: level0,
        output_dir: tmp.path().join("out"),
        options: ExportOptions {
            tile_size: 8,
            transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
            encode_backend: EncodeBackendPreference::PreferDevice,
            codec_validation: CodecValidation::Disabled,
            ..ExportOptions::default()
        },
        color_management: ColorManagement::SourceOrSrgb,
        metadata: MetadataSource::ResearchPlaceholder,
        level_filter: None,
    })
    .unwrap();

    let lanes = report
        .instances
        .iter()
        .map(|instance| {
            (
                instance.level,
                instance.frame_count,
                instance.metrics.routes.gpu_encode_frames,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(lanes, [(0, 144, 144), (1, 36, 0)]);
    for instance in &report.instances {
        assert!(instance.path.is_file());
    }
}
