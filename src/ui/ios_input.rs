//! iPadOS pointer (mouse/trackpad) and hardware keyboard bridge.
//!
//! Vendored winit 0.30.13 on iOS only forwards `UITouch` (primary pointer) and
//! `UIKeyInput` (`insertText:` / `deleteBackward`). The native shim in
//! `ios/RynthVX/Input.m` attaches UIKit recognizers and key-press forwarding
//! to winit's `WinitUIView` and pushes normalized events here:
//! - hover movement (`PointerMoved`)
//! - mouse-wheel / two-finger trackpad scroll (`MouseWheel`)
//! - trackpad pinch zoom (`Zoom`)
//! - secondary / right mouse button press & release (`PointerButton::Secondary`)
//! - hardware keyboard `UIPress` events mapped from USB HID usage codes
//!   (`Key` with full Shift/Ctrl/Alt/Cmd modifiers)
//!
//! On other platforms this module only hosts the queue and tests so it stays
//! compiled and verified locally.

#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

use eframe::egui::{self, Context, Event, Key, Modifiers, MouseWheelUnit, PointerButton, RawInput, pos2, vec2};
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

/// Modifier bitmask shared with `ios/RynthVX/Input.m`.
pub const MOD_SHIFT: u32 = 1 << 0;
pub const MOD_CTRL: u32 = 1 << 1;
pub const MOD_ALT: u32 = 1 << 2;
pub const MOD_COMMAND: u32 = 1 << 3;

/// Maximum queued events if the UI thread has not polled yet.
const QUEUE_LIMIT: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum QueuedEvent {
    Hover {
        x: f32,
        y: f32,
        modifiers: u32,
    },
    Scroll {
        dx: f32,
        dy: f32,
        modifiers: u32,
    },
    Zoom {
        delta: f32,
        modifiers: u32,
    },
    SecondaryButton {
        x: f32,
        y: f32,
        pressed: bool,
        modifiers: u32,
    },
    Key {
        hid_usage: i32,
        pressed: bool,
        repeat: bool,
        modifiers: u32,
    },
    Modifiers(u32),
}

fn decode_modifiers(bits: u32) -> Modifiers {
    let command = (bits & MOD_COMMAND) != 0;
    let ctrl = (bits & MOD_CTRL) != 0;
    Modifiers {
        alt: (bits & MOD_ALT) != 0,
        ctrl,
        shift: (bits & MOD_SHIFT) != 0,
        mac_cmd: command,
        command: command || ctrl,
    }
}

/// Maps USB HID Keyboard/Keypad usage page (0x07) codes reported by
/// `UIKey.keyCode` (`UIKeyboardHIDUsage`) to `egui::Key`.
pub(crate) fn hid_usage_to_egui_key(usage: i32) -> Option<Key> {
    Some(match usage {
        // Letters A..Z (0x04..=0x1D)
        0x04 => Key::A,
        0x05 => Key::B,
        0x06 => Key::C,
        0x07 => Key::D,
        0x08 => Key::E,
        0x09 => Key::F,
        0x0A => Key::G,
        0x0B => Key::H,
        0x0C => Key::I,
        0x0D => Key::J,
        0x0E => Key::K,
        0x0F => Key::L,
        0x10 => Key::M,
        0x11 => Key::N,
        0x12 => Key::O,
        0x13 => Key::P,
        0x14 => Key::Q,
        0x15 => Key::R,
        0x16 => Key::S,
        0x17 => Key::T,
        0x18 => Key::U,
        0x19 => Key::V,
        0x1A => Key::W,
        0x1B => Key::X,
        0x1C => Key::Y,
        0x1D => Key::Z,
        // Digits 1..9, 0 (0x1E..=0x27)
        0x1E => Key::Num1,
        0x1F => Key::Num2,
        0x20 => Key::Num3,
        0x21 => Key::Num4,
        0x22 => Key::Num5,
        0x23 => Key::Num6,
        0x24 => Key::Num7,
        0x25 => Key::Num8,
        0x26 => Key::Num9,
        0x27 => Key::Num0,
        // Editing / navigation / control
        0x28 | 0x58 => Key::Enter,
        0x29 => Key::Escape,
        0x2A => Key::Backspace,
        0x2B => Key::Tab,
        0x2C => Key::Space,
        0x2D => Key::Minus,
        0x2E => Key::Equals,
        0x2F => Key::OpenBracket,
        0x30 => Key::CloseBracket,
        0x31 => Key::Backslash,
        0x33 => Key::Semicolon,
        0x34 => Key::Quote,
        0x35 => Key::Backtick,
        0x36 => Key::Comma,
        0x37 => Key::Period,
        0x38 => Key::Slash,
        // Function keys F1..F12 (0x3A..=0x45)
        0x3A => Key::F1,
        0x3B => Key::F2,
        0x3C => Key::F3,
        0x3D => Key::F4,
        0x3E => Key::F5,
        0x3F => Key::F6,
        0x40 => Key::F7,
        0x41 => Key::F8,
        0x42 => Key::F9,
        0x43 => Key::F10,
        0x44 => Key::F11,
        0x45 => Key::F12,
        // Navigation cluster
        0x4A => Key::Home,
        0x4B => Key::PageUp,
        0x4C => Key::Delete,
        0x4D => Key::End,
        0x4E => Key::PageDown,
        0x4F => Key::ArrowRight,
        0x50 => Key::ArrowLeft,
        0x51 => Key::ArrowDown,
        0x52 => Key::ArrowUp,
        // Keypad operators
        0x54 => Key::Slash,
        0x56 => Key::Minus,
        0x57 => Key::Plus,
        0x67 => Key::Equals,
        _ => return None,
    })
}

