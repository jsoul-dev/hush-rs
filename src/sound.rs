use std::f32::consts::TAU;
use std::sync::mpsc::{self, SyncSender};
use std::thread;
use std::time::Duration;
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
    waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutUnprepareHeader, waveOutWrite,
};
use windows::Win32::Media::MMSYSERR_NOERROR;

#[derive(Debug, Clone, Copy)]
pub enum Cue {
    Unmuted,
    Muted,
}

/// Non-blocking soft audio cue player backed by a single lightweight worker thread.
pub struct SoundPlayer {
    tx: SyncSender<Cue>,
}

impl SoundPlayer {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel::<Cue>(4);
        let _ = thread::Builder::new()
            .name("mic-cue".to_string())
            .stack_size(64 * 1024)
            .spawn(move || {
                let mut unmute_pcm = synthesize_chime(&[(620.0, 42), (880.0, 58)], 0.14);
                let mut mute_pcm = synthesize_chime(&[(660.0, 42), (440.0, 58)], 0.14);

                while let Ok(mut latest) = rx.recv() {
                    // Drain any queued cues so rapid toggles only play the latest state.
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    match latest {
                        Cue::Unmuted => play_pcm(&mut unmute_pcm),
                        Cue::Muted => play_pcm(&mut mute_pcm),
                    }
                }
            });
        Self { tx }
    }

    pub fn play(&self, cue: Cue) {
        let _ = self.tx.try_send(cue);
    }
}

const SAMPLE_RATE: u32 = 22_050;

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
            // Smooth Hann-like edge shaping to avoid any click/pop.
            let smooth_env = env * env * (3.0 - 2.0 * env);
            let sample = (TAU * freq * t).sin() * volume * smooth_env;
            pcm.push((sample * i16::MAX as f32) as i16);
        }
    }

    pcm
}

fn play_pcm(pcm: &mut [i16]) {
    if pcm.is_empty() {
        return;
    }

    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };

    unsafe {
        let mut hwo = HWAVEOUT::default();
        let res = waveOutOpen(
            Some(&mut hwo),
            WAVE_MAPPER,
            &format,
            None,
            None,
            CALLBACK_NULL,
        );
        if res != MMSYSERR_NOERROR {
            return;
        }

        let mut hdr = WAVEHDR {
            lpData: windows::core::PSTR(pcm.as_mut_ptr() as *mut u8),
            dwBufferLength: std::mem::size_of_val(pcm) as u32,
            ..Default::default()
        };

        let hdr_size = std::mem::size_of::<WAVEHDR>() as u32;
        if waveOutPrepareHeader(hwo, &mut hdr, hdr_size) == MMSYSERR_NOERROR {
            if waveOutWrite(hwo, &mut hdr, hdr_size) == MMSYSERR_NOERROR {
                let mut waited_ms = 0u32;
                while (hdr.dwFlags & WHDR_DONE) == 0 && waited_ms < 250 {
                    thread::sleep(Duration::from_millis(5));
                    waited_ms += 5;
                }
            }
            let _ = waveOutUnprepareHeader(hwo, &mut hdr, hdr_size);
        }

        let _ = waveOutClose(hwo);
    }
}
