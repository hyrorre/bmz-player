use serde::Serialize;
use std::collections::BTreeSet;

/// Why the planner routed a chart. The values are the English text kept in logs and JSON.
pub(crate) const ROUTE_SAME_CHART: &str = "chart SHA-256";
pub(crate) const ROUTE_EXISTING_COPY: &str = "existing chart and equivalent resources";
pub(crate) const ROUTE_SAME_SONG: &str = "title and matching used sound";

/// Translation key for a routed chart's reason, or `None` to show the planner's text.
pub(crate) fn route_key(reason: &str) -> Option<&'static str> {
    match reason {
        ROUTE_SAME_CHART | ROUTE_EXISTING_COPY => Some("merge-route-same-chart"),
        ROUTE_SAME_SONG => Some("merge-route-same-song"),
        _ => None,
    }
}

/// Display group for a planner hold or stop reason. The planner keeps its detailed English
/// text for logs and JSON; the UI shows the localized group and the detail beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HoldKind {
    Preview,
    Ambiguous,
    Unmatched,
    Missing,
    Different,
    Competing,
    Collision,
    Unplayable,
    NoShared,
    Structure,
    Changed,
    Dependent,
    Unattributed,
    Other,
}

impl HoldKind {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Preview => "merge-hold-preview",
            Self::Ambiguous => "merge-hold-ambiguous",
            Self::Unmatched => "merge-hold-unmatched",
            Self::Missing => "merge-hold-missing",
            Self::Different => "merge-hold-different",
            Self::Competing => "merge-hold-competing",
            Self::Collision => "merge-hold-collision",
            Self::Unplayable => "merge-hold-unplayable",
            Self::NoShared => "merge-hold-no-shared",
            Self::Structure => "merge-hold-structure",
            Self::Changed => "merge-hold-changed",
            Self::Dependent => "merge-hold-dependent",
            Self::Unattributed => "merge-hold-unattributed",
            Self::Other => "merge-hold-other",
        }
    }
}

// Message heads written by routing, inventory and candidate checks. A head is matched at the
// start of a message part, so a path such as `preview.wav` after a colon does not pick a group.
const HEADS: &[(&str, HoldKind)] = &[
    ("source or routing changed since preview", HoldKind::Changed),
    ("destination changed since preview", HoldKind::Changed),
    ("preview is stale", HoldKind::Changed),
    ("source changed during merge", HoldKind::Changed),
    ("chart changed while reading", HoldKind::Changed),
    ("matching base folders", HoldKind::Ambiguous),
    ("different effective preview", HoldKind::Preview),
    ("different resolved preview", HoldKind::Preview),
    ("unattributed destination preview", HoldKind::Preview),
    ("addition would change destination preview", HoldKind::Preview),
    ("original preview encoding", HoldKind::Preview),
    ("missing resource", HoldKind::Missing),
    ("resource available on one side only", HoldKind::Missing),
    ("incomplete standalone append", HoldKind::Missing),
    ("different resolved resource", HoldKind::Different),
    ("different contents", HoldKind::Different),
    ("alternate resource would compete", HoldKind::Competing),
    ("addition would change destination resource", HoldKind::Competing),
    ("case collision", HoldKind::Collision),
    ("case or directory collision", HoldKind::Collision),
    ("directory collision", HoldKind::Collision),
    ("rename collision", HoldKind::Collision),
    ("conditional chart", HoldKind::Unplayable),
    ("no playable notes", HoldKind::Unplayable),
    ("chart used as a resource", HoldKind::Unplayable),
    ("no verified shared chart", HoldKind::NoShared),
    ("no routable charts", HoldKind::NoShared),
    ("no matching base folder", HoldKind::Unmatched),
    ("no matching chart", HoldKind::Unmatched),
    ("destination contains unverified song families", HoldKind::Unmatched),
    ("unverified recording or remix", HoldKind::Unmatched),
    ("needed by a held chart", HoldKind::Dependent),
    ("unattributed file", HoldKind::Unattributed),
    ("nested song", HoldKind::Structure),
    ("no loose charts", HoldKind::Structure),
    ("link or special file", HoldKind::Structure),
    ("reparse point", HoldKind::Structure),
    ("parent traversal", HoldKind::Structure),
    ("nested backup", HoldKind::Structure),
    ("expected directory", HoldKind::Structure),
    ("folder is or contains a configured song root", HoldKind::Structure),
    ("outside enabled song roots", HoldKind::Structure),
    ("backup directory", HoldKind::Structure),
    ("source outside selected folder", HoldKind::Structure),
];

fn head(part: &str) -> Option<HoldKind> {
    // "2 matching base folders" carries a count before its head.
    let part = part.trim_start().trim_start_matches(|c: char| c.is_ascii_digit()).trim_start();
    HEADS.iter().find(|(head, _)| part.starts_with(head)).map(|(_, kind)| *kind)
}

fn reason(message: &str) -> Option<HoldKind> {
    message.split(": ").flat_map(|part| part.split(" (")).find_map(head)
}

/// The group of one reason. Alternatives joined by " / " take the first recognized one.
pub(crate) fn classify(message: &str) -> HoldKind {
    message.lines().flat_map(|line| line.split(" / ")).find_map(reason).unwrap_or(HoldKind::Other)
}

/// Every group in a multi-line folder error, one line per planner conflict.
pub(crate) fn kinds(message: &str) -> BTreeSet<HoldKind> {
    message.lines().filter(|line| !line.trim().is_empty()).map(classify).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planner_messages_group_by_their_head_and_ignore_file_names() {
        for (message, kind) in [
            ("different effective preview", HoldKind::Preview),
            ("missing resource: preview.wav", HoldKind::Missing),
            ("2 matching base folders", HoldKind::Ambiguous),
            ("no matching base folder", HoldKind::Unmatched),
            ("G:\\BMS\\preview pack: nested song: a/b.bms", HoldKind::Structure),
            (
                "different effective preview (existing copy in G:\\x: different contents: a.wav)",
                HoldKind::Preview,
            ),
            ("unverified recording or remix / different contents: kit.wav", HoldKind::Unmatched),
            ("source or routing changed since preview", HoldKind::Changed),
            ("partial backup at G:\\x: access denied", HoldKind::Other),
            ("unattributed file", HoldKind::Unattributed),
        ] {
            assert_eq!(classify(message), kind, "{message}");
        }
        assert_eq!(
            kinds("different effective preview\nmissing resource: kit.wav\n"),
            BTreeSet::from([HoldKind::Preview, HoldKind::Missing])
        );
    }

    #[test]
    fn routed_chart_reasons_have_labels() {
        assert_eq!(route_key(ROUTE_SAME_CHART), Some("merge-route-same-chart"));
        assert_eq!(route_key(ROUTE_EXISTING_COPY), Some("merge-route-same-chart"));
        assert_eq!(route_key(ROUTE_SAME_SONG), Some("merge-route-same-song"));
        assert_eq!(route_key("org_md5"), None);
    }
}
