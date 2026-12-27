//! The DICOMweb checks against an in-process origin server that serves an
//! exported slide conformingly, and broken one way at a time: each broken
//! response fails the check that holds the server to the requirement.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use super::mock::{MockRequest, MockResponse, MockServer};
use super::origin::{multipart, respond, Break, Slide, BASE, J2K_LOSSLESS};
use crate::dicomweb::{
    check_with_validator, DicomWebOptions, DicomWebReport, DicomWebStatus, DicomWebTransaction,
};
use crate::test_support::NoExternalTools;
use crate::validation::validate_dicom_path_with_runner;
use crate::ValidationStatus;

pub(super) struct Run {
    pub(super) report: DicomWebReport,
    pub(super) requests: Vec<MockRequest>,
}

impl Run {
    pub(super) fn check(&self, name: &str) -> &crate::dicomweb::DicomWebCheck {
        self.report
            .checks
            .iter()
            .find(|check| check.name == name)
            .unwrap_or_else(|| panic!("no check {name}: {:#?}", self.report.checks))
    }

    pub(super) fn status(&self, name: &str) -> DicomWebStatus {
        self.check(name).status
    }

    pub(super) fn object_check(&self, name: &str) -> &crate::ValidationCheck {
        self.report
            .objects
            .checks
            .iter()
            .find(|check| check.name == name)
            .unwrap_or_else(|| panic!("no object check {name}"))
    }
}

pub(super) fn run(
    slide: Arc<Slide>,
    breaks: &[Break],
    configure: impl FnOnce(&mut DicomWebOptions),
) -> Run {
    let breaks: BTreeSet<Break> = breaks.iter().copied().collect();
    run_against(
        slide,
        move |slide, request| respond(slide, &breaks, request),
        configure,
    )
}

/// Runs the checks against a mock server that answers each request for
/// `slide` with `answer`.
fn run_against(
    slide: Arc<Slide>,
    answer: impl Fn(&Slide, &MockRequest) -> MockResponse + Send + Sync + 'static,
    configure: impl FnOnce(&mut DicomWebOptions),
) -> Run {
    slide.reset();
    let server = {
        let slide = Arc::clone(&slide);
        MockServer::start(move |request| answer(&slide, request))
    };
    let mut options = DicomWebOptions {
        base_url: server.url(BASE),
        study: Some(slide.study.clone()),
        ..DicomWebOptions::default()
    };
    configure(&mut options);
    let report = check_with_validator(&options, &|path, validation| {
        validate_dicom_path_with_runner(path, validation, &NoExternalTools)
    })
    .unwrap();
    Run {
        report,
        requests: server.requests(),
    }
}

pub(super) fn slide() -> (tempfile::TempDir, Arc<Slide>) {
    let root = tempfile::tempdir().unwrap();
    let slide = Arc::new(Slide::export(root.path()));
    (root, slide)
}

