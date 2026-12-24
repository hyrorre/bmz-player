use super::play_mode_copy::ModeCopy;
use super::*;
use crate::config::profile_config::PLAY_MODE_CONFIG_MODES;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterLoad {
    Idle,
    Follow,
    KeepManual,
}

#[derive(Clone)]
pub(super) struct PlayModeTab {
    profile: String,
    selected: KeyMode,
    last_source: Option<KeyMode>,
    filter: Option<KeyMode>,
    filter_load: FilterLoad,
    pending: Option<KeyMode>,
    copy: Option<ModeCopy>,
}

impl EguiLayer {
    pub(crate) fn observe_play_mode(
        &self,
        profile: &str,
        source: Option<KeyMode>,
        filter: Option<KeyMode>,
        loading: bool,
    ) {
        if self.visible {
            PlayModeTab::observe(&self.ctx, profile, source, filter, loading);
        }
    }
}

impl PlayModeTab {
    fn id() -> egui::Id {
        egui::Id::new("play_edit_mode")
    }

    pub(super) fn reset(ctx: &egui::Context) {
        ctx.data_mut(|data| data.remove::<Self>(Self::id()));
    }

    fn new(profile: &str, source: Option<KeyMode>, filter: Option<KeyMode>) -> Self {
        Self {
            profile: profile.to_owned(),
            selected: source.or(filter).unwrap_or(KeyMode::K7),
            last_source: source.or(filter),
            filter,
            filter_load: FilterLoad::Idle,
            pending: None,
            copy: None,
        }
    }

    pub(super) fn observe(
        ctx: &egui::Context,
        profile: &str,
        source: Option<KeyMode>,
        filter: Option<KeyMode>,
        loading: bool,
    ) {
        ctx.data_mut(|data| {
            let tab =
                data.get_temp_mut_or_insert_with(Self::id(), || Self::new(profile, source, filter));
            if tab.profile != profile {
                *tab = Self::new(profile, source, filter);
            } else if !loading && tab.filter_load != FilterLoad::Idle {
                // Empty filters can advance to another mode, and ALL may land on
                // a different chart. A click during the load takes precedence.
                if tab.filter_load == FilterLoad::Follow {
                    tab.pending = filter.or(source);
                }
                tab.filter_load = FilterLoad::Idle;
                tab.filter = filter;
                tab.last_source = source.or(filter);
            } else if filter != tab.filter {
                tab.pending = filter.or(source);
                tab.filter = filter;
                if loading {
                    tab.filter_load = FilterLoad::Follow;
                }
                tab.last_source = source.or(filter);
            } else if tab.filter_load == FilterLoad::Idle
                && source.is_some()
                && source != tab.last_source
            {
                // Keep the last known key count across folders with no mode.
                tab.pending = source;
                tab.last_source = source;
            }
        });
    }

    fn pick(&mut self, key: KeyMode) {
        self.selected = key;
        self.pending = None;
        if self.filter_load == FilterLoad::Follow {
            self.filter_load = FilterLoad::KeepManual;
        }
    }

    pub(super) fn copying(ctx: &egui::Context) -> bool {
        ctx.data(|data| data.get_temp::<Self>(Self::id()).is_some_and(|tab| tab.copy.is_some()))
    }

    pub(super) fn show(ui: &mut egui::Ui, profile: &mut ProfileConfig, text: Localizer) -> KeyMode {
        let mut tab = ui
            .data(|data| data.get_temp::<Self>(Self::id()))
            .filter(|tab| tab.profile == profile.id)
            .unwrap_or_else(|| {
                Self::new(&profile.id, Some(profile.active_source_mode.raw()), None)
            });
        if profile.cli_play.is_some() {
            tab.copy = None;
        }
        if let Some(next) = tab.pending
            && tab.copy.is_none()
            && !editing(ui.ctx())
        {
            tab.selected = next;
            tab.pending = None;
        }
        ui.horizontal_wrapped(|ui| {
            for key in PLAY_MODE_CONFIG_MODES {
                if ui.selectable_label(tab.selected == key, key.as_str()).clicked() {
                    tab.pick(key);
                }
            }
            if profile.cli_play.is_none() {
                ui.add_space(8.0);
                if ui.button(tr!(text, "profile-mode-copy")).clicked() {
                    tab.copy = Some(ModeCopy::new(tab.selected));
                }
            }
        });
        if let Some(copy) = &mut tab.copy
            && !copy.show(ui.ctx(), profile, text)
        {
            tab.copy = None;
        }
        let selected = tab.selected;
        ui.data_mut(|data| data.insert_temp(Self::id(), tab));
        selected
    }

    #[cfg(test)]
    pub(super) fn selected(ctx: &egui::Context) -> KeyMode {
        ctx.data(|data| data.get_temp::<Self>(Self::id()).unwrap().selected)
    }
}

