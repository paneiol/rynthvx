mod compatibility;
mod library;

use crate::synthesis::{
    duration_models,
    voice::{
        PreparedVoice, Result, VoiceError, VoiceFamily,
        preparation::{PreparedFile, PreparedModel},
    },
};
use std::{path::Path, sync::Arc};

use crate::synthesis::{settings::DurationModel, voice::PreparedTree};

fn local_models(voice: &PreparedVoice) -> impl Iterator<Item = (&str, &Arc<PreparedTree>)> {
    voice.files.iter().flat_map(|file| {
        file.trees
            .iter()
            .filter(|model| model.role == "duration")
            .map(move |model| (file.name.as_str(), &model.tree))
    })
}

fn shared_models() -> Result<impl Iterator<Item = (DurationModel, library::Candidate)>> {
    let root = duration_models::directory().map_err(VoiceError::new)?;
    Ok(library::candidates(&root)?
        .into_iter()
        .filter_map(move |candidate| {
            let relative = candidate.path.strip_prefix(&root).ok()?.to_owned();
            Some((DurationModel::SharedFile(relative), candidate))
        }))
}

pub(super) fn options(voice: &PreparedVoice) -> Result<Vec<DurationModel>> {
    let mut models = Vec::new();
    for (name, tree) in local_models(voice) {
        if compatibility::matches(voice, tree).unwrap_or(false) {
            models.push(DurationModel::VoiceFile(name.to_owned()));
        }
    }
    match shared_models() {
        Ok(shared) => {
            for (model, candidate) in shared {
                if compatibility::matches(voice, &candidate.tree).unwrap_or(false) {
                    models.push(model);
                }
            }
        }
        Err(error) if models.is_empty() && duration_models::module_path().is_err() => {
            return Err(error);
        }
        Err(_) => {}
    }
    models.dedup();
    if duration_models::module_path().is_ok() {
        models.push(DurationModel::Predictor);
    }
    Ok(models)
}

pub(super) fn attach(voice: &mut PreparedVoice, choice: Option<&DurationModel>) -> Result<()> {
    if !matches!(voice.family, VoiceFamily::Sv2 | VoiceFamily::Sv2Compatible) {
        return Ok(());
    }
    let local = local_models(voice).find_map(|(name, tree)| {
        let selected = match choice {
            None => true,
            Some(DurationModel::VoiceFile(file)) => file == name,
            _ => false,
        };
        (selected && compatibility::matches(voice, tree).unwrap_or(false)).then(|| Arc::clone(tree))
    });
    for file in &mut voice.files {
        file.trees.retain(|model| {
            model.role != "duration"
                || local
                    .as_ref()
                    .is_some_and(|tree| Arc::ptr_eq(tree, &model.tree))
        });
    }
    if local.is_some() {
        return Ok(());
    }
    if choice == Some(&DurationModel::Predictor) {
        duration_models::module_path().map_err(VoiceError::new)?;
        voice.phoneme_model()?;
        return Ok(());
    }
    if !matches!(choice, Some(DurationModel::VoiceFile(_))) {
        for (model, candidate) in shared_models()? {
            if choice.is_some_and(|selected| selected != &model)
                || !compatibility::matches(voice, &candidate.tree).unwrap_or(false)
            {
                continue;
            }
            voice.files.push(PreparedFile {
                name: candidate.path.display().to_string(),
                trees: vec![PreparedModel {
                    role: "duration",
                    tree: candidate.tree,
                }],
            });
            return Ok(());
        }
    }
    if choice.is_some() {
        return Err(VoiceError::new(
            "Selected duration model is missing or incompatible. Choose another model or Automatic in Product Manager.",
        ));
    }
    Ok(())
}

pub(super) fn import(root: &Path) -> Result<usize> {
    let shared = duration_models::directory().map_err(VoiceError::new)?;
    let mut copied = 0;
    for path in duration_models::model_files(root)? {
        // Corrupt and unrelated files in an official library cannot seed the
        // shared pool. Each usable standalone model is retained independently.
        let Ok(models) = library::read(&path) else {
            continue;
        };
        if !models.is_empty() {
            copied += usize::from(
                duration_models::copy_into(&path, &shared)
                    .map_err(VoiceError::new)?
                    .1,
            );
        }
    }
    Ok(copied)
}
