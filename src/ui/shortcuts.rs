mod binding;
mod catalog;
pub(crate) use binding::Binding;
pub(crate) use catalog::{ALL, Shortcut};
use eframe::egui::{Context, Key, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Shortcuts(BTreeMap<String, Option<Binding>>);

impl Shortcuts {
    pub(crate) fn binding(&self, shortcut: &Shortcut) -> Option<Binding> {
        self.0
            .get(shortcut.id)
            .copied()
            .unwrap_or(shortcut.default)
    }
    pub(crate) fn script_binding(&self, id: &str) -> Option<Binding> {
        self.0.get(id).copied().flatten()
    }
    pub(crate) fn script_for_key(&self, key: Key, modifiers: Modifiers) -> Option<&str> {
        self.0.iter().find_map(|(id, binding)| {
            let path = id.strip_prefix("script:")?;
            binding.is_some_and(|value| value.matches(key, modifiers)).then_some(path)
        })
    }
    pub(crate) fn set(&mut self, id: &str, binding: Option<Binding>) {
        let default = ALL.iter().find(|item| item.id == id).and_then(|item| item.default);
        // Release a reused key if its previous script has been removed.
        self.0.retain(|key, value| !key.starts_with("script:") || *value != binding);
        if binding == default {
            self.0.remove(id);
        } else {
            self.0.insert(id.into(), binding);
        }
    }
    fn resolve(&self, key: Key, modifiers: Modifiers) -> Option<Binding> {
        let default = Binding::capture(key, modifiers);
        ALL.iter()
            .find(|shortcut| shortcut.default == Some(default))
            .map_or(Some(default), |shortcut| self.binding(shortcut))
    }
    pub(crate) fn consume(&self, ctx: &Context, key: Key, modifiers: Modifiers) -> bool {
        self.resolve(key, modifiers).is_some_and(|binding| {
            ctx.input_mut(|input| input.consume_key(binding.modifiers(), binding.key))
        })
    }
    pub(crate) fn consume_id(&self, ctx: &Context, id: &str) -> bool {
        ALL.iter()
            .find(|shortcut| shortcut.id == id)
            .and_then(|shortcut| self.binding(shortcut))
            .is_some_and(|binding| {
                ctx.input_mut(|input| input.consume_key(binding.modifiers(), binding.key))
            })
    }
    pub(crate) fn id_label(&self, id: &str) -> String {
        ALL.iter()
            .find(|shortcut| shortcut.id == id)
            .and_then(|shortcut| self.binding(shortcut))
            .map_or_else(String::new, Binding::label)
    }
    pub(crate) fn matches(
        &self,
        default_key: Key,
        default_modifiers: Modifiers,
        key: Key,
        modifiers: Modifiers,
    ) -> bool {
        self.resolve(default_key, default_modifiers)
            .is_some_and(|binding| binding.matches(key, modifiers))
    }
}

pub(crate) fn delete_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Backspace"
    } else {
        "Delete"
    }
}

/// Menu hints follow the same bindings used by the command handlers.
pub(crate) fn menu_label(ctx: &Context, text: &str) -> String {
    let normalized = text
        .replace('←', "ArrowLeft")
        .replace('→', "ArrowRight")
        .replace('↑', "ArrowUp")
        .replace('↓', "ArrowDown");
    let defaults = Shortcuts::default();
    let bindings = ctx
        .data(|data| data.get_temp::<Shortcuts>(eframe::egui::Id::new("shortcut-menu-bindings")))
        .unwrap_or(defaults);
    ALL.iter()
        .find(|shortcut| {
            shortcut
                .default
                .is_some_and(|binding| binding.label() == crate::ui::chrome::shortcut_text(&normalized))
        })
        .map(|shortcut| {
            bindings
                .binding(shortcut)
                .map_or_else(String::new, Binding::label)
        })
        .unwrap_or_else(|| crate::ui::chrome::shortcut_text(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shortcuts_are_unique_and_include_note_selection() {
        let mut seen = BTreeMap::new();
        for shortcut in ALL {
            if let Some(binding) = shortcut.default {
                let label = binding.label();
                if let Some(previous) = seen.insert(label.clone(), shortcut.id) {
                    panic!(
                        "{} and {} share the default shortcut {}",
                        previous, shortcut.id, label
                    );
                }
            }
        }
        for id in ["select-all-notes", "select-notes-before", "select-notes-after"] {
            assert!(
                ALL.iter()
                    .any(|shortcut| shortcut.id == id && shortcut.default.is_some()),
                "missing default binding for {id}"
            );
        }
    }
}