fn editing(ctx: &egui::Context) -> bool {
    // Let the old tab receive the release event and commit its final value.
    ctx.egui_is_using_pointer()
        || ctx.input(|i| i.pointer.any_released())
        || egui::Popup::is_any_open(ctx)
        || ctx
            .memory(|m| m.focused())
            .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyMode::{K5, K7, K9, K14};

    #[test]
    fn filter_changes_take_priority_and_unknown_rows_keep_the_last_tab() {
        let ctx = egui::Context::default();
        let frame = |profile, source, filter| {
            PlayModeTab::observe(&ctx, profile, source, filter, false);
            let mut config = ProfileConfig::new_default(profile, "Test", 1);
            let _ = ctx.run_ui(Default::default(), |ui| {
                PlayModeTab::show(ui, &mut config, Localizer::new(AppLocale::En));
            });
            PlayModeTab::selected(&ctx)
        };
        assert_eq!(frame("a", None, None), K7);
        assert_eq!(frame("a", Some(K9), None), K9);
        assert_eq!(frame("a", None, None), K9);
        assert_eq!(frame("a", None, Some(K14)), K14);
        assert_eq!(frame("a", Some(K14), Some(K14)), K14);
        assert_eq!(frame("a", Some(K14), Some(K5)), K5);
        assert_eq!(frame("a", Some(K14), Some(K5)), K5);
        assert_eq!(frame("a", Some(K14), None), K14);
        assert_eq!(frame("a", None, None), K14);
        assert_eq!(frame("b", None, None), K7);
    }

    #[test]
    fn manual_tab_survives_old_rows_and_arrival_of_the_requested_filter() {
        let ctx = egui::Context::default();
        let mut config = ProfileConfig::new_default("a", "Test", 1);
        let mut frame = |source, filter, loading| {
            PlayModeTab::observe(&ctx, "a", Some(source), filter, loading);
            let _ = ctx.run_ui(Default::default(), |ui| {
                PlayModeTab::show(ui, &mut config, Localizer::new(AppLocale::En));
            });
            PlayModeTab::selected(&ctx)
        };
        assert_eq!(frame(K7, None, false), K7);
        assert_eq!(frame(K7, Some(K14), true), K14);
        let choose_nine = || {
            ctx.data_mut(|data| {
                let mut tab = data.get_temp::<PlayModeTab>(PlayModeTab::id()).unwrap();
                tab.pick(K9);
                data.insert_temp(PlayModeTab::id(), tab);
            })
        };
        choose_nine();
        assert_eq!(frame(K7, Some(K14), true), K9);
        assert_eq!(frame(K14, Some(K14), false), K9);
        assert_eq!(frame(K14, Some(K14), false), K9);
        assert_eq!(frame(K14, None, false), K14);
        assert_eq!(frame(K5, None, false), K5);

        // Course contents can show a 14K stage even under the 7K filter.
        assert_eq!(frame(K14, Some(K7), false), K7);
        choose_nine();
        assert_eq!(frame(K14, Some(K7), true), K9);
        assert_eq!(frame(K14, Some(K7), false), K9);
        assert_eq!(frame(K5, Some(K7), false), K5);

        // ALL follows the final cursor. An empty filter may auto-advance.
        assert_eq!(frame(K5, None, true), K5);
        assert_eq!(frame(K14, None, false), K14);
        assert_eq!(frame(K14, Some(K7), true), K7);
        choose_nine();
        assert_eq!(frame(K5, Some(K5), false), K9);
        assert_eq!(frame(K5, Some(K5), false), K9);
        assert_eq!(frame(K5, Some(K7), true), K7);
        assert_eq!(frame(K14, Some(K14), false), K14);
    }

    #[test]
    fn slider_finishes_in_original_tab_before_following_latest_change() {
        let ctx = egui::Context::default();
        let mut original = 0;
        let mut other = 0;
        let mut profile = ProfileConfig::new_default("a", "Test", 1);
        let mut frame = |mode, events| {
            PlayModeTab::observe(&ctx, "a", Some(mode), None, false);
            let mut rect = egui::Rect::NOTHING;
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                let selected = PlayModeTab::show(ui, &mut profile, Localizer::new(AppLocale::En));
                let value = if selected == K7 { &mut original } else { &mut other };
                rect = ui.add(egui::Slider::new(value, 0..=100).show_value(false)).rect;
            });
            rect
        };
        let rect = frame(K7, vec![]);
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let start = rect.center();
        let end = start + egui::vec2(rect.width() * 0.3, 0.0);
        frame(K7, vec![egui::Event::PointerMoved(start), press(start, true)]);
        frame(K9, vec![egui::Event::PointerMoved(end)]);
        assert_eq!(PlayModeTab::selected(&ctx), K7);
        frame(K14, vec![press(end, false)]);
        assert_eq!(PlayModeTab::selected(&ctx), K7);
        frame(K14, vec![]);
        assert_eq!(PlayModeTab::selected(&ctx), K14);
        assert!(original > 50);
        assert_eq!(other, 0);
    }
}
