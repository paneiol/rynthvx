mod layout;
use crate::{
    app::App,
    ui::shortcuts::{self, Binding},
};
use eframe::egui::*;

#[derive(Clone, Default)]
struct State {
    search: String,
    capture: Option<String>,
    error: Option<String>,
    last_frame: u64,
}

fn action_name(app: &App, shortcut: &shortcuts::Shortcut) -> &'static str {
    let label = if app.editor.current_track().is_instrument() {
        match shortcut.id {
            "select-tool" => "Notes Mode",
            "draw-tool" => "Pitch Mode",
            "anchor-tool" => "Edit Tool",
            "pitch-tool" => "Pencil Tool",
            _ => shortcut.label,
        }
    } else {
        shortcut.label
    };
    crate::i18n::t(label)
}

fn state_id(global: bool) -> Id {
    Id::new(("shortcut-settings", global))
}

pub(super) fn capturing(ctx: &Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    [false, true].into_iter().any(|global| {
        ctx.data(|data| data.get_temp::<State>(state_id(global)))
            .is_some_and(|state| state.last_frame + 1 == frame && state.capture.is_some())
    })
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let global = super::search::active(ui);
    let id = state_id(global);
    let mut state = ui
        .ctx()
        .data(|data| data.get_temp::<State>(id))
        .unwrap_or_default();
    let frame = ui.ctx().cumulative_frame_nr();
    if state.last_frame + 1 < frame {
        state.capture = None;
    }
    state.last_frame = frame;
    layout::style(ui);
    if !global && layout::header(ui, &mut state.search) {
        app.preferences.shortcuts = Default::default();
        state.capture = None;
        state.error = None;
    }
    if ui.input(|i| i.pointer.any_pressed()) {
        state.capture = None;
        state.error = None;
    }
    let mut actions = actions(app);
    capture(app, ui, &mut state, &mut actions);
    if let Some(error) = &state.error {
        ui.colored_label(Color32::LIGHT_RED, error);
    }
    let query = state.search.to_lowercase();
    let mut category = "";
    let mut shown = false;
    for action in &actions {
        let label = action.binding.map_or_else(|| crate::i18n::t("Unassigned").into(), Binding::label);
        let name = action.name.as_str();
        let group = crate::i18n::t(action.category);
        if global && !super::search::include(ui, &[name, group, &label]) {
            continue;
        }
        if !query.is_empty()
            && !format!("{group} {name} {label}")
                .to_lowercase()
                .contains(&query)
        {
            continue;
        }
        shown = true;
        if category != action.category {
            layout::section(ui, group, category.is_empty());
            category = action.category;
        }
        let capturing = state.capture.as_deref() == Some(action.id.as_str());
        let held = ui.input(|input| input.modifiers);
        let button_label = if !capturing {
            label
        } else if held.any() {
            Binding::modifier_label(held)
        } else {
            crate::i18n::t("Press a Shortcut…").into()
        };
        let row = layout::row(ui, name, &button_label, true);
        let help = crate::i18n::t(
            "Click to record a shortcut. Press Backspace to clear it or Escape to cancel.",
        );
        let help = if cfg!(target_os = "macos") {
            help.replace("Backspace", "Fn+Delete")
        } else {
            help.to_owned()
        };
        let row = if let Some(path) = action.id.strip_prefix("script:") {
            row.on_hover_text(format!("{path}\n{help}"))
        } else {
            row.on_hover_text(help)
        };
        if row.clicked() {
            state.capture = Some(action.id.clone());
            state.error = None;
        }
    }
    let fixed = [
        ("Copy / Cut / Paste", "Ctrl+C / Ctrl+X / Ctrl+V"),
        ("Cancel / Unselect", "Esc"),
        ("Create Notes / Edit Lyrics", "Double Click"),
        ("Pan View", "Drag (middle button)"),
    ];
    let mut heading = false;
    for (name, keys) in fixed {
        let name = crate::i18n::t(name);
        let keys = crate::ui::chrome::shortcut_text(keys);
        if global
            && !super::search::include(
                ui,
                &[name, &keys, crate::i18n::t("System Shortcuts and Gestures")],
            )
        {
            continue;
        }
        if !query.is_empty() && !format!("{name} {keys}").to_lowercase().contains(&query) {
            continue;
        }
        shown = true;
        if !heading {
            layout::section(
                ui,
                crate::i18n::t("System Shortcuts and Gestures"),
                category.is_empty(),
            );
            heading = true;
        }
        layout::row(ui, name, &keys, false);
    }
    pencil_section(
        app,
        ui,
        global,
        &query,
        &mut shown,
        category.is_empty() && !heading,
    );
    if !shown && !global {
        ui.weak(crate::i18n::t("No Matching Shortcuts"));
    }
    ui.ctx().data_mut(|data| data.insert_temp(id, state));
}

