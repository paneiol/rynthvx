use crate::{
    model::{GroupRef, Note, beats},
    ui::{state::Viewport, timeline::x_at},
};
use eframe::egui::*;

pub fn group_rect(reference: &GroupRef, canvas: Rect, view: &Viewport) -> Rect {
    let left = x_at(canvas, view, beats(reference.blick_absolute_begin));
    let right = if reference.blick_absolute_end < 0 {
        canvas.right()
    } else {
        x_at(canvas, view, beats(reference.blick_absolute_end))
    };
    Rect::from_min_max(pos2(left, canvas.top()), pos2(right, canvas.bottom()))
}
pub fn clip_rect(reference: &GroupRef, canvas: Rect, view: &Viewport) -> Rect {
    group_rect(reference, canvas, view).intersect(canvas)
}
static NOTE_THICKNESS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Sets the fraction of a piano row filled by a note body. Called once per frame.
pub fn set_note_thickness(thickness: f32) {
    NOTE_THICKNESS.store(thickness.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// Default thickness when none was set yet: the full row, as in SV2.
pub const DEFAULT_NOTE_THICKNESS: f32 = 1.0;

/// Empty space above and below a note body, in points.
pub fn note_inset(row_height: f32) -> f32 {
    let bits = NOTE_THICKNESS.load(std::sync::atomic::Ordering::Relaxed);
    let thickness = if bits == 0 { DEFAULT_NOTE_THICKNESS } else { f32::from_bits(bits) };
    row_height * (1.0 - thickness.clamp(0.5, 1.0)) / 2.0
}

/// Corner radius for a note body: about a sixth of its height, matching SV2's
/// 6 px corners on a 36 px row, never below the old 2 px.
pub fn note_corner_radius(height: f32) -> u8 {
    (height / 6.0).round().clamp(2.0, 8.0) as u8
}

pub fn visible_note_rect(
    note: &Note,
    reference: &GroupRef,
    canvas: Rect,
    view: &Viewport,
    top_pitch: f32,
    row_height: f32,
) -> Option<Rect> {
    let (start, end) = reference.note_range(note)?;
    let y = canvas.top() + (top_pitch - (note.pitch + reference.pitch_offset) as f32) * row_height;
    let inset = note_inset(row_height);
    let rect = Rect::from_min_max(
        pos2(x_at(canvas, view, beats(start)), y + inset),
        pos2(x_at(canvas, view, beats(end)), y + row_height - inset),
    )
    .intersect(canvas);
    (rect.is_positive()).then_some(rect)
}

pub fn label_rect(group: Rect, canvas: Rect, width: f32) -> Option<Rect> {
    let width = width.min(group.width());
    let left = group.left().max(canvas.left()).min(group.right() - width);
    let tag = Rect::from_min_size(
        pos2(left, canvas.top() - 20.0),
        vec2(width, 20.0),
    );
    (tag.width() > 0.0 && tag.right() > canvas.left() && tag.left() < canvas.right())
        .then_some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_corner_radius_scales_with_height() {
        // SV2: about 6 px corners on a 36 px note, clamped to 2-8 px.
        assert_eq!(note_corner_radius(36.0), 6);
        assert_eq!(note_corner_radius(12.0), 2);
        assert_eq!(note_corner_radius(80.0), 8);
        assert_eq!(note_corner_radius(0.0), 2);
    }
}
