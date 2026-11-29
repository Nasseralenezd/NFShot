//! Camera-shutter sound played after a screenshot is saved.
//! The sound is synthesized here (no audio file to ship or license) and played
//! with the Windows PlaySound API straight from memory, without blocking.

use std::sync::OnceLock;

const RATE: u32 = 44_100;

/// A complete 16-bit mono WAV file in memory. Kept for the life of the app,
/// because asynchronous playback reads from it after `play` returns.
fn shutter_wav() -> &'static [u8] {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    WAV.get_or_init(|| wav(&shutter_samples()))
}

/// Two short clicks (shutter opening and closing): a burst of noise for the
/// mechanical snap plus a low thump for body, each fading out quickly.
fn shutter_samples() -> Vec<i16> {
    let len = (RATE as f32 * 0.19) as usize;
    let mut out = vec![0f32; len];
    let mut seed: u32 = 0x9E37_79B9;
    let mut noise = move || {
        // xorshift32: deterministic, so the sound is identical every time.
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    for (start_ms, gain) in [(0.0f32, 1.0f32), (62.0, 0.75)] {
        let start = (start_ms / 1000.0 * RATE as f32) as usize;
        let mut lowpass = 0.0f32;
        for (i, s) in out.iter_mut().enumerate().skip(start) {
            let t = (i - start) as f32 / RATE as f32;
            let snap_env = (-t / 0.006).exp();
            let body_env = (-t / 0.022).exp();
            if snap_env < 1e-4 && body_env < 1e-4 {
                break;
            }
            lowpass += 0.35 * (noise() - lowpass); // soften the hiss a little
            let thump = (2.0 * std::f32::consts::PI * 150.0 * t).sin();
            *s += gain * (0.75 * lowpass * snap_env + 0.45 * thump * body_env);
        }
    }
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs())).max(1e-6);
    out.iter().map(|v| (v / peak * 0.55 * i16::MAX as f32) as i16).collect()
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    b.extend_from_slice(&2u16.to_le_bytes()); // block align
    b.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

/// Plays the shutter sound without blocking. Failures are ignored on purpose:
/// a missing audio device must never stop a screenshot from being saved.
pub fn play_shutter() {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    let wav = shutter_wav();
    // SAFETY: with SND_MEMORY the first argument points at a WAV image; ours is
    // 'static, so it stays valid for the whole asynchronous playback.
    unsafe {
        PlaySoundW(wav.as_ptr() as *const u16, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutter_is_a_valid_short_wav() {
        let w = shutter_wav();
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        let samples = (w.len() - 44) / 2;
        let secs = samples as f32 / RATE as f32;
        assert!(secs > 0.1 && secs < 0.3, "length {secs}s");
        // Loud enough to hear, never clipping.
        let peak = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs()).max().unwrap();
        assert!(peak > 10_000 && peak < i16::MAX as u16);
    }
}
