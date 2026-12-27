//! PS3.16 Context Group membership of coded entries (PS3.3 8.8, PS3.16 7.2).

use dicom_core::Tag;
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;

use super::model::{Code, ContextGroup, Strength};
use super::report::{tag_text, Findings};
use super::scope::string_value;
use super::value_sets::CONTEXT_GROUPS;
use crate::validation::disclosure::{Nesting, WITHHELD};

/// Checks every coded entry in `root`, including optional Code Sequences
/// outside the selected IOD's module tables.
pub(super) fn check_representations(findings: &mut Findings, root: &InMemDicomObject) {
    check_representations_at(findings, root, "", Nesting::default(), 0);
}

fn check_representations_at(
    findings: &mut Findings,
    object: &InMemDicomObject,
    path: &str,
    nesting: Nesting,
    depth: usize,
) {
    for element in object.iter() {
        let Some(items) = element.items() else {
            continue;
        };
        let tag = element.header().tag;
        let label = super::values::element_label(path, tag);
        check_representation(findings, &label, items, nesting.below(tag));
        if depth >= super::MAX_NESTING {
            continue;
        }
        for (index, item) in items.iter().enumerate() {
            let item_path = format!("{label}[{}] > ", index + 1);
            check_representations_at(
                findings,
                item,
                &item_path,
                nesting.item(tag, item),
                depth + 1,
            );
        }
    }
}

/// Checks which of Code Value, Long Code Value and URN Code Value carries
/// the coded entry's identifier (PS3.3 8.1 and Table 8.8-1a).
fn check_representation(
    findings: &mut Findings,
    label: &str,
    items: &[InMemDicomObject],
    nesting: Nesting,
) {
    const CODE_VALUE: (Tag, &str) = (tags::CODE_VALUE, "Code Value (0008,0100)");
    const LONG_CODE_VALUE: (Tag, &str) = (tags::LONG_CODE_VALUE, "Long Code Value (0008,0119)");
    const URN_CODE_VALUE: (Tag, &str) = (tags::URN_CODE_VALUE, "URN Code Value (0008,0120)");
    for (index, item) in items.iter().enumerate() {
        for (tag, name) in [CODE_VALUE, LONG_CODE_VALUE, URN_CODE_VALUE] {
            let Some(value) = string_value(item, tag, 1) else {
                continue;
            };
            let (expected_tag, expected) = if super::conditions::is_urn_or_url(&value) {
                URN_CODE_VALUE
            } else if value.chars().count() <= 16 {
                CODE_VALUE
            } else {
                LONG_CODE_VALUE
            };
            if tag == expected_tag {
                continue;
            }
            let shown = nesting.shown(tag, &value);
            findings.presence.push(|| {
                format!(
                    "{label}[{}] > {name} {shown} is present, but this identifier is encoded in {expected} (PS3.3 {} 8.1 and Table 8.8-1a)",
                    index + 1,
                    super::tables::EDITION
                )
            });
        }
    }
}

/// A coded entry as encoded: the one Code Value Attribute present (Code, Long
/// Code or URN Code Value) and its Coding Scheme Designator when present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::validation) struct Coded {
    pub(super) scheme: Option<String>,
    pub(super) value: String,
    pub(super) meaning: String,
}

impl Coded {
    pub(in crate::validation) fn of(item: &InMemDicomObject) -> Option<Self> {
        let conventional = [tags::CODE_VALUE, tags::LONG_CODE_VALUE]
            .into_iter()
            .find_map(|tag| string_value(item, tag, 1));
        let (scheme, value) = match conventional {
            Some(value) => (
                Some(string_value(item, tags::CODING_SCHEME_DESIGNATOR, 1)?),
                value,
            ),
            None => (
                string_value(item, tags::CODING_SCHEME_DESIGNATOR, 1),
                string_value(item, tags::URN_CODE_VALUE, 1)?,
            ),
        };
        let meaning = string_value(item, tags::CODE_MEANING, 1).unwrap_or_default();
        Some(Self {
            scheme,
            value,
            meaning,
        })
    }

    pub(in crate::validation) fn is(&self, scheme: &str, value: &str) -> bool {
        self.scheme.as_deref() == Some(scheme) && self.value == value
    }

