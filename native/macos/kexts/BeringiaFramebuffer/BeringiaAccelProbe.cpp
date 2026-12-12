// SPDX-License-Identifier: APSL-2.0
/*
 * Discovery logging for the Metal accelerator (T12; BeringiaAccelProbe.h). A line goes out at the 1st, 2nd and 3rd
 * time a (process, kind, key) is seen, then at the 10th, 100th, 1000th...: the counts show how often something is
 * asked without flooding the log.
 */
#include "BeringiaAccelProbe.h"

#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <libkern/c++/OSCollectionIterator.h>
#include <libkern/c++/OSDictionary.h>
#include <libkern/c++/OSNumber.h>
#include <libkern/c++/OSString.h>
#include <libkern/c++/OSSymbol.h>
#include <kern/task.h>
#include <pexpert/pexpert.h>
#include <stdarg.h>
#include <sys/proc.h>

enum { kSlots = 4096, kTotal = 8000 };

static unsigned gProbe;                 /* beringia_probe: 0 off, 1 log, 2 log and look like a GPU's accelerator */
static IOLock *gProbeLock;
static UInt64 gTags[kSlots];
static UInt32 gCounts[kSlots];
static unsigned gLines;

void
beringiaProbeInit(void)
{
	if (gProbeLock) {
		return;
	}
	if (!PE_parse_boot_argn("beringia_probe", &gProbe, sizeof(gProbe))) {
		gProbe = 0;
	}
	if (gProbe) {
		gProbeLock = IOLockAlloc();
		if (!gProbeLock) {
			gProbe = 0;
		}
		IOLog("AGXDISC: discovery logging on (beringia_probe=%u)\n", gProbe);
	}
}

bool
beringiaProbeOn(void)
{
	return gProbe != 0;
}

bool
beringiaProbeAGX(void)
{
	return gProbe >= 2;
}

UInt64
beringiaProbeHash(const char *s)
{
	UInt64 h = 1469598103934665603ULL;

	while (s && *s) {
		h ^= (UInt8)*s++;
		h *= 1099511628211ULL;
	}
	return h;
}

static bool
worthALine(UInt32 n)
{
	if (n <= 3) {
		return true;
	}
	while (n % 10 == 0) {
		n /= 10;
	}
	return n == 1;          /* 10, 100, 1000, ... */
}

void
beringiaProbeLog(const char *kind, UInt64 key, const char *fmt, ...)
{
	char name[32] = "?", line[512];
	va_list ap;
	UInt64 tag;
	UInt32 count = 0;
	unsigned slot, probes;
	bool emit = false, capped = false;
	int pid;

	if (!gProbe || current_task() == kernel_task) {
		return;
	}
	pid = proc_selfpid();
	proc_selfname(name, sizeof(name));
	tag = beringiaProbeHash(name) ^ (beringiaProbeHash(kind) * 31) ^ (key * 0x9e3779b97f4a7c15ULL);
	if (!tag) {
		tag = 1;
	}
	IOLockLock(gProbeLock);
	slot = (unsigned)(tag % kSlots);
	for (probes = 0; probes < kSlots && gTags[slot] && gTags[slot] != tag; probes++) {
		slot = (slot + 1) % kSlots;
	}
	if (probes < kSlots) {
		gTags[slot] = tag;
		count = ++gCounts[slot];
		if (worthALine(count)) {
			if (gLines < kTotal) {
				gLines++;
				emit = true;
			} else if (gLines == kTotal) {
				gLines++;
				capped = true;
			}
		}
	}
	IOLockUnlock(gProbeLock);
	if (capped) {
		IOLog("AGXDISC: the log reached %u lines; no more\n", (unsigned)kTotal);
	}
	if (!emit) {
		return;
	}
	va_start(ap, fmt);
	vsnprintf(line, sizeof(line), fmt, ap);
	va_end(ap);
	IOLog("AGXDISC: %d %s %s #%u %s\n", pid, name, kind, (unsigned)count, line);
}

void
beringiaProbeKeys(const OSObject *obj, char *buf, size_t size)
{
	const OSDictionary *dict = OSDynamicCast(OSDictionary, obj);
	OSCollectionIterator *it;
	const OSSymbol *key;
	size_t n = 0;

	buf[0] = 0;
	if (!dict) {
		snprintf(buf, size, "(%s)", obj ? obj->getMetaClass()->getClassName() : "none");
		return;
	}
	it = OSCollectionIterator::withCollection(dict);
	while (it && n < size && (key = OSDynamicCast(OSSymbol, it->getNextObject())) != NULL) {
		OSObject *value = dict->getObject(key);
		OSString *s = OSDynamicCast(OSString, value);
		OSNumber *num = OSDynamicCast(OSNumber, value);
		int k;

		if (s) {
			k = snprintf(buf + n, size - n, "%s%s=%s", n ? "," : "", key->getCStringNoCopy(), s->getCStringNoCopy());
		} else if (num) {
			k = snprintf(buf + n, size - n, "%s%s=%llu", n ? "," : "", key->getCStringNoCopy(),
			    num->unsigned64BitValue());
		} else {
			k = snprintf(buf + n, size - n, "%s%s:%s", n ? "," : "", key->getCStringNoCopy(),
			    value ? value->getMetaClass()->getClassName() : "?");
		}
		if (k < 0) {
			break;
		}
		n += (size_t)k;
	}
	OSSafeReleaseNULL(it);
}
