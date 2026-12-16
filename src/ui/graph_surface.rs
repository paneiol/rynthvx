use super::{icons::Icon, theme::*, timeline::GUTTER};
use eframe::egui::*;
pub fn canvas(
    ui: &mut Ui,
    rect: Rect,
    icon: Option<Icon>,
    id: impl std::hash::Hash + std::fmt::Debug,
) -> (Rect, Response) {
    let canvas = Rect::from_min_max(rect.min + vec2(GUTTER, 0.0), rect.max);
    ui.painter().rect_filled(rect, 0, PANEL());
    if let Some(icon) = icon {
        icon.paint(
            ui,
            Rect::from_center_size(
                pos2(rect.left() + GUTTER * 0.5, rect.top() + 16.0),
                vec2(18.0, 18.0),
            ),
            TEXT(),
        );
    }
    let response = ui.interact(canvas, ui.id().with(id), Sense::click_and_drag());
    (canvas, response)
}

// Capture the press before egui's drag threshold. This also handles a
// press and release delivered in one frame.
pub fn pencil_press(ui: &Ui, response: &Response, clip: Rect) -> Option<(PointerButton, Pos2)> {
    if !ui.is_enabled()
        || !(response.is_pointer_button_down_on()
            || response.clicked()
            || response.secondary_clicked()
            || response.drag_started())
    {
        return None;
    }
    ui.input(|input| {
        input.events.iter().find_map(|event| {
            let Event::PointerButton {
                pos,
                button,
                pressed: true,
                ..
            } = event
            else {
                return None;
            };
            (input.focused
                && clip.contains(*pos)
                && matches!(button, PointerButton::Primary | PointerButton::Secondary))
            .then_some((*button, *pos))
        })
    })
}

pub fn stroke_positions(ui: &Ui, active_button: PointerButton) -> Vec<Pos2> {
    ui.input(|input| {
        let mut positions = Vec::new();
        for event in &input.events {
            match event {
                Event::PointerButton {
                    button,
                    pos,
                    pressed,
                    ..
                } if *button == active_button => {
                    if *pressed {
                        positions.clear();
                    } else {
                        positions.push(*pos);
                        break;
                    }
                }
                Event::PointerMoved(pos) => positions.push(*pos),
                _ => {}
            }
        }
        positions
    })
}
