use std::f32::consts::TAU;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    Unmuted,
    Muted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundConfig {
    pub volume: u8,
    pub mute_path: Option<PathBuf>,
    pub unmute_path: Option<PathBuf>,
}

impl Default for SoundConfig {
    fn default() -> Self {
        Self {
            volume: 100,
            mute_path: None,
            unmute_path: None,
        }
    }
}

const SAMPLE_RATE: u32 = 22_050;
const DEFAULT_CHIME_GAIN: f32 = 0.14;
const MAX_CUSTOM_WAV_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB safety cap

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_PCM: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

/// Non-blocking soft audio cue player using Win32 `PlaySoundW(SND_MEMORY | SND_ASYNC)`.
///
/// Both WAV payloads live in heap-allocated `Box<[u16]>` buffers (2-byte aligned for `PCWSTR`
/// and pinned at stable heap addresses even if `SoundPlayer` moves). Playback is stopped
/// synchronously before replacing or freeing either buffer.
pub struct SoundPlayer {
    volume: u8,
    unmute_wav: Box<[u16]>,
    mute_wav: Box<[u16]>,
}

impl SoundPlayer {
    #[must_use]
    pub fn from_config(cfg: &SoundConfig) -> Self {
        let volume = cfg.volume.min(100);
        let unmute_wav = load_or_default_cue(Cue::Unmuted, cfg.unmute_path.as_deref(), volume);
        let mute_wav = load_or_default_cue(Cue::Muted, cfg.mute_path.as_deref(), volume);
        Self {
            volume,
            unmute_wav,
            mute_wav,
        }
    }

    /// Stops any active async sound before swapping the in-memory WAV buffers so `PlaySoundW`
    /// never reads freed memory.
    pub fn reload(&mut self, cfg: &SoundConfig) {
        Self::stop_playback();
        let volume = cfg.volume.min(100);
        self.volume = volume;
        self.unmute_wav = load_or_default_cue(Cue::Unmuted, cfg.unmute_path.as_deref(), volume);
        self.mute_wav = load_or_default_cue(Cue::Muted, cfg.mute_path.as_deref(), volume);
    }

    fn stop_playback() {
        unsafe {
            let _ = PlaySoundW(PCWSTR::null(), None, SND_NODEFAULT);
        }
    }

