//! Apple Pencil double-tap and squeeze commands.
//!
//! On iOS the native shim in `ios/RynthVX/Pencil.m` attaches a
//! `UIPencilInteraction` to the winit root view and forwards gesture kinds to
//! `rynthvx_ios_pencil_event`. Each gesture runs the action chosen in
//! Settings, using the same modal guard as keyboard shortcuts and native menu
//! commands. On other platforms this module only provides the persisted
//! settings type so preferences stay portable.

#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

use crate::{app::App, ui::piano::Tool};
use eframe::egui::Context;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Actions an Apple Pencil gesture can run. Kept deliberately small: each
/// entry is a discrete command that makes sense without a keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PencilAction {
    #[default]
    Off,
    Undo,
    Redo,
    PlayPause,
    ToggleEraser,
    SwitchTool,
    ToggleLoop,
    ToggleMetronome,
}

impl PencilAction {
    pub const ALL: [Self; 8] = [
        Self::Off,
        Self::Undo,
        Self::Redo,
        Self::PlayPause,
        Self::ToggleEraser,
        Self::SwitchTool,
        Self::ToggleLoop,
        Self::ToggleMetronome,
    ];

    /// Untranslated label used for settings rows and search.
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::PlayPause => "Play / Pause",
            Self::ToggleEraser => "Toggle Eraser",
            Self::SwitchTool => "Switch Tool",
            Self::ToggleLoop => "Loop Playback",
            Self::ToggleMetronome => "Metronome",
        }
    }
}

/// Native gesture kinds forwarded by `Pencil.m`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PencilGesture {
    DoubleTap = 0,
    Squeeze = 1,
}

impl PencilGesture {
    fn from_native(kind: i32) -> Option<Self> {
        match kind {
            0 => Some(Self::DoubleTap),
            1 => Some(Self::Squeeze),
            _ => None,
        }
    }
}

/// Maximum queued gestures kept if the UI thread has not polled yet. Only the
/// newest events are kept so a long background pause cannot replay a backlog.
const QUEUE_LIMIT: usize = 8;

fn push_event(queue: &mut VecDeque<u8>, kind: i32) -> bool {
    let Some(gesture) = PencilGesture::from_native(kind) else {
        return false;
    };
    while queue.len() >= QUEUE_LIMIT {
        queue.pop_front();
    }
    queue.push_back(gesture as u8);
    true
}

fn pop_event(queue: &mut VecDeque<u8>) -> Option<PencilGesture> {
    match queue.pop_front()? {
        0 => Some(PencilGesture::DoubleTap),
        1 => Some(PencilGesture::Squeeze),
        _ => None,
    }
}

/// Runs one configured action. Tool changes are ignored while a pointer drag
/// or lyric editor owns the piano roll, matching the keyboard handlers.
pub(crate) fn apply(app: &mut App, action: PencilAction) {
    match action {
        PencilAction::Off => {}
        PencilAction::Undo => app.editor.undo(),
        PencilAction::Redo => app.editor.redo(),
        PencilAction::PlayPause => {
            app.stop_midi_recording(true);
            if !app.plugin_requests_host_play_toggle() {
                app.editor.transport.toggle();
            }
        }
        PencilAction::ToggleEraser => toggle_eraser(app),
        PencilAction::SwitchTool => switch_tool(app),
        PencilAction::ToggleLoop => {
            app.editor.transport.looping = !app.editor.transport.looping;
            app.preferences.looping = app.editor.transport.looping;
            app.plugin_set_loop(app.editor.transport.looping);
        }
        PencilAction::ToggleMetronome => {
            let next = !app.synthesis.metronome_enabled();
            app.synthesis.set_metronome(next);
            app.preferences.metronome = next;
        }
    }
}

fn tool_change_allowed(app: &App) -> bool {
    app.gesture.is_none()
        && app.group_gesture.is_none()
        && app.audio_drag.is_none()
        && !app.editor.is_editing()
}

fn eraser_for(app: &App) -> Tool {
    if app.editor.current_track().is_instrument() && app.piano_tool.is_pitch() {
        Tool::PitchErase
    } else {
        Tool::NoteErase
    }
}

/// Select <-> draw within the active tool family; an eraser returns to the
/// select/edit counterpart.
fn alternate_tool(tool: Tool) -> Tool {
    match tool {
        Tool::NoteSelect => Tool::NoteDraw,
        Tool::Pan => Tool::NoteSelect,
        Tool::NoteDraw | Tool::NoteErase => Tool::NoteSelect,
        Tool::PitchAnchor => Tool::PitchDraw,
        Tool::PitchDraw | Tool::PitchErase => Tool::PitchAnchor,
    }
}

fn set_tool(app: &mut App, tool: Tool) {
    app.commit_lyric();
    if tool.is_pitch() {
        app.show_pitch = true;
        // Matches instrument_command / Alt+3: switching into a pitch tool
        // drops the note/control-point selection that the other mode owns.
        if app.editor.current_track().is_instrument() || tool == Tool::PitchAnchor {
            app.editor.selected.clear();
        }
    }
    app.piano_tool = tool;
    app.status.clear();
}

