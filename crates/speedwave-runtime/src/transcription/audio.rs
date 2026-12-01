//! The `AudioCapture` trait: the seam between OS-specific backends (Windows WASAPI, macOS
//! CoreAudio taps) and the engine, plus `FileAudioCapture`, its WAV-backed test/dev impl.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Sample rate every `AudioStream` delivers — Whisper's input rate. Capture
/// backends resample their device-native rate down to this.
pub const SAMPLE_RATE_HZ: u32 = 16_000;

/// Chunk granularity `FileAudioCapture` delivers (and the rough cadence real backends aim for —
/// the macOS CLI's framed stdout protocol uses ~200 ms chunks, ADR-056). A reasonable default.
pub(crate) const CHUNK_DURATION: Duration = Duration::from_millis(200);

/// UI label for the default "system loopback + your microphone" source every backend offers
/// first (ADR-056 dec. 15). Single source so all backends and the Angular fixture agree.
pub(crate) const DEFAULT_MIXED_SOURCE_LABEL: &str =
    "Whole meeting (system audio + your microphone)";

/// What to capture.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum AudioSource {
    /// All system audio output (the "everything" loopback). Always available.
    SystemWide,
    /// A specific microphone input device (the user's own voice).
    Microphone {
        /// Device id (`None` = system default input).
        device: Option<String>,
    },
    /// System audio + your microphone, mixed into one mono stream (the meeting
    /// default). The system side is always the full loopback.
    Mixed {
        /// The microphone device for "your side" (`None` = default input).
        mic: Option<String>,
    },
    /// An audio file imported from disk (SPEED-462): never captured, so no backend starts it.
    ImportedFile,
}

/// Why a backend refuses [`AudioSource::ImportedFile`]: a recording made from a file has no
/// device to capture, so it cannot be started or continued.
pub const IMPORTED_FILE_NOT_CAPTURED: &str =
    "an imported audio file is not a capture source; import the file again instead";

/// A capturable source the UI can offer the user, as returned by
/// `AudioCapture::enumerate_sources()`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AudioSourceInfo {
    /// The source to pass to `start()` if the user picks this entry.
    pub source: AudioSource,
    /// Human-readable label (e.g. `"System (everything)"`, `"Microphone: …"`).
    pub label: String,
}

/// What a capture backend on this host can do — surfaced to the UI.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaptureCapabilities {
    /// `true` if capturing the system loopback at all is possible on this host
    /// (e.g. `false` on macOS < 14.2).
    pub supports_system_audio: bool,
    /// `true` if a microphone input is available.
    pub supports_microphone: bool,
    /// Short human-readable note for the UI when something is limited, else `None`.
    pub note: Option<String>,
}

impl CaptureCapabilities {
    /// The capabilities of `FileAudioCapture` / a dev environment: it can
    /// "capture" from a file path only; nothing real.
    pub fn file_only() -> Self {
        Self {
            supports_system_audio: false,
            supports_microphone: false,
            note: Some("File input only (no live capture backend on this build/OS)".to_string()),
        }
    }
}

/// One chunk of captured PCM: 16 kHz `f32` samples in `[-1.0, 1.0]`, plus the offset of this
/// chunk's first sample from recording start. `Mixed` sources deliver both channels, paired.
#[derive(Debug, Clone)]
pub struct AudioChunk {
    /// 16 kHz mono samples: the only channel, or the system side when `mic` is set.
    pub samples: Vec<f32>,
    /// Mic-side samples index-aligned with `samples` (`Mixed` captures only) —
    /// decoded separately so quiet speech never competes with loud playback.
    pub mic: Option<Vec<f32>>,
    /// Offset of `samples[0]` from the start of capture.
    pub offset: Duration,
}

impl AudioChunk {
    /// An empty idle keepalive: a bounded `next_chunk` wait returns it so the caller regains
    /// control (and can honour its stop signal) while the source delivers nothing.
    pub fn keepalive() -> Self {
        Self {
            samples: Vec::new(),
            mic: None,
            offset: Duration::ZERO,
        }
    }

    /// `true` for an idle keepalive. Consumers must check this before any shape check —
    /// a keepalive carries `mic: None` even on a two-channel stream.
    pub fn is_keepalive(&self) -> bool {
        self.samples.is_empty()
    }
}

/// Errors a capture backend can produce.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    /// The requested source isn't supported on this host (e.g. system loopback
    /// on macOS < 14.2, or a missing sound server).
    #[error("audio source not supported on this host: {0}")]
    Unsupported(String),
    /// The OS denied the recording permission (or, on macOS system audio,
    /// the tap silently delivered only silence — detected by the backend).
    #[error("audio recording permission denied: {0}")]
    PermissionDenied(String),
    /// No capture device available (no input device, no audio device on a CI
    /// runner, etc.).
    #[error("no audio device available: {0}")]
    NoDevice(String),
    /// The capture child process / API failed.
    #[error("audio capture failed: {0}")]
    Failed(String),
    /// I/O error (reading a WAV file, a pipe, …).
    #[error("audio I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Non-fatal capture-health warnings a backend surfaces to the UI (ADR-056:
