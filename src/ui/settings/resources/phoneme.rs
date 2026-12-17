use super::layout::{FolderRow, RowAction, folder_row, section, text_button};
use crate::{app::App, i18n::t, synthesis::settings::DetectedPhonemeData};
use eframe::egui::*;

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let mut add = false;
    let open = section(ui, "phoneme-data", t("Phoneme Data"), true, |ui| {
        add = text_button(ui, t("+ Add Folder"), true);
    });
    let mut sources = app.synthesis.library.settings.phoneme_sources.clone();
    let mut changed = false;
    if add {
        let ctx = ui.ctx().clone();
        app.pick_async(
            crate::dialogs::DialogSpec::new(),
            crate::dialogs::PickMode::Folder,
            &ctx,
            |app, paths| {
                if let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) {
                    let mut sources = app.synthesis.library.settings.phoneme_sources.clone();
                    sources.push(path);
                    app.synthesis.set_phoneme_sources(sources);
                }
            },
        );
    }
    if open {
        let default = super::default_folder(app, ui, crate::synthesis::install::phonemes_root());
        let mut remove = None;
        for (index, source) in sources.iter_mut().enumerate() {
            if default.as_deref() == Some(source.as_path()) {
                continue;
            }
            let chips: Vec<&'static str> = DetectedPhonemeData::detect(source.as_path())
                .into_iter()
                .map(DetectedPhonemeData::label)
                .collect();
            let row = FolderRow {
                chips: &chips,
                warning: chips.is_empty().then_some("No phoneme data found"),
                ..FolderRow::new(source.as_path())
            };
            match folder_row(ui, row) {
                Some(RowAction::Show) => super::reveal(app, source.as_path()),
                Some(RowAction::Change) => {
                    let spec = crate::dialogs::DialogSpec::new().directory(source.as_path());
                    app.pick_async(spec, crate::dialogs::PickMode::Folder, ui.ctx(), move |app, paths| {
                        if let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) {
                            let mut sources = app.synthesis.library.settings.phoneme_sources.clone();
                            if let Some(slot) = sources.get_mut(index) {
                                *slot = path;
                                app.synthesis.set_phoneme_sources(sources);
                            }
                        }
                    });
                }
                Some(RowAction::Remove) => remove = Some(index),
                None => {}
            }
        }
        if let Some(index) = remove {
            sources.remove(index);
            changed = true;
        }
    }
    if changed {
        app.synthesis.set_phoneme_sources(sources);
    }
}
