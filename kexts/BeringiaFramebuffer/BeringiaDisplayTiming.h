// SPDX-License-Identifier: APSL-2.0
#ifndef _BERINGIA_DISPLAY_TIMING_H_
#define _BERINGIA_DISPLAY_TIMING_H_

/* The framebuffer and display pipe share one fixed 1920x1080 CVT-RB mode.  77 blanking lines give 462 us of
 * vertical blanking at 144 Hz (CVT-RB requires at least 460 us). */
enum {
	kDisplayWidth = 1920,
	kDisplayHeight = 1080,
	kRefreshHz = 144,
	kHBlank = 160,             /* front porch 48, sync 32, back porch 80 */
	kHFront = 48,
	kHSync = 32,
	kVBlank = 77,
	kVFront = 3,
	kVSync = 6,
	kPixelClockHz = (kDisplayWidth + kHBlank) * (kDisplayHeight + kVBlank) * kRefreshHz,
	kFrameTimeNs = 1000000000 / kRefreshHz,
	kVBLLogEvery = 60 * kRefreshHz,       /* a log line per minute of continuous VBLs */
};

#endif /* _BERINGIA_DISPLAY_TIMING_H_ */
