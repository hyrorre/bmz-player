use anyhow::{Result, bail};
use bmz_core::{clear::ClearType, freq::freq_title, score::score_rank_index};

use crate::config::app_config::ScreenshotScene;
use crate::filename_template::{self, Part};
use crate::paths::{is_reserved_windows_filename, sanitize_filename_component};

// Leave room below common 255-byte filename limits, including the suffix and extension.
const MAX_FILENAME_BYTES: usize = 240;

impl ScreenshotScene {
    pub(crate) const ALL: [Self; 5] =
        [Self::Select, Self::Decide, Self::Play, Self::Result, Self::CourseResult];

    pub(crate) const fn default_template(self) -> &'static str {
        match self {
            Self::Select => "{date}_{time}_Music_Select",
            Self::Decide => "{date}_{time}_Decide",
            Self::Play => "{date}_{time}_Play_{level} {full_title}",
            Self::Result => "{date}_{time}_{level} {full_title} {clear} {rank}",
            Self::CourseResult => "{date}_{time}_{full_title} {clear} {rank}",
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Select => "SELECT",
            Self::Decide => "DECIDE",
            Self::Play => "PLAY",
            Self::Result => "RESULT",
            Self::CourseResult => "COURSE RESULT",
        }
    }
}

pub(crate) struct CaptureTime {
    date: String,
    time: String,
    millis: u128,
}

impl CaptureTime {
    pub(crate) fn from_millis(millis: u128) -> Self {
        let dt = crate::datetime::local_datetime(i64::try_from(millis / 1000).unwrap_or(0));
        Self {
            date: format!("{:04}{:02}{:02}", dt.year, dt.month, dt.day),
            time: format!("{:02}{:02}{:02}", dt.hour, dt.minute, dt.second),
            millis: millis % 1000,
        }
    }

    fn timestamp(&self) -> String {
        format!("{}_{}_{:03}", self.date, self.time, self.millis)
    }

    pub(crate) fn example() -> Self {
        Self { date: "20261207".into(), time: "234255".into(), millis: 123 }
    }
}

#[derive(Default)]
pub(crate) struct ScreenshotFields<'a> {
    pub(crate) title: &'a str,
    pub(crate) subtitle: &'a str,
    pub(crate) artist: &'a str,
    pub(crate) subartist: &'a str,
    pub(crate) genre: &'a str,
    pub(crate) table: &'a str,
    pub(crate) play_level: &'a str,
    pub(crate) folder: &'a str,
    pub(crate) freq_semitones: i8,
    pub(crate) result: Option<ScreenshotResult>,
}

pub(crate) struct ScreenshotResult {
    pub(crate) clear: ClearType,
    pub(crate) ex_score: u32,
    pub(crate) notes: u32,
    pub(crate) rate: f32,
}

pub(crate) struct ScreenshotStem {
    text: String,
    result_suffix_len: usize,
}

impl ScreenshotStem {
    pub(crate) fn with_png_suffix(&self, index: u64) -> String {
        let suffix = if index == 0 { ".png".to_string() } else { format!("_{index}.png") };
        let (body, result_suffix) = self.text.split_at(self.text.len() - self.result_suffix_len);
        let limit = MAX_FILENAME_BYTES - result_suffix.len() - suffix.len();
        let clipped = if body.len() > limit {
            body[..body.floor_char_boundary(limit)].trim_end_matches([' ', '.'])
        } else {
            body
        };
        let name = format!("{clipped}{result_suffix}");
        if is_reserved_windows_filename(&name) {
            let end = clipped.floor_char_boundary(limit - 1);
            format!("_{}{result_suffix}{suffix}", clipped[..end].trim_end_matches([' ', '.']))
        } else {
            format!("{name}{suffix}")
        }
    }
}

fn clear_label(clear: ClearType) -> &'static str {
    match clear {
        ClearType::NoPlay => "NO PLAY",
        ClearType::Failed => "FAILED",
        ClearType::AssistEasy => "ASSIST EASY CLEAR",
        ClearType::LightAssistEasy => "LIGHT ASSIST EASY CLEAR",
        ClearType::Easy => "EASY CLEAR",
        ClearType::Normal => "CLEAR",
        ClearType::Hard => "HARD CLEAR",
        ClearType::ExHard => "EXHARD CLEAR",
        ClearType::FullCombo => "FULL COMBO",
        ClearType::Perfect => "PERFECT",
        ClearType::Max => "MAX",
    }
}