fn push_event(queue: &mut VecDeque<QueuedEvent>, event: QueuedEvent) {
    while queue.len() >= QUEUE_LIMIT {
        queue.pop_front();
    }
    queue.push_back(event);
}

/// Returns true when a hardware Cmd/Ctrl+V was seen; the caller must then
/// request a paste because egui-winit never sees these injected key events.
fn drain_into_raw_input(queue: &mut VecDeque<QueuedEvent>, raw_input: &mut RawInput) -> bool {
    let mut paste_requested = false;
    while let Some(item) = queue.pop_front() {
        match item {
            QueuedEvent::Hover { x, y, modifiers: _ } => {
                if x.is_finite() && y.is_finite() {
                    raw_input.events.push(Event::PointerMoved(pos2(x, y)));
                }
            }
            QueuedEvent::Scroll { dx, dy, modifiers } => {
                if dx.is_finite() && dy.is_finite() && (dx != 0.0 || dy != 0.0) {
                    let mods = decode_modifiers(modifiers);
                    raw_input.events.push(Event::MouseWheel {
                        unit: MouseWheelUnit::Point,
                        delta: vec2(dx, dy),
                        modifiers: mods,
                        phase: egui::TouchPhase::Move,
                    });
                }
            }
            QueuedEvent::Zoom { delta, modifiers: _ } => {
                if delta.is_finite() && delta > 0.0 {
                    raw_input.events.push(Event::Zoom(delta));
                }
            }
            QueuedEvent::SecondaryButton {
                x,
                y,
                pressed,
                modifiers,
            } => {
                if x.is_finite() && y.is_finite() {
                    let pos = pos2(x, y);
                    let mods = decode_modifiers(modifiers);
                    raw_input.events.push(Event::PointerMoved(pos));
                    raw_input.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Secondary,
                        pressed,
                        modifiers: mods,
                    });
                }
            }
            QueuedEvent::Key {
                hid_usage,
                pressed,
                repeat,
                modifiers,
            } => {
                let mods = decode_modifiers(modifiers);
                if let Some(key) = hid_usage_to_egui_key(hid_usage) {
                    if pressed && mods.command && !mods.alt && !mods.shift {
                        match key {
                            Key::C => {
                                raw_input.events.push(Event::Copy);
                                continue;
                            }
                            Key::X => {
                                raw_input.events.push(Event::Cut);
                                continue;
                            }
                            Key::V => {
                                paste_requested = true;
                                continue;
                            }
                            _ => {}
                        }
                    }
                    raw_input.events.push(Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed,
                        repeat,
                        modifiers: mods,
                    });
                }
            }
            QueuedEvent::Modifiers(_) => {}
        }
    }
    paste_requested
}

fn queue() -> &'static Mutex<VecDeque<QueuedEvent>> {
    static QUEUE: OnceLock<Mutex<VecDeque<QueuedEvent>>> = OnceLock::new();
    QUEUE.get_or_init(Default::default)
}

fn wake_slot() -> &'static Mutex<Option<Context>> {
    static WAKE: OnceLock<Mutex<Option<Context>>> = OnceLock::new();
    WAKE.get_or_init(Default::default)
}

/// Stores the active egui `Context` so incoming native events request a frame
/// immediately rather than waiting for an unrelated touch or timer.
pub fn register_context(ctx: &Context) {
    if let Ok(mut slot) = wake_slot().lock() {
        *slot = Some(ctx.clone());
    }
}

fn enqueue(event: QueuedEvent) {
    if let Ok(mut q) = queue().lock() {
        push_event(&mut q, event);
    }
    if let Ok(slot) = wake_slot().lock()
        && let Some(ctx) = slot.as_ref()
    {
        ctx.request_repaint();
    }
}

