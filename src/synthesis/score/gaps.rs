use super::{ScoreNote, ScorePhone};
mod cache;
pub(crate) use cache::publish;

pub(super) fn blocked(barriers: &[(f64, f64)], begin: f64, end: f64) -> bool {
    let stop = barriers.partition_point(|&(start, _)| start < end);
    barriers[..stop]
        .last()
        .is_some_and(|&(_, stop)| stop > begin)
}

pub(super) fn merge_barriers(mut barriers: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    barriers.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut result: Vec<(f64, f64)> = Vec::new();
    for (begin, end) in barriers {
        if let Some(last) = result.last_mut()
            && begin <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            result.push((begin, end));
        }
    }
    result
}

// SV2P 2.3.1, 0x9b4880 and 0x9b2960. The score clock is already
// quantized, so compare whole frames at the strict 200 ms boundary.
const MAX_GAP_SECONDS: f64 = 0.2;

fn short_gap(seconds: f64) -> bool {
    let frames = (seconds / super::FRAME_SECONDS).round();
    frames > 0.0 && frames < MAX_GAP_SECONDS / super::FRAME_SECONDS
}

// 0x94df10 consults the editor's phoneme table. A converted model token
// can have a different class, particularly for codas and glides.
pub(super) fn mark_cores(notes: &mut [ScoreNote], lexicon: &super::LyricFrontend) {
    use crate::model::Language;
    for word in notes.chunk_by_mut(|a, b| {
        a.source_note_id.is_some() && a.source_note_id == b.source_note_id
    }) {
        if word[0].kind != 0 {
            continue;
        }
        let mut core = Some(0);
        let phones = word.iter().flat_map(|n| &n.phones).filter(|p| !p.separator);
        for (index, phone) in phones.enumerate() {
            let entry = Language::parse(&phone.language).and_then(|language| {
                if phone.xsampa {
                    lexicon.catalog.xsampa(language, &phone.token)
                } else {
                    let token = crate::synthesis::voice::resource_phone_symbol(&phone.token)
                        .unwrap_or(&phone.token);
                    lexicon.catalog.system(language, token)
                }
            });
            let Some(entry) = entry else {
                // Explicit scores and unmapped phones still use the model table.
                core = None;
                break;
            };
            if matches!(entry.category.as_str(), "vowel" | "diphthong") {
                core = Some(index);
                break;
            }
        }
        word[0].gap_core = core;
    }
}

pub(super) fn absorb(notes: &mut [ScoreNote], seconds: f64) -> bool {
    if !short_gap(seconds) {
        return false;
    }
    let Some(last) = notes.last() else {
        return false;
    };
    let source = last.source_note_id;
    for note in notes
        .iter_mut()
        .rev()
        .take_while(|note| note.source_note_id == source)
    {
        note.duration_seconds += seconds;
    }
    true
}

pub(super) fn separator(language: &str) -> ScorePhone {
    ScorePhone {
        dictionary: None,
        separator: true,
        xsampa: false,
        language: language.into(),
        token: "sil".into(),
        display_token: None,
        vocoder_token: None,
        onset_offset_seconds: None,
    }
}

#[cfg(test)]
mod tests {
    use super::short_gap;

    #[test]
    fn rest_threshold_is_independent_of_note_position() {
        for start in [0.0, 1.0, 1.34, 100.005] {
            assert!(!short_gap(0.0));
            assert!(short_gap((start + 0.195) - start));
            assert!(!short_gap((start + 0.2) - start));
            assert!(!short_gap((start + 0.205) - start));
        }
    }
}
