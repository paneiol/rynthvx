use crate::{
    app::App,
    synthesis::unison::UnisonSettings,
    ui::{icons::Icon, theme::*, track_color::TrackColors},
};
use eframe::egui::*;
use serde_json::{Value, json};

#[derive(Clone)]
struct Drag {
    original: [f32; 2],
    origin: Pos2,
}

/// Radius of one unison singer's dot in the room view.
const UNISON_DOT_RADIUS: f32 = 4.0;
/// Gap between neighbouring unison seats at the default spacing (0.7), in
/// logical pixels: the same 16 px step as the voice panel's seating diagram.
const UNISON_SEAT_STEP: f32 = 16.0;
/// Distance between seating rows (only for 9 or more singers), as in the
/// voice panel's seating diagram.
const UNISON_ROW_STEP: f32 = 18.0;

/// Room area of the diagram above the floor line.
fn room_area(rect: Rect, size: f32) -> Rect {
    let baseline = position(rect, size, [0.0, 0.0]).y;
    Rect::from_min_max(rect.min + vec2(1.0, 1.0), pos2(rect.right() - 1.0, baseline))
}

/// Half-size of a track's room marker: the 6 px dot plus its 8 px selection
/// ring for a single singer, or the bounding box of the unison row, so the
/// whole marker can be kept inside the room area when placed at an edge.
fn marker_half(offsets: &[Vec2]) -> Vec2 {
    if offsets.len() <= 1 {
        return Vec2::splat(9.0);
    }
    offsets.iter().fold(Vec2::splat(UNISON_DOT_RADIUS), |half, offset| {
        vec2(
            half.x.max(offset.x.abs() + UNISON_DOT_RADIUS),
            half.y.max(offset.y.abs() + UNISON_DOT_RADIUS),
        )
    })
}

/// Moves the group anchor so the whole marker stays inside the room area;
/// clamping per dot instead would bunch neighbouring dots together at an edge.
fn clamp_anchor(point: Pos2, area: Rect, half: Vec2) -> Pos2 {
    let inner = Rect::from_min_max(area.min + half, area.max - half);
    if inner.is_positive() {
        point.clamp(inner.min, inner.max)
    } else {
        area.center()
    }
}

/// Dot offsets for one track's room marker, in logical pixels relative to the
/// track's room position.
///
/// A single singer keeps the round marker at the position. A unison group
/// shows one equal dot per singer, laid out with the voice panel's seating
/// diagram (one horizontal row up to 8 singers, choir rows from 9 up, and
/// cropped sections keeping their seats inside the full choir), like SV2,
/// instead of stacking smaller dots on the main marker.
fn unison_offsets(unison: &UnisonSettings) -> Vec<Vec2> {
    let seats = unison.seat_offsets();
    if seats.len() <= 1 {
        return vec![Vec2::ZERO];
    }
    let spacing = if unison.spacing.is_finite() {
        unison.spacing.clamp(0.5, 2.0)
    } else {
        0.7
    };
    let gap = spacing * UNISON_SEAT_STEP / 0.7;
    seats
        .into_iter()
        .map(|(x, row)| vec2(x * gap, -row * UNISON_ROW_STEP))
        .collect()
}

fn coordinates(value: &Value) -> [f32; 2] {
    [
        super::super::number(value, "positionX", 0.0) as f32,
        super::super::number(value, "positionY", 0.0) as f32,
    ]
}

fn position(rect: Rect, size: f32, value: [f32; 2]) -> Pos2 {
    let baseline = (rect.top() + rect.width() * 0.5 - 4.0).min(rect.bottom() - 40.0);
    pos2(
        rect.center().x + value[0] * rect.width() / size,
        baseline - value[1] * rect.width() / size,
    )
}

