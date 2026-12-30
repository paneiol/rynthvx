use super::{App, Entry, State, editing, start};
use eframe::egui::{Context, Event};

impl State {
    pub(super) fn shortcut_id(&self, entry: &Entry) -> Option<String> {
        if entry.panel || entry.error.is_some() {
            return None;
        }
        let relative = entry.path.strip_prefix(&self.root).ok()?.to_str()?;
        Some(format!("script:{}", relative.replace('\\', "/")))
    }

    pub(crate) fn shortcut_actions(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.entries.iter().filter_map(|entry| {
            let id = self.shortcut_id(entry)?;
            let name = if entry.category.is_empty() {
                entry.name.clone()
            } else {
                format!("{} / {}", entry.category, entry.name)
            };
            Some((id, name))
        })
    }
}

pub fn handle_shortcut(app: &mut App, ctx: &Context) -> bool {
    if editing(app) || app.scripts.entries.is_empty() {
        return false;
    }
    let selected = ctx.input_mut(|input| {
        let mut selected = None;
        input.events.retain(|event| {
            let Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = event
            else {
                return true;
            };
            let Some(path) = app.preferences.shortcuts.script_for_key(*key, *modifiers) else {
                return true;
            };
            let path = app.scripts.root.join(path);
            let entry = app
                .scripts
                .entries
                .iter()
                .find(|entry| !entry.panel && entry.error.is_none() && entry.path == path);
            if !*repeat && selected.is_none() {
                selected = entry.cloned();
            }
            entry.is_none()
        });
        selected
    });
    let Some(entry) = selected else { return false };
    let mut state = std::mem::take(&mut app.scripts);
    start(app, &mut state, &entry, ctx);
    app.scripts = state;
    true
}
