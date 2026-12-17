use super::layout::{FolderRow, RowAction, folder_row, section, text_button};
use crate::{app::App, i18n::t};
use eframe::egui::*;
use std::path::{Path, PathBuf};

/// User-selected model sources share one list. Automatic pitch discovery stays implicit.
pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let scanning = app.synthesis.library.scanning_dictionaries();
    let (mut add_file, mut add_folder, mut rescan) = (false, false, false);
    let open = section(
        ui,
        "pronunciation-models",
        t("Pronunciation Models"),
        true,
        |ui| {
            rescan = text_button(ui, t("Rescan"), !scanning);
            add_folder = text_button(ui, t("+ Add Folder"), true);
            add_file = text_button(ui, t("+ Add File"), true);
        },
    );
    let mut change: Option<(Option<PathBuf>, Option<PathBuf>)> = None;
    if add_file && let Some(path) = choose_file(None) {
        change = Some((None, Some(path)));
    }
    if add_folder && let Some(path) = super::pick_folder(None) {
        change = Some((None, Some(path)));
    }
    if rescan {
        app.synthesis.rescan_dictionaries();
        app.synthesis.rescan_voices();
    }
    if open {
        let default = super::default_folder(
            app,
            ui,
            crate::synthesis::install::pronunciation_models_root(),
        );
        let mut sources = match app.synthesis.library.dictionary_sources.clone() {
            Ok(sources) => sources,
            Err(error) => {
                crate::ui::resource_manager::error_label(ui, crate::i18n::message(&error));
                Vec::new()
            }
        };
        sources.extend(app.synthesis.library.settings.r2_std_pitch_model.clone());
        for source in sources {
            if default.as_ref() == Some(&source) {
                continue;
            }
            match folder_row(ui, FolderRow::new(&source)) {
                Some(RowAction::Show) => super::reveal(app, &source),
                Some(RowAction::Change) => {
                    let replacement = if source.is_dir() || !is_model_file(&source) {
                        super::pick_folder(Some(&source))
                    } else {
                        choose_file(Some(&source))
                    };
                    if let Some(path) = replacement {
                        change = Some((Some(source), Some(path)));
                    }
                }
                Some(RowAction::Remove) => change = Some((Some(source), None)),
                None => {}
            }
        }
        if scanning {
            ui.spinner();
        }
        let errors: Vec<String> = app
            .synthesis
            .library
            .dictionary_errors()
            .map(crate::i18n::message)
            .collect();
        for error in errors {
            crate::ui::resource_manager::error_label(ui, error);
        }
        models(app, ui);
    }
    if let Some((remove, add)) = change
        && let Err(error) = change_source(app, remove.as_deref(), add.as_deref())
    {
        app.error = Some(error);
    }
}

fn models(app: &App, ui: &mut Ui) {
    for model in app.synthesis.library.dictionary_models() {
        ui.push_id(&model.id, |ui| {
            CollapsingHeader::new(model.label()).show(ui, |ui| {
                ui.add(
                    Label::new(
                        RichText::new(model.path.display().to_string())
                            .small()
                            .weak(),
                    )
                    .truncate(),
                );
                let languages: Vec<_> = model
                    .required_languages()
                    .map(|language| t(language.label()))
                    .collect();
                ui.weak(format!(
                    "{} ┬À {}",
                    t("Required voice languages"),
                    languages.join(" ┬À ")
                ));
            });
        });
    }
}

fn is_pitch_model(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dnni"))
}

fn is_model_file(path: &Path) -> bool {
    is_pitch_model(path)
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rnni"))
}

fn change_source(app: &mut App, remove: Option<&Path>, add: Option<&Path>) -> Result<(), String> {
    let replacing_pitch = remove.is_some()
        && remove == app.synthesis.library.settings.r2_std_pitch_model.as_deref();
    let adding_pitch = add.is_some_and(|path| !path.is_dir() && is_pitch_model(path));
    if remove.is_some() && add.is_some() && replacing_pitch != adding_pitch {
        return Err(t("Select a model of the same type.").to_owned());
    }
    if let Some(path) = add.filter(|_| adding_pitch) {
        crate::synthesis::voice::standard::validate_pitch(path).map_err(|err| err.to_string())?;
        app.synthesis.set_r2_std_pitch_model(Some(path.to_owned()));
    } else if replacing_pitch {
        app.synthesis.set_r2_std_pitch_model(None);
    } else {
        app.synthesis.set_dictionary_source(remove, add)?;
        if remove.into_iter().chain(add).any(|path| !is_model_file(path)) {
            app.synthesis.rescan_voices();
        }
    }
    Ok(())
}

fn choose_file(current: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = crate::dialogs::FileDialog::new();
    dialog = match current {
        Some(path) if is_pitch_model(path) => dialog.add_filter("f0.dnni", &["dnni"]),
        Some(_) => dialog.add_filter("RNNI", &["rnni"]),
        None => dialog.add_filter("RNNI / f0.dnni", &["rnni", "dnni"]),
    };
    if let Some(parent) = current.and_then(Path::parent) {
        dialog = dialog.set_directory(parent);
    }
    dialog.pick_file()
}