fn clean(value: &str) -> String {
    sanitize_filename_component(value).replace('{', "｛").replace('}', "｝")
}

fn join_metadata(main: &str, sub: &str) -> String {
    let main = clean(main);
    let sub = clean(sub);
    if main.is_empty() {
        sub
    } else if sub.is_empty() {
        main
    } else {
        format!("{main} {sub}")
    }
}

fn is_separator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '_' | '-')
}

fn strip_empty_wrapper<'a>(output: &mut String, next: &'a str) -> &'a str {
    let left = output.trim_end();
    let pair = match left.chars().next_back() {
        Some('(') => ')',
        Some('[') => ']',
        _ => return next,
    };
    if let Some(rest) = next.trim_start().strip_prefix(pair) {
        output.truncate(left.len() - 1);
        rest
    } else {
        next
    }
}

pub(crate) fn filename_stem(
    template: &str,
    scene: ScreenshotScene,
    time: &CaptureTime,
    fields: &ScreenshotFields<'_>,
) -> Result<ScreenshotStem> {
    let template = template.trim();
    let template = if template.is_empty() { scene.default_template() } else { template };
    // Allow pasting a filename template including its PNG extension.
    let template = template
        .get(..template.len().saturating_sub(4))
        .filter(|stem| template[stem.len()..].eq_ignore_ascii_case(".png"))
        .unwrap_or(template);
    let result = fields.result.as_ref();
    let clear = result.map_or("", |score| clear_label(score.clear));
    let rank = result
        .and_then(|score| score_rank_index(score.ex_score, score.notes))
        .map_or("", |rank| ["AAA", "AA", "A", "B", "C", "D", "E", "F"][rank]);
    let mut output = String::new();
    let mut omitted = false;
    let mut omitted_after_literal = false;
    let mut previous_literal = false;
    filename_template::visit(template, |part| {
        match part {
            Part::Literal(mut literal) => {
                if omitted_after_literal {
                    literal = strip_empty_wrapper(&mut output, literal);
                    omitted_after_literal = false;
                }
                previous_literal = !literal.is_empty();
                if omitted {
                    let content = literal.trim_start_matches(is_separator);
                    if output.is_empty() || output.ends_with(is_separator) {
                        literal = content;
                    }
                    omitted = content.is_empty();
                }
                output.push_str(literal);
            }
            Part::Placeholder(token) => {
                let value = match token {
                    "date" => time.date.clone(),
                    "time" => time.time.clone(),
                    "timestamp" => time.timestamp(),
                    "scene" => scene.name().into(),
                    "folder" => clean(fields.folder),
                    "title" => freq_title(clean(fields.title), fields.freq_semitones),
                    "subtitle" => clean(fields.subtitle),
                    "full_title" => freq_title(
                        join_metadata(fields.title, fields.subtitle),
                        fields.freq_semitones,
                    ),
                    "artist" => clean(fields.artist),
                    "subartist" => clean(fields.subartist),
                    "full_artist" => join_metadata(fields.artist, fields.subartist),
                    "genre" => clean(fields.genre),
                    "table" => clean(fields.table),
                    "play_level" => clean(fields.play_level),
                    "level" => {
                        let table = clean(fields.table);
                        let level = clean(fields.play_level);
                        if table.is_empty() && !level.is_empty() {
                            format!("LEVEL{level}")
                        } else {
                            table
                        }
                    }
                    "clear" | "clear_beatoraja" => clear.into(),
                    "rank" => rank.into(),
                    "ex_score" => {
                        result.map(|score| score.ex_score.to_string()).unwrap_or_default()
                    }
                    "rate" => result
                        .filter(|score| score.notes > 0)
                        .map(|score| format!("{:.2}", score.rate * 100.0))
                        .unwrap_or_default(),
                    _ => bail!("unknown output placeholder: {{{token}}}"),
                };
                omitted = value.is_empty();
                omitted_after_literal = omitted && previous_literal;
                previous_literal = false;
                output.push_str(&value);
            }
        }
        Ok(())
    })?;
    if omitted {
        output.truncate(output.trim_end_matches(is_separator).len());
    }
    let stem =
        sanitize_filename_component(&output.split_whitespace().collect::<Vec<_>>().join(" "));
    let text = if stem.is_empty() { time.timestamp() } else { stem };
    // Keep the result readable when the chart title fills the filename budget.
    let result_suffix_len = if !clear.is_empty()
        && (template.ends_with(" {clear} {rank}")
            || template.ends_with(" {clear_beatoraja} {rank}"))
    {
        let ending = if rank.is_empty() { format!(" {clear}") } else { format!(" {clear} {rank}") };
        if text.ends_with(&ending) { ending.len() } else { 0 }
    } else {
        0
    };
    Ok(ScreenshotStem { text, result_suffix_len })
}

