//! SSOT catalogue of the models downloaded on demand: Whisper (ADR-056), Silero VAD and the
//! diarization model (ADR-098). Every URL is pinned to one Hugging Face commit per repository.

use crate::transcription::accel::GpuClass;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HfRepo {
    pub(crate) path: &'static str,
    pub(crate) revision: &'static str,
}

const WHISPER_HF_REPO: HfRepo = HfRepo {
    path: "ggerganov/whisper.cpp",
    revision: "5359861c739e955e79d9a303bcbc70fb988958b1",
};
const VAD_HF_REPO: HfRepo = HfRepo {
    path: "ggml-org/whisper-vad",
    revision: "9ffd54a1e1ee413ddf265af9913beaf518d1639b",
};
const DIARIZATION_HF_REPO: HfRepo = HfRepo {
    path: "nvidia/Nemotron-3-Diarization",
    revision: "f667ed73aee57d40cc39428eb768b4fd87a0a29e",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModelFile {
    pub(crate) key: &'static str,
    pub(crate) repo: HfRepo,
    pub(crate) file: &'static str,
    pub(crate) sha256: &'static str,
    pub(crate) approx_bytes: u64,
}

impl ModelFile {
    pub(crate) fn url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo.path, self.repo.revision, self.file
        )
    }
}

/// A downloadable model named by its catalogue key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogModel {
    /// A Whisper model of [`WHISPER_MODELS`].
    Whisper(&'static WhisperModelInfo),
    /// [`DIARIZATION_MODEL`].
    Diarization,
}

/// Resolves a catalogue key to its model; `None` for a key the catalogue does not carry.
pub fn catalog_model(key: &str) -> Option<CatalogModel> {
    if key == DIARIZATION_MODEL.key {
        return Some(CatalogModel::Diarization);
    }
    whisper_model(key).map(CatalogModel::Whisper)
}

/// Where in the pipeline a model fits. Tier names, not scenarios — the class→role mapping lives
/// in `accel.rs` (`live_model_for_class`/`finalize_model_for_class`, key-pinned by its tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    /// `tiny` — dev/test only; Polish quality is poor.
    DevTest,
    /// `base` — smallest "OK-ish" for Polish; not recommended for real use.
    SmallestUsable,
    /// `small` — the live model on CPU-only and integrated-GPU hosts (ADR-085 tiering).
    CpuLive,
    /// `medium` — middle ground; clearly better Polish than `small`.
    Mid,
    /// `large-v3-turbo` — the live model on discrete-GPU hosts; also the finalize model on
    /// CPU/iGPU hosts (the largest that still finishes a long meeting there).
    GpuLive,
    /// `large-v3` — the finalize model on discrete-GPU hosts.
    Finalize,
}

/// Whether a model is a full-precision GGML model or a quantised variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quantization {
    /// Full-precision (`ggml-<size>.bin`).
    Full,
    /// `q5_0` quantisation — present for `medium`/`large-v3`/`large-v3-turbo`.
    Q5_0,
    /// `q5_1` quantisation — present for `tiny`/`base`/`small` (the scheme is
    /// inconsistent across sizes; the catalogue stores the exact filename).
    Q5_1,
}

/// One entry in the Whisper model catalogue.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WhisperModelInfo {
    /// Stable catalogue key (e.g. `"small"`, `"large-v3-turbo-q5_0"`). Used in
    /// config and Tauri commands; never derived from the filename.
    pub key: &'static str,
    /// The GGML filename on Hugging Face (e.g. `"ggml-small.bin"`).
    pub file: &'static str,
    /// Human-readable label for the UI (e.g. `"Small (multilingual)"`).
    pub display_name: &'static str,
    /// Approximate download size in bytes (from the HF API; the SHA256 check
    /// is authoritative — this is for "do I have room?" UI).
    pub approx_bytes: u64,
    /// SHA256 of the file (lowercase hex, 64 chars). Verified on download.
    pub sha256: &'static str,
    /// Where this model fits in the pipeline.
    pub role: ModelRole,
    /// Full-precision vs quantised.
    pub quantization: Quantization,
    /// Weakest host [`GpuClass`] this model keeps up with the live pass on
    /// (`None` = never live): `small` from CPU-only up, `large-v3-turbo` on discrete only.
    pub live_floor: Option<GpuClass>,
    /// SPDX-ish licence string for the model weights.
    pub license: &'static str,
}