#[test]
fn a_conforming_origin_server_passes_every_required_check() {
    let (_root, slide) = slide();
    let run = run(Arc::clone(&slide), &[], |options| {
        options.probe_error_responses = true;
    });
    let unexpected: Vec<String> = run
        .report
        .checks
        .iter()
        .filter(|check| {
            let expected = match check.name.as_str() {
                "dicomweb-store" | "dicomweb-store-readback" => DicomWebStatus::NotRun,
                _ => DicomWebStatus::Passed,
            };
            check.status != expected
        })
        .map(|check| format!("{} {:?}: {}", check.name, check.status, check.message))
        .collect();
    assert!(unexpected.is_empty(), "{unexpected:#?}");
    // The default request budget leaves room for a server holding more
    // Bulk Data and a larger Series than the slide.
    let budget = DicomWebOptions::default().max_requests;
    assert!(
        run.requests.len() + 64 <= budget,
        "{} requests against a budget of {budget}",
        run.requests.len()
    );
    let failed: Vec<String> = run
        .report
        .objects
        .checks
        .iter()
        .filter(|check| check.status == ValidationStatus::Failed)
        .map(|check| format!("{}: {}", check.name, check.message))
        .collect();
    assert!(failed.is_empty(), "{failed:#?}");
    for name in [
        "intrinsic-wsi-dicom-json-model",
        "intrinsic-wsi-dicom-json-bulkdata",
        "intrinsic-wsi-dicom-iod-attribute-presence",
        "intrinsic-wsi-dicom-codestream",
        "intrinsic-wsi-dicom-icc-profile",
    ] {
        assert!(
            run.report
                .objects
                .checks
                .iter()
                .any(|check| check.name == name && check.status == ValidationStatus::Passed),
            "no passing {name}"
        );
    }
    assert_eq!(
        run.report.instance,
        Some(crate::validation::disclosure::withheld(&slide.instance).to_string())
    );
    assert!(!run.report.has_failures());
    // Each frames request names the Frames' own media type and syntax.
    assert!(run.requests.iter().any(|request| {
        request.path().ends_with("/frames/1,2")
            && request.header("accept").is_some_and(|accept| {
                accept.contains("type=\"image/jp2\"; transfer-syntax=1.2.840.10008.1.2.4.90")
            })
    }));
}

