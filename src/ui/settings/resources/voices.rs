use super::layout::{FolderRow, RowAction, folder_row, section, text_button};
use crate::{app::App, i18n::t};
use eframe::egui::*;

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let can_rescan = !app.synthesis.library.is_refreshing() && app.synthesis.library.settings.has_databases();
    let (mut add, mut rescan) = (false, false);
    let open = section(ui, "voices", t("Voices"), true, |ui| {
        add = text_button(ui, t("+ Add Folder"), true);
        rescan = text_button(ui, t("Rescan"), can_rescan);
    });
    if add {
        crate::ui::voice_library::add_source(app, ui.ctx());
    }
    if rescan {
        app.synthesis.refresh_voices();
    }
    if !open {
        return;
    }
    let default = super::default_folder(app, ui, crate::synthesis::install::voices_root());
    let mut paths = app.synthesis.library.settings.voice_folders();
    let mut changed = false;
    let mut remove = None;
    for (index, path_entry) in paths.iter_mut().enumerate() {
        if default.as_deref() == Some(path_entry.as_path()) {
            continue;
        }
        match folder_row(ui, FolderRow::new(path_entry.as_path())) {
            Some(RowAction::Show) => super::reveal(app, path_entry.as_path()),
            Some(RowAction::Change) => {
                let spec = crate::dialogs::DialogSpec::new().directory(path_entry.as_path());
                app.pick_async(spec, crate::dialogs::PickMode::Folder, ui.ctx(), move |app, paths| {
                    if let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) {
                        let mut sources = app.synthesis.library.settings.voice_folders();
                        if let Some(slot) = sources.get_mut(index) {
                            *slot = path;
                            app.synthesis.set_voice_sources(sources);
                        }
                    }
                });
            }
            Some(RowAction::Remove) => remove = Some(index),
            None => {}
        }
    }
    if let Some(index) = remove {
        paths.remove(index);
        changed = true;
    }
    if changed {
        app.synthesis.set_voice_sources(paths);
    }
}
