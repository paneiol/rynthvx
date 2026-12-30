use super::{LyricFrontend, ScorePhone};
use crate::{model::Language, synthesis::voice::{PreparedTree, Result}};

pub(super) fn materialize(
    syllables: Vec<Vec<super::pronunciation::Phone>>, language: Language, frontend: &LyricFrontend,
    tree: &PreparedTree, xsampa: bool, partition: bool,
) -> Result<Vec<Vec<ScorePhone>>> {
    let mut output = Vec::new();
    for syllable in syllables {
        let mut changed = false;
        let mut phones = Vec::with_capacity(syllable.len());
        for phone in syllable {
            let token = match phone {
                super::pronunciation::Phone::Stock(token)=>token,
                super::pronunciation::Phone::Selected(phone)=>{phones.push(*phone);continue;}
            };
            let missing = !frontend.converting() && frontend.resolve_token(language, &token,tree)?.used_silence_fallback
                && frontend.unmapped_phone_class(language, &token)?.is_some();
            changed |= missing;
            let display=if missing {token.clone()}else{frontend.display_token(language,&token,xsampa,tree)?};
            // A Vietnamese phone may sing with another language's accent.
            let accented = (language == Language::Vietnamese)
                .then(|| super::lyrics::vietnamese::model_phone(&token)).flatten();
            let (phone_language, global) = match accented {
                Some((accent, symbol)) => (accent, Some(symbol)),
                None if token.starts_with("xsampa:") => {
                    let resolved = frontend.resolve_token(language, &token, tree)?;
                    (language.model_language(), Some(resolved.unified_symbol))
                }
                None => (language.model_language(), None),
            };
            // Noise identity follows pronunciation, not the selected UI alphabet.
            let seed = if missing { token.clone() }
                else if let Some(symbol) = global { format!("xsampa:{symbol}") }
                else { frontend.display_token(language, &token, false, tree)? };
            let stored=global.unwrap_or(&token);
            phones.push(ScorePhone {
                dictionary: None,
                separator:false,
                xsampa:global.is_some(),
                language: phone_language.id().to_owned(),
                token: if missing { "sil".into() } else { stored.to_owned() },
                display_token: (missing || display!=stored).then_some(display),
                vocoder_token: (!missing && seed!=stored).then_some(seed),
                onset_offset_seconds: None,
            });
        }
        // Vietnamese spelling gives one syllable per written syllable; its
        // second vowels and codas belong to that syllable.
        if !partition || language == Language::Vietnamese {
            output.push(phones);
            continue;
        }

        // A sustain extends the final timing unit. Keep the final consonant
        // with its vowel unless it occupies a separate Japanese mora.
        let mut nuclei = Vec::new();
        for (i, phone) in phones.iter().enumerate() {
            let resolved =
                tree.resolve_phone_alphabet(&phone.language, &phone.token, phone.xsampa)?;
            let silent = changed
                && (matches!(phone.token.as_str(), "sil" | "pau")
                    || matches!(resolved.source_class, Some("silence" | "breath")));
            let symbol =
                crate::synthesis::voice::model_phone_symbol(&phone.token).unwrap_or(&phone.token);
            let nucleus = if phone.xsampa {
                resolved.is_timing_nucleus(true)
            } else {
                timing_nucleus(language, resolved.source_class, symbol)
            };
            if silent || nucleus {
                nuclei.push(i);
            }
        }
        let mut rest = phones;
        let mut consumed = 0;
        for nucleus in nuclei.iter().take(nuclei.len().saturating_sub(1)) {
            let tail = rest.split_off(nucleus + 1 - consumed);
            output.push(rest);
            rest = tail;
            consumed = nucleus + 1;
        }
        output.push(rest);
    }
    Ok(output)
}

fn timing_nucleus(language: Language, class: Option<&str>, symbol: &str) -> bool {
    matches!(class, Some("vowel" | "diphthong"))
        // Raw lexicon codas can carry no class until phone conversion.
        || (language == Language::Japanese
            && (class == Some("coda") || matches!(symbol, "-i" | "-u" | "-N")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nuclei(language: Language, phones: &[(&str, &str)]) -> Vec<usize> {
        phones
            .iter()
            .enumerate()
            .filter_map(|(i, &(symbol, class))| {
                timing_nucleus(language, Some(class), symbol).then_some(i)
            })
            .collect()
    }

    #[test]
    fn cantonese_rhymes_do_not_reserve_half_the_note_for_a_coda() {
        for coda in [":k_}", ":p_}", ":t_}", ":N", ":n", ":m", ":i", ":u"] {
            assert_eq!(
                nuclei(
                    Language::Cantonese,
                    &[("j", "semivowel"), ("9", "vowel"), (coda, "coda"),]
                ),
                vec![1],
                "coda {coda}"
            );
        }
        assert_eq!(nuclei(Language::Cantonese, &[("N=", "vowel")]), vec![0]);
    }

    #[test]
    fn mandarin_nasal_finals_stay_with_the_vowel() {
        for coda in ["N", ":n"] {
            assert_eq!(
                nuclei(
                    Language::Mandarin,
                    &[("sh", "fricative"), ("a", "vowel"), (coda, "coda"),]
                ),
                vec![1]
            );
        }
    }

    #[test]
    fn japanese_moraic_codas_keep_their_timing_units() {
        assert_eq!(
            nuclei(
                Language::Japanese,
                &[("n", "nasal"), ("a", "vowel"), ("-i", "coda"),]
            ),
            vec![1, 2]
        );
        assert!(timing_nucleus(Language::Japanese, None, "-N"));
    }

    #[test]
    fn multiple_vowel_nuclei_still_partition_the_note() {
        for language in [Language::Mandarin, Language::Cantonese] {
            assert_eq!(
                nuclei(
                    language,
                    &[("a", "vowel"), ("n", "coda"), ("ai", "diphthong"),]
                ),
                vec![0, 2]
            );
        }
    }

    #[test]
    fn english_codas_stay_with_the_vowel() {
        assert_eq!(
            nuclei(
                Language::English,
                &[("f", "fricative"), ("uh", "vowel"), ("ll", "coda"),]
            ),
            vec![1]
        );
    }
}
