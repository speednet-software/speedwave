//! Host-side meeting transcription — SSOT layer (ADR-056). Capture + Whisper + model store;
//! gated behind `audio-transcription` (CLI never enables it). Optional speaker diarization of
//! the meeting channel in the offline pass (ADR-098).

pub(crate) mod accel;
pub(crate) mod audio;
#[cfg(target_os = "macos")]
mod audio_macos;
#[cfg(windows)]
mod audio_windows;
pub(crate) mod diarizer;
mod gpu_probe;
mod import;
pub(crate) mod mix;
pub(crate) mod model_catalog;
mod model_store;
pub(crate) mod recording;
pub(crate) mod transcriber;
pub(crate) mod transcript;
pub(crate) mod transcript_driver;
pub(crate) mod transcript_store;

pub use accel::{
    accel_label, decode_threads, finalize_model_for_this_build, gpu_class,
    live_model_for_this_build, GpuClass,
};
pub(crate) use audio::CaptureWarning;
pub use audio::{
    wav_duration, AudioCapture, AudioSource, AudioSourceInfo, CaptureCapabilities,
    FileAudioCapture, IMPORTED_FILE_NOT_CAPTURED, SAMPLE_RATE_HZ,
};
pub use diarizer::{DiarizeError, Diarizer, DiarizerLoader, NemotronDiarizer, SpeakerTurn};
pub use import::{supported_formats, IMPORT_EXTENSIONS};
pub use model_catalog::{
    catalog_model, whisper_model, CatalogModel, WhisperModelInfo, DIARIZATION_MODEL,
};
pub use model_store::{DownloadProgress, ModelStatusEntry, ModelStore, ModelStoreError};
pub use transcriber::{
    DecodeCancel, Language, Segment, TranscribeOptions, Transcriber, WhisperCppTranscriber,
};
pub use transcript::{TranscriptSession, TranscriptStatus, TranscriptSummary};
pub use transcript_driver::{
    run_finalize, DriverConfig, DriverError, FinalizeConfig, StopSignal, TranscriptDriver,
};
pub use transcript_store::{StoreError, TranscriptEvent, TranscriptStore};

use std::path::PathBuf;

/// `<data_dir>/transcripts/` (perms 0o700, files 0o600 — contains audio).
pub(crate) fn transcripts_dir() -> PathBuf {
    crate::consts::data_dir().join(crate::consts::TRANSCRIPTS_SUBDIR)
}

/// `<data_dir>/models/` (whisper/).
pub(crate) fn models_dir() -> PathBuf {
    crate::consts::data_dir().join(crate::consts::MODELS_SUBDIR)
}

/// Resolves the `AudioCapture` backend for this host: macOS = bundled `audio-capture-cli`
/// (CoreAudio taps); Windows = WASAPI loopback via `wasapi` (mic via cpal); else = file input.
pub fn detect_audio_capture() -> Box<dyn AudioCapture> {
    #[cfg(target_os = "macos")]
    {
        Box::new(audio_macos::MacOsAudioCapture::new())
    }
    #[cfg(windows)]
    {
        Box::new(audio_windows::WasapiAudioCapture::new())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Box::new(FileAudioCapture::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirs_are_under_the_data_dir() {
        let transcripts = transcripts_dir();
        let models = models_dir();
        assert!(transcripts.ends_with(crate::consts::TRANSCRIPTS_SUBDIR));
        assert!(models.ends_with(crate::consts::MODELS_SUBDIR));
        assert_eq!(
            transcripts.parent(),
            models.parent(),
            "both dirs must live directly under the same data_dir"
        );
        assert!(
            transcripts
                .parent()
                .is_some_and(|p| p.file_name().is_some()),
            "data-dir parent must be non-empty"
        );
    }

    #[test]
    fn detect_audio_capture_picks_the_host_backend() {
        let caps = detect_audio_capture().capabilities();
        if cfg!(target_os = "macos") {
            assert!(caps.supports_system_audio);
        } else if cfg!(windows) {
            assert!(caps.note.is_some());
        } else {
            assert!(!caps.supports_system_audio);
        }
        assert!(caps.note.is_some());
    }
}