#[test]
fn each_broken_response_fails_the_check_that_requires_it() {
    let (_root, slide) = slide();
    for (broken, check, reason) in [
        (Break::CapabilitiesMissing, "dicomweb-capabilities", "405"),
        (
            Break::StudyMissingKey,
            "dicomweb-search-studies",
            "Patient's Birth Date",
        ),
        (
            Break::IncludefieldLeak,
            "dicomweb-search-studies",
            "shall not return it",
        ),
        (
            Break::NoPagingWarning,
            "dicomweb-search-paging",
            "Warning: 299",
        ),
        (Break::EmptyAs204, "dicomweb-search-matching", "204"),
        (
            Break::InvalidLimitAccepted,
            "dicomweb-search-parameters",
            "400 (Bad Request)",
        ),
        (
            Break::NoAcceptDefaults,
            "dicomweb-accept-required",
            "406 is required",
        ),
        (
            Break::FramesWrongMediaType,
            "dicomweb-retrieve-frames",
            "Table 8.7.3-5",
        ),
        (
            Break::FramesTruncated,
            "dicomweb-retrieve-frames",
            "truncated",
        ),
        (
            Break::NoContentLocation,
            "dicomweb-content-location",
            "no Content-Location",
        ),
        (
            Break::UncompressedWrongSize,
            "dicomweb-retrieve-frames-uncompressed",
            "uncompressed it is",
        ),
        (
            Break::MissingFrame200,
            "dicomweb-retrieve-frames-missing",
            "404 or 400 is required",
        ),
        (
            Break::BulkWrongLocation,
            "dicomweb-retrieve-bulkdata",
            "Content-Location",
        ),
        (
            Break::RenderedProgressive,
            "dicomweb-retrieve-rendered",
            "SOF2",
        ),
        (
            Break::RenderedWrongSize,
            "dicomweb-retrieve-rendered",
            "64x64 is required",
        ),
        (
            Break::ThumbnailPartial,
            "dicomweb-retrieve-thumbnail",
            "offers all",
        ),
        (
            Break::InstanceNotPart10,
            "dicomweb-retrieve-instance",
            "DICM",
        ),
        (
            Break::Unframed,
            "dicomweb-payload-headers",
            "neither Content-Length nor Transfer-Encoding",
        ),
        (
            Break::MetadataRedirect302,
            "dicomweb-retrieve-metadata",
            "is not followed",
        ),
        (
            Break::UnknownParameterRejected,
            "dicomweb-search-parameters",
            "wsidicomprobe=1 answered 400",
        ),
        (
            Break::PagingIgnoresOffset,
            "dicomweb-search-paging",
            "at offset 1 of the same ordered list",
        ),
        (
            Break::PagingIgnoresLimit,
            "dicomweb-search-paging",
            "at offset 0 of the same ordered list",
        ),
        (
            Break::EmptyNotArray,
            "dicomweb-search-matching",
            "it is an empty JSON array ([])",
        ),
        (
            Break::RenderedUnscaledWrongSize,
            "dicomweb-retrieve-rendered",
            "8.3.5.1.3",
        ),
        (
            Break::NoContentType,
            "dicomweb-payload-headers",
            "the payload has no Content-Type",
        ),
        (
            Break::MetadataNoContentLocation,
            "dicomweb-content-location",
            "though the payload is a representation of the Target Resource",
        ),
        (
            Break::FramesMislabelled,
            "dicomweb-retrieve-frames",
            "Content-Type is image/jp2; multipart/related is required",
        ),
        (
            Break::PartNoLength,
            "dicomweb-retrieve-frames",
            "has no Content-Length",
        ),
        (
            Break::FramesNoType,
            "dicomweb-retrieve-frames",
            "has no \"type\" parameter",
        ),
        (
            Break::FramesTwoSyntaxes,
            "dicomweb-retrieve-frames",
            "2 transfer-syntax parameters",
        ),
        (
            Break::InstanceRejectsWildcard,
            "dicomweb-retrieve-instance",
            "406",
        ),
        (Break::RenderedNoPng, "dicomweb-retrieve-rendered", "406"),
        (
            Break::RenderedWrongType,
            "dicomweb-retrieve-rendered",
            "Content-Type is application/octet-stream; image/jpeg is required",
        ),
        (
            Break::CapabilitiesNotWadl,
            "dicomweb-capabilities",
            "text/html",
        ),
        (Break::Capabilities304, "dicomweb-capabilities", "304"),
        (
            Break::CapabilitiesTwoApplications,
            "dicomweb-capabilities",
            "2 \"application\" elements",
        ),
        (
            Break::CapabilitiesNoBase,
            "dicomweb-capabilities",
            "\"base\" attribute",
        ),
        (
            Break::ThumbnailMultipart,
            "dicomweb-retrieve-thumbnail",
            "Content-Type is multipart/related; image/jpeg is required",
        ),
        (
            Break::SearchWrongMediaType,
            "dicomweb-search-studies",
            "application/dicom+json is required",
        ),
        (
            Break::RetrieveUrlMissing,
            "dicomweb-search-retrieve-url",
            "Study, Series, Instance results lack Retrieve URL",
        ),
        (
            Break::SeriesMissingKey,
            "dicomweb-search-series",
            "Series Number",
        ),
        (
            Break::InstanceMissingKey,
            "dicomweb-search-instances",
            "Instance Number",
        ),
        (
            Break::RenderedWithSyntax,
            "dicomweb-retrieve-rendered",
            "which a Rendered Media Type shall not have",
        ),
    ] {
        let run = run(Arc::clone(&slide), &[broken], |_| {});
        let found = run.check(check);
        assert_eq!(
            found.status,
            DicomWebStatus::Failed,
            "{broken:?}: {}",
            found.message
        );
        assert!(
            found.message.contains(reason),
            "{broken:?}: {}",
            found.message
        );
    }
}

#[test]
fn broken_metadata_and_frames_fail_the_object_checks() {
    let (_root, slide) = slide();
    for (broken, name, reason) in [
        (
            Break::MetadataFileMeta,
            "intrinsic-wsi-dicom-json-model",
            "10.4.1.1.2",
        ),
        (
            Break::MetadataLowercaseTag,
            "intrinsic-wsi-dicom-json-model",
            "lowercase",
        ),
        (
            Break::FramesCorrupted,
            "intrinsic-wsi-dicom-codestream",
            "Frame 1",
        ),
    ] {
        let run = run(Arc::clone(&slide), &[broken], |_| {});
        let check = run.object_check(name);
        assert_eq!(
            check.status,
            ValidationStatus::Failed,
            "{broken:?}: {}",
            check.message
        );
        assert!(
            check.message.contains(reason),
            "{broken:?}: {}",
            check.message
        );
        assert!(run.report.has_failures());
    }
}