    /// Plays the cue asynchronously, preempting any currently playing cue so rapid
    /// toggles always reflect the latest mute state.
    pub fn play(&self, cue: Cue) {
        if self.volume == 0 {
            return;
        }
        let wav = match cue {
            Cue::Unmuted => &self.unmute_wav,
            Cue::Muted => &self.mute_wav,
        };
        unsafe {
            // `SND_MEMORY` treats `pszSound` as an opaque pointer to an in-memory RIFF WAVE image.
            let _ = PlaySoundW(
                PCWSTR(wav.as_ptr()),
                None,
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }
}

impl Drop for SoundPlayer {
    fn drop(&mut self) {
        Self::stop_playback();
    }
}

/// Validates a user-selected `.wav` file from disk before saving its path in `config.ini`.
pub fn validate_custom_wav(path: &Path) -> Result<(), String> {
    let bytes = read_bounded_wav_file(path)?;
    validate_wav_bytes(&bytes)
}

fn load_or_default_cue(cue: Cue, custom_path: Option<&Path>, volume: u8) -> Box<[u16]> {
    if let Some(path) = custom_path
        && let Ok(bytes) = read_bounded_wav_file(path)
        && validate_wav_bytes(&bytes).is_ok()
    {
        let scaled = scale_wav_bytes(&bytes, volume);
        return bytes_to_words(&scaled);
    }
    build_builtin_cue(cue, volume)
}

fn build_builtin_cue(cue: Cue, volume: u8) -> Box<[u16]> {
    let gain = DEFAULT_CHIME_GAIN * (f32::from(volume.min(100)) / 100.0);
    let notes: &[(f32, u32)] = match cue {
        Cue::Unmuted => &[(620.0, 42), (880.0, 58)],
        Cue::Muted => &[(660.0, 42), (440.0, 58)],
    };
    bytes_to_words(&build_wav(notes, gain))
}

fn read_bounded_wav_file(path: &Path) -> Result<Vec<u8>, String> {
    let file =
        fs::File::open(path).map_err(|e| format!("could not open '{}': {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("could not inspect '{}': {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file", path.display()));
    }
    if meta.len() > MAX_CUSTOM_WAV_BYTES {
        return Err(format!(
            "'{}' is larger than the 2 MB limit for custom sound cues",
            path.display()
        ));
    }

    let mut bytes = Vec::with_capacity(meta.len() as usize);
    let mut bounded = file.take(MAX_CUSTOM_WAV_BYTES + 1);
    bounded
        .read_to_end(&mut bytes)
        .map_err(|e| format!("could not read '{}': {e}", path.display()))?;
    if bytes.len() as u64 > MAX_CUSTOM_WAV_BYTES {
        return Err(format!(
            "'{}' is larger than the 2 MB limit for custom sound cues",
            path.display()
        ));
    }
    Ok(bytes)
}

fn validate_wav_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("file is not a valid RIFF WAVE (.wav) audio file".to_string());
    }
    let mut has_fmt = false;
    let mut has_data = false;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let payload_start = offset + 8;
        let Some(payload_end) = payload_start.checked_add(size) else {
            break;
        };
        if payload_end > bytes.len() {
            break;
        }
        if id == b"fmt " && size >= 16 {
            has_fmt = true;
        } else if id == b"data" && size > 0 {
            has_data = true;
        }
        offset = payload_end.saturating_add(size & 1);
    }
    if has_fmt && has_data {
        Ok(())
    } else {
        Err("WAV file is missing valid audio format or sample data".to_string())
    }
}

/// Scales standard uncompressed PCM / IEEE-float WAV payloads in memory by `volume` (0..=100).
/// Non-PCM WAVs or `volume >= 100` pass through untouched.
fn scale_wav_bytes(bytes: &[u8], volume: u8) -> Vec<u8> {
    if volume >= 100 {
        return bytes.to_vec();
    }
    let factor = f32::from(volume) / 100.0;
    let mut out = bytes.to_vec();

    let mut fmt_code: Option<u16> = None;
    let mut bits_per_sample: u16 = 0;
    let mut data_range: Option<(usize, usize)> = None;

    let mut offset = 12usize;
    while offset + 8 <= out.len() {
        let id = &out[offset..offset + 4];
        let size = u32::from_le_bytes(out[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let start = offset + 8;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > out.len() {
            break;
        }
        if id == b"fmt " && size >= 16 {
            let tag = u16::from_le_bytes([out[start], out[start + 1]]);
            bits_per_sample = u16::from_le_bytes([out[start + 14], out[start + 15]]);
            fmt_code = if tag == WAVE_FORMAT_EXTENSIBLE && size >= 40 {
                let subfmt = &out[start + 24..start + 40];
                if subfmt == KSDATAFORMAT_SUBTYPE_PCM {
                    Some(WAVE_FORMAT_PCM)
                } else if subfmt == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                    Some(WAVE_FORMAT_IEEE_FLOAT)
                } else {
                    None
                }
            } else {
                Some(tag)
            };
        } else if id == b"data" {
            data_range = Some((start, end));
        }
        offset = end.saturating_add(size & 1);
    }

    let Some((start, end)) = data_range else {
        return out;
    };
    let data = &mut out[start..end];

    match (fmt_code, bits_per_sample) {
        (Some(WAVE_FORMAT_PCM), 8) => {
            // 8-bit WAV PCM is unsigned centered at 128.
            for b in data.iter_mut() {
                let centered = f32::from(*b) - 128.0;
                let scaled = (centered * factor + 128.0).round().clamp(0.0, 255.0) as u8;
                *b = scaled;
            }
        }
        (Some(WAVE_FORMAT_PCM), 16) => {
            for chunk in data.as_chunks_mut::<2>().0 {
                let s = i16::from_le_bytes(*chunk);
                let scaled = (f32::from(s) * factor)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                *chunk = scaled.to_le_bytes();
            }
        }
        (Some(WAVE_FORMAT_PCM), 24) => {
            for chunk in data.as_chunks_mut::<3>().0 {
                let sign_ext = if chunk[2] & 0x80 != 0 { 0xFF } else { 0x00 };
                let s = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], sign_ext]);
                let scaled = (s as f32 * factor).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
                let le = scaled.to_le_bytes();
                *chunk = [le[0], le[1], le[2]];
            }
        }
        (Some(WAVE_FORMAT_PCM), 32) => {
            for chunk in data.as_chunks_mut::<4>().0 {
                let s = i32::from_le_bytes(*chunk);
                let scaled = (f64::from(s) * f64::from(factor))
                    .round()
                    .clamp(f64::from(i32::MIN), f64::from(i32::MAX))
                    as i32;
                *chunk = scaled.to_le_bytes();
            }
        }
        (Some(WAVE_FORMAT_IEEE_FLOAT), 32) => {
            for chunk in data.as_chunks_mut::<4>().0 {
                let s = f32::from_le_bytes(*chunk);
                let scaled = (s * factor).clamp(-1.0, 1.0);
                *chunk = scaled.to_le_bytes();
            }
        }
        _ => {}
    }

    out
}

