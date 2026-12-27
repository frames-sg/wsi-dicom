//! The requests of a run, pinned: each request's method, target and header
//! fields, in the order sent, and the payload of the Store request. A check
//! that asks the origin server for something else changes what a run costs
//! and what its findings mean, so a change here is a change of behavior.

use std::sync::Arc;

use super::origin::BASE;
use super::server::{run, slide};

/// One request per line, of a run that also stores and asks for the 401 and
/// 405 responses: the method, the target below the Base URI, and each header
/// field but Host and User-Agent.
const REQUESTS: &str = r#"
OPTIONS / | accept: application/vnd.sun.wadl+xml, application/json
GET /studies?StudyInstanceUID={study}&includefield=00200013 | accept: application/dicom+json
GET /studies/{study}/series?includefield=00200013 | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances?includefield=00083002 | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances?includefield=00083002 | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances?includefield=00083002&limit=1 | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances?includefield=00083002&limit=1&offset=1 | accept: application/dicom+json
GET /studies/{study}/series?Modality=SM | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID=2.25.299792458299792458299792458299792458 | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID=2.25.299792458299792458299792458299792458 | accept: multipart/related; type="application/dicom+xml"
GET /studies/2.25.299792458299792458299792458299792458/series | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&StudyDate=20260101-29991231&StudyTime=115800-115900 | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&limit=many | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&wsidicomprobe=1 | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}
GET /studies/{study}/series/{series}/metadata | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&includefield=00081030 | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&includefield=all | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&includefield=00081030&limit=1&offset=0&fuzzymatching=false&emptyvaluematching=false&multiplevaluematching=false | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&PatientName=Placeholder%5EResearchXQZ&fuzzymatching=false | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&PatientName=Placeholder%5EResearchXQZ&fuzzymatching=true | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&AccessionNumber=%22%22&emptyvaluematching=false | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&AccessionNumber=%22%22&emptyvaluematching=true | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&ModalitiesInStudy=SM%5CSM&multiplevaluematching=true | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&ModalitiesInStudy=SM%5CZZ&multiplevaluematching=true | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&StudyDate=20260101&StudyTime=120000&ModalitiesInStudy=SM&PatientName=Placeholder%5EResearch&PatientID=RESEARCH | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&StudyDate=19000102 | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&StudyTime=000001 | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&AccessionNumber=WSIDICOMNOMATCH | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&ModalitiesInStudy=WSIDICOMNOMATCH | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&ReferringPhysicianName=WSIDICOMNOMATCH%5EWSIDICOMNOMATCH | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&PatientName=WSIDICOMNOMATCH%5EWSIDICOMNOMATCH | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&PatientID=WSIDICOMNOMATCH | accept: application/dicom+json
GET /studies?StudyInstanceUID={study}&StudyID=WSIDICOMNOMATCH | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID={series}&Modality=SM&SeriesNumber=1 | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID={series}&Modality=WSIDICOMNOMATCH | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID={series}&SeriesNumber=999999 | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID={series}&PerformedProcedureStepStartDate=19000102 | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID={series}&PerformedProcedureStepStartTime=000001 | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID={series}&RequestAttributesSequence.ScheduledProcedureStepID=WSIDICOMNOMATCH | accept: application/dicom+json
GET /studies/{study}/series?SeriesInstanceUID={series}&RequestAttributesSequence.RequestedProcedureID=WSIDICOMNOMATCH | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances?SOPInstanceUID={instance}&SOPClassUID=1.2.840.10008.5.1.4.1.1.77.1.6&InstanceNumber=1 | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances?SOPInstanceUID={instance}&SOPClassUID=2.25.299792458299792458299792458299792458 | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances?SOPInstanceUID={instance}&InstanceNumber=999999 | accept: application/dicom+json
GET /studies/{study}/instances?SeriesInstanceUID={series}&SOPInstanceUID={instance} | accept: application/dicom+json
GET /series?StudyInstanceUID={study}&SeriesInstanceUID={series} | accept: application/dicom+json
GET /instances?StudyInstanceUID={study}&SeriesInstanceUID={series}&SOPInstanceUID={instance} | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances/{instance}/bulk/icc | accept: multipart/related; type="application/octet-stream"
GET /studies/{study}/series/{series}/instances/{instance}/frames/1,2 | accept: multipart/related; type="image/jp2"; transfer-syntax=1.2.840.10008.1.2.4.90
GET /studies/{study}/series/{series}/instances/{instance}/frames/1 | accept: multipart/related; type="application/octet-stream"; transfer-syntax=1.2.840.10008.1.2.1
GET /studies/{study}/series/{series}/instances/{instance}/frames/3 | accept: multipart/related; type="image/jpeg"; transfer-syntax=*, multipart/related; type="application/x-deflate"; transfer-syntax=*, multipart/related; type="image/dicom-rle"; transfer-syntax=*, multipart/related; type="image/jls"; transfer-syntax=*, multipart/related; type="image/jp2"; transfer-syntax=*, multipart/related; type="image/jpx"; transfer-syntax=*, multipart/related; type="image/jphc"; transfer-syntax=*, multipart/related; type="image/jxl"; transfer-syntax=*, multipart/related; type="application/octet-stream"; transfer-syntax=*; q=0.5
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: multipart/related; type="application/dicom+xml"
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/x-wsidicom-unsupported
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: */*
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: wsidicom-invalid, application/x-wsidicom-unsupported; q=0.9, application/dicom+json; q=0.5
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/dicom+json; q=0.5, multipart/related; type="application/dicom+xml"
GET /studies/{study}/series/{series}/instances/{instance}/metadata?accept=application/dicom%2Bjson | accept: multipart/related; type="application/dicom+xml", application/dicom+json; q=0.1
GET /studies/{study}/series/{series}/instances/{instance}/metadata?accept=application/dicom%2Bjson,text/html | accept: */*
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/dicom+json, image/png
GET /studies/{study}/series/{series}/instances/{instance}/frames/1,2/rendered | accept: image/x-wsidicom-unsupported
GET /studies/{study}/series/{series}/instances/{instance}/metadata?charset=x-wsidicom-unsupported | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/dicom+json | accept-charset: utf-8
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/dicom+json | accept-charset: x-wsidicom-unsupported
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/dicom+json; transfer-syntax=1.2.840.10008.1.2.1; charset=utf-8
GET /studies?StudyInstanceUID={study} | accept: application/dicom+json | accept-charset: utf-8
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?charset=UTF-8 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1 | accept: multipart/related; type="application/octet-stream"
GET /studies/{study}/series/{series}/instances/{instance}/frames/1 | accept: multipart/related; type="image/jp2"
GET /studies/{study}/series/{series}/instances/{instance}/frames/1 | accept: multipart/related; type="application/octet-stream"; transfer-syntax=1.2.840.10008.1.2.1, multipart/related; type="image/jp2"; transfer-syntax=1.2.840.10008.1.2.4.90; q=0.5
GET /studies/{study}/series/{series}/instances/{instance} | accept: multipart/related; type="application/dicom"
GET /studies/{study}/series/{series}/instances/{instance} | accept: multipart/related; type="application/dicom"; transfer-syntax=1.2.840.10008.1.2.4.100
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?viewport=64,64 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered | accept: image/png
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered | accept: image/jph
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?annotation=patient | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?quality=90 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?window=128,256,linear | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?quality=101 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?window=128 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?annotation= | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?annotation=patient,wsidicomprobe | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?viewport=64,64,0,0,2,1 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?viewport=64,64,0,0,,1 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?viewport=64 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?iccprofile=no | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?iccprofile=yes | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?iccprofile=srgb | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?iccprofile=adobergb | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?iccprofile=rommrgb | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/rendered?iccprofile=displayp3 | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/thumbnail | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance}/frames/1/thumbnail | accept: image/jpeg
GET /studies/{study}/series/{series}/thumbnail | accept: image/jpeg
GET /studies/{study}/thumbnail | accept: image/jpeg
GET /studies/{study}/series/{series}/instances/{instance} | accept: multipart/related; type="application/dicom"; transfer-syntax=*
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/dicom+json | range: bytes=0-15
GET /studies?StudyInstanceUID={study} | accept: application/dicom+json | authorization: Bearer wsi-dicom-invalid-credential
TRACE /studies | accept: message/http
POST /studies | transfer-encoding: chunked | accept: application/dicom+json | content-type: multipart/related; type="application/dicom"; boundary={boundary}
GET /studies/{study}/series/{series}/instances/{instance}/metadata | accept: application/dicom+json
GET /studies/{study}/series/{series}/instances/{instance} | accept: multipart/related; type="application/dicom"; transfer-syntax=*
"#;