#[test]
fn missing_optional_thumbnails_are_unsupported_not_failed() {
    let (_root, slide) = slide();
    let run = run(Arc::clone(&slide), &[Break::ThumbnailNone], |_| {});
    assert_eq!(
        run.status("dicomweb-retrieve-thumbnail"),
        DicomWebStatus::Unsupported
    );
    assert!(!run.report.has_failures(), "{:#?}", run.report.checks);
}

#[test]
fn store_runs_only_when_allowed_and_reads_the_instance_back() {
    let (root, slide) = slide();
    let file = root.path().join("store.dcm");
    std::fs::write(&file, &slide.file).unwrap();
    let skipped = run(Arc::clone(&slide), &[], |_| {});
    assert!(skipped
        .requests
        .iter()
        .all(|request| request.method != "POST"));
    assert_eq!(skipped.status("dicomweb-store"), DicomWebStatus::NotRun);

    let stored = run(Arc::clone(&slide), &[], |options| {
        options.store_file = Some(file.clone())
    });
    assert_eq!(
        stored.status("dicomweb-store"),
        DicomWebStatus::Passed,
        "{}",
        stored.check("dicomweb-store").message
    );
    assert_eq!(
        stored.status("dicomweb-store-readback"),
        DicomWebStatus::Passed
    );
    let post = stored
        .requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap();
    assert!(post
        .header("content-type")
        .is_some_and(|value| value.starts_with("multipart/related; type=\"application/dicom\"")));
    assert!(post
        .body
        .windows(slide.file.len())
        .any(|window| window == slide.file.as_slice()));

    for (broken, reason) in [
        (Break::StoreNoLocation, "no Location"),
        (Break::StoreNoContentLocation, "no Content-Location"),
        (Break::StoreNoModule, "no Store Instances Response Module"),
        (Break::StoreFailed, "Failed SOP Sequence"),
    ] {
        let run = run(Arc::clone(&slide), &[broken], |options| {
            options.store_file = Some(file.clone())
        });
        let check = run.check("dicomweb-store");
        assert_eq!(
            check.status,
            DicomWebStatus::Failed,
            "{broken:?}: {}",
            check.message
        );
        assert!(
            check.message.contains(reason),
            "{broken:?}: {}",
            check.message
        );
    }
}

/// A run that stores emits every check the requirement catalog credits in
/// the dicomweb scope, and no DICOMweb check the catalog does not know.
#[test]
fn a_run_emits_every_dicomweb_check_the_catalog_names() {
    let (root, slide) = slide();
    let file = root.path().join("store.dcm");
    std::fs::write(&file, &slide.file).unwrap();
    let run = run(Arc::clone(&slide), &[], |options| {
        options.store_file = Some(file.clone())
    });
    let emitted: BTreeSet<&str> = run
        .report
        .checks
        .iter()
        .map(|check| check.name.as_str())
        .chain(
            run.report
                .objects
                .checks
                .iter()
                .map(|check| check.name.as_str()),
        )
        .collect();
    for rule in crate::validation::DICOMWEB_RULES {
        assert!(emitted.contains(rule), "{rule} is not emitted");
    }
    for check in &run.report.checks {
        assert!(
            crate::validation::DICOMWEB_RULES.contains(&check.name.as_str()),
            "{} is not among the catalog's DICOMweb checks",
            check.name
        );
    }
}

#[test]
fn the_bearer_token_goes_to_the_base_origin_only_and_is_never_reported() {
    let (_root, slide) = slide();
    // PATH is set wherever tests run, so it stands in for a token without
    // mutating the environment of concurrent tests.
    let token = std::env::var("PATH").unwrap();
    let run = run(Arc::clone(&slide), &[], |options| {
        options.http.bearer_token_env = Some("PATH".into());
    });
    let expected = format!("Bearer {}", token.trim());
    assert!(run
        .requests
        .iter()
        .all(|request| request.header("authorization") == Some(expected.as_str())));
    let report = serde_json::to_string(&run.report).unwrap();
    assert!(!report.contains(token.trim()));
}