/// a consent-broken tap delivers silence, not an error — detect and say so).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureWarning {
    /// The system-audio side has produced only digital silence since start.
    SystemAudioSilent,
    /// The mic stopped delivering; recording continues with system audio only.
    MicrophoneStalled,
    /// System audio stopped delivering; recording continues with the mic only.
    SystemAudioStalled,
    /// Captured audio was dropped before it reached the recording — that span is missing from
    /// both the WAV and the transcript.
    AudioDropped,
    /// A registered audio part contributed nothing to the offline pass — the
    /// finalized transcript is missing that span (resumed parts, ADR-056 Am. 10).
    RecordingPartMissing,
    /// Speaker diarization of the offline pass failed; the transcript is complete without
    /// speaker labels (ADR-098).
    SpeakerAttributionFailed,
    /// Speaker diarization was on but its model is not downloaded; the transcript has no
    /// speaker labels (ADR-098).
    SpeakerModelMissing,
}

/// A capture-health transition: a warning raised, or a prior one recovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureHealth {
    /// The degradation began.
    Raised(CaptureWarning),
    /// The degraded side recovered.
    Cleared(CaptureWarning),
}

/// A live (or file-backed) stream of `AudioChunk`s. `next_chunk()` returns `Ok(None)` at end of
/// stream (EOF for a file; a live backend ends via dropping it). `Send` for background pumping.
pub trait AudioStream: Send {
    /// Block (bounded) for the next chunk. `Ok(None)` = stream finished; an empty chunk is an
    /// idle keepalive the caller skips. `Err(_)` = capture broke (driver flips to `Failed`).
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, CaptureError>;

    /// Drains capture-health transitions since the last call (default: none).
    fn take_health(&mut self) -> Vec<CaptureHealth> {
        Vec::new()
    }
}

/// RMS of a PCM span (0.0 for an empty span).
pub(crate) fn rms(pcm: &[f32]) -> f32 {
    if pcm.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = pcm.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / pcm.len() as f64).sqrt() as f32
}

/// Flags a system-audio stream that has been pure digital silence since start
/// (the signature of a consent-broken CoreAudio tap or a wrong loopback device).
#[derive(Debug, Default)]
pub(crate) struct ZeroStreakDetector {
    samples_seen: u64,
    nonzero_seen: bool,
    reported: bool,
}

/// Silence-warning threshold: this much all-zero audio from the start.
pub(crate) const SILENT_AFTER_SAMPLES: u64 = SAMPLE_RATE_HZ as u64 * 15;

impl ZeroStreakDetector {
    /// Feeds samples; one-shot `Raised` after [`SILENT_AFTER_SAMPLES`] of pure
    /// zeros, one-shot `Cleared` if signal arrives after the warning fired.
    pub(crate) fn feed(&mut self, samples: &[f32]) -> Option<CaptureHealth> {
        if self.nonzero_seen {
            return None;
        }
        if samples.iter().any(|&s| s != 0.0) {
            self.nonzero_seen = true;
            if self.reported {
                log::info!(
                    target: "transcription::capture",
                    "system audio started delivering signal after the silent-start warning"
                );
                return Some(CaptureHealth::Cleared(CaptureWarning::SystemAudioSilent));
            }
            return None;
        }
        if self.reported {
            return None;
        }
        self.samples_seen += samples.len() as u64;
        if self.samples_seen >= SILENT_AFTER_SAMPLES {
            self.reported = true;
            log::warn!(
                target: "transcription::capture",
                "system audio has been pure silence since capture start — likely a missing/broken System Audio Recording permission"
            );
            return Some(CaptureHealth::Raised(CaptureWarning::SystemAudioSilent));
        }
        None
    }
}

/// A host audio-capture backend. Resolved per-OS at runtime (the same pattern
/// as `ContainerRuntime`); `FileAudioCapture` is the dev/test implementor.
pub trait AudioCapture: Send + Sync {
    /// What this backend can do on this host.
    fn capabilities(&self) -> CaptureCapabilities;

    /// List the sources the user can pick from (input devices, "System (everything)"). May be
    /// empty (no devices / nothing playing yet).
    fn enumerate_sources(&self) -> Result<Vec<AudioSourceInfo>, CaptureError>;

    /// Start capturing `source`. Validation against `capabilities()` is the caller's job, but a
    /// backend may also reject an unsupported source with `CaptureError::Unsupported`.
    fn start(&self, source: AudioSource) -> Result<Box<dyn AudioStream>, CaptureError>;
}

/// "Captures" from a WAV file by streaming it back in [`CHUNK_DURATION`] chunks (file path at
/// construction or via `Microphone{device:Some("<path>")}`); any rate/format converts to 16 kHz.
pub struct FileAudioCapture {
    /// Default path used when `start()` is called with a non-path source.
    default_path: Option<PathBuf>,
}

impl FileAudioCapture {
    /// A `FileAudioCapture` with no fixed path — `start()` must be given the
    /// path via `Microphone { device: Some("<path>") }`.
    pub fn new() -> Self {
        Self { default_path: None }
    }

    fn resolve_path(&self, source: &AudioSource) -> Result<PathBuf, CaptureError> {
        if let Some(p) = &self.default_path {
            return Ok(p.clone());
        }
        match source {
            AudioSource::Microphone { device: Some(path) } => Ok(PathBuf::from(path)),
            other => Err(CaptureError::Unsupported(format!(
                "FileAudioCapture needs a file path (set at construction, or pass Microphone{{device:Some(path)}}); got {other:?}"
            ))),
        }
    }
}

impl Default for FileAudioCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioCapture for FileAudioCapture {
    fn capabilities(&self) -> CaptureCapabilities {
        CaptureCapabilities::file_only()
    }

