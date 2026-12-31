use eframe::egui::Modifiers;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WheelModifier {
    #[default]
    None,
    Control,
    Shift,
}
impl WheelModifier {
    pub fn matches(self, modifiers: Modifiers) -> bool {
        !modifiers.alt
            && match self {
                Self::None => !modifiers.ctrl && !modifiers.command && !modifiers.shift,
                Self::Control => modifiers.command && !modifiers.shift,
                Self::Shift => modifiers.shift && !modifiers.command,
            }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PastePosition {
    #[default]
    NotSet,
    Playhead,
    ScreenPosition,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupPaste {
    #[default]
    NotSet,
    Linked,
    Copies,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EraseBehavior {
    #[default]
    SetToZero,
    RemovePoints,
}

/// Where the piano-roll toolbar (tools, toggles, grid, zoom) sits in its panel.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolbarPosition {
    #[default]
    Top,
    Bottom,
}
impl ToolbarPosition {
    pub fn is_bottom(self) -> bool {
        self == Self::Bottom
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportCleanupHandling {
    #[default]
    AlwaysAsk,
    AlwaysCleanUp,
    KeepManual,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorPreferences {
    pub sv1_project_handling: rynthvx::storage::sv1_migration::Sv1ProjectHandling,
    pub import_overlap_handling: ImportCleanupHandling,
    pub musicxml_import_expression: bool,
    pub snap_playhead: bool,
    pub horizontal_navigation: WheelModifier,
    pub horizontal_scroll_speed: f32,
    pub horizontal_navigation_reversed: bool,
    pub horizontal_zoom: WheelModifier,
    pub horizontal_zoom_reversed: bool,
    pub vertical_navigation: WheelModifier,
    pub vertical_navigation_reversed: bool,
    pub two_dimensional_scroll: bool,
    pub paste_position: PastePosition,
    pub default_lyrics: String,
    pub default_rap: bool,
    pub reset_pitch_to_manual: bool,
    pub reset_pitch_from_manual: bool,
    pub play_note_tone: bool,
    pub show_instrument_note_names: bool,
    pub split_lyrics_by_spaces: bool,
    pub group_paste: GroupPaste,
    pub prevent_group_overlap_drag: bool,
    pub prevent_group_overlap_resize: bool,
    pub parameter_erase: EraseBehavior,
    pub auto_insert_anchor_points: bool,
    pub hide_points_freehand: bool,
    pub simplify_freehand_curves: bool,
    pub snap_points_to_zero: bool,
    pub automatic_language_detection: bool,
    pub toolbar_position: ToolbarPosition,
    /// Fraction of a piano row occupied by a note body (0.5..=1.0).
    pub note_thickness: f32,
    /// Corner radius of the piano keys in points (0..=8).
    pub key_radius: f32,
}
impl Default for EditorPreferences {
    fn default() -> Self {
        Self {
            sv1_project_handling: Default::default(),
            import_overlap_handling: Default::default(),
            musicxml_import_expression: true,
            snap_playhead: true,
            horizontal_navigation: WheelModifier::Shift,
            horizontal_scroll_speed: 1.0,
            horizontal_navigation_reversed: false,
            horizontal_zoom: WheelModifier::Control,
            horizontal_zoom_reversed: false,
            vertical_navigation: WheelModifier::None,
            vertical_navigation_reversed: false,
            two_dimensional_scroll: cfg!(target_os = "macos"),
            paste_position: PastePosition::NotSet,
            default_lyrics: "la".into(),
            default_rap: false,
            reset_pitch_to_manual: false,
            reset_pitch_from_manual: true,
            play_note_tone: false,
            show_instrument_note_names: true,
            split_lyrics_by_spaces: false,
            group_paste: GroupPaste::NotSet,
            prevent_group_overlap_drag: false,
            prevent_group_overlap_resize: false,
            parameter_erase: EraseBehavior::SetToZero,
            auto_insert_anchor_points: true,
            hide_points_freehand: true,
            simplify_freehand_curves: true,
            snap_points_to_zero: false,
            automatic_language_detection: false,
            toolbar_position: ToolbarPosition::Top,
            note_thickness: crate::ui::group_geometry::DEFAULT_NOTE_THICKNESS,
            key_radius: 2.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_wheel_follows_the_primary_modifier() {
        assert!(WheelModifier::Control.matches(Modifiers::COMMAND));
        assert!(!WheelModifier::Control.matches(Modifiers::NONE));
        assert!(!WheelModifier::Control.matches(Modifiers::CTRL));
        assert!(!WheelModifier::Control.matches(Modifiers::COMMAND.plus(Modifiers::SHIFT)));
        assert!(!WheelModifier::Control.matches(Modifiers::COMMAND.plus(Modifiers::ALT)));
    }

    #[test]
    fn wheel_modifiers_stay_mutually_exclusive() {
        assert!(WheelModifier::None.matches(Modifiers::NONE));
        assert!(WheelModifier::Shift.matches(Modifiers::SHIFT));
        assert!(!WheelModifier::None.matches(Modifiers::COMMAND));
        assert!(!WheelModifier::None.matches(Modifiers::CTRL));
        assert!(!WheelModifier::None.matches(Modifiers::SHIFT));
        assert!(!WheelModifier::Shift.matches(Modifiers::COMMAND.plus(Modifiers::SHIFT)));
    }
}