impl WhisperModelInfo {
    pub(crate) fn download(&self) -> ModelFile {
        ModelFile {
            key: self.key,
            repo: WHISPER_HF_REPO,
            file: self.file,
            sha256: self.sha256,
            approx_bytes: self.approx_bytes,
        }
    }

    /// `true` when this model can serve the live pass on a host of GPU class `class`.
    pub fn live_capable_on(&self, class: GpuClass) -> bool {
        self.live_floor.is_some_and(|floor| class >= floor)
    }
}

/// Curated Whisper catalogue (PL+EN multilingual; `.en` English-only models omitted).
/// **Order matters** — the frontend renders this list as-is. Sizes/SHA256 from ADR-056 spike 0C.
pub(crate) const WHISPER_MODELS: &[WhisperModelInfo] = &[
    WhisperModelInfo {
        key: "small",
        file: "ggml-small.bin",
        display_name: "Small (multilingual) — fast, OK for live",
        approx_bytes: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        role: ModelRole::CpuLive,
        quantization: Quantization::Full,
        live_floor: Some(GpuClass::None),
        license: "MIT",
    },
    WhisperModelInfo {
        key: "small-q5_1",
        file: "ggml-small-q5_1.bin",
        display_name: "Small (quantised) — smallest live-capable",
        approx_bytes: 190_085_487,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        role: ModelRole::CpuLive,
        quantization: Quantization::Q5_1,
        live_floor: Some(GpuClass::None),
        license: "MIT",
    },
    WhisperModelInfo {
        key: "medium",
        file: "ggml-medium.bin",
        display_name: "Medium (multilingual) — better Polish",
        approx_bytes: 1_533_774_781,
        sha256: "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
        role: ModelRole::Mid,
        quantization: Quantization::Full,
        live_floor: None,
        license: "MIT",
    },
    WhisperModelInfo {
        key: "medium-q5_0",
        file: "ggml-medium-q5_0.bin",
        display_name: "Medium (quantised)",
        approx_bytes: 539_212_467,
        sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
        role: ModelRole::Mid,
        quantization: Quantization::Q5_0,
        live_floor: None,
        license: "MIT",
    },
    WhisperModelInfo {
        key: "large-v3-turbo",
        file: "ggml-large-v3-turbo.bin",
        display_name: "Large v3 Turbo — live on GPU/Metal",
        approx_bytes: 1_624_555_275,
        sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
        role: ModelRole::GpuLive,
        quantization: Quantization::Full,
        live_floor: Some(GpuClass::Discrete),
        license: "MIT",
    },
    WhisperModelInfo {
        key: "large-v3-turbo-q5_0",
        file: "ggml-large-v3-turbo-q5_0.bin",
        display_name: "Large v3 Turbo (quantised) — live on GPU/Metal, smaller",
        approx_bytes: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        role: ModelRole::GpuLive,
        quantization: Quantization::Q5_0,
        live_floor: Some(GpuClass::Discrete),
        license: "MIT",
    },
    WhisperModelInfo {
        key: "large-v3",
        file: "ggml-large-v3.bin",
        display_name: "Large v3 — best Polish (offline pass)",
        approx_bytes: 3_094_623_691,
        sha256: "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2",
        role: ModelRole::Finalize,
        quantization: Quantization::Full,
        live_floor: None,
        license: "MIT",
    },
    WhisperModelInfo {
        key: "large-v3-q5_0",
        file: "ggml-large-v3-q5_0.bin",
        display_name: "Large v3 (quantised) — offline pass, smaller",
        approx_bytes: 1_081_073_115,
        sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
        role: ModelRole::Finalize,
        quantization: Quantization::Q5_0,
        live_floor: None,
        license: "MIT",
    },
    WhisperModelInfo {
        key: "base",
        file: "ggml-base.bin",
        display_name: "Base (multilingual) — smallest, low accuracy",
        approx_bytes: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        role: ModelRole::SmallestUsable,
        quantization: Quantization::Full,
        live_floor: Some(GpuClass::None),
        license: "MIT",
    },
    WhisperModelInfo {
        key: "tiny",
        file: "ggml-tiny.bin",
        display_name: "Tiny — dev/test only",
        approx_bytes: 77_691_713,
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
        role: ModelRole::DevTest,
        quantization: Quantization::Full,
        live_floor: Some(GpuClass::None),
        license: "MIT",
    },
];

