//! Grapheme-to-phoneme conversion for Japanese, English and Chinese.
//!
//! English uses the shared neural G2P model and CMU dictionary from
//! `freeloid-g2p`, the same model SynthV uses, and converts ARPABET output to
//! VOCALOID6 pronunciation tokens.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::error::{fail, Result};
use crate::tables::{
    CHINESE, CHINESE_VOWELS, ENGLISH_VOWELS, JAPANESE_VOWELS, KANA, KANA_PAIRS, ROMAJI,
};
use crate::util::ascii_lower;

fn map_from_pairs(pairs: &[(&'static str, &'static str)]) -> HashMap<&'static str, &'static str> {
    let mut map = HashMap::with_capacity(pairs.len());
    for &(key, value) in pairs {
        map.entry(key).or_insert(value);
    }
    map
}

static KANA_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| map_from_pairs(KANA));
static KANA_PAIRS_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| map_from_pairs(KANA_PAIRS));
static ROMAJI_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| map_from_pairs(ROMAJI));
static CHINESE_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| map_from_pairs(CHINESE));
static JAPANESE_VOWEL_SET: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| JAPANESE_VOWELS.iter().copied().collect());
static ENGLISH_VOWEL_SET: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| ENGLISH_VOWELS.iter().copied().collect());
static CHINESE_VOWEL_SET: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| CHINESE_VOWELS.iter().copied().collect());

fn join(items: &[String], separator: &str, from: usize) -> String {
    let mut result = String::new();
    for (offset, item) in items.iter().enumerate().skip(from) {
        if offset > from {
            result.push_str(separator);
        }
        result.push_str(item);
    }
    result
}

fn decode(text: &str) -> Vec<char> {
    let bytes = text.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        let extra: usize = if c < 0x80 {
            0
        } else if c >> 5 == 6 {
            1
        } else if c >> 4 == 14 {
            2
        } else if c >> 3 == 30 {
            3
        } else {
            0
        };
        let mut cp: u32 = if extra == 0 {
            c as u32
        } else {
            (c & (0x3f >> extra)) as u32
        };
        let mut k = 1;
        while k <= extra && i + k < bytes.len() {
            cp = (cp << 6) | (bytes[i + k] & 0x3f) as u32;
            k += 1;
        }
        result.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
        i += extra + 1;
    }
    result
}

fn encode(cp: char, out: &mut String) {
    out.push(cp);
}

fn encode_slice(chars: &[char]) -> String {
    let mut result = String::new();
    for &cp in chars {
        encode(cp, &mut result);
    }
    result
}

fn is_white_space(c: char) -> bool {
    let c = c as u32;
    (0x09..=0x0d).contains(&c)
        || c == 0x20
        || c == 0x85
        || c == 0xa0
        || c == 0x1680
        || (0x2000..=0x200a).contains(&c)
        || c == 0x2028
        || c == 0x2029
        || c == 0x202f
        || c == 0x205f
        || c == 0x3000
}

fn trim_start(text: &str) -> String {
    let chars = decode(text);
    let first = chars
        .iter()
        .position(|&c| !is_white_space(c))
        .unwrap_or(chars.len());
    encode_slice(&chars[first..])
}

fn trim_unicode(text: &str) -> String {
    let chars = decode(text);
    let mut first = 0usize;
    let mut last = chars.len();
    while first < last && is_white_space(chars[first]) {
        first += 1;
    }
    while last > first && is_white_space(chars[last - 1]) {
        last -= 1;
    }
    encode_slice(&chars[first..last])
}

fn is_blank(text: &str) -> bool {
    trim_start(text).is_empty()
}

fn ascii_lower_char(c: char) -> char {
    if ('A'..='Z').contains(&c) {
        ((c as u32) + 32) as u8 as char
    } else {
        c
    }
}

fn is_vowel(language: i32, phoneme: &str) -> bool {
    let set = match language {
        0 => &*JAPANESE_VOWEL_SET,
        1 => &*ENGLISH_VOWEL_SET,
        _ => &*CHINESE_VOWEL_SET,
    };
    set.contains(phoneme)
}

fn move_coda(syllables: &mut [String], start: usize, last: usize, language: i32) {
    let tokens: Vec<String> = syllables[start]
        .split(' ')
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect();
    let mut vowel: Option<usize> = None;
    for i in (0..tokens.len()).rev() {
        if is_vowel(language, &tokens[i]) {
            vowel = Some(i);
            break;
        }
    }
    let Some(vowel) = vowel else {
        return;
    };
    if vowel == tokens.len() - 1 {
        return;
    }
    let head = join(&tokens[..=vowel], " ", 0);
    syllables[start] = head;
    syllables[last] = format!("- {}", join(&tokens, " ", vowel + 1));
}

