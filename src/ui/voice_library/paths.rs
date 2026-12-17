use std::path::Path;

use crate::app::App;
use eframe::egui::*;

pub(super) fn directory_menu(app:&mut App,ui:&mut Ui) {
    if ui.button(crate::i18n::t("VOICE_SOURCE_ADD")).clicked() {
        ui.close();add_source(app, ui.ctx());
    }
}

pub fn add_source(app: &mut App, ctx: &Context) {
    app.pick_async(folder_dialog(None), crate::dialogs::PickMode::Folder, ctx, |app, paths| {
        let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) else {
            return;
        };
        let mut paths = app.synthesis.library.settings.voice_folders();
        let is_default = crate::synthesis::install::voices_root()
            .ok()
            .is_some_and(|root| crate::synthesis::settings::SynthesisSettings::canonical_same(&root, &path));
        if !is_default
            && !paths
                .iter()
                .any(|p| crate::synthesis::settings::SynthesisSettings::canonical_same(p, &path))
        {
            paths.push(path);
            app.synthesis.set_voice_sources(paths);
        }
    });
}

pub fn choose_phoneme_data(app: &mut App,version:crate::synthesis::settings::PhonemeVersion,ctx:&Context) {
    let spec = folder_dialog(app.synthesis.library.settings.phoneme_data.get(version));
    app.pick_async(spec, crate::dialogs::PickMode::Folder, ctx, move |app, paths| {
        if let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) {
            app.synthesis.set_phoneme_data(version,Some(path));
        }
    });
}

fn folder_dialog(path: Option<&Path>) -> crate::dialogs::DialogSpec {
    let dialog = crate::dialogs::DialogSpec::new();
    match path {
        Some(path) => dialog.directory(path),
        None => dialog,
    }
}