#[test]
fn a_run_sends_the_same_requests_in_the_same_order() {
    let (root, slide) = slide();
    let file = root.path().join("store.dcm");
    std::fs::write(&file, &slide.file).unwrap();
    let run = run(Arc::clone(&slide), &[], |options| {
        options.probe_error_responses = true;
        options.store_file = Some(file.clone());
    });
    let mut boundary = String::new();
    let sent: Vec<String> = run
        .requests
        .iter()
        .map(|request| {
            let target = request.target.strip_prefix(BASE).unwrap();
            let mut line = format!("{} {target}", request.method);
            for (name, value) in &request.headers {
                match name.as_str() {
                    "host" => {}
                    "user-agent" => {
                        assert_eq!(value, concat!("wsi-dicom/", env!("CARGO_PKG_VERSION")));
                    }
                    _ => line.push_str(&format!(" | {name}: {value}")),
                }
            }
            if request.method == "POST" {
                boundary = line.rsplit("boundary=").next().unwrap().to_string();
                line = line.replace(&boundary, "{boundary}");
            }
            line.replace(&slide.study, "{study}")
                .replace(&slide.series, "{series}")
                .replace(&slide.instance, "{instance}")
        })
        .collect();
    let expected: Vec<&str> = REQUESTS.trim().lines().collect();
    assert_eq!(sent, expected, "{}", sent.join("\n"));

    // The Store payload: one application/dicom part holding the file.
    assert!(boundary.starts_with("wsi-dicom-"), "{boundary}");
    let mut payload = format!(
        "--{boundary}\r\nContent-Type: application/dicom\r\nContent-Length: {}\r\n\r\n",
        slide.file.len()
    )
    .into_bytes();
    payload.extend_from_slice(&slide.file);
    payload.extend_from_slice(format!("\r\n--{boundary}--").as_bytes());
    let stored = run
        .requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap();
    assert!(stored.body == payload, "the Store payload changed");
    assert!(run
        .requests
        .iter()
        .all(|request| request.method == "POST" || request.body.is_empty()));
}