    fn enumerate_sources(&self) -> Result<Vec<AudioSourceInfo>, CaptureError> {
        Ok(self
            .default_path
            .iter()
            .map(|p| AudioSourceInfo {
                source: AudioSource::Microphone {
                    device: Some(p.to_string_lossy().into_owned()),
                },
                label: format!("File: {}", p.display()),
            })
            .collect())
    }

    fn start(&self, source: AudioSource) -> Result<Box<dyn AudioStream>, CaptureError> {
        let path = self.resolve_path(&source)?;
        let mono16k = read_wav_as_mono_16k(&path)?;
        let frames_per_chunk =
            (SAMPLE_RATE_HZ as u128 * CHUNK_DURATION.as_millis() / 1000) as usize;
        Ok(Box::new(FilePlaybackStream {
            samples: mono16k,
            pos: 0,
            frames_per_chunk: frames_per_chunk.max(1),
        }))
    }
}

/// The `AudioStream` returned by `FileAudioCapture::start()`.
struct FilePlaybackStream {
    samples: Vec<f32>,
    pos: usize,
    frames_per_chunk: usize,
}

impl AudioStream for FilePlaybackStream {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, CaptureError> {
        if self.pos >= self.samples.len() {
            return Ok(None);
        }
        let end = (self.pos + self.frames_per_chunk).min(self.samples.len());
        let chunk = AudioChunk {
            samples: self.samples[self.pos..end].to_vec(),
            mic: None,
            offset: Duration::from_micros(
                (self.pos as u128 * 1_000_000 / SAMPLE_RATE_HZ as u128) as u64,
            ),
        };
        self.pos = end;
        Ok(Some(chunk))
    }
}

/// Parses a WAV file into mono `f32` samples (no resampling). Returns the downmixed samples and
/// the file's sample rate so callers can choose to resample or trust it.
pub(crate) fn parse_wav_to_mono_f32(path: &Path) -> Result<(Vec<f32>, u32), CaptureError> {
    let (channels, rate) = parse_wav_to_channels_f32(path)?;
    let mono = match channels.len() {
        0 => Vec::new(),
        1 => channels.into_iter().next().unwrap_or_default(),
        n => {
            let len = channels.iter().map(Vec::len).min().unwrap_or(0);
            (0..len)
                .map(|i| channels.iter().map(|ch| ch[i]).sum::<f32>() / n as f32)
                .collect()
        }
    };
    Ok((mono, rate))
}

/// Parses a WAV file into per-channel `f32` samples (no resampling, no downmix).
/// Returns one `Vec` per channel plus the file's sample rate.
pub fn parse_wav_to_channels_f32(path: &Path) -> Result<(Vec<Vec<f32>>, u32), CaptureError> {
    let wav = WavSamples::open(path)?;
    let rate = wav.rate;
    let mut out: Vec<Vec<f32>> = (0..wav.channels)
        .map(|_| Vec::with_capacity(wav.frames))
        .collect();
    wav.for_each(|channel, sample| out[channel].push(sample))?;
    Ok((out, rate))
}

pub(super) fn append_wav_channel_f32(
    path: &Path,
    channel: usize,
    out: &mut Vec<f32>,
) -> Result<usize, CaptureError> {
    let wav = WavSamples::open(path)?;
    out.reserve(wav.frames);
    let start = out.len();
    wav.for_each(|ch, sample| {
        if ch == channel {
            out.push(sample);
        }
    })?;
    Ok(out.len() - start)
}

struct WavSamples {
    reader: hound::WavReader<std::io::BufReader<std::fs::File>>,
    format: WavSampleFormat,
    channels: usize,
    frames: usize,
    rate: u32,
}

enum WavSampleFormat {
    Int16,
    Float32,
}

impl WavSamples {
    fn open(path: &Path) -> Result<Self, CaptureError> {
        let open_error = |e: &dyn std::fmt::Display| {
            CaptureError::Failed(format!("open WAV {}: {e}", path.display()))
        };
        let file = std::fs::File::open(path).map_err(|e| open_error(&e))?;
        let file_len = file.metadata().map_err(|e| open_error(&e))?.len();
        let reader =
            hound::WavReader::new(std::io::BufReader::new(file)).map_err(|e| open_error(&e))?;
        let spec = reader.spec();
        let format = match (spec.bits_per_sample, spec.sample_format) {
            (16, hound::SampleFormat::Int) => WavSampleFormat::Int16,
            (32, hound::SampleFormat::Float) => WavSampleFormat::Float32,
            (bits, fmt) => {
                return Err(CaptureError::Failed(format!(
                    "unsupported WAV format ({bits}-bit {fmt:?}) — need 16-bit int or 32-bit float"
                )))
            }
        };
        let channels = usize::from(spec.channels.max(1));
        let frame_bytes = u64::from(spec.bits_per_sample / 8) * channels as u64;
        let frames = u64::from(reader.duration()).min(file_len / frame_bytes);
        Ok(Self {
            reader,
            format,
            channels,
            frames: usize::try_from(frames).unwrap_or(0),
            rate: spec.sample_rate,
        })
    }

