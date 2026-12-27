//! What every response is held to: its status, its Content-Type, its payload
//! header fields (PS3.18 8.4) and, for a representation of a resource, its
//! Content-Location; and the reading of DICOM JSON and multipart payloads.

use std::collections::BTreeMap;

use dicom_core::Tag;
use dicom_object::mem::InMemElement;
use dicom_object::InMemDicomObject;

use super::client::Exchange;
use super::media::{MediaType, JSON};
use super::multipart::{self, Part};
use super::report::Verdict;
use super::EDITION;
use crate::validation::{read_json_data_sets, unpadded};

/// "PS3.18 <edition> <sections>".
pub(crate) fn sec(sections: &str) -> String {
    format!("PS3.18 {EDITION} {sections}")
}

/// The start of a payload as text, for the Status Report of an error.
fn status_report(exchange: &Exchange) -> String {
    if exchange.body.is_empty() {
        return String::new();
    }
    format!(" ({} byte Status Report payload)", exchange.body.len())
}

/// Whether the status is one of `statuses`; records a violation otherwise.
pub(crate) fn expect_status(
    verdict: &mut Verdict,
    exchange: &Exchange,
    statuses: &[u16],
    reference: &str,
) -> bool {
    if statuses.contains(&exchange.status) {
        return true;
    }
    let expected: Vec<String> = statuses.iter().map(u16::to_string).collect();
    let unfollowed = exchange
        .unfollowed
        .as_deref()
        .map(|reason| format!("; {reason}"))
        .unwrap_or_default();
    verdict.fail(format!(
        "{} answered {}{}{unfollowed}; {} is required ({})",
        exchange.request_line(),
        exchange.status,
        status_report(exchange),
        expected.join(" or "),
        sec(reference)
    ));
    false
}

/// The Content-Type, required to be `essence`.
pub(crate) fn expect_media_type(
    verdict: &mut Verdict,
    exchange: &Exchange,
    essence: &str,
    reference: &str,
) -> Option<MediaType> {
    let line = exchange.request_line();
    match exchange.media_type() {
        None => {
            verdict.fail(format!(
                "{line}: the payload has no Content-Type; {essence} is required ({})",
                sec(&format!("{reference}, 8.4.2 Table 8.4.2-1"))
            ));
            None
        }
        Some(Err(reason)) => {
            verdict.fail(format!("{line}: Content-Type {reason} ({})", sec("8.7")));
            None
        }
        Some(Ok(media)) if media.essence != essence => {
            verdict.fail(format!(
                "{line}: Content-Type is {}; {essence} is required ({})",
                media.reported_essence(),
                sec(reference)
            ));
            None
        }
        Some(Ok(media)) => Some(media),
    }
}

/// The Data Sets of an application/dicom+json response, its JSON Model
/// violations recorded.
pub(crate) fn expect_json(
    verdict: &mut Verdict,
    exchange: &Exchange,
    reference: &str,
) -> Option<Vec<InMemDicomObject>> {
    expect_media_type(verdict, exchange, JSON, reference)?;
    data_sets(verdict, exchange)
}

/// The Data Sets of a DICOM JSON payload, its JSON Model violations
/// recorded.
pub(crate) fn data_sets(
    verdict: &mut Verdict,
    exchange: &Exchange,
) -> Option<Vec<InMemDicomObject>> {
    match read_json_data_sets(&exchange.body, &BTreeMap::new()) {
        Ok((objects, violations)) => {
            if let Some(violations) = violations {
                verdict.fail(format!("{}: {violations}", exchange.request_line()));
            }
            Some(objects)
        }
        Err(reason) => {
            verdict.fail(format!("{}: {reason}", exchange.request_line()));
            None
        }
    }
}

