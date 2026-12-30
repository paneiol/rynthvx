use super::WheelModifier;
use crate::{i18n, ui::theme};
use eframe::egui::*;

pub(super) struct Bar<'a> {
    ui: &'a Ui,
    cursor: Pos2,
    right: f32,
    show_shortcuts: bool,
    wheel: Option<Modifiers>,
}

impl<'a> Bar<'a> {
    pub fn new(ui: &'a Ui, status: &str, show_shortcuts: bool) -> Self {
        let rect = ui.max_rect();
        let bounds = ui.painter().text(
            rect.right_center(),
            Align2::RIGHT_CENTER,
            i18n::message(status),
            FontId::proportional(11.0),
            theme::MUTED(),
        );
        Self {
            ui,
            cursor: rect.left_center(),
            show_shortcuts,
            wheel: if show_shortcuts { wheel_gesture(ui) } else { None },
            right: bounds.left() - 12.0,
        }
    }

    pub fn message(&self, message: &str) {
        let mut clip = self.ui.max_rect();
        clip.max.x = self.right;
        self.ui.painter().with_clip_rect(clip).text(
            self.cursor,
            Align2::LEFT_CENTER,
            message,
            FontId::proportional(11.0),
            theme::MUTED(),
        );
    }

    pub fn context(&mut self, title: &str) {
        self.text(i18n::t(title), theme::TEXT());
        self.cursor.x += 20.0;
    }

    fn text(&mut self, text: &str, color: Color32) {
        if self.cursor.x >= self.right {
            return;
        }
        let mut clip = self.ui.max_rect();
        clip.max.x = self.right;
        let bounds = self.ui.painter().with_clip_rect(clip).text(
            self.cursor,
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(11.0),
            color,
        );
        self.cursor.x = bounds.right();
    }

    pub fn wheel(&mut self, modifier: WheelModifier, title: &str) {
        let keys: &[&str] = match modifier {
            WheelModifier::Control => if cfg!(target_os = "macos") {
                &["⌘", "Mouse Wheel"]
            } else {
                &["Ctrl", "Mouse Wheel"]
            },
            WheelModifier::Shift => &["Shift", "Mouse Wheel"],
            WheelModifier::None => &["Mouse Wheel"],
        };
        let active = self
            .wheel
            .is_some_and(|modifiers| modifier.matches(modifiers));
        self.draw_hint(keys, title, active);
    }

    pub fn hint(&mut self, keys: &[&str], title: &str) {
        self.draw_hint(keys, title, false);
    }

    fn draw_hint(&mut self, keys: &[&str], title: &str, wheel_active: bool) {
        if !self.show_shortcuts || keys.is_empty() || self.cursor.x >= self.right {
            return;
        }
        for (index, &key) in keys.iter().enumerate() {
            if index > 0 {
                self.text(" + ", theme::MUTED());
            }
            let down = if key == "Mouse Wheel" {
                wheel_active
            } else {
                self.ui.input(|input| pressed(input, key))
            };
            self.text(
                i18n::t(key),
                if down { theme::TEXT() } else { theme::MUTED() },
            );
        }
        if !title.is_empty() {
            self.text(&format!(": {}", i18n::t(title)), theme::MUTED());
        }
        self.cursor.x += 18.0;
    }
}

// Wheel detents arrive as individual events. Keep the last gesture lit
// between events, including the modifiers that were down when it occurred.
fn wheel_gesture(ui: &Ui) -> Option<Modifiers> {
    let id = Id::new("status-wheel-gesture");
    let (now, focused, event) = ui.input(|input| {
        let event = input.raw.events.iter().rev().find_map(|event| match event {
            Event::MouseWheel {
                delta, modifiers, ..
            } if *delta != Vec2::ZERO => Some(*modifiers),
            _ => None,
        });
        (input.time, input.focused, event)
    });
    let gesture = ui.data_mut(|data| {
        if !focused {
            data.remove::<(f64, Modifiers)>(id);
            return None;
        }
        if let Some(modifiers) = event {
            data.insert_temp(id, (now + 0.18, modifiers));
        }
        data.get_temp::<(f64, Modifiers)>(id)
    });
    let (until, modifiers) = gesture?;
    if until <= now {
        return None;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(until - now));
    Some(modifiers)
}

fn pressed(input: &InputState, key: &str) -> bool {
    if !input.focused {
        return false;
    }
    match key {
        "Ctrl" => input.modifiers.ctrl,
        "Shift" => input.modifiers.shift,
        "Alt" | "Opt" | "Option" => input.modifiers.alt,
        "Cmd" | "⌘" => input.modifiers.mac_cmd,
        "Drag" => input.pointer.primary_down() && input.pointer.is_decidedly_dragging(),
        "Double Click" => false,
        "Click" => input.pointer.primary_down() && !input.pointer.is_decidedly_dragging(),
        "Drag (middle button)" => input.pointer.button_down(PointerButton::Middle),
        "Drag (right button)" => input.pointer.secondary_down(),
        _ => Key::from_name(key).is_some_and(|key| input.key_down(key)),
    }
}
