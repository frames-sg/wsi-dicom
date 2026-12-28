//! The DICOM JSON Model (PS3.18 Annex F): each Attribute object checked
//! against F.2.2 to F.2.7 and read into an in-memory Data Set.
//!
//! Values are read as their DICOM Value Representation holds them, so the
//! PS3.5 6.2 Definition, Character Repertoire and Length of Value checks that
//! F.2.3 requires are the IOD value checks' to apply to the converted object;
//! this module checks what only the JSON shows: member names and order, JSON
//! types, null values, InlineBinary and BulkDataURI.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use wsi_dicom_core::tags;
use wsi_dicom_core::Dataset;
use wsi_dicom_core::{Element, Tag, Vr};
use wsi_dicom_core::{PrimitiveValue, Sequence, Value};

use super::cite;
use super::json::Json;
use crate::dicomweb::hex_tag;
use crate::validation::disclosure::{withheld, withholds_content, Nesting, Shown};
use crate::validation::iod::{
    check_shown_value_format, is_private_creator, unpadded, Family, EDITION, MAX_NESTING,
    PIXEL_DATA_TAGS,
};

/// Where the document comes from, which decides whether PS3.18 10.4.1.1.2
/// (no File Meta Information in Metadata) applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// A saved DICOM JSON document.
    File,
    /// The response of a Retrieve Transaction on a Metadata resource.
    Metadata,
}

/// One Attribute the document gives as a BulkDataURI rather than a Value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BulkReference {
    /// JSON Pointer (RFC 6901) to the Attribute object.
    pub(crate) pointer: String,
    pub(crate) tag: Tag,
    pub(crate) vr: Vr,
    pub(crate) uri: String,
    /// Pixel Data, Float Pixel Data or Double Float Pixel Data of the
    /// top-level Data Set, which only Frames retrieval checks.
    pub(crate) pixel_data: bool,
}

impl BulkReference {
    /// Whether the checks read a stand-in for its Value: it is not Pixel
    /// Data, which they never read, and was not `fetched`.
    pub(super) fn unresolved(&self, fetched: &BTreeMap<String, Vec<u8>>) -> bool {
        !self.pixel_data && !fetched.contains_key(&self.uri)
    }
}

/// What a BulkDataURI Attribute holds while it is read: the fetched Value,
/// or one of two stand-ins whose difference shows which checks depend on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stand {
    /// Short Values of zeros.
    Sparse,
    /// Values a check would accept where it can: an sRGB ICC Profile, Pixel
    /// Data of the Icon Image's declared size, ones elsewhere.
    Plausible,
}

/// Reads Data Sets out of DICOM JSON Model objects.
pub(super) struct Reader<'r> {
    pub(super) source: Source,
    pub(super) stand: Stand,
    /// Bulk Data Values fetched by URI.
    pub(super) fetched: &'r BTreeMap<String, Vec<u8>>,
    /// Model violations; `None` while re-reading for a second stand-in.
    pub(super) violations: Option<&'r mut Family>,
    pub(super) bulk: Vec<BulkReference>,
    /// Group 0002 Attributes the document holds, by tag.
    pub(super) file_meta: Vec<(Tag, String)>,
    /// What messages withhold of the Values of the object being read.
    pub(super) nesting: Nesting,
}

/// The value tokens of a VR the model writes as JSON Strings.
const STRING_VRS: &[Vr] = &[
    Vr::AE,
    Vr::AS,
    Vr::CS,
    Vr::DA,
    Vr::DT,
    Vr::LO,
    Vr::LT,
    Vr::SH,
    Vr::ST,
    Vr::TM,
    Vr::UC,
    Vr::UI,
    Vr::UR,
    Vr::UT,
];
const BINARY_VRS: &[Vr] = &[Vr::OB, Vr::OD, Vr::OF, Vr::OL, Vr::OV, Vr::OW, Vr::UN];
/// F.2.2 BulkDataURI, which PS3.18 10.4.3.3.2 repeats for Metadata.
const BULK_VRS: &[Vr] = &[
    Vr::DS,
    Vr::FL,
    Vr::FD,
    Vr::IS,
    Vr::LT,
    Vr::OB,
    Vr::OD,
    Vr::OF,
    Vr::OL,
    Vr::OV,
    Vr::OW,
    Vr::SL,
    Vr::SS,
    Vr::ST,
    Vr::SV,
    Vr::UC,
    Vr::UL,
    Vr::UN,
    Vr::US,
    Vr::UT,
    Vr::UV,
];

/// RFC 6901 escaping of one reference token.
pub(super) fn pointer_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