fn japanese_syllables(lyric: &str) -> Option<Vec<String>> {
    let mut text: Vec<char> = Vec::new();
    for c in decode(lyric) {
        let mut c = ascii_lower_char(c);
        if c == ' ' || c == '\u{3000}' {
            continue;
        }
        if ('\u{30A1}'..='\u{30F6}').contains(&c)
            && c != '\u{30F4}'
            && c != '\u{30F5}'
            && c != '\u{30F6}'
        {
            c = char::from_u32(c as u32 - 0x60)?;
        }
        text.push(c);
    }
    if text.is_empty() {
        return None;
    }
    let mut morae: Vec<String> = Vec::new();
    let mut kana = false;
    let mut romaji = false;
    let mut i = 0usize;
    while i < text.len() {
        let mut length = std::cmp::min(4usize, text.len() - i);
        if length == 0 {
            return None;
        }
        let mut matched = false;
        loop {
            let unit = encode_slice(&text[i..i + length]);
            let mut mora: Option<&'static str> = None;
            if unit == "-" {
                mora = Some("-");
            } else if length <= 2 {
                let source = if length == 2 {
                    &*KANA_PAIRS_MAP
                } else {
                    &*KANA_MAP
                };
                if let Some(&value) = source.get(unit.as_str()) {
                    mora = Some(value);
                    kana = true;
                }
            }
            if mora.is_none() {
                if let Some(&value) = ROMAJI_MAP.get(unit.as_str()) {
                    mora = Some(value);
                    romaji = true;
                }
            }
            if let Some(mora) = mora {
                morae.push(mora.to_owned());
                i += length;
                matched = true;
                break;
            }
            length -= 1;
            if length == 0 {
                break;
            }
        }
        if !matched {
            return None;
        }
    }
    // A long "o" written as "ou" or "oo" is a held "o", not two vowels:
    // leaving the second mora as "M" makes the V6 model sing "o" then "u"
    // (heard as "uu"). Use the same "-" extension token as the chōonpu "ー".
    for i in 1..morae.len() {
        let previous_vowel = morae[i - 1].rsplit(' ').next().unwrap_or("");
        let current = morae[i].as_str();
        if previous_vowel == "o" && matches!(current, "M" | "o") {
            morae[i] = "-".to_owned();
        }
    }
    let particle = (text[0] == '\u{306F}' || text[0] == '\u{3078}')
        && text[1..].iter().all(|&c| c == '\u{30FC}');
    let candidates = (romaji && !kana) || particle;
    if candidates {
        Some(morae)
    } else {
        Some(vec![join(&morae, " ", 0)])
    }
}

fn split_english(pronunciation: &str) -> Vec<String> {
    let tokens: Vec<String> = pronunciation.split(' ').map(str::to_owned).collect();
    let mut vowels: Vec<usize> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if ENGLISH_VOWEL_SET.contains(token.as_str()) {
            vowels.push(i);
        }
    }
    let mut syllables: Vec<String> = Vec::new();
    let mut start = 0usize;
    for v in 0..vowels.len().saturating_sub(1) {
        let consonants = vowels[v + 1] as i32 - vowels[v] as i32 - 1;
        let end = vowels[v] + 1 + if consonants >= 2 { 1 } else { 0 };
        syllables.push(join(&tokens[start..end], " ", 0));
        start = end;
    }
    syllables.push(join(&tokens, " ", start));
    syllables
}

/// Maps shared ARPABET tokens to the VOCALOID6 G2P token set.
fn arpabet_to_v6(phone: &str) -> Option<&'static str> {
    let token = match phone {
        "AA" => "Q",
        "AE" => "{",
        "AH" => "@",
        "AO" => "O:",
        "AW" => "aU",
        "AY" => "aI",
        "B" => "b",
        "CH" => "tS",
        "D" => "d",
        "DH" => "D",
        "EH" => "e",
        "ER" => "@r",
        "EY" => "eI",
        "F" => "f",
        "G" => "g",
        "HH" => "h",
        "IH" => "I",
        "IY" => "i:",
        "JH" => "dZ",
        "K" => "k",
        "L" => "l",
        "M" => "m",
        "N" => "n",
        "NG" => "N",
        "OW" => "@U",
        "OY" => "OI",
        "P" => "p",
        "R" => "r",
        "S" => "s",
        "SH" => "S",
        "T" => "t",
        "TH" => "T",
        "UH" => "U",
        "UW" => "u:",
        "V" => "v",
        "W" => "w",
        "Y" => "j",
        "Z" => "z",
        "ZH" => "Z",
        _ => return None,
    };
    Some(token)
}

