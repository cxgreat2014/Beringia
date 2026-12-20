// SPDX-License-Identifier: GPL-2.0-only
//! The arithmetic of BeringiaAudio.driver, apart from CoreAudio so that it runs in user space on Linux too:
//! the volume control's curve, the gain it gives the sound, and the device's clock.
//!
//! Volume. The control's scalar (0..1, the slider) maps linearly onto decibels from HAL_DB_MIN to 0; the bottom of the
//! slider is silence. The gain is 10^(dB/20).
//!
//! Clock. The device has no hardware: its time is the host's, at exactly HAL_RATE frames a second. The zero time stamp
//! marks each HAL_PERIOD frames from the moment I/O started; CoreAudio derives its I/O times from it.

use beringia_abi::{BERINGIA_AUDIO_CHANNELS, BERINGIA_AUDIO_FRAME_BYTES, BERINGIA_AUDIO_RATE};

pub const HAL_RATE: f64 = BERINGIA_AUDIO_RATE as f64;
pub const HAL_CHANNELS: u32 = BERINGIA_AUDIO_CHANNELS;
/// Frames between zero time stamps.
pub const HAL_PERIOD: u32 = 16384;
pub const HAL_DB_MIN: f64 = -64.0;

const _: () = assert!(BERINGIA_AUDIO_CHANNELS == 2);
const _: () = assert!(BERINGIA_AUDIO_FRAME_BYTES as usize == HAL_CHANNELS as usize * std::mem::size_of::<f32>());

pub fn scalar_to_db(scalar: f64) -> f64 {
    if scalar <= 0.0 {
        return HAL_DB_MIN;
    }
    if scalar >= 1.0 {
        return 0.0;
    }
    HAL_DB_MIN + scalar * -HAL_DB_MIN
}

pub fn db_to_scalar(db: f64) -> f64 {
    if db <= HAL_DB_MIN {
        return 0.0;
    }
    if db >= 0.0 {
        return 1.0;
    }
    (db - HAL_DB_MIN) / -HAL_DB_MIN
}

/// The factor the samples are multiplied by: 0 when muted or at the bottom of the slider.
pub fn gain(scalar: f64, muted: bool) -> f32 {
    if muted || scalar <= 0.0 {
        return 0.0;
    }
    10.0_f64.powf(scalar_to_db(scalar) / 20.0) as f32
}

pub fn apply_gain(out: &mut [f32], input: &[f32], g: f32) {
    for (o, &i) in out.iter_mut().zip(input.iter()) {
        *o = i * g;
    }
}

/// The latest zero time stamp at or before `now`, for a clock that started at `anchor` (host ticks) and runs
/// `ticks_per_frame` host ticks a frame: its sample time (a multiple of HAL_PERIOD) and host time.
pub fn zero_time(anchor: u64, ticks_per_frame: f64, now: u64) -> (f64, u64) {
    let period_ticks = ticks_per_frame * HAL_PERIOD as f64;
    let periods = if now > anchor {
        ((now - anchor) as f64 / period_ticks) as u64
    } else {
        0
    };
    let sample_time = periods as f64 * HAL_PERIOD as f64;
    let host_time = anchor + (periods as f64 * period_ticks) as u64;
    (sample_time, host_time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_mute_and_the_clock() {
        assert_eq!(
            format!(
                "gain {:.4} {:.4} {:.4} {:.4}",
                gain(0.0, false),
                gain(0.5, false),
                gain(1.0, false),
                gain(1.0, true)
            ),
            "gain 0.0000 0.0251 1.0000 0.0000"
        );
        assert_eq!(
            format!(
                "db {:.1} {:.1} {:.1} scalar {:.3} {:.3}",
                scalar_to_db(0.0),
                scalar_to_db(0.5),
                scalar_to_db(1.0),
                db_to_scalar(-32.0),
                db_to_scalar(-100.0)
            ),
            "db -64.0 -32.0 0.0 scalar 0.500 0.000"
        );
        let input = [1.0_f32, -0.5, 0.25, 1.0];
        let mut out = [0.0_f32; 4];
        apply_gain(&mut out, &input, gain(1.0, true));
        assert!(out.iter().all(|&x| x == 0.0));
        apply_gain(&mut out, &input, gain(1.0, false));
        assert_eq!(out, [1.0, -0.5, 0.25, 1.0]);

        let mut prev = -1.0_f64;
        let mut prevh = 0_u64;
        let mut ok = true;
        let mut now = 1000_u64;
        while now < 1000 + 5_000_000_000 {
            let (s, h) = zero_time(1000, 1e9 / 48000.0, now);
            if s < prev || h < prevh || h > now || !(s as u64).is_multiple_of(16384) {
                ok = false;
            }
            if s != prev && prev >= 0.0 && s - prev != 16384.0 {
                ok = false;
            }
            prev = s;
            prevh = h;
            now += 7_777_777;
        }
        let (s, h) = zero_time(1000, 1e9 / 48000.0, 1000 + 1_000_000_000);
        assert!(ok);
        assert_eq!(s as u64, 32768);
        assert_eq!(h, 682_667_666);
    }
}