#[test]
fn a_token_is_refused_over_plain_http_to_another_host() {
    let mut options = DicomWebOptions {
        base_url: "http://dicomweb.example.org/dicomweb".into(),
        ..DicomWebOptions::default()
    };
    options.http.bearer_token_env = Some("PATH".into());
    let error = crate::dicomweb::check_dicomweb_server(&options).unwrap_err();
    assert!(error.to_string().contains("plain HTTP"));
}

#[test]
fn the_request_budget_and_response_limit_stop_checks_without_failing_them() {
    let (_root, slide) = slide();
    let limited = run(Arc::clone(&slide), &[], |options| options.max_requests = 2);
    assert!(limited.requests.len() <= 2);
    assert!(limited.report.checks.iter().any(|check| {
        check.status == DicomWebStatus::NotRun && check.message.contains("budget")
    }));
    let small = run(Arc::clone(&slide), &[], |options| {
        options.series = Some(slide.series.clone());
        options.instance = Some(slide.instance.clone());
        options.http.max_response_bytes = 64;
    });
    let metadata = small.check("dicomweb-retrieve-metadata");
    assert_eq!(
        metadata.status,
        DicomWebStatus::NotRun,
        "{}",
        metadata.message
    );
    assert!(metadata.message.contains("max_response_bytes=64"));
}

#[test]
fn a_request_that_outlives_its_timeout_is_not_run() {
    let server = MockServer::start(|_| MockResponse {
        delay: Some(Duration::from_secs(3)),
        ..MockResponse::status(200)
    });
    let mut options = DicomWebOptions {
        base_url: server.url(BASE),
        study: Some("1.2.3".into()),
        max_requests: 1,
        skip: vec![DicomWebTransaction::Search],
        ..DicomWebOptions::default()
    };
    options.http.timeout_secs = 1;
    let report = crate::dicomweb::check_dicomweb_server(&options).unwrap();
    let capabilities = report
        .checks
        .iter()
        .find(|check| check.name == "dicomweb-capabilities")
        .unwrap();
    assert_eq!(capabilities.status, DicomWebStatus::NotRun);
    assert!(
        capabilities.message.contains("timed out"),
        "{}",
        capabilities.message
    );
}

#[test]
fn skipped_transactions_send_no_request() {
    let (_root, slide) = slide();
    let run = run(Arc::clone(&slide), &[], |options| {
        options.skip = vec![
            DicomWebTransaction::Capabilities,
            DicomWebTransaction::Instance,
            DicomWebTransaction::Thumbnail,
        ];
    });
    assert!(run
        .requests
        .iter()
        .all(|request| request.method != "OPTIONS"
            && !request.path().ends_with("/thumbnail")
            && !request
                .path()
                .ends_with(&format!("/instances/{}", slide.instance))));
    assert_eq!(
        run.status("dicomweb-retrieve-instance"),
        DicomWebStatus::NotRun
    );
}

/// The reason of a check left out names the `--skip` value that leaves its
/// transaction out.
#[test]
fn a_skipped_check_names_the_skip_value_of_its_transaction() {
    use clap::ValueEnum;

    for transaction in DicomWebTransaction::value_variants() {
        let value = transaction.to_possible_value().unwrap();
        assert_eq!(transaction.flag(), value.get_name());
    }
    let (_root, slide) = slide();
    let run = run(Arc::clone(&slide), &[], |options| {
        options.skip = DicomWebTransaction::value_variants().to_vec();
    });
    for (check, value) in [
        ("dicomweb-capabilities", "capabilities"),
        ("dicomweb-search-studies", "search"),
        ("dicomweb-retrieve-metadata", "metadata"),
        ("dicomweb-retrieve-frames", "frames"),
        ("dicomweb-retrieve-bulkdata", "bulkdata"),
        ("dicomweb-retrieve-rendered", "rendered"),
        ("dicomweb-retrieve-thumbnail", "thumbnail"),
        ("dicomweb-retrieve-instance", "instance"),
    ] {
        assert_eq!(
            run.check(check).message,
            format!("skipped by request (--skip {value})"),
            "{check}"
        );
    }
}

