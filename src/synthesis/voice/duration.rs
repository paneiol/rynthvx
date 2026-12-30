use super::{PreparedTree, PreparedVoice, Result, VoiceError, VoiceFamily};
use crate::synthesis::stages::duration::{
    DurationResult, DurationStage, frontend, provider,
};

impl PreparedVoice {
    pub fn uses_independent_timing(&self) -> bool {
        matches!(self.family, VoiceFamily::Sv2 | VoiceFamily::Sv2Compatible)
            && !self
                .files
                .iter()
                .flat_map(|file| &file.trees)
                .any(|model| model.role == "duration")
    }

    pub fn phoneme_model(&self) -> Result<&PreparedTree> {
        self.model(if self.uses_independent_timing() {
            "f0"
        } else {
            "duration"
        })
    }

    pub(crate) fn predict_sv2_duration(
        &self,
        phrase: &crate::synthesis::score::PreparedPhrase,
        seeds: &[u32],
        identity: Option<u64>,
        control: f32,
    ) -> Result<DurationResult> {
        if self.uses_independent_timing() {
            let tree = self.phoneme_model()?;
            let mut filtered = phrase.clone();
            for (record, sources) in filtered.records.iter_mut().zip(&mut filtered.phone_sources) {
                *sources = record.phones.iter().zip(sources.iter())
                    .filter(|(phone, _)| !phone.separator).map(|(_, source)| *source).collect();
                record.phones.retain(|phone| !phone.separator);
            }
            for note in &mut filtered.provider_source { note.phones.retain(|phone| !phone.separator); }
            let result = provider::predict(tree, &filtered, seeds, control)?;
            return crate::synthesis::stages::duration::separators::restore(tree, &phrase.records, result);
        }
        let records = &phrase.records;
        let tree = self.model("duration")?;
        let identity = identity
            .ok_or_else(|| VoiceError::new("This voice requires its model identity condition"))?;
        let mut stage = DurationStage::prepare(tree, identity, self.speaker)?;
        // A shared duration tree belongs to the pool. Take overrides from the selected voice.
        stage.temperature = self.model("f0")?.r3.duration_temperature.unwrap_or(stage.temperature);
        let mut result = stage.predict_explicit_seeded(records, seeds)?;
        if control != 0.0 {
            result.durations =
                frontend::postprocess_controlled(tree, records, &result.prediction, control)?;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sv2_families_can_use_independent_timing_without_a_duration_model() {
        for (family, expected) in [
            (VoiceFamily::Sv2Compatible, true),
            (VoiceFamily::Sv2, true),
            (VoiceFamily::Sv1, false),
            (VoiceFamily::R1Std, false),
            (VoiceFamily::R2Std, false),
        ] {
            let voice = PreparedVoice::new(Vec::new(), family, None, Vec::new());
            assert_eq!(voice.uses_independent_timing(), expected);
        }
    }
}