pub(in crate::ui::instruments::effects) fn show(
    app: &App,
    ui: &mut Ui,
    value: &mut Value,
    linked: &mut bool,
) {
    ui.checkbox(linked, crate::i18n::t("Link settings across all tracks"));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 148.0), Sense::hover());
    let id = ui.make_persistent_id("room-position");
    let size = super::super::number(value, "size", 15.0) as f32;
    // The drag target covers every singer's dot, so a unison group can be
    // grabbed anywhere along its row, not just at the centre.
    let unison = UnisonSettings::from_voice(
        app.editor.current_track().main_ref.extra.get("voice"),
    )
    .unwrap_or_default();
    let offsets = unison_offsets(&unison);
    let marker = marker_half(&offsets);
    let point = clamp_anchor(
        position(rect, size, coordinates(value)),
        room_area(rect, size),
        marker,
    );
    let target = marker.max(Vec2::splat(11.0));
    let response = ui
        .interact(
            Rect::from_center_size(point, target * 2.0).intersect(rect),
            id,
            Sense::drag(),
        )
        .on_hover_cursor(CursorIcon::Grab);
    let mut drag = ui.ctx().data(|data| data.get_temp::<Drag>(id));
    if response.drag_started()
        && let Some(origin) = ui.input(|input| input.pointer.press_origin())
    {
        drag = Some(Drag {
            original: coordinates(value),
            origin,
        });
    }
    if (response.dragged() || response.drag_stopped())
        && let Some(drag) = &drag
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let delta = (pointer - drag.origin) * size / rect.width();
        value["positionX"] = json!(
            (((drag.original[0] + delta.x) * 2.0).round() * 0.5).clamp(-size * 0.5, size * 0.5)
        );
        value["positionY"] =
            json!((((drag.original[1] - delta.y) * 2.0).round() * 0.5).clamp(0.0, size * 0.5));
    }
    if response.drag_stopped() || !ui.input(|input| input.pointer.primary_down()) {
        drag = None;
    }
    ui.ctx().data_mut(|data| {
        if let Some(drag) = drag {
            data.insert_temp(id, drag);
        } else {
            data.remove::<Drag>(id);
        }
    });
    if app.preferences.graph_coordinate_entry {
        let current = coordinates(value);
        let hit = response
            .hovered()
            .then_some(((), position(rect, size, current), current.map(f64::from)));
        crate::ui::graph_points::edit(
            ui,
            id.with("coordinates"),
            hit,
            ["X (m)", "Y (m)"],
            true,
            |_, old, [x, y]| {
                let half = f64::from(size) / 2.0;
                if old != current.map(f64::from)
                    || !(-half..=half).contains(&x)
                    || !(0.0..=half).contains(&y)
                {
                    return false;
                }
                if old[0] != x {
                    value["positionX"] = json!(x as f32);
                }
                if old[1] != y {
                    value["positionY"] = json!(y as f32);
                }
                true
            },
        );
    }
    super::super::knobs(
        ui,
        value,
        &[
            (
                "size",
                "Room Size",
                super::super::scale(5.0, 30.0, 15.0, 0.1, false, " m"),
            ),
            (
                "reflectionGain",
                "Reflection",
                super::super::scale(-15.0, 15.0, 0.0, 0.1, false, " dB"),
            ),
        ],
        None,
    );
    paint(app, ui, rect, value);
}

