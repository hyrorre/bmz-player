//! What the helper tells the player's progress window while it applies an update, one line
//! each on its standard output after `APPLY`.
//!
//! The helper cannot show a window itself: it may load only glibc and `libgcc_s.so.1`. The
//! player starts a progress window from its own binary before it closes and hands it the
//! read end of the helper's output. When the helper starts BMZ Player again, it passes the
//! same pipe to the restarted player as [`READY_FD_ENV`], which writes [`READY`] once its
//! window is up; the progress window closes then.
use crate::progress::{ApplyProgress, ApplyStage};

/// The descriptor of the pipe to the progress window, for the restarted player.
pub const READY_FD_ENV: &str = "BMZ_UPDATE_READY_FD";
/// Written by the restarted player when its window is up.
pub const READY: &str = "READY";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The new version is in place.
    Updated,
    /// The update failed and the previous version is in place.
    Failed,
    /// The update stopped half way; the next start finishes or undoes it.
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    Progress(ApplyProgress),
    /// How the update ended, before the helper starts BMZ Player (unless interrupted).
    Outcome(Outcome),
    /// The restarted player's window is up.
    Ready,
}

const STAGES: [(ApplyStage, &str); 6] = [
    (ApplyStage::Waiting, "waiting"),
    (ApplyStage::Verifying, "verifying"),
    (ApplyStage::Replacing, "replacing"),
    (ApplyStage::Checking, "checking"),
    (ApplyStage::Cleaning, "cleaning"),
    (ApplyStage::Starting, "starting"),
];

const OUTCOMES: [(Outcome, &str); 3] = [
    (Outcome::Updated, "updated"),
    (Outcome::Failed, "failed"),
    (Outcome::Interrupted, "interrupted"),
];

impl Report {
    /// The line for the pipe, without its newline.
    pub fn line(&self) -> String {
        match self {
            Self::Progress(progress) => {
                let stage = STAGES.iter().find(|(stage, _)| *stage == progress.stage).unwrap().1;
                format!("PROGRESS {stage} {} {}", progress.done, progress.total)
            }
            Self::Outcome(outcome) => {
                let name = OUTCOMES.iter().find(|(known, _)| known == outcome).unwrap().1;
                format!("OUTCOME {name}")
            }
            Self::Ready => READY.to_owned(),
        }
    }

    /// Reads one line; anything else is ignored by the progress window.
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_ascii_whitespace();
        let report = match words.next()? {
            "PROGRESS" => {
                let name = words.next()?;
                let stage = STAGES.iter().find(|(_, known)| *known == name)?.0;
                let done = words.next()?.parse().ok()?;
                let total = words.next()?.parse().ok()?;
                Self::Progress(ApplyProgress { stage, done, total })
            }
            "OUTCOME" => {
                let name = words.next()?;
                Self::Outcome(OUTCOMES.iter().find(|(_, known)| *known == name)?.0)
            }
            READY => Self::Ready,
            _ => return None,
        };
        words.next().is_none().then_some(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_report_reads_back_and_other_lines_are_ignored() {
        let mut reports = vec![Report::Ready];
        for (stage, _) in STAGES {
            reports.push(Report::Progress(ApplyProgress { stage, done: 3, total: 1 << 40 }));
        }
        for (outcome, _) in OUTCOMES {
            reports.push(Report::Outcome(outcome));
        }
        for report in reports {
            assert_eq!(Report::parse(&report.line()), Some(report), "{}", report.line());
        }
        assert_eq!(
            Report::parse("PROGRESS verifying 1 2\n"),
            Report::parse("PROGRESS verifying 1 2")
        );
        for line in
            ["", "READY now", "PROGRESS moving 1 2", "PROGRESS verifying 1", "OUTCOME ok", "APPLY"]
        {
            assert_eq!(Report::parse(line), None, "{line}");
        }
    }
}