/// Looks up a Whisper model by its catalogue [`key`](WhisperModelInfo::key).
pub fn whisper_model(key: &str) -> Option<&'static WhisperModelInfo> {
    WHISPER_MODELS.iter().find(|m| m.key == key)
}

/// The Silero VAD model gating decode windows against hallucinations (ADR-056 Amendment 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VadModelInfo {
    /// Key the download is logged and capped under.
    pub key: &'static str,
    /// The GGML filename on Hugging Face (whisper.cpp's official conversion).
    pub file: &'static str,
    /// Download size in bytes (the SHA256 check is authoritative).
    pub approx_bytes: u64,
    /// SHA256 of the file (lowercase hex). Verified on download.
    pub sha256: &'static str,
    /// SPDX-ish licence string for the model weights.
    pub license: &'static str,
}

impl VadModelInfo {
    pub(crate) fn download(&self) -> ModelFile {
        ModelFile {
            key: self.key,
            repo: VAD_HF_REPO,
            file: self.file,
            sha256: self.sha256,
            approx_bytes: self.approx_bytes,
        }
    }
}

/// The one VAD model this build uses. v5.1.2 is the version whisper.cpp ships
/// its VAD support against; bump = edit this const.
pub(crate) const VAD_MODEL: VadModelInfo = VadModelInfo {
    key: "silero-vad",
    file: "ggml-silero-v5.1.2.bin",
    approx_bytes: 885_098,
    sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
    license: "MIT",
};

/// The speaker-diarization model of the optional offline-pass speaker attribution (ADR-098).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiarizationModelInfo {
    /// Stable key used in Tauri commands, download progress and `ModelsUsed`.
    pub key: &'static str,
    /// The GGUF filename on Hugging Face.
    pub file: &'static str,
    /// Human-readable label for the UI.
    pub display_name: &'static str,
    /// Download size in bytes (the SHA256 check is authoritative).
    pub approx_bytes: u64,
    /// SHA256 of the file (lowercase hex). Verified on download.
    pub sha256: &'static str,
    /// SPDX-ish licence string for the model weights.
    pub license: &'static str,
}

impl DiarizationModelInfo {
    pub(crate) fn download(&self) -> ModelFile {
        ModelFile {
            key: self.key,
            repo: DIARIZATION_HF_REPO,
            file: self.file,
            sha256: self.sha256,
            approx_bytes: self.approx_bytes,
        }
    }
}