fn paint(app: &App, ui: &Ui, rect: Rect, value: &Value) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect(
        rect,
        4,
        CANVAS(),
        Stroke::new(0.5, BORDER()),
        StrokeKind::Inside,
    );
    if !ui.is_enabled() {
        return;
    }
    let size = super::super::number(value, "size", 15.0) as f32;
    let area = room_area(rect, size);
    let baseline = area.bottom();
    let grid = painter.with_clip_rect(area.intersect(ui.clip_rect()));
    for index in -(size.ceil() as i32)..=(size.ceil() as i32) {
        let x = position(rect, size, [index as f32, 0.0]).x;
        grid.vline(x, area.y_range(), Stroke::new(0.5, BORDER()));
        if index >= 0 {
            let y = position(rect, size, [0.0, index as f32]).y;
            grid.hline(area.x_range(), y, Stroke::new(0.5, BORDER()));
        }
    }
    painter.hline(area.x_range(), baseline, Stroke::new(1.0, MUTED()));
    for offset in [-16.0, 16.0] {
        Icon::DynamicMicrophone.paint(
            ui,
            Rect::from_center_size(
                pos2(rect.center().x + offset, baseline + 20.0),
                vec2(25.0, 26.0),
            ),
            MUTED(),
        );
    }
    for track in app
        .editor
        .project
        .tracks
        .iter()
        .filter(|track| !track.is_instrument() && !track.is_instrumental())
    {
        let selected = track.id == app.editor.track;
        let room = if selected {
            value
        } else {
            track
                .mixer
                .get("fxParams")
                .and_then(|fx| fx.get("room"))
                .unwrap_or(&Value::Null)
        };
        if !selected && room.get("enabled").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let color = TrackColors::new(track).accent;
        let fill = if selected { color } else { color.gamma_multiply(0.6) };
        let unison = UnisonSettings::from_voice(track.main_ref.extra.get("voice")).unwrap_or_default();
        let offsets = unison_offsets(&unison);
        let point = clamp_anchor(
            position(rect, size, coordinates(room)),
            area,
            marker_half(&offsets),
        );
        if offsets.len() > 1 {
            // One equal dot per unison singer in a row (choir rows from 9 up),
            // as in SV2. Fixed pixel offsets keep the dots apart at every room
            // size; dragging any of them moves the whole group via the centre.
            let radius = if selected { UNISON_DOT_RADIUS } else { UNISON_DOT_RADIUS - 0.5 };
            for offset in &offsets {
                painter.circle_filled(point + *offset, radius, fill);
            }
        } else {
            painter.circle_filled(point, if selected { 6.0 } else { 4.0 }, fill);
            if selected {
                painter.circle_stroke(point, 8.0, Stroke::new(1.0, color));
            }
        }
    }
    // Truncate room dimensions while keeping knob formatting at one decimal.
    painter.text(
        rect.right_bottom() - vec2(8.0, 16.0),
        Align2::RIGHT_CENTER,
        format!("{0}x{0}m", size as i32),
        FontId::proportional(10.0),
        MUTED(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unison(count: usize, spacing: f32) -> UnisonSettings {
        UnisonSettings { count, spacing, ..UnisonSettings::default() }
    }

    #[test]
    fn unison_dots_form_one_row_without_overlap() {
        let offsets = unison_offsets(&unison(4, 0.7));
        assert_eq!(offsets.len(), 4);
        // One horizontal row centred on the room position.
        assert!(offsets.iter().all(|offset| offset.y == 0.0));
        assert!(offsets.iter().map(|offset| offset.x).sum::<f32>().abs() < 1e-4);
        for pair in offsets.windows(2) {
            assert!(pair[1].x - pair[0].x >= 2.0 * UNISON_DOT_RADIUS);
        }
        // Even at the smallest spacing setting the dots stay apart.
        for pair in unison_offsets(&unison(8, 0.5)).windows(2) {
            assert!(pair[1].x - pair[0].x > 2.0 * UNISON_DOT_RADIUS);
        }
    }

    #[test]
    fn single_singer_keeps_one_centered_marker() {
        assert_eq!(unison_offsets(&unison(1, 0.7)), vec![Vec2::ZERO]);
    }

    #[test]
    fn nine_singers_wrap_to_the_choir_rows() {
        let offsets = unison_offsets(&unison(9, 0.7));
        assert_eq!(offsets.len(), 9);
        // Three rows: 5 on top, none in the middle, 4 on the bottom.
        let top = offsets.iter().filter(|offset| offset.y < 0.0).count();
        let bottom = offsets.iter().filter(|offset| offset.y > 0.0).count();
        assert_eq!((top, bottom), (5, 4));
        assert_eq!(offsets.iter().filter(|offset| offset.y == 0.0).count(), 0);
        // Every pair of dots, in any row, stays clear of one another.
        for (i, a) in offsets.iter().enumerate() {
            for b in &offsets[i + 1..] {
                assert!((*a - *b).length() >= 2.0 * UNISON_DOT_RADIUS);
            }
        }
    }

    #[test]
    fn cropped_choir_section_keeps_its_choir_seats() {
        let section = UnisonSettings { count: 4, full_size: 16, center: 8, ..UnisonSettings::default() };
        let offsets = unison_offsets(&section);
        assert_eq!(offsets.len(), 4);
        assert!(offsets.iter().any(|offset| offset.y < 0.0));
        assert!(offsets.iter().any(|offset| offset.y > 0.0));
        for (i, a) in offsets.iter().enumerate() {
            for b in &offsets[i + 1..] {
                assert!((*a - *b).length() >= 2.0 * UNISON_DOT_RADIUS);
            }
        }
    }
}
