use super::*;

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_route_cache_separates_execution_settings() {
    let options = ExportOptions {
        transfer_syntax: TransferSyntax::Htj2kLossless,
        encode_backend: EncodeBackendPreference::Auto,
        ..ExportOptions::default()
    };
    let key = |options: &ExportOptions| {
        auto_metal_input_route_cache_key(
            std::path::Path::new("slide.svs"),
            NormalizedExportOptions::from_validated(options),
            JpegBaselineFrameLocation::first_series_level(0),
            96,
        )
        .unwrap()
    };
    let baseline = key(&options);
    let mut changed = options.clone();
    changed.codec_validation = CodecValidation::RoundTrip;
    assert_ne!(baseline, key(&changed));
    changed = options.clone();
    changed.gpu_pipeline_depth = Some(1);
    assert_ne!(baseline, key(&changed));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let single = pool.install(|| key(&options));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    assert_ne!(single, pool.install(|| key(&options)));
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn require_device_lossless_j2k_metal_input_requires_source_device_decode_opt_in() {
    assert_eq!(
        lossless_j2k_metal_input_preference(EncodeBackendPreference::RequireDevice, false),
        EncodeBackendPreference::CpuOnly
    );
    assert_eq!(
        lossless_j2k_metal_input_preference(EncodeBackendPreference::RequireDevice, true),
        EncodeBackendPreference::RequireDevice
    );
    assert_eq!(
        lossless_j2k_metal_input_preference(EncodeBackendPreference::PreferDevice, false),
        EncodeBackendPreference::PreferDevice
    );
    assert_eq!(
        lossless_j2k_metal_input_preference(EncodeBackendPreference::Auto, false),
        EncodeBackendPreference::Auto
    );
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_metal_input_routing_ignores_device_decode_env_until_explicitly_preferred() {
    let _guard = DEVICE_DECODE_ENV_MUTEX.lock().unwrap();
    let old_jpeg = std::env::var_os(WSI_RS_JPEG_DEVICE_DECODE_ENV);
    let old_jp2k = std::env::var_os(WSI_RS_JP2K_DEVICE_DECODE_ENV);
    std::env::remove_var(WSI_RS_JPEG_DEVICE_DECODE_ENV);
    std::env::remove_var(WSI_RS_JP2K_DEVICE_DECODE_ENV);

    assert!(!wsi_rs_device_decode_opted_in());
    assert!(!MetalInputTileReader::new(EncodeBackendPreference::Auto, false).enabled());
    assert!(!lossless_j2k_auto_allows_metal_input(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLosslessRpcl,
        1,
        true
    ));
    assert!(!lossless_j2k_auto_allows_metal_input(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLosslessRpcl,
        15,
        true
    ));
    assert!(lossless_j2k_auto_allows_metal_input(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLosslessRpcl,
        16,
        true
    ));
    assert!(lossless_j2k_auto_allows_metal_input(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLosslessRpcl,
        16,
        false
    ));
    assert!(lossless_j2k_auto_allows_metal_input(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLossless,
        16,
        true
    ));
    assert!(auto_metal_input_route_cache_key(
        &PathBuf::from("slide.svs"),
        NormalizedExportOptions::from_validated(&ExportOptions {
            transfer_syntax: TransferSyntax::Htj2kLossless,
            encode_backend: EncodeBackendPreference::Auto,
            ..ExportOptions::default()
        }),
        JpegBaselineFrameLocation::first_series_level(0),
        16
    )
    .is_some());
    assert!(lossless_j2k_auto_should_start_cpu_only(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLosslessRpcl,
        1,
        true
    ));
    assert!(!lossless_j2k_auto_should_start_cpu_only(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLosslessRpcl,
        16,
        true
    ));
    assert!(lossless_j2k_auto_should_start_cpu_only(
        EncodeBackendPreference::Auto,
        TransferSyntax::Jpeg2000Lossless,
        64,
        true
    ));
    assert!(!lossless_j2k_auto_should_start_cpu_only(
        EncodeBackendPreference::PreferDevice,
        TransferSyntax::Htj2kLosslessRpcl,
        1,
        true
    ));
    assert!(!jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::Auto,
        512,
        512,
        4,
        false
    ));

    std::env::set_var(WSI_RS_JP2K_DEVICE_DECODE_ENV, "1");
    assert!(wsi_rs_device_decode_opted_in());
    assert!(!MetalInputTileReader::new(EncodeBackendPreference::Auto, false).enabled());
    assert!(!lossless_j2k_auto_allows_metal_input(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLosslessRpcl,
        1,
        false
    ));
    assert!(lossless_j2k_auto_allows_metal_input(
        EncodeBackendPreference::Auto,
        TransferSyntax::Htj2kLosslessRpcl,
        30,
        false
    ));
    assert!(!lossless_j2k_auto_allows_metal_input(
        EncodeBackendPreference::Auto,
        TransferSyntax::Jpeg2000Lossless,
        1,
        false
    ));
    assert!(!jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::Auto,
        512,
        512,
        1,
        true
    ));
    assert!(!jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::Auto,
        256,
        512,
        4,
        true
    ));
    assert!(!jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::Auto,
        512,
        512,
        2,
        true
    ));
    assert!(!jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::Auto,
        512,
        512,
        4,
        false
    ));
    assert!(jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::Auto,
        512,
        512,
        4,
        true
    ));
    // The device encoder takes device-decoded tiles only, so PreferDevice
    // leaves the frames to the CPU until source device decode is enabled.
    assert!(!jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::PreferDevice,
        64,
        64,
        1,
        false
    ));
    assert!(jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::PreferDevice,
        64,
        64,
        1,
        true
    ));
    // RequireDevice has no CPU route; the reader refuses the missing opt-in.
    for source_device_decode in [false, true] {
        assert!(jpeg_baseline_auto_allows_metal_batch(
            EncodeBackendPreference::RequireDevice,
            64,
            64,
            1,
            source_device_decode
        ));
    }
    assert!(!jpeg_baseline_auto_allows_metal_batch(
        EncodeBackendPreference::CpuOnly,
        1024,
        1024,
        8,
        true
    ));

    match old_jpeg {
        Some(value) => std::env::set_var(WSI_RS_JPEG_DEVICE_DECODE_ENV, value),
        None => std::env::remove_var(WSI_RS_JPEG_DEVICE_DECODE_ENV),
    }
    match old_jp2k {
        Some(value) => std::env::set_var(WSI_RS_JP2K_DEVICE_DECODE_ENV, value),
        None => std::env::remove_var(WSI_RS_JP2K_DEVICE_DECODE_ENV),
    }
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_lossless_j2k_probe_covers_minimum_decision_scope() {
    assert!(LOSSLESS_J2K_AUTO_ROUTE_PROBE_MAX_FRAMES as u64 >= LOSSLESS_J2K_AUTO_ROUTE_MIN_FRAMES);
    for threads in [1, 2, 8, 12, 16, 64, 1024] {
        let frames = lossless_j2k_auto_route_probe_frames(threads);
        assert!(frames as u64 >= LOSSLESS_J2K_AUTO_ROUTE_MIN_FRAMES);
        assert!(frames <= LOSSLESS_J2K_AUTO_ROUTE_PROBE_MAX_FRAMES);
    }
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_lossless_j2k_probe_times_several_cpu_waves_in_whole_device_chunks() {
    // A 16-frame probe on a 12-thread pool timed one device submission against
    // two CPU waves and chose the CPU route that was 2x slower at level scale.
    assert_eq!(lossless_j2k_auto_route_probe_frames(12), 64);
    assert_eq!(lossless_j2k_auto_route_probe_frames(18), 96);
    assert_eq!(lossless_j2k_auto_route_probe_frames(8), 32);
    assert_eq!(lossless_j2k_auto_route_probe_frames(1), 32);
    assert_eq!(lossless_j2k_auto_route_probe_frames(64), 128);
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_lossless_j2k_probe_accumulates_narrow_rows_before_deciding() {
    let mut totals = AutoLosslessJ2kProbeTotals::new(96);
    assert_eq!(
        totals.observe(
            57,
            auto_route_candidate(true, 1_000),
            auto_route_candidate(true, 5_000),
            auto_route_candidate(false, 1),
            AutoLosslessJ2kSteadyObservation {
                frames: 25,
                cpu_duration: Duration::from_micros(500),
                partial_gpu_duration: Duration::from_micros(600),
            },
        ),
        None
    );
    assert_eq!(totals.remaining_frames(), 39);
    assert_eq!(
        totals.observe(
            39,
            auto_route_candidate(true, 700),
            auto_route_candidate(true, 400),
            auto_route_candidate(false, 1),
            AutoLosslessJ2kSteadyObservation {
                frames: 39,
                cpu_duration: Duration::from_micros(700),
                partial_gpu_duration: Duration::from_micros(400),
            },
        ),
        Some(AutoLosslessJ2kRouteDecision::CpuInputDeviceEncode)
    );
    assert_eq!(totals.remaining_frames(), 0);
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_lossless_j2k_probe_respects_a_smaller_profile_budget() {
    let mut totals = AutoLosslessJ2kProbeTotals::new(64);
    assert_eq!(
        totals.observe(
            57,
            auto_route_candidate(true, 1_000),
            auto_route_candidate(true, 900),
            auto_route_candidate(false, 1),
            AutoLosslessJ2kSteadyObservation {
                frames: 25,
                cpu_duration: Duration::from_micros(500),
                partial_gpu_duration: Duration::from_micros(400),
            },
        ),
        None
    );
    assert_eq!(totals.remaining_frames(), 7);
    assert!(totals
        .observe(
            7,
            auto_route_candidate(true, 200),
            auto_route_candidate(true, 100),
            auto_route_candidate(false, 1),
            AutoLosslessJ2kSteadyObservation {
                frames: 7,
                cpu_duration: Duration::from_micros(200),
                partial_gpu_duration: Duration::from_micros(100),
            },
        )
        .is_some());
    assert_eq!(totals.remaining_frames(), 0);
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_lossless_j2k_profile_accumulates_narrow_rows_within_budget() {
    if j2k_metal_support::system_default_device().is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("narrow-rows.dcm");
    write_source_dicom_with_dimensions(&source, "1.2.826.0.1.3680043.10.999.802", 57 * 32, 2 * 32);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(18)
        .build()
        .unwrap();

    for max_frames in [96, 64] {
        let report = pool
            .install(|| {
                profile_dicom_routes(RouteProfileRequest {
                    source_path: source.clone(),
                    options: ExportOptions {
                        tile_size: 32,
                        transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
                        encode_backend: EncodeBackendPreference::Auto,
                        ..ExportOptions::default()
                    },
                    source_aware_transfer_syntax: false,
                    level: 0,
                    max_frames,
                })
            })
            .unwrap();
        assert_eq!(report.metrics.routes.total_frames, max_frames);
        assert_eq!(report.metrics.routes.auto_route_probe_frames, max_frames);
        assert_eq!(report.metrics.routes.gpu_input_decode_frames, 0);
    }
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn direct_source_jpeg_transcoding_support_is_independent_of_metal_route() {
    let auto_reader = MetalInputTileReader::new_for_lossless_j2k(
        EncodeBackendPreference::Auto,
        true,
        None,
        false,
    );
    assert!(auto_reader.enabled());
    assert!(jpeg_direct_htj2k::transfer_syntax(
        TransferSyntax::Htj2kLosslessRpcl
    ));

    let cpu_reader = MetalInputTileReader::new_for_lossless_j2k(
        EncodeBackendPreference::CpuOnly,
        false,
        None,
        false,
    );
    assert!(!cpu_reader.enabled());
    assert!(jpeg_direct_htj2k::transfer_syntax(
        TransferSyntax::Htj2kLosslessRpcl
    ));
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn lossless_j2k_source_device_decode_enables_private_jpeg_handoff() {
    let reader = MetalInputTileReader::new_for_lossless_j2k(
        EncodeBackendPreference::PreferDevice,
        true,
        None,
        true,
    );
    assert!(reader.private_jpeg_decode);

    let reader = MetalInputTileReader::new_for_lossless_j2k(
        EncodeBackendPreference::Auto,
        true,
        None,
        false,
    );
    assert!(reader.private_jpeg_decode);

    let jpeg_baseline_reader =
        MetalInputTileReader::new(EncodeBackendPreference::PreferDevice, true);
    assert!(!jpeg_baseline_reader.private_jpeg_decode);
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_lossless_j2k_probe_requires_material_speedup() {
    assert_eq!(
        select_auto_lossless_j2k_probe_route(
            auto_route_candidate(true, 1_000),
            auto_route_candidate(true, 920),
            auto_route_candidate(false, 1),
        ),
        AutoLosslessJ2kRouteDecision::CpuOnly
    );
    assert_eq!(
        select_auto_lossless_j2k_probe_route(
            auto_route_candidate(true, 1_000),
            auto_route_candidate(true, 910),
            auto_route_candidate(false, 1),
        ),
        AutoLosslessJ2kRouteDecision::CpuInputDeviceEncode
    );
    assert_eq!(
        select_auto_lossless_j2k_probe_route(
            auto_route_candidate(true, 1_000),
            auto_route_candidate(true, 780),
            auto_route_candidate(true, 700),
        ),
        AutoLosslessJ2kRouteDecision::GpuInputDeviceEncode
    );
    assert_eq!(
        select_auto_lossless_j2k_probe_route(
            auto_route_candidate(false, 1_000),
            auto_route_candidate(true, 900),
            auto_route_candidate(true, 800),
        ),
        AutoLosslessJ2kRouteDecision::GpuInputDeviceEncode
    );
    assert_eq!(
        select_auto_lossless_j2k_probe_route(
            auto_route_candidate(true, 1_000),
            auto_route_candidate(false, 1),
            auto_route_candidate(false, 1),
        ),
        AutoLosslessJ2kRouteDecision::CpuOnly
    );
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_cpu_input_device_encode_allows_gray_and_rgb_profiles() {
    let gray = PixelProfile {
        components: 1,
        bits_allocated: 8,
        photometric_interpretation: "MONOCHROME2",
    };
    let rgb = PixelProfile {
        components: 3,
        bits_allocated: 8,
        photometric_interpretation: "RGB",
    };
    let cmyk = PixelProfile {
        components: 4,
        bits_allocated: 8,
        photometric_interpretation: "CMYK",
    };

    assert!(cpu_input_device_encode_profile_allowed(gray));
    assert!(cpu_input_device_encode_profile_allowed(rgb));
    assert!(!cpu_input_device_encode_profile_allowed(cmyk));
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_metal_input_route_cache_reuses_probe_decision() {
    let _guard = DEVICE_DECODE_ENV_MUTEX.lock().unwrap();
    clear_auto_metal_input_route_cache_for_tests();
    clear_auto_metal_input_route_cache_state_for_tests();
    let key = AutoMetalInputRouteCacheKey {
        source_path: PathBuf::from("slide.svs"),
        scene_idx: 0,
        series_idx: 0,
        level: 2,
        z: 0,
        c: 0,
        t: 0,
        tile_size: 512,
        transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
        route_scope_frames: 1,
        execution_identity: "test-execution".into(),
    };
    let full_key = AutoMetalInputRouteCacheKey {
        source_path: PathBuf::from("slide.svs"),
        scene_idx: 0,
        series_idx: 0,
        level: 2,
        z: 0,
        c: 0,
        t: 0,
        tile_size: 512,
        transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
        route_scope_frames: 128,
        execution_identity: "test-execution".into(),
    };
    let partial_key = AutoMetalInputRouteCacheKey {
        source_path: PathBuf::from("partial.svs"),
        scene_idx: 0,
        series_idx: 0,
        level: 0,
        z: 0,
        c: 0,
        t: 0,
        tile_size: 512,
        transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
        route_scope_frames: 16,
        execution_identity: "test-execution".into(),
    };

    let mut reader = MetalInputTileReader::new_with_auto_device_decode_and_cache_key(
        EncodeBackendPreference::Auto,
        true,
        Some(key.clone()),
        false,
    );
    assert!(reader.enabled());
    assert!(reader.auto_input_probe_pending());
    reader.record_auto_route_probe_decision(AutoLosslessJ2kRouteDecision::CpuOnly);

    let cached_cpu_reader = MetalInputTileReader::new_with_auto_device_decode_and_cache_key(
        EncodeBackendPreference::Auto,
        true,
        Some(key.clone()),
        false,
    );
    assert!(!cached_cpu_reader.enabled());
    assert!(!cached_cpu_reader.auto_input_probe_pending());
    assert_eq!(
        cached_cpu_reader.auto_route_decision(),
        AutoLosslessJ2kRouteDecision::CpuOnly
    );

    let mut uncached_full_reader = MetalInputTileReader::new_with_auto_device_decode_and_cache_key(
        EncodeBackendPreference::Auto,
        true,
        Some(full_key.clone()),
        false,
    );
    assert!(uncached_full_reader.enabled());
    assert!(uncached_full_reader.auto_input_probe_pending());
    uncached_full_reader
        .record_auto_route_probe_decision_uncached(AutoLosslessJ2kRouteDecision::CpuOnly);
    assert_eq!(cached_auto_metal_input_decision(&full_key), None);
    assert!(!uncached_full_reader.auto_input_probe_pending());

    store_cached_auto_metal_input_decision(
        &key,
        AutoLosslessJ2kRouteDecision::GpuInputDeviceEncode,
    );
    let cached_gpu_reader = MetalInputTileReader::new_with_auto_device_decode_and_cache_key(
        EncodeBackendPreference::Auto,
        true,
        Some(key),
        false,
    );
    assert!(cached_gpu_reader.enabled());
    assert!(!cached_gpu_reader.auto_input_probe_pending());
    assert_eq!(
        cached_gpu_reader.auto_route_decision(),
        AutoLosslessJ2kRouteDecision::GpuInputDeviceEncode
    );

    store_cached_auto_metal_input_decision(
        &partial_key,
        AutoLosslessJ2kRouteDecision::CpuInputDeviceEncode,
    );
    let cached_partial_reader = MetalInputTileReader::new_with_auto_device_decode_and_cache_key(
        EncodeBackendPreference::Auto,
        true,
        Some(partial_key),
        false,
    );
    assert!(!cached_partial_reader.enabled());
    assert!(!cached_partial_reader.auto_input_probe_pending());
    assert_eq!(
        cached_partial_reader.auto_route_decision(),
        AutoLosslessJ2kRouteDecision::CpuInputDeviceEncode
    );

    clear_auto_metal_input_route_cache_for_tests();
    clear_auto_metal_input_route_cache_state_for_tests();
}

#[cfg(all(feature = "metal", target_os = "macos"))]
#[test]
fn auto_metal_input_route_cache_can_persist_when_path_is_configured() {
    let _guard = DEVICE_DECODE_ENV_MUTEX.lock().unwrap();
    clear_auto_metal_input_route_cache_for_tests();
    clear_auto_metal_input_route_cache_state_for_tests();
    let tmp = tempfile::tempdir().unwrap();
    let cache_path = tmp.path().join("auto-route-cache.json");

    let key = AutoMetalInputRouteCacheKey {
        source_path: PathBuf::from("slide.svs"),
        scene_idx: 0,
        series_idx: 0,
        level: 2,
        z: 0,
        c: 0,
        t: 0,
        tile_size: 512,
        transfer_syntax: TransferSyntax::Htj2kLosslessRpcl,
        route_scope_frames: 128,
        execution_identity: "test-execution".into(),
    };
    store_cached_auto_metal_input_decision(
        &key,
        AutoLosslessJ2kRouteDecision::GpuInputDeviceEncode,
    );
    flush_persistent_auto_metal_input_route_cache_to_path(cache_path.clone()).unwrap();

    clear_auto_metal_input_route_cache_for_tests();
    clear_auto_metal_input_route_cache_state_for_tests();
    load_persistent_auto_metal_input_route_cache_from_path(cache_path).unwrap();

    assert_eq!(
        cached_auto_metal_input_decision(&key),
        Some(AutoLosslessJ2kRouteDecision::GpuInputDeviceEncode)
    );

    clear_auto_metal_input_route_cache_for_tests();
    clear_auto_metal_input_route_cache_state_for_tests();
}
