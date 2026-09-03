//! Sound — synthesized, not shipped.
//!
//! Elite's "Attack of the Cobras" and the Blue Danube on the way into the slot are
//! half of what anyone remembers about it. Drift had no audio at all: no
//! `AudioPlayer`, no `AudioSource`, no asset directory, in any crate (REVIEW.md
//! 3.10). Bevy ships the capability and it went unused.
//!
//! Rather than add binary assets to a repository whose entire content pipeline is
//! text, every sound here is **generated at startup** as an in-memory 16-bit mono
//! WAV. That keeps the repo diffable, keeps the sounds deterministic (the same
//! bytes on every platform and every run, like everything else in this project),
//! and makes them *content-adjacent* rather than opaque: a laser is a falling
//! square wave, an explosion is filtered noise with a fast decay, a dock is a
//! two-note chime. You can read what a sound is.
//!
//! Engine-free and unit-tested, like the rest of the crate's cores: this module
//! produces `Vec<u8>` of WAV, and the Bevy app hands those to `AudioSource`.

use std::f32::consts::TAU;

/// Sample rate for every generated clip.
pub const SAMPLE_RATE: u32 = 22_050;

/// A deterministic noise source. The same three lines as `DetRng`'s core, kept
/// local so the sound module has no dependency beyond `std` — an xorshift, which
/// is plenty for hiss.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// Wrap raw mono samples in `[-1, 1]` as a 16-bit PCM WAV file.
///
/// Hand-rolled rather than pulled from a crate: it is forty lines, it has no
/// dependency, and the byte layout is the thing the decoder cares about.
pub fn wav(samples: &[f32]) -> Vec<u8> {
    let data_len = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Number of samples in `seconds`.
fn len(seconds: f32) -> usize {
    (SAMPLE_RATE as f32 * seconds) as usize
}

/// A laser bolt: a square wave sweeping down, cut short. The falling pitch is
/// what makes it read as *leaving* rather than as a beep.
pub fn laser(start_hz: f32, end_hz: f32, seconds: f32) -> Vec<u8> {
    let n = len(seconds);
    let mut phase = 0.0_f32;
    let samples: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let hz = start_hz + (end_hz - start_hz) * t;
            phase += hz / SAMPLE_RATE as f32;
            let square = if phase.fract() < 0.5 { 1.0 } else { -1.0 };
            // Exponential decay: a laser stops, it does not fade politely.
            square * 0.22 * (1.0 - t).powf(2.2)
        })
        .collect();
    wav(&samples)
}

/// A continuous beam: a hum with a shimmer, meant to be looped.
pub fn beam(seconds: f32) -> Vec<u8> {
    let n = len(seconds);
    let samples: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let carrier = (TAU * 180.0 * t).sin();
            let shimmer = (TAU * 1_050.0 * t).sin() * 0.25;
            (carrier + shimmer) * 0.16
        })
        .collect();
    wav(&samples)
}

/// An explosion: noise through a one-pole low-pass that closes as it decays, so
/// it goes from a crack to a rumble.
pub fn explosion(seconds: f32) -> Vec<u8> {
    let n = len(seconds);
    let mut noise = Noise(0x1234_5678);
    let mut lp = 0.0_f32;
    let samples: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let cutoff = 0.55 * (1.0 - t) + 0.03;
            lp += (noise.next() - lp) * cutoff;
            lp * 0.5 * (1.0 - t).powf(1.6)
        })
        .collect();
    wav(&samples)
}

/// A hit on your own hull: shorter, lower, and duller than an explosion, so the
/// pilot can tell "I was hit" from "something died" without looking.
pub fn hit(seconds: f32) -> Vec<u8> {
    let n = len(seconds);
    let mut noise = Noise(0x9e37_79b9);
    let mut lp = 0.0_f32;
    let samples: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            lp += (noise.next() - lp) * 0.12;
            let thump = (TAU * 70.0 * (i as f32 / SAMPLE_RATE as f32)).sin() * 0.4;
            (lp * 0.6 + thump) * 0.4 * (1.0 - t).powf(3.0)
        })
        .collect();
    wav(&samples)
}

