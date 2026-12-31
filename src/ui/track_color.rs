use super::theme::{CANVAS, TEXT};
use crate::model::{Track, TrackColor};
use eframe::egui::containers::menu::{MenuConfig, SubMenuButton};
use eframe::egui::*;

#[derive(Clone, Copy)]
pub struct TrackColors {
    pub accent: Color32,
    pub note: Color32,
    pub inactive: Color32,
    pub highlight: Color32,
}

impl TrackColors {
    pub fn new(track: &Track) -> Self {
        let accent = color32(track.disp_color);
        Self {
            accent,
            note: accent.lerp_to_gamma(Color32::BLACK, 0.30),
            inactive: accent.lerp_to_gamma(CANVAS(), 0.60),
            highlight: accent.lerp_to_gamma(Color32::WHITE, 0.40),
        }
    }
}

fn color32(color: TrackColor) -> Color32 {
    let [r, g, b, a] = color.rgba();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub fn foreground(color: Color32) -> Color32 {
    let linear = |value: u8| {
        let value = value as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance =
        0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b());
    if luminance > 0.20 {
        Color32::from_rgb(35, 35, 37)
    } else {
        Color32::from_gray(240)
    }
}

/// Result of one frame of the track colour picker.
pub enum Pick {
    /// Apply this colour as one undoable edit. `close` is set for palette
    /// swatches, which also close the track menu.
    Set { color: TrackColor, close: bool },
    /// The custom picker is being dragged: preview this colour on the track
    /// live; the undo entry is committed on release (`Commit`) or by a later
    /// `Set`.
    Preview(TrackColor),
    /// The custom drag ended: commit the previewed colour as one undo entry.
    Commit,
}

/// Width of the custom picker's saturation/value square, hue slider and
/// numeric fields.
const CUSTOM_PICKER_WIDTH: f32 = 180.0;

pub fn picker(ui: &mut Ui, current: TrackColor) -> Option<Pick> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.label(RichText::new(crate::i18n::t("Track Color")).size(11.0).color(TEXT()));
        ui.add_space(5.0);
        ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
        for row in TrackColor::PALETTE.chunks(6) {
            ui.horizontal(|ui| {
                for &(name, color) in row {
                    let selected = current == color;
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                    response.widget_info(|| {
                        WidgetInfo::selected(
                            WidgetType::SelectableLabel,
                            ui.is_enabled(),
                            selected,
                            crate::i18n::t(name),
                        )
                    });
                    ui.painter()
                        .rect_filled(rect.shrink(2.0), 2, color32(color));
                    if selected || response.hovered() || response.has_focus() {
                        ui.painter().rect_stroke(
                            rect,
                            3,
                            Stroke::new(1.0, if selected { Color32::WHITE } else { TEXT() }),
                            StrokeKind::Inside,
                        );
                    }
                    if response
                        .on_hover_cursor(CursorIcon::Default)
                        .on_hover_text(crate::i18n::t(name))
                        .clicked()
                    {
                        picked = Some(Pick::Set { color, close: true });
                    }
                }
            });
        }
        custom(ui, current, &mut picked);
    });
    picked
}

/// "Custom Color" submenu: a full HSV/RGB picker for any colour outside the
/// twelve-swatch palette.
fn custom(ui: &mut Ui, current: TrackColor, picked: &mut Option<Pick>) {
    // Set while the picker is being dragged, so the release frame commits the
    // single undo entry started by the first previewed change.
    let drag_id = ui.make_persistent_id("track-color-custom-drag");
    ui.add_space(3.0);
    // A submenu with egui's default CloseOnClick behaviour would close on the
    // first click inside the picker; keep it open while the user drags or
    // types and only close when clicking outside it.
    let config = MenuConfig::default().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    SubMenuButton::from_button(
        Button::new(crate::i18n::t("Custom Color")).right_text(SubMenuButton::RIGHT_ARROW),
    )
    .config(config)
    .ui(ui, |ui| {
        ui.set_min_width(CUSTOM_PICKER_WIDTH);
        ui.spacing_mut().slider_width = CUSTOM_PICKER_WIDTH;
        let [r, g, b, _] = current.rgba();
        let mut color = Color32::from_rgb(r, g, b);
        let changed = widgets::color_picker::color_picker_color32(
            ui,
            &mut color,
            widgets::color_picker::Alpha::Opaque,
        );
        let color = TrackColor::from_rgb(color.r(), color.g(), color.b());
        let held = ui.input(|input| input.pointer.primary_down());
        let was_dragging = ui
            .ctx()
            .data(|data| data.get_temp::<bool>(drag_id).unwrap_or(false));
        if changed {
            if held {
                ui.ctx().data_mut(|data| data.insert_temp(drag_id, true));
                *picked = Some(Pick::Preview(color));
            } else {
                // A typed value (or a click without drag): commit straight away.
                ui.ctx().data_mut(|data| data.remove::<bool>(drag_id));
                *picked = Some(Pick::Set { color, close: false });
            }
        } else if was_dragging && !held {
            ui.ctx().data_mut(|data| data.remove::<bool>(drag_id));
            *picked = Some(Pick::Commit);
        }
    });
}
