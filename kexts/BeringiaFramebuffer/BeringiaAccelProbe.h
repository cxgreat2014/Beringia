// SPDX-License-Identifier: APSL-2.0
/*
 * Discovery logging for the Metal accelerator (T12, boot argument beringia_probe=1): what processes ask of
 * BeringiaMetalAccelerator and AGXDeviceUserClient before they would composite on it. Each line is
 *
 *   AGXDISC: <pid> <process> <kind> <details>
 *
 * on the kernel log (the host's trace). Rate-limited: each (process, kind, key) is logged at most kPerKey times, and
 * all of it at most kTotal lines in a run. Off (no cost but one test) without the boot argument.
 */
#ifndef _BERINGIA_ACCEL_PROBE_H_
#define _BERINGIA_ACCEL_PROBE_H_

#include <IOKit/IOTypes.h>

class OSDictionary;
class OSObject;

void beringiaProbeInit(void);
bool beringiaProbeOn(void);
/* beringia_probe=2 too: AGXDeviceUserClient takes every connect type (and answers each method kIOReturnUnsupported),
 * and the accelerator publishes the properties a GPU's accelerator has (beringiaProbeAGXProperties). */
bool beringiaProbeAGX(void);
/* Only from a user task's system call (the kernel's own lookups are not what is asked). key: what the line is about
 * (a selector, a type, a hash of a property name), for the rate limit. */
void beringiaProbeLog(const char *kind, UInt64 key, const char *fmt, ...) __attribute__((format(printf, 3, 4)));
UInt64 beringiaProbeHash(const char *s);
/* The keys of a dictionary, comma-separated, into buf (for matching tables and set-properties). */
void beringiaProbeKeys(const OSObject *dict, char *buf, size_t size);

#endif /* _BERINGIA_ACCEL_PROBE_H_ */