pub(crate) fn preview(template: &str, scene: ScreenshotScene) -> Result<String> {
    let mut fields = ScreenshotFields {
        title: "Example Song",
        subtitle: "[ANOTHER]",
        artist: "Artist",
        subartist: "Subartist",
        table: "sl11",
        play_level: "12",
        ..Default::default()
    };
    match scene {
        ScreenshotScene::Select => fields.folder = "Example Folder",
        ScreenshotScene::Result | ScreenshotScene::CourseResult => {
            fields.result = Some(ScreenshotResult {
                clear: ClearType::Hard,
                ex_score: 1700,
                notes: 1000,
                rate: 0.85,
            });
            if scene == ScreenshotScene::CourseResult {
                fields = ScreenshotFields {
                    title: "Example Course",
                    result: fields.result,
                    ..Default::default()
                };
            }
        }
        _ => {}
    }
    Ok(filename_stem(template, scene, &CaptureTime::example(), &fields)?.with_png_suffix(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_fields_do_not_leave_extra_separators() {
        for (template, expected) in [
            (
                "{date}_{time}_{level} {genre} {full_title} {clear} {rank}",
                "20261207_234255_sl11 Example Song [ANOTHER] HARD CLEAR AA.png",
            ),
            ("{genre}_{title}_{genre}-{genre}", "Example Song.png"),
            ("{title} ({genre}) [{genre}] - {artist}", "Example Song Artist.png"),
            ("{title} [{subtitle}]", "Example Song [[ANOTHER]].png"),
            ("{genre}", "20261207_234255_123.png"),
        ] {
            assert_eq!(preview(template, ScreenshotScene::Result).unwrap(), expected);
        }
    }

    #[test]
    fn combined_metadata_omits_empty_sides() {
        assert_eq!(join_metadata("Artist", "Subartist"), "Artist Subartist");
        assert_eq!(join_metadata(" Artist ", " "), "Artist");
        assert_eq!(join_metadata("", "Subartist"), "Subartist");
        assert_eq!(join_metadata("\t", "\n"), "");
    }

    #[test]
    fn validates_templates_and_uses_beatoraja_clear_labels() {
        for template in ["{freq}", "{genre", "title}", "{nonexistent}"] {
            assert!(preview(template, ScreenshotScene::Play).is_err());
        }
        assert_eq!(
            preview("{clear} {clear_beatoraja}.PNG", ScreenshotScene::Result).unwrap(),
            "HARD CLEAR HARD CLEAR.png"
        );
        assert_eq!(preview("CON", ScreenshotScene::Result).unwrap(), "_CON.png");
        assert_eq!(
            preview("a/{title}:?.png", ScreenshotScene::Result).unwrap(),
            "a／Example Song：？.png"
        );
    }

    #[test]
    fn clear_types_use_the_beatoraja_labels() {
        for (clear, expected) in [
            (ClearType::NoPlay, "NO PLAY"),
            (ClearType::Failed, "FAILED"),
            (ClearType::AssistEasy, "ASSIST EASY CLEAR"),
            (ClearType::LightAssistEasy, "LIGHT ASSIST EASY CLEAR"),
            (ClearType::Easy, "EASY CLEAR"),
            (ClearType::Normal, "CLEAR"),
            (ClearType::Hard, "HARD CLEAR"),
            (ClearType::ExHard, "EXHARD CLEAR"),
            (ClearType::FullCombo, "FULL COMBO"),
            (ClearType::Perfect, "PERFECT"),
            (ClearType::Max, "MAX"),
        ] {
            assert_eq!(clear_label(clear), expected);
        }
    }
}