impl Reader<'_> {
    fn violation(&mut self, pointer: &str, message: impl FnOnce() -> String) {
        if let Some(family) = self.violations.as_deref_mut() {
            family.push(|| format!("{pointer}: {}", message()));
        }
    }

    /// Reads one DICOM JSON Model object (F.2.2) at `pointer` as a Data Set.
    pub(super) fn data_set(
        &mut self,
        members: &[(String, Json<'_>)],
        pointer: &str,
        depth: usize,
    ) -> Dataset {
        let mut object = Dataset::new();
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut previous: Option<&str> = None;
        for (name, value) in members {
            let here = format!("{pointer}/{}", pointer_token(name));
            if !seen.insert(name.as_str()) {
                self.violation(&here, || format!(
                    "Attribute {name} appears more than once in one object; the DICOM JSON Model allows each Tag once ({})",
                    cite("F.3.1")
                ));
                continue;
            }
            if let Some(previous) = previous.filter(|previous| name.as_str() < *previous) {
                self.violation(&here, || format!(
                    "Attribute {name} follows {previous}; Attribute objects shall be ordered by property name in ascending order ({})",
                    cite("F.2.2")
                ));
            }
            previous = Some(previous.map_or(name.as_str(), |previous| previous.max(name.as_str())));
            let Some(tag) = self.tag_name(name, &here) else {
                continue;
            };
            let Json::Object(attribute) = value else {
                self.violation(&here, || {
                    format!(
                        "the Attribute is {}, not an Attribute object ({})",
                        value.kind(),
                        cite("F.2.2")
                    )
                });
                continue;
            };
            if tag.element() == 0x0000 {
                self.violation(&here, || {
                    format!(
                        "Group Length ({:04X},0000) shall not be included ({})",
                        tag.group(),
                        cite("F.2.2")
                    )
                });
                continue;
            }
            self.check_private(tag, attribute, &object, &here);
            let Some(element) = self.attribute(tag, attribute, &object, &here, depth) else {
                continue;
            };
            if tag.group() == 0x0002 {
                self.file_meta_attribute(&element, &here);
                continue;
            }
            object.put(element);
        }
        object
    }

    /// F.2.2: "The eight character uppercase hexadecimal representation of a
    /// DICOM Tag".
    fn tag_name(&mut self, name: &str, here: &str) -> Option<Tag> {
        let Some(tag) = hex_tag(name) else {
            self.violation(here, || format!(
                "property name {name:?} is not the eight character uppercase hexadecimal representation of a Tag ({})",
                cite("F.2.2")
            ));
            return None;
        };
        if name.bytes().any(|byte| byte.is_ascii_lowercase()) {
            self.violation(here, || {
                format!(
                    "property name {name} uses lowercase hexadecimal; Tags are uppercase ({})",
                    cite("F.2.2")
                )
            });
        }
        Some(tag)
    }

    /// F.2.2 "For Private Data Elements, the group and element numbers will
    /// follow the rules specified in PS3.5 7.8.1": a Private Creator is LO,
    /// and a Private Data Element follows its Private Creator.
    fn check_private(
        &mut self,
        tag: Tag,
        attribute: &[(String, Json<'_>)],
        object: &Dataset,
        here: &str,
    ) {
        if tag.group().is_multiple_of(2) {
            return;
        }
        let element = tag.element();
        if is_private_creator(tag) {
            let vr = attribute.iter().find_map(|(name, value)| match value {
                Json::String(vr) if name == "vr" => Some(vr.as_str()),
                _ => None,
            });
            if vr.is_some_and(|vr| vr != "LO") {
                self.violation(here, || format!(
                    "Private Creator ({:04X},{element:04X}) has VR {}; a Private Creator Data Element is LO (PS3.5 {EDITION} 7.8.1, {})",
                    tag.group(),
                    vr.unwrap_or_default(),
                    cite("F.2.2")
                ));
            }
        } else if element >= 0x1000 {
            let creator = Tag(tag.group(), element >> 8);
            if object.get(creator).is_none() {
                self.violation(here, || format!(
                    "Private Data Element ({:04X},{element:04X}) has no Private Creator ({:04X},{:04X}) in its object (PS3.5 {EDITION} 7.8.1, {})",
                    tag.group(),
                    creator.group(),
                    creator.element(),
                    cite("F.2.2")
                ));
            }
        }
    }

    /// Group 0002 in Metadata violates PS3.18 10.4.1.1.2; in a saved document
    /// it is kept as the File Meta Information the document declares.
    fn file_meta_attribute(&mut self, element: &Element, here: &str) {
        let tag = element.header().tag;
        if self.source == Source::Metadata {
            self.violation(here, || {
                format!(
                "({:04X},{:04X}) is File Meta Information, which Metadata does not include ({})",
                tag.group(),
                tag.element(),
                cite("10.4.1.1.2")
            )
            });
        }
        if let Ok(value) = element.to_str() {
            self.file_meta.push((tag, unpadded(&value).to_string()));
        }
    }

    /// One Attribute object (F.2.2): its "vr" and at most one of "Value",
    /// "BulkDataURI" and "InlineBinary".
    fn attribute(
        &mut self,
        tag: Tag,
        members: &[(String, Json<'_>)],
        parent: &Dataset,
        here: &str,
        depth: usize,
    ) -> Option<Element> {
        let mut seen: Vec<&str> = Vec::new();
        let mut vr_member = None;
        let mut payload: Vec<(&str, &Json<'_>)> = Vec::new();
        for (name, value) in members {
            if seen.contains(&name.as_str()) {
                self.violation(here, || {
                    format!(
                        "member {name:?} appears more than once in the Attribute object ({})",
                        cite("F.2.2")
                    )
                });
                continue;
            }
            seen.push(name.as_str());
            match name.as_str() {
                "vr" => vr_member = Some(value),
                "Value" | "BulkDataURI" | "InlineBinary" => payload.push((name.as_str(), value)),
                _ => self.violation(here, || format!(
                    "member {name:?} is not part of an Attribute object, which holds \"vr\" and at most one of \"Value\", \"BulkDataURI\" and \"InlineBinary\" ({})",
                    cite("F.2.2")
                )),
            }
        }
        let vr = self.vr(vr_member, here)?;
        if payload.len() > 1 {
            let names: Vec<&str> = payload.iter().map(|(name, _)| *name).collect();
            self.violation(here, || {
                format!(
                    "the Attribute object holds {}; it holds at most one of them ({})",
                    names.join(" and "),
                    cite("F.2.2")
                )
            });
        }
        let value = match payload.first() {
            None => empty(vr),
            Some(("Value", value)) => self.value(tag, vr, value, here, depth)?,
            Some(("InlineBinary", value)) => self.inline_binary(vr, value, here)?,
            Some((_, value)) => self.bulk_data(tag, vr, value, parent, here, depth)?,
        };
        Some(Element::new(tag, vr, value))
    }

    fn vr(&mut self, member: Option<&Json<'_>>, here: &str) -> Option<Vr> {
        let Some(member) = member else {
            self.violation(here, || {
                format!(
                    "the Attribute object has no \"vr\"; each Attribute object includes its VR ({})",
                    cite("F.2.3")
                )
            });
            return None;
        };
        let Json::String(text) = member else {
            self.violation(here, || {
                format!(
                    "\"vr\" is {}, not a String ({})",
                    member.kind(),
                    cite("F.2.2")
                )
            });
            return None;
        };
        let vr = text.as_bytes().try_into().ok().and_then(Vr::from_bytes);
        if vr.is_none() {
            self.violation(here, || {
                format!(
                    "\"vr\" {text:?} is not a Value Representation of Table F.2.3-1 ({})",
                    cite("F.2.3")
                )
            });
        }
        vr
    }

    /// F.2.4 "Value": a non-empty Array, element types per Table F.2.3-1.
    fn value(
        &mut self,
        tag: Tag,
        vr: Vr,
        value: &Json<'_>,
        here: &str,
        depth: usize,
    ) -> Option<Value> {
        let here = format!("{here}/Value");
        let Json::Array(elements) = value else {
            self.violation(&here, || {
                format!(
                    "\"Value\" is {}, not an Array ({})",
                    value.kind(),
                    cite("F.2.4")
                )
            });
            return None;
        };
        if BINARY_VRS.contains(&vr) {
            self.violation(&here, || format!(
                "a {vr} Attribute has a \"Value\"; OB, OD, OF, OL, OV, OW and UN are encoded as InlineBinary or BulkDataURI ({})",
                cite("F.2.2")
            ));
            return None;
        }
        let empty_value = elements.is_empty()
            || (vr != Vr::SQ && elements.len() == 1 && is_empty_value(&elements[0]));
        if empty_value {
            self.violation(&here, || format!(
                "an empty Attribute (Value Length 0) shall be encoded without \"Value\", \"BulkDataURI\" or \"InlineBinary\", not as {} ({})",
                if elements.is_empty() { "an empty Array".to_string() } else { format!("[{}]", render(&elements[0])) },
                cite("F.2.5")
            ));
        }
        Some(match vr {
            Vr::SQ => Value::from(Sequence::from(self.items(tag, elements, &here, depth))),
            Vr::PN => Value::Primitive(self.person_names(tag, elements, &here)),
            _ => Value::Primitive(self.primitive(tag, vr, elements, &here)),
        })
    }

    /// The Items of Sequence `tag`, each read with its `Nesting`.
    fn items(&mut self, tag: Tag, elements: &[Json<'_>], here: &str, depth: usize) -> Vec<Dataset> {
        if depth >= MAX_NESTING {
            self.violation(here, || {
                format!("Sequence Items nest deeper than {MAX_NESTING} levels; deeper Items are not read")
            });
            return Vec::new();
        }
        let mut items = Vec::with_capacity(elements.len());
        for (index, element) in elements.iter().enumerate() {
            let item_pointer = format!("{here}/{index}");
            match element {
                Json::Object(members) => {
                    let outer = self.nesting;
                    self.nesting = outer.below(tag).with_content(content_withheld(members));
                    items.push(self.data_set(members, &item_pointer, depth + 1));
                    self.nesting = outer;
                }
                other => {
                    self.violation(&item_pointer, || format!(
                        "a Sequence Item is {}; Items are DICOM JSON Model objects, an empty Item an empty object ({})",
                        other.kind(),
                        cite("F.2.5")
                    ));
                    items.push(Dataset::new());
                }
            }
        }
        items
    }

    /// F.2.2: each PN Value is an object of the non-empty component groups
    /// "Alphabetic", "Ideographic" and "Phonetic"; an empty Value is null.
    fn person_names(&mut self, tag: Tag, elements: &[Json<'_>], here: &str) -> PrimitiveValue {
        let mut names = Vec::new();
        for (index, element) in elements.iter().enumerate() {
            let at = format!("{here}/{index}");
            match element {
                Json::Null => names.push(String::new()),
                Json::Object(members) => {
                    let name = self.person_name(members, &at);
                    if !name.is_empty() {
                        self.encoding((tag, Vr::PN), &name, &at);
                    }
                    names.push(name);
                }
                other => {
                    self.violation(&at, || format!(
                        "a PN Value is {}; Table F.2.3-1 requires an object of Person Name component groups ({})",
                        other.kind(),
                        cite("F.2.3")
                    ));
                    if let Json::String(text) = other {
                        names.push(text.clone());
                    }
                }
            }
        }
        PrimitiveValue::Strs(names)
    }

    fn person_name(&mut self, members: &[(String, Json<'_>)], at: &str) -> String {
        let mut groups: [Option<String>; 3] = [None, None, None];
        for (name, value) in members {
            let slot = match name.as_str() {
                "Alphabetic" => 0,
                "Ideographic" => 1,
                "Phonetic" => 2,
                _ => {
                    self.violation(at, || format!(
                        "PN member {name:?} is not \"Alphabetic\", \"Ideographic\" or \"Phonetic\" ({})",
                        cite("F.2.2")
                    ));
                    continue;
                }
            };
            if groups[slot].is_some() {
                self.violation(at, || {
                    format!(
                        "PN member {name:?} appears more than once ({})",
                        cite("F.2.2")
                    )
                });
                continue;
            }
            match value {
                Json::String(text) if text.is_empty() => {
                    self.violation(at, || format!(
                        "PN component group {name:?} is empty; only non-empty component groups are encoded ({})",
                        cite("F.2.2")
                    ));
                    groups[slot] = Some(String::new());
                }
                Json::String(text) => groups[slot] = Some(text.clone()),
                other => self.violation(at, || {
                    format!(
                        "PN component group {name:?} is {}, not a String ({})",
                        other.kind(),
                        cite("F.2.2")
                    )
                }),
            }
        }
        if groups.iter().all(Option::is_none) {
            self.violation(at, || {
                format!(
                    "a PN Value object has no component group; an empty Value is null ({})",
                    cite("F.2.5")
                )
            });
        }
        let mut joined = groups
            .iter()
            .map(|group| group.as_deref().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("=");
        while joined.ends_with('=') {
            joined.pop();
        }
        joined
    }

    fn primitive(&mut self, tag: Tag, vr: Vr, elements: &[Json<'_>], here: &str) -> PrimitiveValue {
        match vr {
            Vr::AT => self.tags(tag, elements, here),
            Vr::US | Vr::SS | Vr::UL | Vr::SL | Vr::SV | Vr::UV => {
                self.integers((tag, vr), elements, here)
            }
            Vr::FL | Vr::FD => self.floats((tag, vr), elements, here),
            _ => {
                debug_assert!(
                    STRING_VRS.contains(&vr) || matches!(vr, Vr::DS | Vr::IS),
                    "{tag} {vr}"
                );
                self.strings((tag, vr), elements, here)
            }
        }
    }

    /// The VRs the model writes as Strings, and DS and IS, which are a
    /// Number or a String (Table F.2.3-1). A String's format is the IOD
    /// value checks' to judge (`encoding`); an IS Number is an integer.
    fn strings(
        &mut self,
        (tag, vr): (Tag, Vr),
        elements: &[Json<'_>],
        here: &str,
    ) -> PrimitiveValue {
        let numeric = matches!(vr, Vr::DS | Vr::IS);
        let required = if numeric {
            "a Number or String"
        } else {
            "a String"
        };
        let mut values = Vec::new();
        for (index, element) in elements.iter().enumerate() {
            let at = format!("{here}/{index}");
            match element {
                Json::Null => values.push(String::new()),
                Json::String(text) => {
                    if text.is_empty() {
                        if elements.len() > 1 {
                            self.violation(&at, || {
                                format!(
                                    "an empty Value is encoded as null, not as an empty String ({})",
                                    cite("F.2.5")
                                )
                            });
                        }
                    } else {
                        self.encoding((tag, vr), text, &at);
                    }
                    values.push(text.clone());
                }
                Json::Number(text) => {
                    if !numeric {
                        self.wrong_type(&at, vr, element, required);
                    } else if vr == Vr::IS && !is_integer_literal(text) {
                        let number = self.number(tag, text);
                        self.violation(&at, || format!(
                            "IS Number {number} is not an integer; an Integer String holds an integer (PS3.5 {EDITION} 6.2, {})",
                            cite("F.2.3")
                        ));
                    }
                    values.push((*text).to_string());
                }
                other => self.wrong_type(&at, vr, other, required),
            }
        }
        PrimitiveValue::Strs(values)
    }

    /// F.1: "a data source that is creating a new instance of a DICOM JSON
    /// Model shall follow the DICOM encoding rules in creating Values", and
    /// F.2.3: the encodings "shall conform to the Definition, Character
    /// Repertoire (if applicable) and Length of Value" of the VR (PS3.5
    /// 6.2), padding to even length aside.
    fn encoding(&mut self, (tag, vr): (Tag, Vr), value: &str, at: &str) {
        let unpadded = match vr {
            Vr::UI => value.strip_suffix('\0'),
            _ => value.strip_suffix(' '),
        }
        .unwrap_or(value);
        let shown = self.nesting.shown(tag, value);
        if let Err(reason) = check_shown_value_format(vr, unpadded, shown) {
            self.violation(at, || format!(
                "{vr} Value {shown}: {reason}; a Value follows the Definition, Character Repertoire and Length of Value of its VR (PS3.5 {EDITION} 6.2, {})",
                cite("F.1 and F.2.3")
            ));
        }
    }

    /// A Value of `tag` written as a JSON Number, as a message shows it:
    /// as it is, unless `disclosure` withholds it.
    fn number<'v>(&self, tag: Tag, text: &'v str) -> Number<'v> {
        Number(
            self.nesting
                .withholds(tag)
                .then(|| self.nesting.shown(tag, text)),
            text,
        )
    }

    fn wrong_type(&mut self, at: &str, vr: Vr, found: &Json<'_>, required: &str) {
        let found = found.kind();
        self.violation(at, || {
            format!(
                "a {vr} Value is {found}; Table F.2.3-1 requires {required} ({})",
                cite("F.2.3")
            )
        });
    }

    /// F.2.3: "Attributes with a Value Representation of AT shall be
    /// restricted to eight character uppercase hexadecimal representation".
    fn tags(&mut self, tag: Tag, elements: &[Json<'_>], here: &str) -> PrimitiveValue {
        let mut values = Vec::new();
        for (index, element) in elements.iter().enumerate() {
            let at = format!("{here}/{index}");
            let Json::String(text) = element else {
                self.violation(&at, || {
                    format!(
                    "an AT Value is {}; it is a String of eight uppercase hexadecimal digits ({})",
                    element.kind(),
                    cite("F.2.3")
                )
                });
                continue;
            };
            let uppercase = !text.bytes().any(|byte| byte.is_ascii_lowercase());
            match hex_tag(text).filter(|_| uppercase) {
                Some(value) => values.push(value),
                None => {
                    let shown = self.nesting.shown(tag, text);
                    self.violation(&at, || format!(
                        "AT Value {shown} is not the eight character uppercase hexadecimal representation of a Tag ({})",
                        cite("F.2.3")
                    ))
                }
            }
        }
        PrimitiveValue::Tags(values)
    }

    /// US, SS, UL, SL: Numbers. SV, UV: Numbers or decimal Strings.
    fn integers(
        &mut self,
        (tag, vr): (Tag, Vr),
        elements: &[Json<'_>],
        here: &str,
    ) -> PrimitiveValue {
        let (min, max): (i128, i128) = match vr {
            Vr::US => (0, u16::MAX.into()),
            Vr::SS => (i16::MIN.into(), i16::MAX.into()),
            Vr::UL => (0, u32::MAX.into()),
            Vr::SL => (i32::MIN.into(), i32::MAX.into()),
            Vr::SV => (i64::MIN.into(), i64::MAX.into()),
            _ => (0, u64::MAX.into()),
        };
        let strings_allowed = matches!(vr, Vr::SV | Vr::UV);
        let mut values: Vec<i128> = Vec::with_capacity(elements.len());
        for (index, element) in elements.iter().enumerate() {
            let at = format!("{here}/{index}");
            let text = match element {
                Json::Number(text) => *text,
                Json::String(text) if strings_allowed => text.as_str(),
                Json::Null => {
                    self.binary_null(&at, vr);
                    continue;
                }
                other => {
                    let required = if strings_allowed {
                        "a Number or String"
                    } else {
                        "a Number"
                    };
                    self.wrong_type(&at, vr, other, required);
                    continue;
                }
            };
            let number = self.number(tag, text);
            match integer_value(text) {
                Some(value) if (min..=max).contains(&value) => values.push(value),
                Some(_) => self.violation(&at, || {
                    format!(
                        "{vr} Value {number} is outside {min} to {max} (PS3.5 {EDITION} 6.2, {})",
                        cite("F.2.3")
                    )
                }),
                None => self.violation(&at, || {
                    format!(
                        "{vr} Value {number} is not an integer (PS3.5 {EDITION} 6.2, {})",
                        cite("F.2.3")
                    )
                }),
            }
        }
        integer_primitive(vr, &values)
    }

    fn binary_null(&mut self, at: &str, vr: Vr) {
        self.violation(at, || format!(
            "a {vr} Value is null; a binary VR has no empty Value within a multi-valued Attribute (PS3.5 {EDITION} 6.4, {})",
            cite("F.2.5")
        ));
    }

    fn floats(
        &mut self,
        (tag, vr): (Tag, Vr),
        elements: &[Json<'_>],
        here: &str,
    ) -> PrimitiveValue {
        let mut values = Vec::with_capacity(elements.len());
        for (index, element) in elements.iter().enumerate() {
            let at = format!("{here}/{index}");
            match element {
                Json::Number(text) => {
                    let value = text.parse::<f64>().unwrap_or(f64::INFINITY);
                    let finite =
                        value.is_finite() && (vr == Vr::FD || value.abs() <= f64::from(f32::MAX));
                    if finite {
                        values.push(value);
                    } else {
                        let number = self.number(tag, text);
                        self.violation(&at, || format!(
                            "{vr} Value {number} is outside the range of an IEEE 754 {} (PS3.5 {EDITION} 6.2, {})",
                            if vr == Vr::FL { "binary32" } else { "binary64" },
                            cite("F.2.3")
                        ));
                    }
                }
                Json::Null => self.binary_null(&at, vr),
                other => self.wrong_type(&at, vr, other, "a Number"),
            }
        }
        if vr == Vr::FL {
            PrimitiveValue::F32(values.iter().map(|value| *value as f32).collect())
        } else {
            PrimitiveValue::F64(values.into_iter().collect())
        }
    }

    /// F.2.7 InlineBinary: the base64 encoding of an OB, OD, OF, OL, OV, OW
    /// or UN Value Field.
    fn inline_binary(&mut self, vr: Vr, value: &Json<'_>, here: &str) -> Option<Value> {
        let here = format!("{here}/InlineBinary");
        if !BINARY_VRS.contains(&vr) {
            self.violation(&here, || format!(
                "a {vr} Attribute has InlineBinary, which encodes only OB, OD, OF, OL, OV, OW and UN ({})",
                cite("F.2.2")
            ));
            return None;
        }
        let Json::String(text) = value else {
            self.violation(&here, || {
                format!(
                    "InlineBinary is {}, not a base64 String ({})",
                    value.kind(),
                    cite("F.2.7")
                )
            });
            return None;
        };
        let bytes = match base64::engine::general_purpose::STANDARD.decode(text) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.violation(&here, || {
                    format!(
                        "InlineBinary is not base64 (RFC 4648 4, with padding): {err} ({})",
                        cite("F.2.7")
                    )
                });
                return None;
            }
        };
        self.binary_length(vr, bytes.len(), &here);
        Some(Value::Primitive(binary_value(vr, &bytes)))
    }

    /// PS3.5 6.2: an OW, OF, OL, OD or OV Value Field is a whole number of
    /// its words.
    fn binary_length(&mut self, vr: Vr, length: usize, here: &str) {
        let word = word_size(vr);
        if !length.is_multiple_of(word) {
            self.violation(here, || format!(
                "{vr} Value Field of {length} bytes is not a multiple of {word} bytes (PS3.5 {EDITION} 6.2)"
            ));
        }
    }

    /// F.2.6 BulkDataURI, for the VRs F.2.2 lists, in a form PS3.18
    /// 10.4.1.1.5.1 defines.
    fn bulk_data(
        &mut self,
        tag: Tag,
        vr: Vr,
        value: &Json<'_>,
        parent: &Dataset,
        here: &str,
        depth: usize,
    ) -> Option<Value> {
        let at = format!("{here}/BulkDataURI");
        if !BULK_VRS.contains(&vr) {
            self.violation(&at, || format!(
                "a {vr} Attribute has a BulkDataURI, which only DS, FL, FD, IS, LT, OB, OD, OF, OL, OV, OW, SL, SS, ST, SV, UC, UL, UN, US, UT and UV Attributes may have ({}, {})",
                cite("F.2.2"),
                cite("10.4.3.3.2")
            ));
            return None;
        }
        let Json::String(uri) = value else {
            self.violation(&at, || {
                format!(
                    "BulkDataURI is {}, not a String ({})",
                    value.kind(),
                    cite("F.2.6")
                )
            });
            return None;
        };
        if let Err(reason) = bulk_uri_form(uri) {
            self.violation(&at, || {
                format!(
                    "BulkDataURI {} {reason} ({})",
                    withheld(uri),
                    cite("10.4.1.1.5.1")
                )
            });
        }
        let pixel_data = depth == 0 && PIXEL_DATA_TAGS.contains(&tag);
        // Group 0002 is kept out of the Data Set, so its Values are not read.
        if tag.group() != 0x0002 {
            self.bulk.push(BulkReference {
                pointer: here.to_string(),
                tag,
                vr,
                uri: uri.clone(),
                pixel_data,
            });
        }
        if let Some(bytes) = self.fetched.get(uri).filter(|_| !pixel_data) {
            return Some(Value::Primitive(fetched_value(vr, bytes)));
        }
        Some(Value::Primitive(stand_in(
            tag, vr, parent, pixel_data, self.stand,
        )))
    }
}

fn empty(vr: Vr) -> Value {
    if vr == Vr::SQ {
        Value::from(Sequence::from(Vec::<Dataset>::new()))
    } else {
        Value::Primitive(PrimitiveValue::Empty)
    }
}

fn is_empty_value(element: &Json<'_>) -> bool {
    matches!(element, Json::Null) || matches!(element, Json::String(text) if text.is_empty())
}

/// A JSON Number as a message shows it (`Reader::number`): the withheld
/// form, or the number's text.
struct Number<'v>(Option<Shown<'v>>, &'v str);

impl std::fmt::Display for Number<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(withheld) => withheld.fmt(f),
            None => f.write_str(self.1),
        }
    }
}

/// Whether the Content Item a DICOM JSON Model object encodes has a Value
/// messages withhold, from its Value Type (0040A040) and the first Item of
/// its Concept Name Code Sequence (0040A043); `false` for another object.
fn content_withheld(members: &[(String, Json<'_>)]) -> bool {
    let Some(value_type) = first_text(members, "0040A040") else {
        return false;
    };
    let concept = match first_value(members, "0040A043") {
        Some(Json::Object(code)) => Some(code),
        _ => None,
    };
    let scheme = concept.and_then(|code| first_text(code, "00080102"));
    // Code Value, Long Code Value or URN Code Value, whichever holds the
    // identifier, as `code_identifier` reads a parsed Item.
    let value = concept.and_then(|code| {
        ["00080100", "00080119", "00080120"]
            .into_iter()
            .find_map(|name| first_text(code, name).filter(|value| !value.is_empty()))
    });
    withholds_content(&value_type, scheme.as_deref().zip(value.as_deref()))
}

/// The first Value of Attribute `name` of a DICOM JSON Model object.
fn first_value<'j, 'a>(members: &'j [(String, Json<'a>)], name: &str) -> Option<&'j Json<'a>> {
    let (_, Json::Object(attribute)) = members.iter().find(|(own, _)| own == name)? else {
        return None;
    };
    let (_, Json::Array(values)) = attribute.iter().find(|(own, _)| own == "Value")? else {
        return None;
    };
    values.first()
}

/// `first_value` when it is a String, without trailing padding.
fn first_text(members: &[(String, Json<'_>)], name: &str) -> Option<String> {
    match first_value(members, name)? {
        Json::String(text) => Some(text.trim_end().to_string()),
        _ => None,
    }
}

fn render(element: &Json<'_>) -> String {
    match element {
        Json::Null => "null".into(),
        Json::Bool(value) => value.to_string(),
        Json::String(text) => format!("{text:?}"),
        other => other.kind().into(),
    }
}

/// An RFC 8259 number without fraction or exponent.
fn is_integer_literal(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// The exact integer `text` writes: an integer literal, or a Number whose
/// fraction and exponent leave an integer within 2^53.
fn integer_value(text: &str) -> Option<i128> {
    if is_integer_literal(text) {
        return text.parse::<i128>().ok();
    }
    let value = text.parse::<f64>().ok()?;
    (value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0)
        .then_some(value as i128)
}

fn integer_primitive(vr: Vr, values: &[i128]) -> PrimitiveValue {
    // Values were range-checked against `vr`, so these conversions are exact.
    match vr {
        Vr::US => PrimitiveValue::U16(values.iter().map(|value| *value as u16).collect()),
        Vr::SS => PrimitiveValue::I16(values.iter().map(|value| *value as i16).collect()),
        Vr::UL => PrimitiveValue::U32(values.iter().map(|value| *value as u32).collect()),
        Vr::SL => PrimitiveValue::I32(values.iter().map(|value| *value as i32).collect()),
        Vr::SV => PrimitiveValue::I64(values.iter().map(|value| *value as i64).collect()),
        _ => PrimitiveValue::U64(values.iter().map(|value| *value as u64).collect()),
    }
}

fn word_size(vr: Vr) -> usize {
    match vr {
        Vr::OW => 2,
        Vr::OF | Vr::OL => 4,
        Vr::OD | Vr::OV => 8,
        _ => 1,
    }
}

/// The whole `N`-byte words of a Value Field.
fn words<const N: usize>(bytes: &[u8]) -> impl Iterator<Item = [u8; N]> + '_ {
    bytes.as_chunks::<N>().0.iter().copied()
}

/// A binary Value Field in Little Endian words.
pub(super) fn binary_value(vr: Vr, bytes: &[u8]) -> PrimitiveValue {
    if !bytes.len().is_multiple_of(word_size(vr)) {
        return PrimitiveValue::U8(bytes.to_vec());
    }
    match vr {
        Vr::OW => PrimitiveValue::U16(words(bytes).map(u16::from_le_bytes).collect()),
        Vr::OF => PrimitiveValue::F32(words(bytes).map(f32::from_le_bytes).collect()),
        Vr::OL => PrimitiveValue::U32(words(bytes).map(u32::from_le_bytes).collect()),
        Vr::OD => PrimitiveValue::F64(words(bytes).map(f64::from_le_bytes).collect()),
        Vr::OV => PrimitiveValue::U64(words(bytes).map(u64::from_le_bytes).collect()),
        _ => PrimitiveValue::U8(bytes.to_vec()),
    }
}

/// A fetched Bulk Data Value: "a stream of uncompressed bytes (octets) in
/// Little Endian byte order" (PS3.18 8.7.3.3.1), text as UTF-8.
fn fetched_value(vr: Vr, bytes: &[u8]) -> PrimitiveValue {
    match vr {
        Vr::US => PrimitiveValue::U16(words(bytes).map(u16::from_le_bytes).collect()),
        Vr::SS => PrimitiveValue::I16(words(bytes).map(i16::from_le_bytes).collect()),
        Vr::UL => PrimitiveValue::U32(words(bytes).map(u32::from_le_bytes).collect()),
        Vr::SL => PrimitiveValue::I32(words(bytes).map(i32::from_le_bytes).collect()),
        Vr::FL => PrimitiveValue::F32(words(bytes).map(f32::from_le_bytes).collect()),
        Vr::FD => PrimitiveValue::F64(words(bytes).map(f64::from_le_bytes).collect()),
        Vr::SV => PrimitiveValue::I64(words(bytes).map(i64::from_le_bytes).collect()),
        Vr::UV => PrimitiveValue::U64(words(bytes).map(u64::from_le_bytes).collect()),
        Vr::DS | Vr::IS | Vr::UC => {
            let text = String::from_utf8_lossy(bytes);
            PrimitiveValue::Strs(
                unpadded(&text)
                    .split('\\')
                    .map(|value| value.trim().to_string())
                    .collect(),
            )
        }
        Vr::LT | Vr::ST | Vr::UT => PrimitiveValue::Strs(
            [unpadded(&String::from_utf8_lossy(bytes)).to_string()]
                .into_iter()
                .collect(),
        ),
        _ => binary_value(vr, bytes),
    }
}

/// The stand-in for a Value the document gives only as a BulkDataURI.
fn stand_in(tag: Tag, vr: Vr, parent: &Dataset, pixel_data: bool, stand: Stand) -> PrimitiveValue {
    if pixel_data {
        // Present and not empty, as a BulkDataURI implies; never decoded.
        return binary_value(vr, &[0; 8]);
    }
    let plausible = stand == Stand::Plausible;
    if BINARY_VRS.contains(&vr) {
        let bytes = match (plausible, tag) {
            (false, _) => vec![0; 8],
            (true, tags::ICC_PROFILE) => {
                crate::icc::synthetic_srgb_icc_profile().unwrap_or_default()
            }
            (true, tags::PIXEL_DATA) => vec![0; icon_bytes(parent)],
            (true, _) => vec![1; 16],
        };
        return binary_value(vr, &bytes);
    }
    let one = i32::from(plausible);
    match vr {
        Vr::DS | Vr::IS => PrimitiveValue::from(one.to_string()),
        Vr::LT | Vr::ST | Vr::UC | Vr::UT => {
            PrimitiveValue::from(if plausible { "-" } else { "0" })
        }
        Vr::FL => PrimitiveValue::from(one as f32),
        Vr::FD => PrimitiveValue::from(f64::from(one)),
        Vr::US => PrimitiveValue::from(one as u16),
        Vr::SS => PrimitiveValue::from(one as i16),
        Vr::UL => PrimitiveValue::from(one as u32),
        Vr::SL => PrimitiveValue::from(one),
        Vr::SV => PrimitiveValue::from(i64::from(one)),
        _ => PrimitiveValue::from(one as u64),
    }
}

/// Native Pixel Data bytes of the image `item` declares, capped at 16 MiB.
fn icon_bytes(item: &Dataset) -> usize {
    let value = |tag| {
        item.get(tag)
            .and_then(|element| element.to_int::<u64>().ok())
            .unwrap_or(1)
    };
    let bits = value(tags::BITS_ALLOCATED).max(8);
    let bytes = value(tags::ROWS)
        .saturating_mul(value(tags::COLUMNS))
        .saturating_mul(value(tags::SAMPLES_PER_PIXEL))
        .saturating_mul(bits / 8);
    let capped = bytes.min(16 * 1024 * 1024);
    usize::try_from(capped + capped % 2).unwrap_or(2)
}

/// PS3.18 10.4.1.1.5.1: an absolute http(s) URI, or a relative reference with
/// an absolute or relative path, of RFC 3986 characters.
fn bulk_uri_form(uri: &str) -> Result<(), &'static str> {
    if uri.is_empty() {
        return Err("is empty");
    }
    if uri
        .bytes()
        .any(|byte| !(byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&byte)))
    {
        return Err("has a character RFC 3986 does not allow in a URI");
    }
    if uri.starts_with("//") {
        return Err("is a network-path reference, which is not one of the absolute URI, absolute-path and relative-path forms");
    }
    if let Some((scheme, rest)) = crate::dicomweb::split_scheme(uri) {
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            || !rest.starts_with("//")
        {
            return Err("names a scheme other than an http or https absolute URI");
        }
    }
    Ok(())
}