fn bytes_to_words(bytes: &[u8]) -> Box<[u16]> {
    let (chunks, remainder) = bytes.as_chunks::<2>();
    let mut words = Vec::with_capacity(chunks.len() + usize::from(!remainder.is_empty()));
    words.extend(chunks.iter().map(|&pair| u16::from_le_bytes(pair)));
    if let Some(&last) = remainder.first() {
        words.push(u16::from_le_bytes([last, 0]));
    }
    words.into_boxed_slice()
}

fn build_wav(notes: &[(f32, u32)], volume: f32) -> Vec<u8> {
    let pcm = synthesize_chime(notes, volume);
    let data_bytes = (pcm.len() * 2) as u32;
    let riff_size = 36 + data_bytes;

    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // WAVE_FORMAT_PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    for sample in pcm {
        wav.extend_from_slice(&sample.to_le_bytes());
    }

    wav
}

fn synthesize_chime(notes: &[(f32, u32)], volume: f32) -> Vec<i16> {
    let total_samples: usize = notes
        .iter()
        .map(|&(_, ms)| (SAMPLE_RATE as usize * ms as usize) / 1000)
        .sum();
    let mut pcm = Vec::with_capacity(total_samples);

    for &(freq, ms) in notes {
        let count = (SAMPLE_RATE as usize * ms as usize) / 1000;
        let fade = (count / 6).max(1);
        for i in 0..count {
            let t = i as f32 / SAMPLE_RATE as f32;
            let env = if i < fade {
                i as f32 / fade as f32
            } else if i >= count - fade {
                (count - 1 - i) as f32 / fade as f32
            } else {
                1.0
            };
            // Smooth Hermite envelope prevents clicks/pops at note edges.
            let smooth_env = env * env * (3.0 - 2.0 * env);
            let sample = (TAU * freq * t).sin() * volume * smooth_env;
            pcm.push((sample * f32::from(i16::MAX)) as i16);
        }
    }

    pcm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_riff_wave_headers() {
        let wav = build_wav(&[(620.0, 42), (880.0, 58)], DEFAULT_CHIME_GAIN);
        assert!(validate_wav_bytes(&wav).is_ok());

        let riff_size = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
        let data_size = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(riff_size + 8, wav.len());
        assert_eq!(data_size + 44, wav.len());
        assert!(data_size > 0);
    }

    #[test]
    fn scales_16bit_pcm_wav_samples_by_volume() {
        let full = build_wav(&[(620.0, 20)], 0.5);
        let half = scale_wav_bytes(&full, 50);
        assert_eq!(full.len(), half.len());

        let mut checked_nonzero = false;
        for (a, b) in full[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .zip(half[44..].as_chunks::<2>().0.iter())
        {
            let sa = i16::from_le_bytes(*a);
            let sb = i16::from_le_bytes(*b);
            if sa.abs() > 100 {
                checked_nonzero = true;
                let expected = (f32::from(sa) * 0.5).round() as i16;
                assert!((sb - expected).abs() <= 1);
            }
        }
        assert!(checked_nonzero);

        let silent = scale_wav_bytes(&full, 0);
        assert!(silent[44..].iter().all(|&b| b == 0));
    }

    #[test]
    fn rejects_invalid_wav_and_falls_back_to_builtin_chime() {
        assert!(validate_wav_bytes(b"not a wav file").is_err());

        let missing = PathBuf::from("C:\\definitely_missing_hush_rs_cue_9999.wav");
        let fallback = load_or_default_cue(Cue::Muted, Some(&missing), 75);
        let expected = build_builtin_cue(Cue::Muted, 75);
        assert_eq!(fallback, expected);
    }
}