    /// The entry as a message names it; `withheld` when it sits below a
    /// Sequence whose Values messages withhold (`disclosure::Nesting`).
    fn describe(&self, withheld: bool) -> String {
        if withheld {
            return format!("a coded entry {WITHHELD}");
        }
        match &self.scheme {
            Some(scheme) => format!("({}, {}, \"{}\")", self.value, scheme, self.meaning),
            None => format!(
                "({}, no Coding Scheme Designator, \"{}\")",
                self.value, self.meaning
            ),
        }
    }
}

/// Whether the Code Sequence Item `item` is the coded entry (`scheme`,
/// `value`): its Coding Scheme Designator is `scheme` and its identifier is
/// `value`, in whichever of Code Value, Long Code Value and URN Code Value
/// carries it (`code_identifier`), as for `Coded::is`. Which of the three
/// should carry an identifier is `check_representation`'s finding (PS3.3
/// 8.1), so an entry in the wrong one is still that entry.
pub(in crate::validation) fn is_code(item: &InMemDicomObject, scheme: &str, value: &str) -> bool {
    string_value(item, tags::CODING_SCHEME_DESIGNATOR, 1).as_deref() == Some(scheme)
        && code_identifier(item).as_deref() == Some(value)
}

/// The coded entry's identifier, from whichever of Code Value, Long Code
/// Value and URN Code Value holds it.
pub(in crate::validation) fn code_identifier(item: &InMemDicomObject) -> Option<String> {
    [
        tags::CODE_VALUE,
        tags::LONG_CODE_VALUE,
        tags::URN_CODE_VALUE,
    ]
    .into_iter()
    .find_map(|tag| string_value(item, tag, 1))
}

/// Homo sapiens in Patient Species Code Sequence (PS3.16 CID 7454), with its
/// legacy SNOMED-RT and NCBI Taxonomy identifiers. L-85003 is the SNOMED-RT
/// identifier CID 7454 lists for 337915000; L-85B00 is the one earlier
/// editions and existing objects use.
const HOMO_SAPIENS: [(&str, &str); 4] = [
    ("SCT", "337915000"),
    ("SRT", "L-85003"),
    ("SRT", "L-85B00"),
    ("NCBITaxon", "9606"),
];

/// Whether the Patient is a non-human organism, as the first Item of Patient
/// Species Code Sequence (0010,2202) states: Homo sapiens is human, and any
/// other species is not, whatever its coding scheme. `None` without a coded
/// species (no Item, or one lacking its Coding Scheme Designator or its
/// identifier): nothing encoded then states it, since a Patient Species
/// Description is free text.
pub(in crate::validation) fn non_human_species(root: &InMemDicomObject) -> Option<bool> {
    let species = super::scope::items(root, tags::PATIENT_SPECIES_CODE_SEQUENCE).first()?;
    let scheme = string_value(species, tags::CODING_SCHEME_DESIGNATOR, 1)?;
    let value = code_identifier(species)?;
    Some(!HOMO_SAPIENS.contains(&(scheme.as_str(), value.as_str())))
}

pub(super) fn group(id: u32) -> Option<&'static ContextGroup> {
    CONTEXT_GROUPS
        .binary_search_by_key(&id, |group| group.id)
        .ok()
        .map(|index| &CONTEXT_GROUPS[index])
}

/// Whether the group holds the code, by its SNOMED CT identifier or by the
/// SNOMED-RT identifier that the retired "SRT" designator used.
pub(super) fn contains(group: &ContextGroup, coded: &Coded) -> bool {
    let Some(scheme) = coded.scheme.as_deref() else {
        return false;
    };
    if group.schemes.contains(&scheme) {
        return true;
    }
    let found = group
        .codes
        .binary_search_by(|code: &Code| {
            (code.scheme, code.value).cmp(&(scheme, coded.value.as_str()))
        })
        .is_ok();
    found
        || (scheme == "SRT"
            && group
                .codes
                .iter()
                .any(|code| code.scheme == "SCT" && code.legacy == coded.value))
}