/// Apple Pencil double-tap and squeeze assignments. The rows only appear on
/// iOS; the function itself compiles on every target so desktop builds check
/// the layout types as well.
fn pencil_section(
    app: &mut App,
    ui: &mut Ui,
    global: bool,
    query: &str,
    shown: &mut bool,
    first: bool,
) {
    if !cfg!(target_os = "ios") {
        return;
    }
    let group = crate::i18n::t("Apple Pencil");
    let rows = [
        (
            "Double Tap",
            "pencil-double-tap-action",
            "Double-tap Apple Pencil (2nd generation or later).",
        ),
        ("Squeeze", "pencil-squeeze-action", "Squeeze Apple Pencil Pro."),
    ];
    let mut heading = false;
    for (index, (name, id, hint)) in rows.into_iter().enumerate() {
        let value = if index == 0 {
            &mut app.preferences.pencil_double_tap
        } else {
            &mut app.preferences.pencil_squeeze
        };
        let name = crate::i18n::t(name);
        let hint = crate::i18n::t(hint);
        let action = crate::i18n::t(value.label());
        if global && !super::search::include(ui, &[name, hint, group, action]) {
            continue;
        }
        if !query.is_empty()
            && !format!("{group} {name} {action} {hint}")
                .to_lowercase()
                .contains(query)
        {
            continue;
        }
        *shown = true;
        if !heading {
            layout::section(ui, group, first);
            heading = true;
        }
        layout::action_row(ui, name, hint, id, value);
    }
}

struct Action {
    id: String,
    name: String,
    category: &'static str,
    binding: Option<Binding>,
}

fn actions(app: &App) -> Vec<Action> {
    let bindings = &app.preferences.shortcuts;
    let commands = shortcuts::ALL.iter().map(|shortcut| Action {
        id: shortcut.id.into(),
        name: action_name(app, shortcut).into(),
        category: shortcut.category,
        binding: bindings.binding(shortcut),
    });
    let scripts = app.scripts.shortcut_actions().map(|(id, name)| Action {
        binding: bindings.script_binding(&id),
        id,
        name,
        category: "Launch Scripts",
    });
    commands.chain(scripts).collect()
}

fn clear_key() -> Key {
    if cfg!(target_os = "macos") {
        Key::Delete
    } else {
        Key::Backspace
    }
}

fn capture(app: &mut App, ui: &Ui, state: &mut State, actions: &mut [Action]) {
    let Some(id) = state.capture.as_deref() else {
        return;
    };
    let pressed = ui.input_mut(|input| {
        let key = input.events.iter().find_map(|event| match event {
            Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat: false,
                ..
            } if !Binding::is_modifier(*key) => Some((*key, *modifiers)),
            _ => None,
        });
        if key.is_some() {
            input
                .events
                .retain(|event| !matches!(event, Event::Key { .. } | Event::Text(_)));
        }
        key
    });
    if let Some((key, modifiers)) = pressed {
        if key == Key::Escape {
            state.capture = None;
            return;
        }
        if matches!(key, Key::C | Key::X | Key::V) && modifiers.command {
            state.error = Some(
                crate::i18n::t("Copy, Cut and Paste use the system clipboard shortcuts.").into(),
            );
            return;
        }
        let binding = (key != clear_key()).then(|| Binding::capture(key, modifiers));
        if binding.is_some()
            && let Some(conflict) = actions.iter().find(|item| item.id != id && item.binding == binding)
        {
            state.error = Some(crate::lformat!(
                "This shortcut is already assigned to {}.",
                conflict.name
            ));
            return;
        }
        if let Some(action) = actions.iter_mut().find(|item| item.id == id) {
            app.preferences.shortcuts.set(id, binding);
            action.binding = binding;
        }
        state.capture = None;
        state.error = None;
    }
}
