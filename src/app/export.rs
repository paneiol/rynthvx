use super::App;
use crate::{model::Track, ui::state::Column};

impl App {
    /// Opens and focuses the Render side panel for audio mixdown/stem export.
    pub fn open_render_panel(&mut self) {
        self.view.open(Column::Render);
    }

    /// Exports the current project to a user-selected `.mid` file.
    pub fn export_midi(&mut self) {
        self.commit_lyric();
        self.editor.finish();
        let default_name = self.default_export_stem();
        let spec = crate::dialogs::DialogSpec::new()
            .title(crate::i18n::t("Export as Midi..."))
            .file_name(format!("{default_name}.mid"))
            .filter(&["mid", "midi"]);
        let ctx = self.egui_context().clone();
        self.pick_async(spec, crate::dialogs::PickMode::Save, &ctx, |app, paths| {
            let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) else {
                return;
            };
            let path = if path.extension().is_some() {
                path
            } else {
                path.with_extension("mid")
            };
            let project = app.project_for_save();
            match rynthvx::midi::export::export_project(&path, &project) {
                Ok(()) => app.status = crate::lformat!("Exported MIDI: {}", path.display()),
                Err(error) => app.error = Some(error),
            }
        });
    }

    /// Returns whether the currently active group can be exported as a `.ust` file.
    pub fn can_export_current_group_ust(&self) -> bool {
        self.editor.exportable_group_ref().is_some()
    }

    /// Exports the active (or first non-empty) group on the current track to a `.ust` file.
    pub fn export_current_group_ust(&mut self) {
        self.commit_lyric();
        self.editor.finish();
        let Some(reference) = self.editor.exportable_group_ref().cloned() else {
            self.error = Some(crate::i18n::t("No exportable notes in current group").into());
            return;
        };
        let default_name = self
            .editor
            .project
            .group(&reference.group_id)
            .map(|group| {
                self.editor
                    .current_track()
                    .group_display_name(group)
                    .into_owned()
            })
            .unwrap_or_else(|| self.default_export_stem());
        let spec = crate::dialogs::DialogSpec::new()
            .title(crate::i18n::t("Export current group as UST..."))
            .file_name(format!("{default_name}.ust"))
            .filter(&["ust"]);
        let ctx = self.egui_context().clone();
        self.pick_async(spec, crate::dialogs::PickMode::Save, &ctx, move |app, paths| {
            let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) else {
                return;
            };
            let path = if path.extension().is_some() {
                path
            } else {
                path.with_extension("ust")
            };
            let track: &Track = app.editor.current_track();
            match rynthvx::storage::ust_export::export_group_ust(
                &path,
                &app.editor.project,
                track,
                &reference,
            ) {
                Ok(()) => app.status = crate::lformat!("Exported UST: {}", path.display()),
                Err(error) => app.error = Some(error),
            }
        });
    }

    pub fn can_export_vocals(&self) -> bool {
        self.vocal_export.is_none()
            && self.editor.project.tracks.iter().any(|track| {
                !track.is_instrumental()
                    && !track.is_instrument()
                    && track.rocoflex.is_none()
                    && track.visible_references().next().is_some()
            })
    }

    pub fn export_vocals(&mut self, label: &str, format: &'static str, extension: &str) {
        self.commit_lyric();
        self.editor.finish();
        let spec = crate::dialogs::DialogSpec::new()
            .title(crate::i18n::t("Export Vocals"))
            .file_name(format!("{}.{}", self.default_export_stem(), extension))
            .filter(&[extension]);
        let label = label.to_owned();
        let extension = extension.to_owned();
        let ctx = self.egui_context().clone();
        self.pick_async(spec, crate::dialogs::PickMode::Save, &ctx, move |app, paths| {
            let Some(path) = paths.and_then(|mut paths| paths.drain(..).next()) else {
                return;
            };
            if !path
                .extension()
                .is_some_and(|value| value.eq_ignore_ascii_case(&extension))
            {
                app.error = Some(crate::lformat!("Choose a .{extension} file for {label}."));
                return;
            }
            let project = app.project_for_save();
            let (sender, receiver) = std::sync::mpsc::channel();
            let wake = app.egui_context().clone();
            match std::thread::Builder::new()
                .name("vocal-export".into())
                .spawn(move || {
                    let result = rynthvx::project_import::vocals::export(project, &path, format)
                        .map(|()| crate::lformat!("Exported vocals to {}", path.display()));
                    let _ = sender.send(result);
                    wake.request_repaint();
                }) {
                Ok(_) => {
                    app.vocal_export = Some(receiver);
                    app.status = crate::i18n::t("Exporting vocals...").into();
                }
                Err(error) => app.error = Some(error.to_string()),
            }
        });
    }

    pub(super) fn poll_vocal_export(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(receiver) = &self.vocal_export else {
            return;
        };
        match receiver.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.error = Some(crate::i18n::t("Vocal export stopped unexpectedly").into())
            }
            Ok(Err(error)) => self.error = Some(error),
            Ok(Ok(message)) => self.status = message,
        }
        self.vocal_export = None;
    }

    fn default_export_stem(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| crate::i18n::t("untitled").to_owned())
    }
}
