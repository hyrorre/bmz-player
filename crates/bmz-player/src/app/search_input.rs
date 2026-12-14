//! Window edits are ordered with IME. Only key presses need an ownership
//! decision from capture. Keep consumed keys as slots, never as editable text.
use super::*;
use std::collections::VecDeque;
use winit::event::Ime;

pub(super) enum Edit {
    Key(Stroke, Option<String>),
    Ime(Ime),
}

enum Step {
    Window(Option<Edit>),
    Raw(bool),
}

#[derive(Default)]
pub(super) struct SearchStream(VecDeque<Step>);

impl SearchStream {
    fn push(&mut self, step: Step) {
        if self.0.len() < 4096 {
            self.0.push_back(step);
        }
    }

    pub(super) fn opening(&self) -> bool {
        self.0.iter().any(|step| {
            matches!(step, Step::Window(Some(Edit::Key(key, _)))
            if key.physical_key == PhysicalKey::Code(KeyCode::Slash))
        })
    }

    pub(super) fn expire_raw(&mut self) {
        if matches!(self.0.front(), Some(Step::Raw(_))) {
            self.0.clear();
        }
    }

    pub(super) fn window(&mut self, edit: Option<Edit>) -> Option<Edit> {
        if matches!(edit, Some(Edit::Ime(_))) {
            if !matches!(self.0.front(), Some(Step::Window(_))) {
                return edit;
            }
        } else if let Some(Step::Raw(allow)) = self.0.front() {
            let allow = *allow;
            self.0.pop_front();
            return edit.filter(|_| allow);
        }
        self.push(Step::Window(edit));
        None
    }

    pub(super) fn window_pending(&self) -> bool {
        matches!(self.0.front(), Some(Step::Window(_)))
    }

    pub(super) fn raw(&mut self, allow: bool) -> Option<Edit> {
        if self.window_pending() {
            let Some(Step::Window(edit)) = self.0.pop_front() else { unreachable!() };
            return edit.filter(|_| allow);
        }
        self.push(Step::Raw(allow));
        None
    }

    // After a complete raw pump, remaining window-only edits can run.
    pub(super) fn ready(&mut self, drained: bool) -> Option<Edit> {
        while let Some(Step::Window(edit)) = self.0.front() {
            if !drained && !matches!(edit, Some(Edit::Ime(_))) {
                break;
            }
            if let Some(Step::Window(Some(edit))) = self.0.pop_front() {
                return Some(edit);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> Edit {
        Edit::Key(
            Stroke {
                physical_key: PhysicalKey::Code(code),
                native: false,
                repeat: false,
                state: ElementState::Pressed,
                timestamp: bmz_gameplay::input::backend::DeviceTimestamp::MonotonicNs(1),
                text: Some("a".into()),
            },
            None,
        )
    }

    #[test]
    fn ime_commit_does_not_overtake_editing_keys_or_consume_a_raw_press() {
        for code in [KeyCode::Enter, KeyCode::Backspace, KeyCode::KeyA] {
            let mut stream = SearchStream::default();
            let mut search = SelectSearchRuntime::new(Instant::now());
            search.set_active(true);
            if code != KeyCode::KeyA {
                search.apply_ime(&Ime::Preedit("あ".into(), None));
            }
            assert!(stream.window(Some(key(code))).is_none());
            assert!(stream.window(Some(Edit::Ime(Ime::Commit("あ".into())))).is_none());
            assert!(stream.window(Some(key(KeyCode::KeyA))).is_none());
            let Some(Edit::Key(k, _)) = stream.raw(true) else { panic!() };
            assert_eq!(search.handle_key(&k, false, false), SearchInputAction::Consumed);
            let Some(Edit::Ime(commit)) = stream.ready(false) else { panic!() };
            search.apply_ime(&commit);
            assert_eq!(search.trimmed_query(), if code == KeyCode::KeyA { "aあ" } else { "あ" });
            assert!(stream.ready(false).is_none());
            assert!(matches!(stream.raw(true), Some(Edit::Key(..))));
        }
    }

    #[test]
    fn consumed_tab_cannot_shift_the_next_shortcut_onto_a_letter() {
        for raw_first in [false, true] {
            let mut stream = SearchStream::default();
            let commands = |stream: &mut SearchStream| {
                assert!(stream.raw(true).is_none()); // Tab consumed by egui
                assert!(stream.raw(false).is_none()); // F12, mapped to A by Windows
            };
            if raw_first {
                commands(&mut stream);
            }
            assert!(stream.window(None).is_none());
            assert!(stream.window(Some(key(KeyCode::KeyA))).is_none());
            if !raw_first {
                commands(&mut stream);
            }
            assert!(stream.ready(true).is_none());
            assert!(stream.0.is_empty());
        }
    }
}
