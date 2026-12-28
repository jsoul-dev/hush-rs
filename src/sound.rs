use std::f32::consts::TAU;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    Unmuted,
    Muted,
}

const SAMPLE_RATE: u32 = 22_050;

/// Non-blocking soft audio cue player using Win32 `PlaySoundW(SND_MEMORY | SND_ASYNC)`.
///
/// Both WAV payloads live in heap-allocated `Box<[u16]>` buffers (2-byte aligned for `PCWSTR`
/// and pinned at stable heap addresses even if `SoundPlayer` moves). `Drop` stops playback
/// synchronously before freeing the buffers.
pub struct SoundPlayer {
    unmute_wav: Box<[u16]>,
    mute_wav: Box<[u16]>,
}

impl SoundPlayer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            unmute_wav: build_wav_words(&[(620.0, 42), (880.0, 58)], 0.14),
            mute_wav: build_wav_words(&[(660.0, 42), (440.0, 58)], 0.14),
        }
    }

    /// Plays the cue asynchronously, preempting any currently playing cue so rapid
    /// toggles always reflect the latest mute state.
    pub fn play(&self, cue: Cue) {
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
        unsafe {
            // Stop any active async playback before `unmute_wav` / `mute_wav` are freed.
            let _ = PlaySoundW(PCWSTR::null(), None, SND_NODEFAULT);
        }
    }
}

fn build_wav_words(notes: &[(f32, u32)], volume: f32) -> Box<[u16]> {
    let bytes = build_wav(notes, volume);
    let (chunks, remainder) = bytes.as_chunks::<2>();
    debug_assert!(remainder.is_empty());
    chunks
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect::<Vec<u16>>()
        .into_boxed_slice()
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
        let wav = build_wav(&[(620.0, 42), (880.0, 58)], 0.14);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");

        let riff_size = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
        let data_size = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(riff_size + 8, wav.len());
        assert_eq!(data_size + 44, wav.len());
        assert!(data_size > 0);
    }
}