/// Drains queued iPadOS pointer and keyboard events into `raw_input`.
/// Called from `eframe::App::raw_input_hook`.
pub fn apply_raw_input(ctx: &Context, raw_input: &mut RawInput) {
    let mut paste = false;
    if let Ok(mut q) = queue().lock()
        && !q.is_empty()
    {
        paste = drain_into_raw_input(&mut q, raw_input);
    }
    if paste {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_pointer_hover(x: f32, y: f32, modifiers: u32) {
    enqueue(QueuedEvent::Hover { x, y, modifiers });
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_pointer_scroll(dx: f32, dy: f32, modifiers: u32) {
    enqueue(QueuedEvent::Scroll { dx, dy, modifiers });
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_pointer_zoom(delta: f32, modifiers: u32) {
    enqueue(QueuedEvent::Zoom { delta, modifiers });
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_pointer_secondary(x: f32, y: f32, pressed: i32, modifiers: u32) {
    enqueue(QueuedEvent::SecondaryButton {
        x,
        y,
        pressed: pressed != 0,
        modifiers,
    });
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_key_event(hid_usage: i32, pressed: i32, repeat: i32, modifiers: u32) {
    enqueue(QueuedEvent::Key {
        hid_usage,
        pressed: pressed != 0,
        repeat: repeat != 0,
        modifiers,
    });
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_set_modifiers(modifiers: u32) {
    enqueue(QueuedEvent::Modifiers(modifiers));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hid_usage_maps_letters_digits_navigation_and_function_keys() {
        assert_eq!(hid_usage_to_egui_key(0x04), Some(Key::A));
        assert_eq!(hid_usage_to_egui_key(0x1D), Some(Key::Z));
        assert_eq!(hid_usage_to_egui_key(0x1E), Some(Key::Num1));
        assert_eq!(hid_usage_to_egui_key(0x27), Some(Key::Num0));
        assert_eq!(hid_usage_to_egui_key(0x2C), Some(Key::Space));
        assert_eq!(hid_usage_to_egui_key(0x28), Some(Key::Enter));
        assert_eq!(hid_usage_to_egui_key(0x29), Some(Key::Escape));
        assert_eq!(hid_usage_to_egui_key(0x2A), Some(Key::Backspace));
        assert_eq!(hid_usage_to_egui_key(0x4C), Some(Key::Delete));
        assert_eq!(hid_usage_to_egui_key(0x4F), Some(Key::ArrowRight));
        assert_eq!(hid_usage_to_egui_key(0x50), Some(Key::ArrowLeft));
        assert_eq!(hid_usage_to_egui_key(0x51), Some(Key::ArrowDown));
        assert_eq!(hid_usage_to_egui_key(0x52), Some(Key::ArrowUp));
        assert_eq!(hid_usage_to_egui_key(0x3A), Some(Key::F1));
        assert_eq!(hid_usage_to_egui_key(0x45), Some(Key::F12));
        assert_eq!(hid_usage_to_egui_key(0xFFFF), None);
    }

    #[test]
    fn modifiers_decode_command_and_ctrl_correctly() {
        let cmd = decode_modifiers(MOD_COMMAND | MOD_SHIFT);
        assert!(cmd.command && cmd.mac_cmd && cmd.shift && !cmd.ctrl && !cmd.alt);

        let ctrl = decode_modifiers(MOD_CTRL | MOD_ALT);
        assert!(ctrl.command && ctrl.ctrl && ctrl.alt && !ctrl.mac_cmd && !ctrl.shift);
    }

    #[test]
    fn drain_injects_hover_scroll_secondary_and_key_events() {
        let mut q = VecDeque::new();
        push_event(&mut q, QueuedEvent::Hover { x: 10.0, y: 20.0, modifiers: 0 });
        push_event(&mut q, QueuedEvent::Scroll { dx: -5.0, dy: 12.0, modifiers: MOD_SHIFT });
        push_event(
            &mut q,
            QueuedEvent::SecondaryButton { x: 30.0, y: 40.0, pressed: true, modifiers: 0 },
        );
        push_event(
            &mut q,
            QueuedEvent::Key {
                hid_usage: 0x1D, // Z
                pressed: true,
                repeat: false,
                modifiers: MOD_COMMAND,
            },
        );
        let mut raw = RawInput::default();
        drain_into_raw_input(&mut q, &mut raw);
        assert!(q.is_empty());
        assert_eq!(raw.events.len(), 5);
        assert!(matches!(raw.events[0], Event::PointerMoved(p) if p == pos2(10.0, 20.0)));
        assert!(matches!(raw.events[1], Event::MouseWheel { delta, .. } if delta == vec2(-5.0, 12.0)));
        assert!(matches!(raw.events[2], Event::PointerMoved(p) if p == pos2(30.0, 40.0)));
        assert!(matches!(
            raw.events[3],
            Event::PointerButton { button: PointerButton::Secondary, pressed: true, .. }
        ));
        assert!(matches!(
            raw.events[4],
            Event::Key { key: Key::Z, pressed: true, repeat: false, modifiers, .. } if modifiers.command
        ));
    }

    #[test]
    fn queue_is_bounded_and_drops_oldest() {
        let mut q = VecDeque::new();
        for i in 0..(QUEUE_LIMIT + 10) {
            push_event(&mut q, QueuedEvent::Modifiers(i as u32));
        }
        assert_eq!(q.len(), QUEUE_LIMIT);
        assert_eq!(q.front(), Some(&QueuedEvent::Modifiers(10)));
    }
}