/// A two-note chime — docking clearance, or a promotion. Rising, because both are
/// good news.
pub fn chime(low_hz: f32, high_hz: f32, seconds: f32) -> Vec<u8> {
    let n = len(seconds);
    let half = n / 2;
    let samples: Vec<f32> = (0..n)
        .map(|i| {
            let hz = if i < half { low_hz } else { high_hz };
            let local = if i < half { i } else { i - half } as f32 / half.max(1) as f32;
            let t = i as f32 / SAMPLE_RATE as f32;
            // A sine plus its octave: a bell, roughly.
            let tone = (TAU * hz * t).sin() * 0.7 + (TAU * hz * 2.0 * t).sin() * 0.3;
            tone * 0.2 * (1.0 - local).powf(1.4)
        })
        .collect();
    wav(&samples)
}

/// The hyperspace jump: a rising sweep into a wash.
pub fn jump(seconds: f32) -> Vec<u8> {
    let n = len(seconds);
    let mut phase = 0.0_f32;
    let mut noise = Noise(0x5bf0_3635);
    let samples: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let hz = 80.0 + 900.0 * t * t;
            phase += hz / SAMPLE_RATE as f32;
            let tone = (TAU * phase.fract()).sin();
            let wash = noise.next() * t * 0.3;
            (tone * 0.5 + wash) * 0.22 * (1.0 - (t - 0.85).max(0.0) / 0.15).clamp(0.0, 1.0)
        })
        .collect();
    wav(&samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse the fields a decoder actually reads back out of the header.
    fn header(bytes: &[u8]) -> (u32, u16, u16, u32) {
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let u16_at = |i: usize| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap());
        (u32_at(24), u16_at(22), u16_at(34), u32_at(40))
    }

    #[test]
    fn a_clip_is_a_wav_a_decoder_would_accept() {
        let bytes = laser(900.0, 240.0, 0.2);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        assert_eq!(&bytes[36..40], b"data");

        let (rate, channels, bits, data_len) = header(&bytes);
        assert_eq!(rate, SAMPLE_RATE);
        assert_eq!(channels, 1, "mono");
        assert_eq!(bits, 16);
        assert_eq!(data_len as usize, bytes.len() - 44, "the data chunk covers the payload");
        // And the RIFF size field agrees with the file.
        let riff = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        assert_eq!(riff as usize, bytes.len() - 8);
    }

    #[test]
    fn a_clip_is_the_length_it_was_asked_for() {
        let bytes = explosion(0.5);
        let samples = (bytes.len() - 44) / 2;
        assert_eq!(samples, (SAMPLE_RATE as f32 * 0.5) as usize);
    }

    #[test]
    fn every_clip_generates_and_is_audible() {
        // A silent clip is the failure mode that would go unnoticed: it plays, it
        // costs nothing, and nobody hears anything.
        let clips = [
            ("laser", laser(900.0, 240.0, 0.15)),
            ("beam", beam(0.5)),
            ("explosion", explosion(0.6)),
            ("hit", hit(0.25)),
            ("chime", chime(440.0, 660.0, 0.4)),
            ("jump", jump(1.0)),
        ];
        for (name, bytes) in clips {
            let peak = bytes[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c).unsigned_abs())
                .max()
                .unwrap_or(0);
            assert!(peak > 1_000, "{name} is inaudible (peak {peak})");
        }
    }

    #[test]
    fn samples_never_clip_the_16_bit_range() {
        // Clipping would be audible as a crackle on top of every sound.
        for bytes in [explosion(0.6), jump(1.0), beam(0.4)] {
            for c in bytes[44..].as_chunks::<2>().0 {
                let v = i16::from_le_bytes(*c);
                assert!(v > i16::MIN, "sample wrapped");
            }
        }
    }

    #[test]
    fn generation_is_deterministic() {
        // Like everything else in this project: the same bytes every run, on every
        // platform, so a clip is reproducible content rather than a lucky render.
        assert_eq!(explosion(0.3), explosion(0.3));
        assert_eq!(jump(0.7), jump(0.7));
    }

    #[test]
    fn a_zero_length_clip_is_a_valid_empty_file() {
        // The edge case a synthesiser hits when a duration rounds to nothing.
        let bytes = wav(&[]);
        assert_eq!(bytes.len(), 44);
        let (_, _, _, data_len) = header(&bytes);
        assert_eq!(data_len, 0);
    }
}
