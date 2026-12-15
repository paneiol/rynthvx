use super::{VoiceCatalog, VoiceCatalogEntry};
use crate::synthesis::{settings::VoiceSelection, voice::VoiceFamily};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VoiceProductKey {
    Named { name: String, vendor: String },
    Bank(String),
}

impl VoiceCatalog {
    /// Every revision of one product, newest first, with one entry per
    /// revision. Copies of the same revision found under different
    /// database ids collapse to the selected copy when present, otherwise
    /// to the most self-contained loadable copy.
    pub fn product_revisions(&self, selected: &VoiceSelection) -> Vec<&VoiceCatalogEntry> {
        let Some(entry) = self.entry(selected) else {
            return Vec::new();
        };
        let product = entry.product_key();
        let mut by_revision: BTreeMap<crate::synthesis::voice::VoiceRevision, &VoiceCatalogEntry> =
            BTreeMap::new();
        for candidate in self
            .entries
            .iter()
            .filter(|entry| entry.product_key() == product)
        {
            match by_revision.get(&candidate.revision) {
                None => {
                    by_revision.insert(candidate.revision, candidate);
                }
                Some(&current)
                    if revision_rank(candidate, selected) > revision_rank(current, selected) =>
                {
                    by_revision.insert(candidate.revision, candidate);
                }
                Some(_) => {}
            }
        }
        by_revision
            .into_values()
            .rev()
            .collect()
    }
}

fn revision_rank(entry: &VoiceCatalogEntry, selected: &VoiceSelection) -> (bool, u8) {
    (
        entry.selection() == *selected,
        entry.availability.preference(),
    )
}

impl VoiceCatalogEntry {
    /// One product across its installs and revisions.
    ///
    /// Compatible bundles are revisions of the original R2 product, so they
    /// group by name and vendor. SV2 installs are the same story when a
    /// fresh database id was minted per revision or copy (for example a
    /// 201 bank that also exists as a 205, or a second 201 installed from
    /// another source): grouping those by database id would list one card
    /// per copy. Separately named custom (flat) builds retain their own
    /// identities.
    pub fn product_key(&self) -> VoiceProductKey {
        if matches!(
            self.family,
            Some(VoiceFamily::Sv2 | VoiceFamily::Sv2Compatible)
        ) || self.family == Some(VoiceFamily::Sv1) && !self.database_id.starts_with("flat:")
        {
            VoiceProductKey::Named {
                name: self.display_name.trim().to_lowercase(),
                vendor: self.vendor.trim().to_lowercase(),
            }
        } else {
            VoiceProductKey::Bank(self.database_id.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthesis::voice::{VoiceAvailability, VoiceRevision};
    use std::path::PathBuf;

    fn entry(
        id: &str,
        revision: &str,
        directory: &str,
        availability: VoiceAvailability,
    ) -> VoiceCatalogEntry {
        VoiceCatalogEntry {
            configuration: None,
            database_id: id.to_owned(),
            revision: revision.parse().unwrap(),
            model_version: Some(2),
            family: Some(VoiceFamily::Sv2),
            directory: PathBuf::from(directory),
            display_name: "Kasane Teto AI 2".to_owned(),
            vendor: "AHS Co., Ltd.".to_owned(),
            localized_names: Default::default(),
            localized_vendors: Default::default(),
            genres: Vec::new(),
            gender: None,
            pitch_range: None,
            languages: vec!["japanese".to_owned()],
            icon: None,
            portrait: None,
            availability,
        }
    }

    #[test]
    fn sv2_copies_with_different_database_ids_are_one_product() {
        let first = entry("bank-a", "201", "a/201", VoiceAvailability::Loadable);
        let second = entry("bank-b", "205", "b/205", VoiceAvailability::Loadable);
        assert_eq!(first.product_key(), second.product_key());
    }

    #[test]
    fn product_revisions_lists_each_revision_once() {
        let catalog = VoiceCatalog {
            entries: vec![
                entry(
                    "bank-a",
                    "201",
                    "a/201",
                    VoiceAvailability::IndependentTiming,
                ),
                entry("bank-b", "201", "b/201", VoiceAvailability::Loadable),
                entry("bank-c", "205", "c/205", VoiceAvailability::Loadable),
            ],
            warnings: Vec::new(),
        };
        let selected = VoiceSelection {
            database_id: "bank-c".to_owned(),
            revision: "205".parse::<VoiceRevision>().unwrap(),
        };
        let revisions = catalog.product_revisions(&selected);
        let listed: Vec<_> = revisions
            .iter()
            .map(|entry| (entry.revision.to_string(), entry.database_id.clone()))
            .collect();
        // Newest first; the duplicate 201 keeps the loadable copy.
        assert_eq!(
            listed,
            [
                ("205".to_owned(), "bank-c".to_owned()),
                ("201".to_owned(), "bank-b".to_owned()),
            ]
        );
    }
}