fn toggle_eraser(app: &mut App) {
    if !tool_change_allowed(app) {
        return;
    }
    if app.piano_tool.erasing() {
        let restore = app
            .pencil_previous_tool
            .take()
            .filter(|tool| !tool.erasing())
            .unwrap_or(if app.editor.current_track().is_instrument() && app.piano_tool.is_pitch() {
                Tool::PitchAnchor
            } else {
                Tool::NoteSelect
            });
        set_tool(app, restore);
    } else {
        let eraser = eraser_for(app);
        app.pencil_previous_tool = Some(app.piano_tool);
        set_tool(app, eraser);
    }
}

fn switch_tool(app: &mut App) {
    if !tool_change_allowed(app) {
        return;
    }
    set_tool(app, alternate_tool(app.piano_tool));
}

/// Poll native gestures and apply the configured actions. Non-iOS builds only
/// keep this type-checked.
pub(crate) fn update(app: &mut App, ctx: &Context) {
    #[cfg(target_os = "ios")]
    {
        native::register(ctx);
        for _ in 0..QUEUE_LIMIT {
            let Some(gesture) = native::take() else {
                break;
            };
            // Like native menu commands, discard gestures that arrived while
            // a modal owned input instead of deferring them.
            if !app.menu_commands_allowed(ctx) {
                continue;
            }
            let action = match gesture {
                PencilGesture::DoubleTap => app.preferences.pencil_double_tap,
                PencilGesture::Squeeze => app.preferences.pencil_squeeze,
            };
            apply(app, action);
        }
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (app, ctx);
    }
}

#[cfg(target_os = "ios")]
mod native {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    static QUEUE: OnceLock<Mutex<VecDeque<u8>>> = OnceLock::new();
    static CONTEXT: OnceLock<Mutex<Option<Context>>> = OnceLock::new();

    fn queue() -> &'static Mutex<VecDeque<u8>> {
        QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
    }

    pub(super) fn push(kind: i32) {
        let queued = {
            let mut queue = queue().lock().unwrap_or_else(|poison| poison.into_inner());
            push_event(&mut queue, kind)
        };
        if !queued {
            return;
        }
        if let Some(context) = CONTEXT
            .get()
            .and_then(|slot| slot.lock().ok())
            .and_then(|slot| (*slot).clone())
        {
            context.request_repaint();
        }
    }

    pub(super) fn register(ctx: &Context) {
        let slot = CONTEXT.get_or_init(|| Mutex::new(None));
        *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(ctx.clone());
    }

    pub(super) fn take() -> Option<PencilGesture> {
        let mut queue = queue().lock().unwrap_or_else(|poison| poison.into_inner());
        pop_event(&mut queue)
    }
}

/// Called by `Pencil.m` on the main thread: 0 = double-tap, 1 = squeeze.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_pencil_event(kind: i32) {
    native::push(kind);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_serialize_stably_and_default_off() {
        assert_eq!(PencilAction::default(), PencilAction::Off);
        for action in PencilAction::ALL {
            let json = serde_json::to_string(&action).unwrap();
            assert_eq!(serde_json::from_str::<PencilAction>(&json).unwrap(), action);
        }
        assert_eq!(serde_json::to_string(&PencilAction::ToggleEraser).unwrap(), "\"toggle_eraser\"");
    }

    #[test]
    fn engine_events_are_bounded_and_ignore_unknown_kinds() {
        let mut queue = VecDeque::new();
        assert!(!push_event(&mut queue, 9));
        assert!(!push_event(&mut queue, -1));
        for index in 0..(QUEUE_LIMIT + 4) {
            assert!(push_event(&mut queue, (index % 2) as i32));
        }
        assert_eq!(queue.len(), QUEUE_LIMIT);
        // The oldest entries were dropped, newest events survive in order.
        assert_eq!(pop_event(&mut queue), Some(PencilGesture::DoubleTap));
        assert_eq!(queue.len(), QUEUE_LIMIT - 1);
    }

    #[test]
    fn alternate_tool_toggles_select_and_draw() {
        assert_eq!(alternate_tool(Tool::NoteSelect), Tool::NoteDraw);
        assert_eq!(alternate_tool(Tool::NoteDraw), Tool::NoteSelect);
        assert_eq!(alternate_tool(Tool::NoteErase), Tool::NoteSelect);
        assert_eq!(alternate_tool(Tool::Pan), Tool::NoteSelect);
        assert_eq!(alternate_tool(Tool::PitchAnchor), Tool::PitchDraw);
        assert_eq!(alternate_tool(Tool::PitchDraw), Tool::PitchAnchor);
        assert_eq!(alternate_tool(Tool::PitchErase), Tool::PitchAnchor);
    }
}