/// The parts of a multipart/related response (PS3.18 8.6.1.2, 8.7.1): the
/// required "type" and "boundary" parameters, `root` the media type the
/// "type" parameter must name if given, the framing, and each part's
/// Content-Type and Content-Length.
pub(crate) fn expect_multipart<'e>(
    verdict: &mut Verdict,
    exchange: &'e Exchange,
    root: Option<&str>,
    reference: &str,
) -> Option<(MediaType, Vec<Part<'e>>)> {
    let media = expect_media_type(verdict, exchange, "multipart/related", reference)?;
    let line = exchange.request_line();
    match media.parameter("type").map(MediaType::parse) {
        None => verdict.fail(format!(
            "{line}: multipart/related has no \"type\" parameter, which is required ({})",
            sec("8.7.1 and 8.7.3.5.1")
        )),
        Some(Err(reason)) => verdict.fail(format!(
            "{line}: the \"type\" parameter {reason} ({})",
            sec("8.7.1")
        )),
        Some(Ok(kind)) => {
            if let Some(root) = root.filter(|root| *root != kind.essence) {
                verdict.fail(format!(
                    "{line}: the \"type\" parameter is {}; {root} is required ({})",
                    kind.reported_essence(),
                    sec(reference)
                ));
            }
        }
    }
    let Some(boundary) = media.parameter("boundary") else {
        verdict.fail(format!(
            "{line}: multipart/related has no \"boundary\" parameter ({})",
            sec("8.7.3.5.1")
        ));
        return None;
    };
    let read = multipart::parse(&exchange.body, boundary);
    for violation in &read.violations {
        verdict.fail(format!("{line}: {violation}"));
    }
    let chunked = exchange.header("transfer-encoding").is_some();
    for (index, part) in read.parts.iter().enumerate() {
        let number = index + 1;
        match part.header("content-type").map(MediaType::parse) {
            None => verdict.fail(format!(
                "{line}: part {number} has no Content-Type ({})",
                sec("8.6.1.2 Table 8.6.1-1")
            )),
            Some(Err(reason)) => verdict.fail(format!(
                "{line}: part {number} Content-Type {reason} ({})",
                sec("8.6.1.2")
            )),
            Some(Ok(_)) => {}
        }
        if !chunked && part.header("content-length").is_none() {
            verdict.fail(format!(
                "{line}: part {number} has no Content-Length, which a part has unless the response payload has a transfer encoding ({})",
                sec("8.6.1.2 Table 8.6.1-1")
            ));
        }
    }
    Some((media, read.parts))
}

/// The trimmed text of a Data Set's Attribute.
pub(crate) fn text(object: &InMemDicomObject, tag: Tag) -> Option<String> {
    object.get(tag).and_then(element_text)
}

/// The trimmed text of an Attribute's Values.
pub(crate) fn element_text(element: &InMemElement) -> Option<String> {
    element
        .to_str()
        .ok()
        .map(|value| unpadded(&value).trim().to_string())
}

/// The first of `objects` whose Attribute `tag` is `value`.
pub(crate) fn find_by<'o>(
    objects: &'o [InMemDicomObject],
    tag: Tag,
    value: &str,
) -> Option<&'o InMemDicomObject> {
    objects
        .iter()
        .find(|object| text(object, tag).as_deref() == Some(value))
}

/// An Attribute's first Value as an unsigned integer.
pub(crate) fn integer(object: &InMemDicomObject, tag: Tag) -> Option<u64> {
    object
        .get(tag)
        .and_then(|element| element.to_int::<u64>().ok())
}

/// The Tag that eight hexadecimal digits name, as a DICOM JSON property
/// name and a Search Query Parameter key do (PS3.18 F.2.2 and 8.3.4.1).
pub(crate) fn hex_tag(text: &str) -> Option<Tag> {
    let hex = text.len() == 8 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    let value = u32::from_str_radix(text, 16).ok().filter(|_| hex)?;
    Some(Tag((value >> 16) as u16, value as u16))
}

/// "(gggg,eeee)".
pub(crate) fn tag_text(tag: Tag) -> String {
    format!("({:04X},{:04X})", tag.group(), tag.element())
}
