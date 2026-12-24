use super::*;
use bmz_core::audio_mixer::{Bus, Effect, FREQUENCIES, MixerSettings, Slot};

pub(super) fn show(ui: &mut egui::Ui, mixer: &mut MixerSettings, text: Localizer) {
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut mixer.eq_enabled, tr!(text, "mixer-eq"));
        ui.weak("MASTER");
        if ui.button(tr!(text, "mixer-flat")).clicked() {
            mixer.gains.fill(0);
        }
        ui.checkbox(&mut mixer.bypass, tr!(text, "mixer-bypass"));
    });
    ui.add_space(6.);
    equalizer(ui, &mut mixer.gains);
    ui.add_space(8.);
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr!(text, "mixer-effects"));
        ui.weak(tr!(text, "mixer-order"));
    });
    for (index, slot) in mixer.slots.iter_mut().enumerate() {
        ui.separator();
        ui.push_id(index, |ui| effect(ui, index, slot, text));
    }
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!(text, "mixer-limiter"));
        ui.strong(if mixer.active() { "ON" } else { "OFF" });
        ui.weak(tr!(text, "mixer-limit-help"));
    });
}

fn equalizer(ui: &mut egui::Ui, gains: &mut [i8; 7]) {
    let count = if ui.available_width() >= 480. {
        7
    } else if ui.available_width() >= 270. {
        4
    } else {
        2
    };
    for (row, bands) in gains.chunks_mut(count).enumerate() {
        ui.columns(count, |columns| {
            for (i, (db, column)) in bands.iter_mut().zip(columns).enumerate() {
                let hz = FREQUENCIES[row * count + i];
                column.vertical_centered(|ui| {
                    let label = if hz >= 1000 {
                        format!("{} kHz", hz as f32 / 1000.)
                    } else {
                        format!("{hz} Hz")
                    };
                    ui.label(label);
                    ui.spacing_mut().slider_width = 134.;
                    let handle = egui::style::HandleShape::Rect { aspect_ratio: 0.55 };
                    // The vertical slider creates its own left-aligned child UI.
                    // Constrain it to one rail so the parent can center it.
                    let slider = ui.add_sized(
                        egui::vec2(ui.spacing().interact_size.y, ui.spacing().slider_width),
                        egui::Slider::new(db, -12..=12)
                            .vertical()
                            .show_value(false)
                            .handle_shape(handle),
                    );
                    if slider.double_clicked() {
                        *db = 0;
                    }
                    // Mark unity gain independently of the selected frequency.
                    let mid = slider.rect.center();
                    for side in [-1., 1.] {
                        ui.painter().line_segment(
                            [mid + egui::vec2(12. * side, 0.), mid + egui::vec2(19. * side, 0.)],
                            ui.visuals().widgets.inactive.fg_stroke,
                        );
                    }
                    ui.add(egui::DragValue::new(db).range(-12..=12).speed(0.1).suffix(" dB"));
                });
            }
        });
    }
}

fn effect(ui: &mut egui::Ui, index: usize, slot: &mut Slot, text: Localizer) {
    let labels = match slot.effect {
        Effect::None => None,
        Effect::Reverb => Some([tr!(text, "mixer-size"), tr!(text, "mixer-wet")]),
        Effect::Delay => Some([tr!(text, "mixer-time"), tr!(text, "mixer-feedback")]),
        Effect::LowPass | Effect::HighPass => {
            Some([tr!(text, "mixer-cutoff"), tr!(text, "mixer-resonance")])
        }
        Effect::Flanger | Effect::Chorus => {
            Some([tr!(text, "mixer-depth"), tr!(text, "mixer-rate")])
        }
        Effect::Distortion => Some([tr!(text, "mixer-drive"), tr!(text, "mixer-mix")]),
    };
    let width = ui.available_width();
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut slot.enabled, format!("FX {}", index + 1));
        egui::ComboBox::from_id_salt("effect")
            .width(118.)
            .selected_text(slot.effect.label())
            .show_ui(ui, |ui| {
                for kind in Effect::ALL {
                    ui.selectable_value(&mut slot.effect, kind, kind.label());
                }
            })
            .response
            .on_hover_text(tr!(text, "mixer-type"));
        egui::ComboBox::from_id_salt("target")
            .width(94.)
            .selected_text(slot.target.label())
            .show_ui(ui, |ui| {
                for bus in Bus::ALL {
                    ui.selectable_value(&mut slot.target, bus, bus.label());
                }
            })
            .response
            .on_hover_text(tr!(text, "mixer-target"));
        for (i, param) in slot.params.iter_mut().enumerate() {
            let w = ((width - 315.) * 0.5).clamp(132., 205.);
            ui.allocate_ui_with_layout(
                egui::vec2(w, 42.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add_enabled_ui(labels.is_some(), |ui| {
                        ui.label(labels.as_ref().map_or("—", |l| l[i].as_str()));
                        ui.spacing_mut().slider_width = w - 52.;
                        ui.add(egui::Slider::new(param, 0..=100).trailing_fill(slot.enabled));
                    });
                },
            );
        }
    });
}