/// The mock origin server as one that holds the slide's Pixel Data in
/// Transfer Syntax `held` and in no other form: it names `held` as the
/// Available Transfer Syntax UID, serves the Frames in the Bulk Data media
/// type of `held` to every request that accepts it, and answers 406 to a
/// request for the Frames or the Instance in another form. The Frames keep
/// their JPEG 2000 bytes; only the checks of the selection are read.
fn holding(slide: &Slide, held: &str, request: &MockRequest) -> MockResponse {
    let conforming = || respond(slide, &BTreeSet::new(), request);
    let media = crate::dicomweb::media::media_type_of(held).expect("a Table 8.7.3-5 syntax");
    let not_acceptable = || {
        MockResponse::new(
            406,
            "text/html",
            format!("<html><body>406 Not Acceptable: available {media}</body></html>"),
        )
    };
    let accept = request.header("accept").unwrap_or_default();
    let path = request.path().strip_prefix(BASE).unwrap_or_default();
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    match segments.as_slice() {
        ["studies", _, "series", _, "instances", _, "frames", list] => {
            let numbers: Vec<usize> = list.split(',').filter_map(|n| n.parse().ok()).collect();
            if numbers.iter().any(|number| *number > slide.frames.len()) {
                return conforming();
            }
            if !accept.contains(&format!("type=\"{media}\"")) {
                return not_acceptable();
            }
            let host = request.header("host").unwrap_or("127.0.0.1");
            let frames = request.path().trim_end_matches(list);
            let parts = numbers
                .iter()
                .map(|number| {
                    (
                        format!("{media}; transfer-syntax={held}"),
                        Some(format!("http://{host}{frames}{number}")),
                        slide.frames[number - 1].clone(),
                    )
                })
                .collect();
            multipart(media, parts, false)
        }
        ["studies", _, "series", _, "instances", _] if !accept.contains("transfer-syntax=*") => {
            not_acceptable()
        }
        _ => {
            let mut response = conforming();
            let json = response
                .headers
                .iter()
                .any(|(name, value)| name == "Content-Type" && value == "application/dicom+json");
            if json {
                let body = String::from_utf8(response.body).expect("JSON is UTF-8");
                response.body = body.replace(J2K_LOSSLESS, held).into_bytes();
            }
            response
        }
    }
}

