use super::App;
use crate::{i18n::t, storage::{self, ProjectFormat}, ui};
use std::path::{Path, PathBuf};

impl App {
    pub fn can_save_project_as(&self) -> bool {
        ProjectFormat::ALL.into_iter().any(|format| {
            format != ProjectFormat::Rvp && format.can_save(&self.editor.project)
        })
    }

    pub fn save_project(&mut self, save_as: bool) -> bool {
        self.stop_midi_recording(false);
        if save_as && !self.can_save_project_as() {
            return false;
        }
        ui::piano::cancel_audition(self);
        ui::tempo_input::finish(self);
        self.commit_lyric();
        self.editor.finish();

        let project = self.project_for_save();
        let current = self.path.as_deref().and_then(ProjectFormat::from_path)
            .filter(|format| format.can_save(&project) && !format.omits_tracks(&project));
        let target = if !save_as && current.is_some() {
            self.path.clone()
        } else {
            let rvp_only = !self.can_save_project_as() || (!save_as && self.path.is_some());
            let primary = current.unwrap_or(ProjectFormat::Rvp);
            let formats: Vec<_> = if rvp_only {
                vec![ProjectFormat::Rvp]
            } else {
                std::iter::once(primary).chain(ProjectFormat::ALL.into_iter().filter(|&format| {
                    format != primary && format.can_save(&project)
                })).collect()
            };
            let spec = self.project_save_spec(&formats);
            let wake = self.egui_context().clone();
            let ctx = self.egui_context().clone();
            self.pick_async(spec, crate::dialogs::PickMode::Save, &wake, move |app, paths| {
                let Some(mut path) = paths.and_then(|mut paths| paths.drain(..).next()) else {
                    return;
                };
                if path.extension().is_none_or(|extension| extension.is_empty()) {
                    path.set_extension(formats[0].extension());
                }
                if !ProjectFormat::from_path(&path).is_some_and(|format| formats.contains(&format)) {
                    app.error = Some(t(if rvp_only { "RVP_SAVE_REQUIRED" } else { "PROJECT_FORMAT_INCOMPATIBLE" }).into());
                    return;
                }
                if app.save_project_to_path(path, &project) {
                    // Saving was requested from the unsaved-changes prompt:
                    // continue with the action the user originally wanted.
                    if let Some(action) = app.pending.take() {
                        app.perform_file(action, &ctx);
                    }
                }
            });
            return false;
        };
        let Some(path) = target else { return false };
        self.save_project_to_path(path, &project)
    }

    fn save_project_to_path(&mut self, path: PathBuf, project: &crate::model::Project) -> bool {
        match storage::save(&path, project) {
            Ok(()) => {
                let omits_tracks = ProjectFormat::from_path(&path)
                    .is_some_and(|format| format.omits_tracks(project));
                self.preferences.remember_project(&path);
                if !omits_tracks {
                    self.editor.mark_saved();
                    self.path = Some(path);
                }
                self.status = t("Project saved").into();
                !omits_tracks
            }
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }

    fn project_save_spec(&self, formats: &[ProjectFormat]) -> crate::dialogs::DialogSpec {
        let name = self.path.as_deref().and_then(Path::file_stem).and_then(|name| name.to_str())
            .unwrap_or(t("untitled"));
        let mut spec = crate::dialogs::DialogSpec::new().title(t("Save Project"));
        for format in formats {
            spec = spec.filter(&[format.extension()]);
        }
        if let Some(parent) = self.path.as_deref().and_then(Path::parent) {
            spec = spec.directory(parent);
        }
        spec.file_name(name)
    }
}
