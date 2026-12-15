use super::LyricFrontend;
use crate::{
    model::Language,
    synthesis::voice::{PreparedTree, ResolvedPhone, Result, VoiceError},
};

impl LyricFrontend {
    // Older multiphone tables use model-specific names. Resolve the exact
    // X-SAMPA spelling via its source language, retaining the singer's accent.
    fn resolve_xsampa<'a>(
        &self,
        language: Language,
        symbol: &str,
        tree: &'a PreparedTree,
    ) -> Result<ResolvedPhone<'a>> {
        let direct = tree.resolve_phone_alphabet(language.id(), symbol, true);
        if direct.is_ok() || self.conversion.is_none() {
            return direct;
        }
        for entry in &self.catalog.entries {
            if entry.xsampa != symbol {
                continue;
            }
            let Some(source) = entry.language else { continue };
            if source == Language::Vietnamese || source == language {
                continue;
            }
            let Ok(unified) = self.unified_token(source, &entry.symbol, tree) else {
                continue;
            };
            if unified != "sil" {
                return tree.resolve_phone_alphabet(language.id(), &unified, true);
            }
        }
        direct
    }

    /// The unified-table phone of one source-language phone.
    pub(super) fn unified_token(&self, language: Language, symbol: &str, tree: &PreparedTree) -> Result<String> {
        let model = self.model_token(language, symbol, tree)?;
        let converted = self.convert_tokens(language, std::slice::from_ref(&model))?;
        let resolved = self.resolve_token(language, &converted[0], tree)?;
        if resolved.used_silence_fallback {
            return Err(VoiceError::new(format!("{} has no model phone for {symbol}", language.label())));
        }
        Ok(resolved.unified_symbol.to_owned())
    }

    pub(in crate::synthesis::score) fn resolve_token<'a>(
        &self,
        language: Language,
        token: &str,
        tree: &'a PreparedTree,
    ) -> Result<crate::synthesis::voice::ResolvedPhone<'a>> {
        if language == Language::Vietnamese {
            return self.vietnamese_resolve(token, tree);
        }
        match token.strip_prefix("xsampa:") {
            Some(symbol) => self.resolve_xsampa(language, symbol, tree),
            None => tree.resolve_phone(language.id(), token),
        }
    }
    pub(in crate::synthesis::score) fn model_token(
        &self,
        language: Language,
        token: &str,
        tree: &PreparedTree,
    ) -> Result<String> {
        if language == Language::Vietnamese {
            return self.vietnamese_model_token(token, tree);
        }
        if let Some(symbol) = token.strip_prefix("xsampa:") {
            self.resolve_xsampa(language, symbol, tree)?;
            return Ok(token.to_owned());
        }
        if crate::synthesis::voice::is_converted_phone(token) {
            if self.conversion.is_none() {
                return Err(VoiceError::new(crate::i18n::t("PHONE_CONVERSION_REQUIRED")));
            }
            tree.resolve_phone(language.id(), token)?;
            return Ok(token.into());
        }
        if self.conversion.is_some() {
            self.catalog.system(language, token).ok_or_else(|| {
                VoiceError::new(format!("{} does not support phoneme: {token}", language.label()))
            })?;
            return Ok(token.into());
        }
        if self.local_alphabet {
            return tree.native_phone_token(language.id(), token);
        }
        let entry = self
            .catalog
            .system(language, token)
            .ok_or_else(|| VoiceError::new(format!("{} does not support phoneme: {token}", language.label())))?;
        if entry.language.is_none() {
            let resolved = tree.resolve_phone(language.id(), token)?;
            if resolved.used_silence_fallback {
                return Err(VoiceError::new(format!("{} does not support phoneme: {token}", language.label())));
            }
            return Ok(token.to_owned());
        }
        tree.model_phone_token(language.id(), &entry.symbol, &entry.xsampa)
    }

    pub(in crate::synthesis::score) fn input_token(
        &self,
        language: Language,
        token: &str,
        xsampa: bool,
        tree: &PreparedTree,
    ) -> Result<String> {
        if language == Language::Vietnamese {
            return self.vietnamese_input_token(token, xsampa, tree);
        }
        if self.conversion.is_some() {
            if let Some(entry) = if xsampa {
                self.catalog.xsampa(language, token)
            } else {
                self.catalog.system(language, token)
            } {
                return Ok(entry.symbol.clone());
            }
            if xsampa {
                self.resolve_xsampa(language, token, tree)?;
                return Ok(format!("xsampa:{token}"));
            }
            return Err(VoiceError::new(format!(
                "{} does not support phoneme: {token}",
                language.label()
            )));
        }
        if token.starts_with("xsampa:") {
            return tree.native_phone_token(language.id(), token);
        }
        if !self.xsampa(xsampa) {
            return self.model_token(language, token, tree).or_else(|original| {
                if crate::synthesis::voice::is_converted_phone(token) {
                    return Err(original);
                }
                tree.native_phone_token(language.id(), &format!("xsampa:{token}")).map_err(|_| original)
            });
        }
        if let Some(entry) = self.catalog.xsampa(language, token) {
            return self.model_token(language, &entry.symbol, tree);
        }
        self.resolve_xsampa(language, token, tree)?;
        Ok(format!("xsampa:{token}"))
    }

    pub(in crate::synthesis::score) fn display_token(
        &self,
        language: Language,
        token: &str,
        xsampa: bool,
        tree: &PreparedTree,
    ) -> Result<String> {
        if language == Language::Vietnamese {
            return self.vietnamese_display_token(token, xsampa, tree);
        }
        if let Some(symbol) = token.strip_prefix("xsampa:") {
            if !self.xsampa(xsampa) && tree.native_phone_token(language.id(), token).is_ok() {
                return Ok(token.to_owned());
            }
            return if self.xsampa(xsampa) {
                Ok(symbol.to_owned())
            } else {
                self.catalog
                    .convert(language, symbol, false)
                    .map_err(VoiceError::new)
            };
        }
        if self.conversion.is_some() && !crate::synthesis::voice::is_converted_phone(token) {
            let entry = self.catalog.system(language, token).ok_or_else(|| {
                VoiceError::new(format!("{} does not support phoneme: {token}", language.label()))
            })?;
            return Ok(if self.xsampa(xsampa) {
                entry.xsampa.clone()
            } else {
                entry.symbol.clone()
            });
        }
        if self.local_alphabet {
            return tree.native_phone_token(language.id(), token);
        }
        let xsampa = self.xsampa(xsampa);
        if let Some(symbol) = crate::synthesis::voice::resource_phone_symbol(token) {
            return if xsampa {
                self.catalog
                    .convert(language, symbol, true)
                    .map_err(VoiceError::new)
            } else {
                Ok(symbol.into())
            };
        }
        let entry = self
            .catalog
            .system(language, token)
            .filter(|entry| {
                tree.model_phone_token(language.id(), &entry.symbol, &entry.xsampa)
                    .is_ok_and(|t| t == token)
            })
            .or_else(|| {
                self.catalog.for_language(language).find(|entry| {
                    tree.model_phone_token(language.id(), &entry.symbol, &entry.xsampa)
                        .is_ok_and(|t| t == token)
                })
            });
        if let Some(entry) = entry {
            return Ok(if xsampa { &entry.xsampa } else { &entry.symbol }.clone());
        }
        let resolved = tree.resolve_phone(language.id(), token)?;
        if xsampa {
            return Ok(resolved.unified_symbol.to_owned());
        }
        self.catalog
            .convert(language, resolved.unified_symbol, false)
            .map_err(VoiceError::new)
    }
}
