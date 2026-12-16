/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * The arithmetic of BeringiaAudio.driver (BeringiaAudioPlugIn.c), apart from CoreAudio so that it runs in user space on
 * Linux too (xtask/tests/native.rs, audio_hal): the volume control's curve, the gain it gives the sound, and the device's
 * clock.
 *
 * Volume. The control's scalar (0..1, the slider) maps linearly onto decibels from HAL_DB_MIN to 0; the bottom of the
 * slider is silence. The gain is 10^(dB/20).
 *
 * Clock. The device has no hardware: its time is the host's, at exactly HAL_RATE frames a second. The zero time stamp
 * marks each HAL_PERIOD frames from the moment I/O started; CoreAudio derives its I/O times from it.
 */
#ifndef BERINGIA_HAL_CORE_H
#define BERINGIA_HAL_CORE_H

#include <math.h>
#include <stdint.h>

#define HAL_RATE        48000.0
#define HAL_CHANNELS    2
#define HAL_PERIOD      16384           /* frames between zero time stamps */
#define HAL_DB_MIN      (-64.0)

static inline double hal_scalar_to_db(double scalar)
{
	if (scalar <= 0.0)
		return HAL_DB_MIN;
	if (scalar >= 1.0)
		return 0.0;
	return HAL_DB_MIN + scalar * -HAL_DB_MIN;
}

static inline double hal_db_to_scalar(double db)
{
	if (db <= HAL_DB_MIN)
		return 0.0;
	if (db >= 0.0)
		return 1.0;
	return (db - HAL_DB_MIN) / -HAL_DB_MIN;
}

/* The factor the samples are multiplied by: 0 when muted or at the bottom of the slider. */
static inline float hal_gain(double scalar, int muted)
{
	if (muted || scalar <= 0.0)
		return 0.0f;
	return (float)pow(10.0, hal_scalar_to_db(scalar) / 20.0);
}

static inline void hal_apply_gain(float *out, const float *in, uint32_t samples, float gain)
{
	for (uint32_t i = 0; i < samples; i++)
		out[i] = in[i] * gain;
}

/* The latest zero time stamp at or before `now`, for a clock that started at `anchor` (host ticks) and runs
 * `ticks_per_frame` host ticks a frame: its sample time (a multiple of HAL_PERIOD) and host time. */
static inline void hal_zero_time(uint64_t anchor, double ticks_per_frame, uint64_t now, double *sample_time,
    uint64_t *host_time)
{
	double period_ticks = ticks_per_frame * HAL_PERIOD;
	uint64_t periods = now > anchor ? (uint64_t)((double)(now - anchor) / period_ticks) : 0;

	*sample_time = (double)periods * HAL_PERIOD;
	*host_time = anchor + (uint64_t)((double)periods * period_ticks);
}

#endif
