mod paint;

use super::{control_hints, piano::Tool, settings::WheelModifier, shortcuts};
use crate::app::App;
use eframe::egui::*;

#[derive(Clone, Copy)]
pub(super) enum Target {
    Piano(Tool),
    Note { resize: bool },
    Arrangement,
    Phonemes,
    Group { resize: bool },
    Parameter { points: bool },
    Dynamics { drawing: bool },
}

pub(crate) fn begin_frame(ui: &Ui) {
    ui.data_mut(|data| data.remove::<Target>(Id::new("status-target")));
}

pub(super) fn target(ui: &Ui, target: Target) {
    ui.data_mut(|data| data.insert_temp(Id::new("status-target"), target));
}

pub(crate) fn show(app: &App, ui: &mut Ui) {
    let mut bar = paint::Bar::new(ui, super::synthesis::status(app), app.preferences.show_shortcuts);
    let hovered = ui.data(|data| data.get_temp::<Target>(Id::new("status-target")));
    let pan = app.view_pan.target();
    let hovered = match pan {
        Some(super::view_pan::Target::Piano) => Some(Target::Piano(app.piano_tool)),
        Some(super::view_pan::Target::Arrangement) => Some(Target::Arrangement),
        Some(super::view_pan::Target::Phonemes) => Some(Target::Phonemes),
        Some(super::view_pan::Target::Parameter(_)) => Some(Target::Parameter { points: false }),
        Some(super::view_pan::Target::InstrumentDynamics) => {
            bar.context("Dynamics");
            bar.hint(&["Drag (middle button)"], "Pan");
            return;
        }
        None => hovered,
    };
    if pan.is_none()
        && let Some(hint) = control_hints::hovered_control(ui.ctx())
    {
        bar.context(hint.title);
        if !hint.shortcut.is_empty() {
            let shortcut = shortcuts::menu_label(ui.ctx(), hint.shortcut);
            if !shortcut.is_empty() {
                bar.hint(&shortcut.split('+').map(str::trim).collect::<Vec<_>>(), "");
            }
        }
    } else if let Some(target) = hovered {
        bar.context(match target {
            Target::Piano(_) => "Piano Roll",
            Target::Note { .. } => "Note",
            Target::Arrangement => "Arrangement",
            Target::Group { .. } => "Group",
            Target::Parameter { .. } => "Parameters",
            Target::Dynamics { .. } => "Dynamics",
            Target::Phonemes => "Phoneme Timing",
        });
        let editor = &app.preferences.editor;
        bar.wheel(editor.horizontal_navigation, "Horizontal Navigation");
        bar.wheel(editor.horizontal_zoom, "Horizontal Zooming");
        if matches!(
            target,
            Target::Piano(_) | Target::Note { .. } | Target::Arrangement | Target::Group { .. }
        ) {
            bar.wheel(editor.vertical_navigation, "Vertical Navigation");
        }
        bar.hint(&["Drag (middle button)"], "Pan");
        if pan.is_some() {
            return;
        }
        actions(&mut bar, target, app);
    } else if !app.status.is_empty() {
        bar.message(&crate::i18n::message(&app.status));
        return;
    }
    for id in ["undo", "redo", "delete", "play", "stop"] {
        if let Some(action) = shortcuts::ALL.iter().find(|action| action.id == id)
            && let Some(binding) = app.preferences.shortcuts.binding(action)
        {
            bar.hint(
                &binding.label().split('+').collect::<Vec<_>>(),
                action.label,
            );
        }
    }
}

fn actions(bar: &mut paint::Bar, target: Target, app: &App) {
    match target {
        Target::Phonemes => {}
        Target::Piano(Tool::NoteSelect) => {
            bar.hint(&["Double Click"], "Create Notes");
            bar.hint(&["Drag"], "Select Notes");
            bar.hint(&["Ctrl", "Drag"], "Draw Notes");
        }
        Target::Piano(Tool::Pan) => bar.hint(&["Drag"], "Pan the Piano Roll"),
        Target::Piano(Tool::NoteErase) => bar.hint(&["Drag"], "Delete Note"),
        Target::Piano(Tool::PitchErase) => bar.hint(&["Drag"], "Erase Freehand Pitch"),
        Target::Piano(Tool::NoteDraw) => {
            bar.hint(&["Drag"], "Draw Notes");
            bar.hint(&["Double Click"], "Create Notes");
        }
        Target::Piano(Tool::PitchDraw) => {
            bar.hint(&["Drag"], "Freehand Pitch");
            bar.hint(&["Drag (right button)"], "Erase Freehand Pitch");
        }
        Target::Piano(Tool::PitchAnchor) => {
            bar.hint(&["Double Click"], "Create Anchor Points");
            bar.hint(&["Drag"], "Selection Tool");
        }
        Target::Note { resize: true } => {
            bar.hint(&["Drag"], "Resize the note");
            bar.hint(&["Ctrl", "Alt", "Drag"], "Resize without snapping");
        }
        Target::Note { resize: false } => {
            bar.hint(&["Drag"], "Move Notes");
            if !app.editor.current_track().is_instrument() {
                bar.hint(&["Double Click"], "Edit Lyrics");
            }
            bar.hint(&["Alt", "Drag"], "Duplicate Notes");
            bar.hint(&["Shift", "Click"], "Select Notes");
        }
        Target::Group { resize: true } => bar.hint(&["Drag"], "Resize the group"),
        Target::Group { resize: false } => {
            bar.hint(&["Drag"], "Move the group");
            bar.hint(&["Double Click"], "Rename Note Group");
        }
        Target::Arrangement => bar.hint(&["Double Click"], "Insert New Group"),
        Target::Dynamics { drawing: false } => {
            bar.hint(&["Double Click"], "Add a control point");
            bar.hint(&["Drag"], "Area-select notes and points");
            bar.hint(&["Ctrl", "Drag"], "Draw the dynamics curve");
        }
        Target::Dynamics { drawing: true } if app.piano_tool.erasing() => {
            bar.hint(&["Drag"], "Erase the dynamics curve");
        }
        Target::Dynamics { drawing: true } => {
            bar.hint(&["Drag"], "Draw the dynamics curve");
            if super::instruments::lanes::pencil_selected(app) {
                bar.hint(&["Drag (right button)"], "Erase the dynamics curve");
            }
        }
        Target::Parameter { points: false } if app.editor.current_track().is_instrument() => {
            if app.piano_tool.erasing() {
                bar.hint(&["Drag"], "Reset value to default");
            } else {
                bar.hint(&["Drag"], "Draw a curve");
                if super::instruments::lanes::pencil_selected(app) {
                    bar.hint(&["Drag (right button)"], "Reset value to default");
                }
            }
        }
        Target::Parameter { points: true } => bar.hint(&["Click"], "Create a control point"),
        Target::Parameter { points: false } => bar.hint(&["Drag"], "Draw Parameter Curve"),
    }
}
