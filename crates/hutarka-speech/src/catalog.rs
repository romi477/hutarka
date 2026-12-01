//! Local speech models: a small catalog pinned from Handy's `catalog.json`
//! (MIT, https://github.com/cjpais/Handy/blob/939c9573a346/src-tauri/src/catalog/catalog.json).
//! The files live in the app's models folder; the app downloads them.

use std::path::{Path, PathBuf};

use crate::ModelId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Asr,
    Diarize,
}

#[derive(Debug, Clone, Copy)]
pub struct CatalogEntry {
    pub id: ModelId,
    pub role: Role,
    pub name: &'static str,
    pub repository: &'static str,
    pub revision: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub const SPEAKERS: ModelId = ModelId::SortformerSpeakers;

pub const CATALOG: [CatalogEntry; 5] = [
    CatalogEntry {
        id: ModelId::GigaamV3E2eRnnt,
        role: Role::Asr,
        name: "GigaAM v3 (Russian)",
        repository: "handy-computer/gigaam-v3-e2e-rnnt-gguf",
        revision: "f719d70812344f4d0fb8c11c0887b190501a7465",
        file: "gigaam-v3-e2e-rnnt-Q8_0.gguf",
        size: 273_724_832,
        sha256: "78d63b47723b7f8d78c6113a6ef983b5a86e2a86f6c273e1f5cb6967b1c4467a",
    },
    CatalogEntry {
        id: ModelId::GigaamV3E2eCtc,
        role: Role::Asr,
        name: "GigaAM v3 CTC (Russian)",
        repository: "handy-computer/gigaam-v3-e2e-ctc-gguf",
        revision: "59717de63d50dd9dd93b3249da6ad3f2f1c4ad6b",
        file: "gigaam-v3-e2e-ctc-Q8_0.gguf",
        size: 272_151_136,
        sha256: "9ccce4750dc813a493d96ca15ee251712bedec15ac9a02fa3d2bd732f08ae5eb",
    },
    CatalogEntry {
        id: ModelId::WhisperLargeV3Turbo,
        role: Role::Asr,
        name: "Whisper Large v3 Turbo (many languages)",
        repository: "handy-computer/whisper-large-v3-turbo-gguf",
        revision: "5eaf945c7978e564bae5b28a5b1639dd93c2bfb1",
        file: "whisper-large-v3-turbo-Q8_0.gguf",
        size: 886_381_760,
        sha256: "b2e30cc286bc9f3aba4db9099fc7403543497c05ce7100d0d83091ddfd25a183",
    },
    CatalogEntry {
        id: ModelId::ParakeetUltra,
        role: Role::Asr,
        name: "Parakeet Ultra (English and 24 more)",
        repository: "handy-computer/parakeet-ultra-gguf",
        revision: "39eeb55181f0d354fd934f06e92fd8d5037fed8e",
        file: "parakeet-ultra-Q8_0.gguf",
        size: 740_363_168,
        sha256: "007a59761e9258779f189df396b50d12b83bb5b79e66df4b955c230d2f2a0a59",
    },
    CatalogEntry {
        id: SPEAKERS,
        role: Role::Diarize,
        name: "Sortformer (speakers)",
        repository: "handy-computer/diar_streaming_sortformer_4spk-v2.1-gguf",
        revision: "ae4afbb5c3d33b71cf2dbf600022b655ee706dd0",
        file: "diar_streaming_sortformer_4spk-v2.1-Q8_0.gguf",
        size: 139_310_336,
        sha256: "a5dacdc650790266c7a362e54e6bf51952015487edaa606c4e11632bc32442a9",
    },
];

pub fn entry(id: ModelId) -> &'static CatalogEntry {
    CATALOG.iter().find(|e| e.id == id).unwrap_or(&CATALOG[0])
}

pub fn path_of(models_dir: &Path, id: ModelId) -> PathBuf {
    models_dir.join(entry(id).file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_parakeet_ultra() {
        let e = entry(ModelId::ParakeetUltra);
        assert_eq!(e.id, ModelId::ParakeetUltra);
        assert_eq!(e.file, "parakeet-ultra-Q8_0.gguf");
        assert_eq!(e.size, 740_363_168);
        assert_eq!(
            serde_json::to_string(&ModelId::ParakeetUltra).unwrap(),
            "\"parakeet-ultra\""
        );
    }

    #[test]
    fn sortformer_is_the_diarize_model() {
        let model = entry(ModelId::SortformerSpeakers);
        assert_eq!(model.role, Role::Diarize);
        assert_eq!(model.file, "diar_streaming_sortformer_4spk-v2.1-Q8_0.gguf");
        assert_eq!(model.size, 139_310_336);
        assert_eq!(
            model.sha256,
            "a5dacdc650790266c7a362e54e6bf51952015487edaa606c4e11632bc32442a9"
        );
        assert!(
            CATALOG
                .iter()
                .filter(|e| e.id != model.id)
                .all(|e| e.role == Role::Asr)
        );
    }

    #[test]
    fn every_model_has_exactly_one_entry() {
        for id in [
            ModelId::GigaamV3E2eRnnt,
            ModelId::GigaamV3E2eCtc,
            ModelId::WhisperLargeV3Turbo,
            ModelId::ParakeetUltra,
            ModelId::SortformerSpeakers,
        ] {
            assert_eq!(CATALOG.iter().filter(|e| e.id == id).count(), 1, "{id:?}");
        }
    }
}