    fn for_each(mut self, mut f: impl FnMut(usize, f32)) -> Result<(), CaptureError> {
        let channels = self.channels;
        let mut channel = 0;
        let mut emit = |sample: f32| {
            f(channel, sample);
            channel = if channel + 1 == channels {
                0
            } else {
                channel + 1
            };
        };
        match self.format {
            WavSampleFormat::Int16 => {
                for sample in self.reader.samples::<i16>() {
                    let sample = sample
                        .map_err(|e| CaptureError::Failed(format!("read i16 samples: {e}")))?;
                    emit(f32::from(sample) / 32_768.0);
                }
            }
            WavSampleFormat::Float32 => {
                for sample in self.reader.samples::<f32>() {
                    emit(
                        sample
                            .map_err(|e| CaptureError::Failed(format!("read f32 samples: {e}")))?,
                    );
                }
            }
        }
        Ok(())
    }
}

/// Duration of a WAV file from its header (`None` when unreadable or the header
/// carries a zero sample rate). Never decodes samples — cheap on long recordings.
pub fn wav_duration(path: &Path) -> Option<Duration> {
    let reader = hound::WavReader::open(path).ok()?;
    let rate = reader.spec().sample_rate;
    if rate == 0 {
        return None;
    }
    Some(Duration::from_secs_f64(
        f64::from(reader.duration()) / f64::from(rate),
    ))
}

/// Rewrites the RIFF and `data` sizes of a WAV whose writer never finalized (the app closed mid
/// recording, so `hound` left both at 0). Returns `true` when it changed the header.
pub(crate) fn repair_wav_header(path: &Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let file_len = file.metadata()?.len();
    let mut riff = [0u8; 12];
    if file_len < 12 || file.read_exact(&mut riff).is_err() {
        return Ok(false);
    }
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Ok(false);
    }
    let mut pos: u64 = 12;
    let mut block_align: u64 = 1;
    while pos + 8 <= file_len {
        let mut head = [0u8; 8];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut head)?;
        let declared = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        if &head[0..4] == b"fmt " && declared >= 14 {
            let mut fmt = [0u8; 14];
            file.read_exact(&mut fmt)?;
            block_align = u64::from(u16::from_le_bytes([fmt[12], fmt[13]])).max(1);
        }
        if &head[0..4] == b"data" {
            let available = file_len - (pos + 8);
            let data_len = (available - available % block_align).min(u64::from(u32::MAX));
            let riff_len = (file_len - 8).min(u64::from(u32::MAX));
            let stored_riff = u64::from(u32::from_le_bytes([riff[4], riff[5], riff[6], riff[7]]));
            if declared == data_len && stored_riff == riff_len {
                return Ok(false);
            }
            file.seek(SeekFrom::Start(4))?;
            file.write_all(&(riff_len as u32).to_le_bytes())?;
            file.seek(SeekFrom::Start(pos + 4))?;
            file.write_all(&(data_len as u32).to_le_bytes())?;
            file.sync_all()?;
            return Ok(true);
        }
        pos += 8 + declared + (declared & 1);
    }
    Ok(false)
}

/// File-backed dev path: parse + resample to 16 kHz.
fn read_wav_as_mono_16k(path: &Path) -> Result<Vec<f32>, CaptureError> {
    let (mono, rate) = parse_wav_to_mono_f32(path)?;
    Ok(resample_linear(&mono, rate, SAMPLE_RATE_HZ))
}

/// Decodes raw little-endian f32 bytes into samples. Trailing bytes (`len % 4`)
/// are silently truncated — the caller already aligns to 4-byte frames.
pub(crate) fn bytes_to_f32_samples(raw: &[u8]) -> Vec<f32> {
    raw.chunks_exact(4)
        .map(|f| f32::from_le_bytes([f[0], f[1], f[2], f[3]]))
        .collect()
}

/// Spawns a background thread draining a child's stderr into the log so it can't deadlock on a
/// full pipe. `target` distinguishes log lines per capture backend.
pub(crate) fn drain_child_stderr(
    child: &mut std::process::Child,
    target: &'static str,
) -> ChildStderr {
    use std::io::BufRead;
    let collected = ChildStderr::default();
    if let Some(stderr) = child.stderr.take() {
        let sink = collected.clone();
        std::thread::spawn(move || {
            let reader = std::io::BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if line.to_ascii_lowercase().contains("denied") {
                    log::warn!(target: "transcription::capture", "{target}: {line}");
                } else {
                    log::debug!(target: "transcription::capture", "{target}: {line}");
                }
                if let Ok(mut lines) = sink.lines.lock() {
                    if lines.len() < MAX_STDERR_LINES {
                        lines.push(line);
                    }
                }
            }
            sink.done.store(true, std::sync::atomic::Ordering::SeqCst);
        });
    } else {
        collected
            .done
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    collected
}

/// Cap on buffered child-stderr lines (diagnostics only).
const MAX_STDERR_LINES: usize = 50;

/// Handle to a capture child's collected stderr (see [`drain_child_stderr`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct ChildStderr {
    lines: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl ChildStderr {
    /// Joined stderr lines; waits up to `timeout` for the drain to finish
    /// (the child must already have exited, else this just times out).
    pub(crate) fn wait_snapshot(&self, timeout: Duration) -> String {
        let deadline = std::time::Instant::now() + timeout;
        while !self.done.load(std::sync::atomic::Ordering::SeqCst)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.lines.lock().map(|l| l.join("; ")).unwrap_or_default()
    }
}