/// PS3.18 8.7.3.1, 8.7.3.3 and 8.7.3.4 waive the uncompressed Default when
/// the origin server "has only access to the pixel data in lossy compressed
/// form": a 406 to a request for uncompressed Frames or for the Instance in
/// Explicit VR Little Endian is then no failure. That holds for every
/// Transfer Syntax of Table 8.7.3-5 whose Pixel Data is or may be lossy
/// compressed, not only for those this crate exports, and for no lossless
/// one.
#[test]
fn a_406_for_uncompressed_pixel_data_is_tolerated_for_every_lossy_transfer_syntax_and_no_other() {
    use dicom_dictionary_std::uids;

    // Always lossy, then lossy or lossless as the codestream shows. JPEG
    // Baseline, JPEG 2000 and HTJ2K are the syntaxes the exporter writes.
    const LOSSY: [&str; 3] = [
        uids::JPEG_BASELINE8_BIT,
        uids::JPEG_EXTENDED12_BIT,
        uids::JPEGXLJPEG_RECOMPRESSION,
    ];
    const CODESTREAM_DECIDES: [&str; 5] = [
        uids::JPEGLS_NEAR_LOSSLESS,
        uids::JPEG2000,
        uids::JPEG2000MC,
        uids::HTJ2K,
        uids::JPEGXL,
    ];
    let (_root, slide) = slide();
    let mut unexpected = Vec::new();
    let image_syntaxes: Vec<&str> = crate::dicomweb::media::BULK_MEDIA_TYPES
        .iter()
        .filter(|row| row.essence != "application/octet-stream")
        .flat_map(|row| row.syntaxes.iter().copied())
        .collect();
    for held in LOSSY.iter().chain(&CODESTREAM_DECIDES) {
        assert!(image_syntaxes.contains(held), "{held} is not served");
    }
    for held in image_syntaxes {
        let tolerated = LOSSY.contains(&held) || CODESTREAM_DECIDES.contains(&held);
        let run = run_against(
            Arc::clone(&slide),
            move |slide, request| holding(slide, held, request),
            |_| {},
        );
        let native = run.check("dicomweb-retrieve-frames");
        assert_eq!(
            native.status,
            DicomWebStatus::Passed,
            "{held}: {}",
            native.message
        );
        for (name, note) in [
            (
                "dicomweb-retrieve-frames-uncompressed",
                format!("406: the origin server holds the Pixel Data lossy compressed ({held})"),
            ),
            (
                "dicomweb-transfer-syntaxes",
                "answered 406: the Pixel Data is held lossy compressed (8.7.3.4)".to_string(),
            ),
        ] {
            let check = run.check(name);
            let expected = if tolerated {
                check.status == DicomWebStatus::Passed && check.message.contains(&note)
            } else {
                check.status == DicomWebStatus::Failed
                    && check.message.contains("answered 406")
                    && check.message.contains("200 is required")
            };
            if !expected {
                unexpected.push(format!(
                    "{held} (406 {}) {name} {:?}: {}",
                    if tolerated {
                        "tolerated"
                    } else {
                        "not tolerated"
                    },
                    check.status,
                    check.message
                ));
            }
        }
    }
    assert!(unexpected.is_empty(), "{unexpected:#?}");
}

/// The mock origin server with its Series listed otherwise: the Instance
/// search and the Series Metadata name an annotation Instance first and the
/// slide, as a VL Whole Slide Microscopy Instance of one Frame, after it.
fn slide_listed_last(slide: &Slide, request: &MockRequest) -> MockResponse {
    use serde_json::{json, Value};

    let mut response = respond(slide, &BTreeSet::new(), request);
    let series = format!("/series/{}/", slide.series);
    let lists_instances = request.path().contains(&series)
        && (request.path().ends_with("/instances") || request.path().ends_with("/metadata"))
        && !request.path().contains("/instances/");
    let Ok(Value::Array(mut objects)) = serde_json::from_slice(&response.body) else {
        return response;
    };
    if !lists_instances || response.status != 200 {
        return response;
    }
    let class = |object: &Value| object["00080016"]["Value"][0].as_str().map(str::to_string);
    let is_slide = |object: &Value| class(object).as_deref() == Some(slide.class.as_str());
    for object in objects.iter_mut().filter(|object| is_slide(object)) {
        if !object["00280008"].is_null() {
            object["00280008"]["Value"] = json!([1]);
        }
    }
    if objects.iter().all(is_slide) && !objects.is_empty() {
        let uid = |value: &str| json!({"vr": "UI", "Value": [value]});
        objects.push(json!({
            "00080016": uid("1.2.840.10008.5.1.4.1.1.91.1"),
            "00080018": uid(&format!("{}.9", slide.instance)),
            "0020000D": uid(&slide.study),
            "0020000E": uid(&slide.series),
        }));
    }
    objects.sort_by_key(is_slide);
    response.body = serde_json::to_vec(&objects).expect("JSON");
    response
}