/// Checks that each Code Sequence Item holds `code`, which the IOD Content
/// Constraint of PS3.3 `section` requires; `nesting` is the Items'.
pub(super) fn check_code(
    findings: &mut Findings,
    (label, tag): (&str, u32),
    code: Code,
    section: &str,
    items: &[InMemDicomObject],
    nesting: Nesting,
) {
    for (index, item) in items.iter().enumerate() {
        let Some(coded) = Coded::of(item) else {
            continue; // the Code Sequence Macro presence checks report it
        };
        if !coded.is(code.scheme, code.value) {
            findings.value_sets.push(|| {
                format!(
                    "{label} {}[{}]: {} is not {code}, which PS3.3 {section} requires",
                    tag_text(tag),
                    index + 1,
                    coded.describe(nesting.withholds_every_value())
                )
            });
        }
    }
}

/// How a coded entry departs from the Context Groups it is held to.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::validation) enum CodeFinding {
    /// Outside a Defined non-extensible group.
    Violation(String),
    /// Outside a Defined extensible group without a declared extension, or
    /// outside a Baseline group.
    Advisory(String),
}

/// The departure of the coded entry of the Code Sequence Item `item` from
/// `groups`, described as "<code> is not in Defined CID n \"name\" (PS3.16
/// <edition>)"; `None` for a member, an Item without a coded entry (the Code
/// Sequence Macro presence checks report it), or a declared extension of an
/// extensible group (Context Group Extension Flag "Y", PS3.3 8.7).
pub(in crate::validation) fn code_finding(
    strength: Strength,
    groups: &[u32],
    item: &InMemDicomObject,
) -> Option<CodeFinding> {
    code_finding_in(strength, groups, item, false)
}

/// `code_finding`, the code withheld (`disclosure`) when `withheld`.
pub(in crate::validation) fn code_finding_in(
    strength: Strength,
    groups: &[u32],
    item: &InMemDicomObject,
    withheld: bool,
) -> Option<CodeFinding> {
    let groups: Vec<&ContextGroup> = groups.iter().filter_map(|id| group(*id)).collect();
    let coded = Coded::of(item)?;
    if groups.iter().any(|group| contains(group, &coded)) {
        return None;
    }
    let names = groups
        .iter()
        .map(|group| format!("CID {} \"{}\"", group.id, group.name))
        .collect::<Vec<_>>()
        .join(" or ");
    let message = format!(
        "{} is not in {} {names} (PS3.16 {})",
        coded.describe(withheld),
        match strength {
            Strength::Baseline => "Baseline",
            Strength::Defined => "Defined",
        },
        super::tables::EDITION
    );
    let extensible = groups.iter().any(|group| group.extensible);
    let declared =
        string_value(item, tags::CONTEXT_GROUP_EXTENSION_FLAG, 1).as_deref() == Some("Y");
    match strength {
        Strength::Defined if !extensible => Some(CodeFinding::Violation(message)),
        Strength::Defined if declared => None,
        Strength::Defined => Some(CodeFinding::Advisory(format!(
            "{message}; an extension of an extensible group is declared with Context Group Extension Flag (0008,010B) \"Y\""
        ))),
        Strength::Baseline => Some(CodeFinding::Advisory(message)),
    }
}

/// Checks the coded entry of each Code Sequence Item against `groups`
/// (`code_finding`); `nesting` is the Items'.
pub(super) fn check_items(
    findings: &mut Findings,
    (label, tag): (&str, u32),
    (strength, groups): (Strength, &[u32]),
    items: &[InMemDicomObject],
    nesting: Nesting,
) {
    for (index, item) in items.iter().enumerate() {
        let at = || format!("{label} {}[{}]", tag_text(tag), index + 1);
        match code_finding_in(strength, groups, item, nesting.withholds_every_value()) {
            Some(CodeFinding::Violation(message)) => {
                findings.value_sets.push(|| format!("{}: {message}", at()));
            }
            Some(CodeFinding::Advisory(message)) => {
                findings.advisories.add(format!("{}: {message}", at()));
            }
            None => {}
        }
    }
}

/// The name of Context Group `id` among those the IODs reach.
pub(in crate::validation) fn context_group_name(id: u32) -> Option<&'static str> {
    group(id).map(|group| group.name)
}