/// Best-effort graceful kill: skip if already exited, else SIGKILL + reap.
pub(crate) fn kill_child_gracefully(child: &mut std::process::Child) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Linear-interpolation resampler. `src` is mono; returns unchanged when `from == to`.
/// Deliberately simple — production backends use real resamplers; this is dev/test-only.
fn resample_linear(src: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || src.is_empty() {
        return src.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let out_len = ((src.len() as f64) * ratio).round() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 / ratio;
        let i0 = src_pos.floor() as usize;
        let i1 = (i0 + 1).min(src.len() - 1);
        let frac = (src_pos - i0 as f64) as f32;
        let s0 = src[i0.min(src.len() - 1)];
        let s1 = src[i1];
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    impl FileAudioCapture {
        pub(in crate::transcription) fn for_file(path: impl AsRef<Path>) -> Self {
            Self {
                default_path: Some(path.as_ref().to_path_buf()),
            }
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    #[test]
    fn rms_of_known_signals() {
        assert_eq!(rms(&[]), 0.0);
        assert!((rms(&vec![0.5f32; 100]) - 0.5).abs() < 1e-6);
        assert!((rms(&vec![-0.5f32; 100]) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn audio_source_kinds_match_ts_union() {
        let src = include_str!("../../../../desktop/src/src/app/models/transcript.ts");
        for (source, kind) in [
            (AudioSource::SystemWide, "system_wide"),
            (AudioSource::Microphone { device: None }, "microphone"),
            (AudioSource::Mixed { mic: None }, "mixed"),
            (AudioSource::ImportedFile, "imported_file"),
        ] {
            let json = serde_json::to_value(&source).unwrap();
            assert_eq!(json["kind"], kind);
            assert!(
                src.contains(&format!("{{ kind: '{kind}'")),
                "models/transcript.ts AudioSource must carry the '{kind}' kind"
            );
        }
    }

    #[test]
    fn file_capture_refuses_an_imported_file() {
        let err = FileAudioCapture::new()
            .start(AudioSource::ImportedFile)
            .err()
            .unwrap();
        assert!(matches!(err, CaptureError::Unsupported(_)), "{err:?}");
    }

    #[test]
    fn capture_warning_variants_match_ts_union() {
        let src = include_str!("../../../../desktop/src/src/app/models/transcript.ts");
        for (variant, json) in [
            (CaptureWarning::SystemAudioSilent, "system_audio_silent"),
            (CaptureWarning::MicrophoneStalled, "microphone_stalled"),
            (CaptureWarning::SystemAudioStalled, "system_audio_stalled"),
            (CaptureWarning::AudioDropped, "audio_dropped"),
            (
                CaptureWarning::RecordingPartMissing,
                "recording_part_missing",
            ),
            (
                CaptureWarning::SpeakerAttributionFailed,
                "speaker_attribution_failed",
            ),
            (CaptureWarning::SpeakerModelMissing, "speaker_model_missing"),
        ] {
            assert_eq!(
                serde_json::to_string(&variant).unwrap(),
                format!("\"{json}\"")
            );
            assert!(
                src.contains(json),
                "models/transcript.ts must carry '{json}'"
            );
        }
        assert!(
            src.contains("kind: 'capture_warning'"),
            "TS TranscriptEvent union must carry the capture_warning kind"
        );
        assert!(
            src.contains("kind: 'capture_warning_cleared'"),
            "TS TranscriptEvent union must carry the capture_warning_cleared kind"
        );
    }

    #[test]
    fn zero_streak_detector_fires_once_only_for_pure_silence() {
        let mut z = ZeroStreakDetector::default();
        let five_secs = vec![0.0f32; SAMPLE_RATE_HZ as usize * 5];
        assert_eq!(z.feed(&five_secs), None);
        assert_eq!(z.feed(&five_secs), None);
        assert_eq!(
            z.feed(&five_secs),
            Some(CaptureHealth::Raised(CaptureWarning::SystemAudioSilent))
        );
        assert_eq!(z.feed(&five_secs), None);
        let mut z2 = ZeroStreakDetector::default();
        assert_eq!(z2.feed(&[0.0, 0.001]), None);
        assert_eq!(
            z2.feed(&vec![0.0f32; SAMPLE_RATE_HZ as usize * 20]),
            None,
            "signal was seen — never warn"
        );
    }

    #[test]
    fn zero_streak_detector_clears_once_when_signal_finally_arrives() {
        let mut z = ZeroStreakDetector::default();
        let five_secs = vec![0.0f32; SAMPLE_RATE_HZ as usize * 5];
        for _ in 0..3 {
            let _ = z.feed(&five_secs);
        }
        assert_eq!(
            z.feed(&[0.0, 0.2]),
            Some(CaptureHealth::Cleared(CaptureWarning::SystemAudioSilent))
        );
        assert_eq!(z.feed(&[0.3]), None);
        assert_eq!(z.feed(&five_secs), None, "disarmed for good after signal");
    }

    /// Writes a 16-bit-int WAV to a temp dir from mono samples at `rate`/`channels` (duplicated
    /// across channels). Returns the `TempDir` guard (keeps the file alive) and the WAV path.
    fn write_temp_wav(
        samples_mono: &[f32],
        rate: u32,
        channels: u16,
    ) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.wav");
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for &s in samples_mono {
            let v = (s.clamp(-1.0, 1.0) * 32_767.0) as i16;
            for _ in 0..channels {
                w.write_sample(v).unwrap();
            }
        }
        w.finalize().unwrap();
        (dir, path)
    }

    fn sine(n: usize, rate: u32, freq: f32) -> Vec<f32> {
        (0..n)
            .map(|i| 0.3 * (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn file_capture_streams_a_16k_mono_wav_in_chunks() {
        let samples = sine(16_000, 16_000, 220.0);
        let (_guard, path) = write_temp_wav(&samples, 16_000, 1);
        let cap = FileAudioCapture::for_file(&path);
        assert_eq!(
            cap.capabilities().note.as_deref(),
            Some("File input only (no live capture backend on this build/OS)")
        );
        let mut stream = cap.start(AudioSource::SystemWide).unwrap();
        let mut total = 0usize;
        let mut last_offset = Duration::ZERO;
        let mut chunks = 0;
        while let Some(c) = stream.next_chunk().unwrap() {
            assert!(
                c.samples.len() <= 16_000 / 5,
                "chunk should be ≤ 200 ms ({} frames)",
                c.samples.len()
            );
            assert!(c.offset >= last_offset, "offsets must be monotonic");
            last_offset = c.offset;
            total += c.samples.len();
            chunks += 1;
        }
        assert_eq!(total, 16_000, "all samples delivered");
        assert_eq!(chunks, 5, "1 s of audio at 200 ms chunks = 5 chunks");
        assert!(
            stream.next_chunk().unwrap().is_none(),
            "stream stays exhausted"
        );
    }

    #[test]
    fn file_capture_downmixes_stereo_and_resamples() {
        let samples = sine(24_000, 48_000, 440.0);
        let (_guard, path) = write_temp_wav(&samples, 48_000, 2);
        let cap = FileAudioCapture::for_file(&path);
        let mut stream = cap.start(AudioSource::SystemWide).unwrap();
        let mut total = 0usize;
        while let Some(c) = stream.next_chunk().unwrap() {
            for s in &c.samples {
                assert!(s.is_finite() && s.abs() <= 1.0, "samples stay in range");
            }
            total += c.samples.len();
        }
        let expected = 16_000 / 2;
        assert!(
            (total as i64 - expected as i64).abs() <= 8,
            "resampled length ~{expected}, got {total}"
        );
    }

    #[test]
    fn file_capture_can_take_the_path_via_the_source_argument() {
        let samples = sine(8_000, 16_000, 330.0);
        let (_guard, path) = write_temp_wav(&samples, 16_000, 1);
        let cap = FileAudioCapture::new();
        assert!(cap.enumerate_sources().unwrap().is_empty());
        let mut stream = cap
            .start(AudioSource::Microphone {
                device: Some(path.to_string_lossy().into_owned()),
            })
            .unwrap();
        let mut total = 0;
        while let Some(c) = stream.next_chunk().unwrap() {
            total += c.samples.len();
        }
        assert_eq!(total, 8_000);
    }

    /// `Box<dyn AudioStream>` has no `Debug`, so `unwrap_err()` won't compile — pattern-match.
    fn start_err(cap: &dyn AudioCapture, source: AudioSource) -> CaptureError {
        match cap.start(source) {
            Ok(_) => panic!("expected start() to fail"),
            Err(e) => e,
        }
    }

    #[test]
    fn file_capture_rejects_a_non_path_source_when_unbound() {
        let cap = FileAudioCapture::new();
        let err = start_err(&cap, AudioSource::SystemWide);
        assert!(
            matches!(err, CaptureError::Unsupported(_)),
            "expected Unsupported, got {err:?}"
        );
    }

    #[test]
    fn file_capture_errors_cleanly_on_a_missing_file() {
        let cap = FileAudioCapture::for_file("/nonexistent/definitely/not/here.wav");
        let err = start_err(&cap, AudioSource::SystemWide);
        assert!(
            matches!(err, CaptureError::Failed(_)),
            "expected Failed, got {err:?}"
        );
    }

    #[test]
    fn file_capture_errors_cleanly_on_a_corrupt_wav() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corrupt.wav");
        std::fs::write(&path, b"RIFF\x00\x00\x00\x00not a real wav at all").unwrap();
        let cap = FileAudioCapture::for_file(&path);
        let err = start_err(&cap, AudioSource::SystemWide);
        assert!(
            matches!(err, CaptureError::Failed(_)),
            "expected Failed, got {err:?}"
        );
    }

    #[test]
    fn empty_wav_yields_an_empty_stream() {
        let (_guard, path) = write_temp_wav(&[], 16_000, 1);
        let cap = FileAudioCapture::for_file(&path);
        let mut stream = cap.start(AudioSource::SystemWide).unwrap();
        assert!(
            stream.next_chunk().unwrap().is_none(),
            "no samples → no chunks"
        );
    }

    /// Hand-crafts a minimal 16-bit mono PCM WAV so headers hound's writer
    /// refuses (e.g. a zero sample rate) can still be planted.
    fn write_raw_wav(path: &Path, rate: u32, frames: u32) {
        let data_len = frames * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&rate.saturating_mul(2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn wav_duration_reads_the_header_of_a_valid_file() {
        let (_g1, mono) = write_temp_wav(&vec![0.1f32; 8_000], 16_000, 1);
        assert_eq!(wav_duration(&mono), Some(Duration::from_millis(500)));
        let (_g2, stereo) = write_temp_wav(&vec![0.1f32; 4_000], 16_000, 2);
        assert_eq!(wav_duration(&stereo), Some(Duration::from_millis(250)));
        let (_g3, empty) = write_temp_wav(&[], 16_000, 1);
        assert_eq!(wav_duration(&empty), Some(Duration::ZERO));
    }

    #[test]
    fn wav_duration_rejects_a_zero_sample_rate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zero-rate.wav");
        write_raw_wav(&path, 0, 100);
        assert_eq!(wav_duration(&path), None, "rate 0 must never divide");
        let ok = dir.path().join("ok.wav");
        write_raw_wav(&ok, 16_000, 8_000);
        assert_eq!(wav_duration(&ok), Some(Duration::from_millis(500)));
    }

    fn zero_wav_sizes(path: &Path) {
        let mut b = std::fs::read(path).unwrap();
        b[4..8].copy_from_slice(&0u32.to_le_bytes());
        b[40..44].copy_from_slice(&0u32.to_le_bytes());
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn repair_wav_header_restores_the_sizes_an_unfinalized_writer_left_at_zero() {
        let (_g, path) = write_temp_wav(&vec![0.1f32; 8_000], 16_000, 2);
        let intact = std::fs::read(&path).unwrap();
        zero_wav_sizes(&path);
        assert_eq!(wav_duration(&path), Some(Duration::ZERO));

        assert!(repair_wav_header(&path).unwrap());
        assert_eq!(wav_duration(&path), Some(Duration::from_millis(500)));
        assert_eq!(std::fs::read(&path).unwrap(), intact);
        assert!(
            !repair_wav_header(&path).unwrap(),
            "a repaired header is left alone"
        );
    }

    #[test]
    fn repair_wav_header_leaves_a_finalized_file_untouched() {
        let (_g, path) = write_temp_wav(&vec![0.2f32; 1_600], 16_000, 1);
        let before = std::fs::read(&path).unwrap();
        assert!(!repair_wav_header(&path).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn repair_wav_header_drops_a_trailing_partial_frame() {
        let (_g, path) = write_temp_wav(&vec![0.1f32; 100], 16_000, 2);
        zero_wav_sizes(&path);
        let mut b = std::fs::read(&path).unwrap();
        b.extend_from_slice(&[1, 2, 3]);
        std::fs::write(&path, b).unwrap();

        assert!(repair_wav_header(&path).unwrap());
        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.duration(), 100, "only whole stereo frames count");
    }

    #[test]
    fn repair_wav_header_ignores_non_wav_and_header_only_files() {
        let dir = tempfile::tempdir().unwrap();
        let garbage = dir.path().join("garbage.wav");
        std::fs::write(&garbage, vec![0xAAu8; 200]).unwrap();
        assert!(!repair_wav_header(&garbage).unwrap());
        assert_eq!(std::fs::read(&garbage).unwrap(), vec![0xAAu8; 200]);

        let short = dir.path().join("short.wav");
        std::fs::write(&short, b"RIFF").unwrap();
        assert!(!repair_wav_header(&short).unwrap());

        let header_only = dir.path().join("header.wav");
        write_raw_wav(&header_only, 16_000, 0);
        assert!(!repair_wav_header(&header_only).unwrap());

        assert_eq!(
            repair_wav_header(&dir.path().join("missing.wav"))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn wav_duration_is_none_for_unreadable_or_corrupt_files() {
        assert_eq!(wav_duration(Path::new("/no/such/file.wav")), None);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("garbage.wav");
        std::fs::write(&path, vec![0xAAu8; 200]).unwrap();
        assert_eq!(wav_duration(&path), None);
    }

    fn write_wav_samples<S: hound::Sample + Copy>(
        path: &Path,
        channels: u16,
        bits_per_sample: u16,
        sample_format: hound::SampleFormat,
        interleaved: &[S],
    ) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: 16_000,
            bits_per_sample,
            sample_format,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for &s in interleaved {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
    }

    fn assert_reserved_exactly(channels: &[Vec<f32>]) {
        for ch in channels {
            assert_eq!(
                ch.capacity(),
                ch.len(),
                "each channel is reserved from the header frame count and never regrows"
            );
        }
    }

    #[test]
    fn parse_wav_to_channels_splits_16_bit_frames_into_their_channels() {
        let dir = tempfile::tempdir().unwrap();
        let stereo = dir.path().join("stereo.wav");
        write_wav_samples(
            &stereo,
            2,
            16,
            hound::SampleFormat::Int,
            &[16_384i16, -32_768, 0, 8_192, -16_384, 32_767],
        );

        let (channels, rate) = parse_wav_to_channels_f32(&stereo).unwrap();

        assert_eq!(rate, 16_000);
        assert_eq!(
            channels,
            vec![vec![0.5, 0.0, -0.5], vec![-1.0, 0.25, 32_767.0 / 32_768.0]]
        );
        assert_reserved_exactly(&channels);

        let mono = dir.path().join("mono.wav");
        write_wav_samples(
            &mono,
            1,
            16,
            hound::SampleFormat::Int,
            &[16_384i16, -8_192, 0],
        );
        let (channels, _) = parse_wav_to_channels_f32(&mono).unwrap();
        assert_eq!(channels, vec![vec![0.5, -0.25, 0.0]]);
        assert_reserved_exactly(&channels);
    }

    #[test]
    fn parse_wav_to_channels_splits_float_frames_into_their_channels() {
        let dir = tempfile::tempdir().unwrap();
        let stereo = dir.path().join("stereo.wav");
        write_wav_samples(
            &stereo,
            2,
            32,
            hound::SampleFormat::Float,
            &[0.1f32, -0.9, 0.2, -0.8],
        );

        let (channels, _) = parse_wav_to_channels_f32(&stereo).unwrap();

        assert_eq!(channels, vec![vec![0.1, 0.2], vec![-0.9, -0.8]]);
        assert_reserved_exactly(&channels);

        let mono = dir.path().join("mono.wav");
        write_wav_samples(&mono, 1, 32, hound::SampleFormat::Float, &[0.75f32]);
        let (channels, _) = parse_wav_to_channels_f32(&mono).unwrap();
        assert_eq!(channels, vec![vec![0.75]]);
    }

    #[test]
    fn parse_wav_to_channels_returns_one_empty_channel_per_channel_of_an_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.wav");
        write_wav_samples::<i16>(&path, 2, 16, hound::SampleFormat::Int, &[]);

        let (channels, _) = parse_wav_to_channels_f32(&path).unwrap();

        assert_eq!(channels, vec![Vec::<f32>::new(), Vec::new()]);
    }

    #[test]
    fn parse_wav_to_channels_rejects_a_format_other_than_16_bit_int_or_32_bit_float() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("i32.wav");
        write_wav_samples(&path, 1, 32, hound::SampleFormat::Int, &[1i32, 2]);

        let err = parse_wav_to_channels_f32(&path).unwrap_err();

        assert!(
            err.to_string()
                .contains("unsupported WAV format (32-bit Int)"),
            "{err}"
        );
    }

    #[test]
    fn parse_wav_to_channels_fails_on_a_missing_file_or_a_header_that_overstates_the_data() {
        let err = parse_wav_to_channels_f32(Path::new("/no/such/file.wav")).unwrap_err();
        assert!(err.to_string().contains("open WAV"), "{err}");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("overstated.wav");
        write_wav_samples(&path, 2, 16, hound::SampleFormat::Int, &[1i16, 2, 3, 4]);
        let mut b = std::fs::read(&path).unwrap();
        b[40..44].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        std::fs::write(&path, b).unwrap();

        let err = parse_wav_to_channels_f32(&path).unwrap_err();

        assert!(err.to_string().contains("read i16 samples"), "{err}");
    }

    #[test]
    fn append_wav_channel_adds_only_the_chosen_channel_after_what_the_buffer_holds() {
        let dir = tempfile::tempdir().unwrap();
        let stereo = dir.path().join("stereo.wav");
        write_wav_samples(
            &stereo,
            2,
            16,
            hound::SampleFormat::Int,
            &[16_384i16, -32_768, 8_192, 0, -16_384, 32_767],
        );
        let mut buf = vec![0.0f32; 2];

        let meeting = append_wav_channel_f32(&stereo, 0, &mut buf).unwrap();

        assert_eq!(meeting, 3);
        assert_eq!(buf, vec![0.0, 0.0, 0.5, 0.25, -0.5]);

        let mic = append_wav_channel_f32(&stereo, 1, &mut buf).unwrap();
        assert_eq!(mic, 3);
        assert_eq!(&buf[5..], &[-1.0, 0.0, 32_767.0 / 32_768.0]);

        assert_eq!(append_wav_channel_f32(&stereo, 2, &mut buf).unwrap(), 0);
        assert_eq!(buf.len(), 8);
    }

    #[test]
    fn append_wav_channel_fails_on_a_missing_file_and_leaves_the_buffer_alone() {
        let mut buf = vec![0.5f32];

        let err = append_wav_channel_f32(Path::new("/no/such/file.wav"), 0, &mut buf).unwrap_err();

        assert!(err.to_string().contains("open WAV"), "{err}");
        assert_eq!(buf, vec![0.5]);
    }

    #[test]
    fn bytes_to_f32_decodes_le_and_drops_a_trailing_partial_sample() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&1.0f32.to_le_bytes());
        raw.extend_from_slice(&(-0.5f32).to_le_bytes());
        raw.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
        assert_eq!(bytes_to_f32_samples(&raw), vec![1.0, -0.5]);
        assert!(bytes_to_f32_samples(&[]).is_empty());
        assert!(bytes_to_f32_samples(&[1, 2, 3]).is_empty());
    }

    #[test]
    fn resample_linear_is_identity_when_rates_match() {
        let v = sine(100, 16_000, 100.0);
        assert_eq!(resample_linear(&v, 16_000, 16_000), v);
        assert!(resample_linear(&[], 48_000, 16_000).is_empty());
    }

    #[test]
    fn audio_source_round_trips_through_serde() {
        let cases = [
            AudioSource::SystemWide,
            AudioSource::Microphone { device: None },
            AudioSource::Microphone {
                device: Some("/tmp/x.wav".into()),
            },
            AudioSource::Mixed {
                mic: Some("default".into()),
            },
        ];
        for c in cases {
            let j = serde_json::to_string(&c).unwrap();
            let back: AudioSource = serde_json::from_str(&j).unwrap();
            assert_eq!(back, c, "round-trip failed for {c:?} (json: {j})");
        }
        let old = r#"{"kind":"mixed","system":{"kind":"system_wide"},"mic":null}"#;
        assert_eq!(
            serde_json::from_str::<AudioSource>(old).unwrap(),
            AudioSource::Mixed { mic: None }
        );
        let j = serde_json::to_value(AudioSource::Microphone { device: None }).unwrap();
        assert_eq!(j["kind"], "microphone");
    }

    #[test]
    fn capabilities_round_trip_through_serde() {
        let c = CaptureCapabilities {
            supports_system_audio: true,
            supports_microphone: false,
            note: Some("x".into()),
        };
        let back: CaptureCapabilities =
            serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        assert!(!CaptureCapabilities::file_only().supports_system_audio);
    }
}
