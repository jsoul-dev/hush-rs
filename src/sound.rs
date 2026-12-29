use std::f32::consts::TAU;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FLAGS, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::core::{PCWSTR, PWSTR, w};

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
            volume: 50,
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
            let _ = PlaySoundW(PCWSTR::null(), None, SND_FLAGS(0));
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

/// Opens a native Windows file picker filtered to `.wav` files without changing the process CWD.
pub fn pick_wav_file(owner: HWND, title: &str) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 4096];
    let filter: Vec<u16> = "WAV Audio (*.wav)\0*.wav\0All Files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY,
        lpstrDefExt: w!("wav"),
        ..Default::default()
    };

    if !unsafe { GetOpenFileNameW(&raw mut ofn).as_bool() } {
        return None;
    }

    let len = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..len])))
}

/// Validates a user-selected `.wav` file from disk before saving its path in `config.ini`.
pub fn validate_custom_wav(path: &Path) -> Result<(), String> {
    let bytes = read_bounded_wav_file(path)?;
    parse_wav(&bytes).map(|_| ())
}

struct ParsedWav {
    riff_end: usize,
    fmt_code: Option<u16>,
    bits_per_sample: u16,
    data_range: (usize, usize),
}

/// Strictly validates the RIFF container bounds and every nested chunk so `PlaySoundW(SND_MEMORY)`
/// can never read past the end of the heap-allocated `Box<[u16]>` buffer.
fn parse_wav(bytes: &[u8]) -> Result<ParsedWav, String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("file is not a valid RIFF WAVE (.wav) audio file".to_string());
    }

    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let riff_end = 8usize
        .checked_add(riff_size)
        .ok_or_else(|| "WAV RIFF header size overflows".to_string())?;
    if riff_size < 36 || riff_end > bytes.len() {
        return Err("WAV RIFF header size does not match file length".to_string());
    }

    let mut fmt_code: Option<u16> = None;
    let mut bits_per_sample: u16 = 0;
    let mut has_fmt = false;
    let mut data_range: Option<(usize, usize)> = None;

    let mut offset = 12usize;
    while offset < riff_end {
        if offset + 8 > riff_end {
            return Err("WAV contains a truncated chunk header".to_string());
        }
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let start = offset + 8;
        let end = start
            .checked_add(size)
            .ok_or_else(|| "WAV chunk size overflows".to_string())?;
        if end > riff_end {
            return Err("WAV chunk extends past RIFF container end".to_string());
        }

        if id == b"fmt " {
            if size < 16 {
                return Err("WAV fmt chunk is too small".to_string());
            }
            let tag = u16::from_le_bytes([bytes[start], bytes[start + 1]]);
            let channels = u16::from_le_bytes([bytes[start + 2], bytes[start + 3]]);
            let sample_rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
            let block_align = u16::from_le_bytes([bytes[start + 12], bytes[start + 13]]);
            bits_per_sample = u16::from_le_bytes([bytes[start + 14], bytes[start + 15]]);
            if channels == 0 || sample_rate == 0 || block_align == 0 {
                return Err("WAV fmt chunk has invalid audio parameters".to_string());
            }
            fmt_code = if tag == WAVE_FORMAT_EXTENSIBLE {
                if size < 40 {
                    return Err("WAV extensible fmt chunk is truncated".to_string());
                }
                let subfmt = &bytes[start + 24..start + 40];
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
            has_fmt = true;
        } else if id == b"data" && size > 0 {
            data_range = Some((start, end));
        }

        let padded_end = end
            .checked_add(size & 1)
            .ok_or_else(|| "WAV chunk padding overflows".to_string())?;
        if padded_end > riff_end {
            return Err("WAV chunk padding extends past RIFF container end".to_string());
        }
        offset = padded_end;
    }

    let Some(data_range) = data_range else {
        return Err("WAV file is missing audio sample data".to_string());
    };
    if !has_fmt {
        return Err("WAV file is missing fmt chunk".to_string());
    }

    Ok(ParsedWav {
        riff_end,
        fmt_code,
        bits_per_sample,
        data_range,
    })
}

fn load_or_default_cue(cue: Cue, custom_path: Option<&Path>, volume: u8) -> Box<[u16]> {
    if let Some(path) = custom_path
        && let Ok(bytes) = read_bounded_wav_file(path)
        && let Ok(parsed) = parse_wav(&bytes)
    {
        let scaled = scale_wav_bytes(&bytes[..parsed.riff_end], &parsed, volume);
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

/// Scales standard uncompressed PCM / IEEE-float WAV payloads in memory by `volume` (0..=100).
/// Non-PCM WAVs or `volume >= 100` pass through untouched.
fn scale_wav_bytes(bytes: &[u8], parsed: &ParsedWav, volume: u8) -> Vec<u8> {
    let mut out = bytes.to_vec();
    if volume >= 100 {
        return out;
    }

    let factor = f32::from(volume) / 100.0;
    let (start, end) = parsed.data_range;
    let data = &mut out[start..end];

    match (parsed.fmt_code, parsed.bits_per_sample) {
        (Some(WAVE_FORMAT_PCM), 8) => {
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
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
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
        let parsed = parse_wav(&wav).unwrap();
        assert_eq!(parsed.riff_end, wav.len());
        assert_eq!(parsed.data_range.0, 44);
        assert_eq!(parsed.data_range.1, wav.len());
    }

    #[test]
    fn scales_16bit_pcm_wav_samples_by_volume() {
        let full = build_wav(&[(620.0, 20)], 0.5);
        let parsed = parse_wav(&full).unwrap();
        let half = scale_wav_bytes(&full, &parsed, 50);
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

        let silent = scale_wav_bytes(&full, &parsed, 0);
        assert!(silent[44..].iter().all(|&b| b == 0));
    }

    #[test]
    fn rejects_malformed_or_oversized_riff_headers_and_falls_back() {
        assert!(parse_wav(b"not a wav file").is_err());

        // Inflated RIFF size (would cause PlaySoundW heap over-read if accepted!)
        let mut inflated = build_wav(&[(620.0, 20)], 0.5);
        inflated[4..8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert!(parse_wav(&inflated).is_err());

        // Trailing truncated/overflowing chunk inside RIFF container
        let mut trailing_bad = build_wav(&[(620.0, 20)], 0.5);
        trailing_bad.extend_from_slice(b"JUNK");
        trailing_bad.extend_from_slice(&999_999u32.to_le_bytes());
        let new_riff = (trailing_bad.len() - 8) as u32;
        trailing_bad[4..8].copy_from_slice(&new_riff.to_le_bytes());
        assert!(parse_wav(&trailing_bad).is_err());

        let missing = PathBuf::from("C:\\definitely_missing_hush_rs_cue_9999.wav");
        let fallback = load_or_default_cue(Cue::Muted, Some(&missing), 75);
        let expected = build_builtin_cue(Cue::Muted, 75);
        assert_eq!(fallback, expected);
    }
}