/// Search and Retrieve choose the Instance to target alike. A Series that
/// lists another Instance before its only slide, a single-Frame VL Whole
/// Slide Microscopy Instance, has that slide targeted whether the Instance
/// search chooses it or, with Search skipped, the Series Metadata does.
#[test]
fn the_slide_is_targeted_alike_whether_search_or_series_metadata_chooses_it() {
    let (_root, slide) = slide();
    let annotation = format!("/instances/{}.9", slide.instance);
    let image = format!("/instances/{}/", slide.instance);
    for skip in [vec![], vec![DicomWebTransaction::Search]] {
        let run = run_against(Arc::clone(&slide), slide_listed_last, |options| {
            options.series = Some(slide.series.clone());
            options.skip = skip.clone();
        });
        let requests = |instance: &str| {
            run.requests
                .iter()
                .filter(|request| request.path().contains(instance))
                .count()
        };
        assert_eq!(
            (requests(&annotation), requests(&image) > 0),
            (0, true),
            "skip {skip:?}: requests for the annotation Instance, and whether any for the slide"
        );
        assert_eq!(
            run.report.instance,
            Some(crate::validation::disclosure::withheld(&slide.instance).to_string()),
            "skip {skip:?}"
        );
    }
}

/// The order of that choice: the VL Whole Slide Microscopy Instance with the
/// fewest Frames beyond one, else any such Instance, else the first.
#[test]
fn the_default_instance_is_the_smallest_multiframe_slide_then_any_slide_then_the_first() {
    use dicom_core::{DataElement, PrimitiveValue, VR};
    use dicom_dictionary_std::tags;
    use dicom_object::InMemDicomObject;

    const ANNOTATION: &str = "1.2.840.10008.5.1.4.1.1.91.1";
    let instance = |uid: &str, class: &str, frames: Option<&str>| {
        let mut object = InMemDicomObject::new_empty();
        object.put(DataElement::new(
            tags::SOP_CLASS_UID,
            VR::UI,
            PrimitiveValue::from(class),
        ));
        object.put(DataElement::new(
            tags::SOP_INSTANCE_UID,
            VR::UI,
            PrimitiveValue::from(uid),
        ));
        if let Some(frames) = frames {
            object.put(DataElement::new(
                tags::NUMBER_OF_FRAMES,
                VR::IS,
                PrimitiveValue::from(frames),
            ));
        }
        object
    };
    let slide =
        |uid: &str, frames: Option<&str>| instance(uid, crate::VL_WSI_SOP_CLASS_UID, frames);
    let other = |uid: &str| instance(uid, ANNOTATION, None);
    for (objects, expected) in [
        (
            vec![
                other("1.1"),
                slide("1.2", Some("1")),
                slide("1.3", Some("8")),
                slide("1.4", Some("4")),
            ],
            Some("1.4"),
        ),
        (
            vec![other("2.1"), slide("2.2", None), slide("2.3", Some("1"))],
            Some("2.2"),
        ),
        (vec![other("3.1"), other("3.2")], Some("3.1")),
        (Vec::new(), None),
    ] {
        let chosen = crate::dicomweb::search::default_instance(&objects)
            .and_then(|object| crate::dicomweb::response::text(object, tags::SOP_INSTANCE_UID));
        assert_eq!(chosen.as_deref(), expected);
    }
}

/// A CA bundle is read whole up to its 4 MiB limit and refused beyond it,
/// before anything in it is parsed.
#[test]
fn a_ca_file_is_read_up_to_its_size_limit_and_refused_beyond_it() {
    use crate::dicomweb::transport::Transport;

    const LIMIT: usize = 4 * 1024 * 1024;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("ca.pem");
    let refusal = |bytes: Option<usize>| {
        if let Some(bytes) = bytes {
            std::fs::write(&path, vec![b' '; bytes]).expect("CA file");
        }
        match Transport::new(1, Some(&path)) {
            Err(crate::Error::InvalidOptions { reason }) => reason,
            Err(other) => panic!("unexpected error: {other}"),
            Ok(_) => panic!("a CA file without a certificate was accepted"),
        }
    };
    let shown = path.display();
    assert!(refusal(None).starts_with(&format!("cannot read CA file {shown}: ")));
    assert_eq!(
        refusal(Some(LIMIT)),
        format!("CA file {shown} holds no certificate")
    );
    assert_eq!(
        refusal(Some(LIMIT + 1)),
        format!("CA file {shown} exceeds 4194304 bytes")
    );
}