/// The one diarization model this build uses: Nemotron-3 Diarization, q8_0 GGUF.
pub const DIARIZATION_MODEL: DiarizationModelInfo = DiarizationModelInfo {
    key: "nemotron-3-diarization-q8_0",
    file: "Nemotron-3-Diarization.q8_0.gguf",
    display_name: "Nemotron-3 Diarization",
    approx_bytes: 107_012_128,
    sha256: "08456d9e22cd9a323c0364d98375f3746d6e68507ebb705cd46438c534c7a3a1",
    license: "OpenMDW-1.1",
};

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn is_lower_hex(s: &str, len: usize) -> bool {
        s.len() == len
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }

    fn is_hex64(s: &str) -> bool {
        is_lower_hex(s, 64)
    }

    fn is_hex40(s: &str) -> bool {
        is_lower_hex(s, 40)
    }

    fn resolve_prefix(repo: HfRepo) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/",
            repo.path, repo.revision
        )
    }

    #[test]
    fn whisper_catalogue_is_non_empty_and_well_formed() {
        assert!(
            !WHISPER_MODELS.is_empty(),
            "Whisper catalogue must not be empty"
        );
        let mut keys: HashSet<&str> = HashSet::new();
        let mut files: HashSet<&str> = HashSet::new();
        for m in WHISPER_MODELS {
            assert!(keys.insert(m.key), "duplicate Whisper key: {}", m.key);
            assert!(files.insert(m.file), "duplicate Whisper file: {}", m.file);
            assert!(
                m.file.starts_with("ggml-") && m.file.ends_with(".bin"),
                "bad GGML filename: {}",
                m.file
            );
            assert!(
                is_hex64(m.sha256),
                "Whisper {} sha256 must be 64 lowercase hex chars, got {:?}",
                m.key,
                m.sha256
            );
            assert!(
                m.approx_bytes > 1_000_000,
                "Whisper {} approx_bytes implausibly small: {}",
                m.key,
                m.approx_bytes
            );
            assert!(
                !m.display_name.is_empty(),
                "Whisper {} display_name empty",
                m.key
            );
            assert!(!m.license.is_empty(), "Whisper {} license empty", m.key);
            let url = m.download().url();
            assert!(
                url.starts_with(&resolve_prefix(WHISPER_HF_REPO)),
                "Whisper {} url not from the expected HF repo: {url}",
                m.key
            );
            assert!(
                url.ends_with(m.file),
                "Whisper {} url does not end with its file: {url}",
                m.key
            );
        }
    }

    #[test]
    fn whisper_catalogue_has_the_v1_default_set() {
        assert!(
            whisper_model("small").is_some(),
            "v1 needs the `small` CPU-live model"
        );
        assert!(
            whisper_model("large-v3-turbo").is_some(),
            "v1 needs the `large-v3-turbo` GPU-live model"
        );
        assert!(
            whisper_model("large-v3").is_some(),
            "v1 needs the `large-v3` finalize model"
        );
        assert!(WHISPER_MODELS
            .iter()
            .any(|m| m.role == ModelRole::CpuLive && m.live_capable_on(GpuClass::None)));
        assert!(WHISPER_MODELS
            .iter()
            .any(|m| m.role == ModelRole::GpuLive && m.live_capable_on(GpuClass::Discrete)));
        assert!(WHISPER_MODELS.iter().any(|m| m.role == ModelRole::Finalize));
    }

    #[test]
    fn vad_model_is_well_formed() {
        let m = VAD_MODEL;
        assert!(
            m.file.starts_with("ggml-") && m.file.ends_with(".bin"),
            "bad GGML filename: {}",
            m.file
        );
        assert!(is_hex64(m.sha256));
        assert!(m.approx_bytes > 100_000 && m.approx_bytes < 10_000_000);
        assert!(!m.license.is_empty());
        let url = m.download().url();
        assert!(url.starts_with(&resolve_prefix(VAD_HF_REPO)));
        assert!(url.ends_with(m.file));
        assert!(WHISPER_MODELS.iter().all(|w| w.file != m.file));
    }

    #[test]
    fn diarization_model_is_well_formed() {
        let m = DIARIZATION_MODEL;
        assert!(m.file.ends_with(".gguf"), "bad GGUF filename: {}", m.file);
        assert!(is_hex64(m.sha256));
        assert!(m.approx_bytes > 10_000_000 && m.approx_bytes < 1_000_000_000);
        assert!(!m.license.is_empty());
        assert!(!m.display_name.is_empty());
        let url = m.download().url();
        assert!(url.starts_with(&resolve_prefix(DIARIZATION_HF_REPO)));
        assert!(url.ends_with(m.file));
        let host = reqwest::Url::parse(&url).unwrap();
        assert!(crate::consts::TRANSCRIPTION_MODEL_ALLOWED_REDIRECT_HOSTS
            .contains(&host.host_str().unwrap()));
    }

    #[test]
    fn a_catalogue_key_resolves_to_its_model_and_an_unknown_key_to_none() {
        assert_eq!(
            catalog_model(DIARIZATION_MODEL.key),
            Some(CatalogModel::Diarization)
        );
        assert_eq!(
            catalog_model("small"),
            Some(CatalogModel::Whisper(whisper_model("small").unwrap()))
        );
        assert_eq!(catalog_model(VAD_MODEL.key), None);
        assert_eq!(catalog_model(""), None);
        assert_eq!(catalog_model("nope"), None);
    }

    #[test]
    fn every_download_carries_its_own_key_file_hash_and_size() {
        let small = whisper_model("small").unwrap();
        for (file, key, name, sha, bytes) in [
            (
                small.download(),
                small.key,
                small.file,
                small.sha256,
                small.approx_bytes,
            ),
            (
                VAD_MODEL.download(),
                VAD_MODEL.key,
                VAD_MODEL.file,
                VAD_MODEL.sha256,
                VAD_MODEL.approx_bytes,
            ),
            (
                DIARIZATION_MODEL.download(),
                DIARIZATION_MODEL.key,
                DIARIZATION_MODEL.file,
                DIARIZATION_MODEL.sha256,
                DIARIZATION_MODEL.approx_bytes,
            ),
        ] {
            assert_eq!(
                (file.key, file.file, file.sha256, file.approx_bytes),
                (key, name, sha, bytes)
            );
            assert_eq!(
                file.url(),
                format!(
                    "https://huggingface.co/{}/resolve/{}/{name}",
                    file.repo.path, file.repo.revision
                )
            );
        }
    }

    fn all_downloads() -> Vec<ModelFile> {
        WHISPER_MODELS
            .iter()
            .map(WhisperModelInfo::download)
            .chain([VAD_MODEL.download(), DIARIZATION_MODEL.download()])
            .collect()
    }

    #[test]
    fn every_download_url_is_pinned_to_a_commit_not_a_branch() {
        for file in all_downloads() {
            assert!(
                is_hex40(file.repo.revision),
                "{}: revision must be a full 40-hex commit, got {:?}",
                file.key,
                file.repo.revision
            );
            let url = file.url();
            let revision = url
                .split("/resolve/")
                .nth(1)
                .and_then(|rest| rest.split('/').next())
                .unwrap();
            assert!(
                is_hex40(revision),
                "{}: url does not carry a commit: {url}",
                file.key
            );
        }
    }

    #[test]
    fn diarization_model_key_and_file_never_collide_with_other_models() {
        let m = DIARIZATION_MODEL;
        assert!(whisper_model(m.key).is_none());
        assert!(WHISPER_MODELS.iter().all(|w| w.file != m.file));
        assert_ne!(VAD_MODEL.file, m.file);
    }

    #[test]
    fn lookups_work() {
        assert_eq!(
            whisper_model("medium").map(|m| m.file),
            Some("ggml-medium.bin")
        );
        assert!(whisper_model("nope").is_none());
    }

    #[test]
    fn enums_round_trip_through_serde() {
        for r in [
            ModelRole::DevTest,
            ModelRole::SmallestUsable,
            ModelRole::CpuLive,
            ModelRole::Mid,
            ModelRole::GpuLive,
            ModelRole::Finalize,
        ] {
            let j = serde_json::to_string(&r).unwrap();
            assert_eq!(serde_json::from_str::<ModelRole>(&j).unwrap(), r);
        }
        for q in [Quantization::Full, Quantization::Q5_0, Quantization::Q5_1] {
            let j = serde_json::to_string(&q).unwrap();
            assert_eq!(serde_json::from_str::<Quantization>(&j).unwrap(), q);
        }
    }

    #[test]
    fn a_realistic_model_set_fits_under_the_global_dome() {
        let total: u64 = WHISPER_MODELS
            .iter()
            .filter(|m| matches!(m.quantization, Quantization::Full))
            .map(|m| m.approx_bytes)
            .sum::<u64>()
            + VAD_MODEL.approx_bytes
            + DIARIZATION_MODEL.approx_bytes;
        assert!(
            total < crate::consts::MAX_TOTAL_TRANSCRIPTION_MODELS_BYTES,
            "realistic model set ({total} B = {:.1} GiB) exceeds the global dome ({} B = {:.1} GiB) — raise MAX_TOTAL_TRANSCRIPTION_MODELS_BYTES",
            total as f64 / 1_073_741_824.0,
            crate::consts::MAX_TOTAL_TRANSCRIPTION_MODELS_BYTES,
            crate::consts::MAX_TOTAL_TRANSCRIPTION_MODELS_BYTES as f64 / 1_073_741_824.0,
        );
        let biggest = WHISPER_MODELS.iter().map(|m| m.approx_bytes).max().unwrap();
        assert!(biggest < crate::consts::MAX_TOTAL_TRANSCRIPTION_MODELS_BYTES);
    }
}