fn english_syllables(word: &str) -> Result<Option<Vec<String>>> {
    if word.is_empty() {
        return Ok(None);
    }
    let parts: Vec<&str> = word.split('-').collect();
    let named: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|part| !part.is_empty())
        .collect();
    if named.is_empty() {
        return Ok(Some(vec!["-".to_owned()]));
    }
    let lookup = named.join("-");
    let arpabet = match freeloid_g2p::english::dictionary_pronunciation(&lookup) {
        Some(phones) => phones,
        None => match freeloid_g2p::english::predict_pronunciation(&lookup) {
            Ok(phones) => phones,
            Err(_) => return Ok(None),
        },
    };
    let pronunciation = arpabet
        .iter()
        .map(|phone| arpabet_to_v6(phone))
        .collect::<Option<Vec<_>>>()
        .map(|phones| phones.join(" "));
    let Some(pronunciation) = pronunciation else {
        return Ok(None);
    };
    let spoken = split_english(&pronunciation);
    if named.len() > 1 && named.len() != spoken.len() {
        return Ok(None);
    }
    let mut syllables: Vec<String> = Vec::new();
    let mut index = 0usize;
    for part in &parts {
        if !part.is_empty() {
            if named.len() == 1 {
                syllables.extend(spoken.iter().cloned());
            } else {
                syllables.push(spoken[index].clone());
            }
            index += 1;
        } else if index > 0 || named.len() > 1 || spoken.len() == 1 {
            syllables.push("-".to_owned());
        }
    }
    let mut start = 0usize;
    while start < syllables.len() {
        if syllables[start] == "-" {
            start += 1;
            continue;
        }
        let mut last = start;
        while last + 1 < syllables.len() && syllables[last + 1] == "-" {
            last += 1;
        }
        if last > start {
            move_coda(&mut syllables, start, last, 1);
        }
        start += 1;
    }
    if word.starts_with('-') {
        return Ok(Some(vec![join(&syllables, " ", 0)]));
    }
    Ok(Some(syllables))
}

fn chinese_syllables(lyric: &str) -> Option<Vec<String>> {
    let words: Vec<&str> = lyric.split(' ').filter(|word| !word.is_empty()).collect();
    if words.is_empty() {
        return None;
    }
    let mut syllables: Vec<String> = Vec::new();
    for word in words {
        let leading = word.bytes().position(|b| b != b'-').unwrap_or(word.len());
        let mut body = &word[leading..];
        let mut trailing = 0usize;
        let body_bytes = body.as_bytes();
        while trailing < body.len() && body_bytes[body.len() - 1 - trailing] == b'-' {
            trailing += 1;
        }
        body = &body[..body.len() - trailing];
        for _ in 0..leading {
            syllables.push("-".to_owned());
        }
        if leading == word.len() {
            continue;
        }
        let lookup = ascii_lower(body);
        let value = *CHINESE_MAP.get(lookup.as_str())?;
        syllables.push(value.to_owned());
        for _ in 0..trailing {
            syllables.push("-".to_owned());
        }
    }
    let trimmed = trim_start(lyric);
    if trimmed.starts_with('-') {
        return Some(vec![join(&syllables, " ", 0)]);
    }
    Some(syllables)
}

/// Splits a lyric into syllable pronunciations.
pub fn syllables(lyric: &str, language: i32) -> Result<Option<Vec<String>>> {
    match language {
        0 => Ok(japanese_syllables(lyric)),
        1 => english_syllables(&ascii_lower(&trim_unicode(lyric))),
        4 => Ok(chinese_syllables(lyric)),
        _ => fail("language"),
    }
}

/// Assigns phoneme tokens to each note of a lyric group (first note carries
/// the text, following notes are extensions).
pub fn assign(
    lyric: &str,
    hint: Option<&str>,
    language: i32,
    extend: &[bool],
) -> Result<Vec<String>> {
    let mut result = vec!["-".to_owned(); extend.len()];
    if let Some(hint) = hint {
        if !is_blank(hint) {
            result[0] = hint.to_owned();
            return Ok(result);
        }
    }
    let Some(syllable_list) = syllables(lyric, language)? else {
        return fail(format!(
            "V6 cannot phonemize '{lyric}' in language {language}."
        ));
    };
    let mut effective_extend = extend.to_vec();
    let mut syllable_notes: Vec<usize> = Vec::new();
    for i in 0..extend.len() {
        if i == 0 || !extend[i] {
            syllable_notes.push(i);
        }
    }
    if !syllable_list.is_empty() && syllable_notes.len() > syllable_list.len() {
        // Notes beyond the word's syllable count continue the last syllable:
        // treat them as vowel extensions so the coda moves to the final note
        // and the first note keeps an open vowel.
        for &slot in &syllable_notes[syllable_list.len()..] {
            effective_extend[slot] = true;
        }
        syllable_notes.truncate(syllable_list.len());
    }
    for (k, &note_index) in syllable_notes.iter().enumerate() {
        if k == syllable_notes.len() - 1 {
            let tail = join(&syllable_list, " ", std::cmp::min(k, syllable_list.len()));
            if !is_blank(&tail) {
                result[note_index] = tail;
            }
        } else if k < syllable_list.len() {
            result[note_index] = syllable_list[k].clone();
        }
    }
    for &start in &syllable_notes {
        let mut last = start;
        while last + 1 < effective_extend.len() && effective_extend[last + 1] {
            last += 1;
        }
        if last > start {
            move_coda(&mut result, start, last, language);
        }
    }
    Ok(result)
}
