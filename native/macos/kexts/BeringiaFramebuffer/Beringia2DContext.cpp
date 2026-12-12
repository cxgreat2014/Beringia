// SPDX-License-Identifier: APSL-2.0
/*
 * Beringia2DContext.cpp - concrete IOAccel2DContext2 for the type-2 WindowServer open.
 *
 * All bodies below are the IOAF2 KDK 25A349 implementations, read from
 * r0/scratchpad/ghidra-dump/full/all/IOAcceleratorFamily2/ (addresses in the comments).  The ones
 * whose IOAF2 vtable entry is non-external are *inline members* in Apple's headers, so every
 * consumer emits its own copy; AppleParavirtGPU's copies are at APGPU 0xcf8..0xd4e and match these
 * bodies.  Defining them here reproduces that, instead of importing a non-exported IOAF2 symbol.
 */
#include "Beringia2DContext.h"

OSDefineMetaClassAndStructors(Beringia2DContext, IOAccel2DContext2);

/* ---------------------------------------------------------------- driver slots 360/361 */

/*
 * IOAccel2DContext2's two pure slots.  AppleParavirt2DContext answers both with an empty body:
 *   full/all/AppleParavirtGPU/AppleParavirt2DContext__blitCopy.c (APGPU 0xcac)
 *   full/all/AppleParavirtGPU/AppleParavirt2DContext__blitFill.c (APGPU 0xcb2)
 * The paravirtual device has no 2D engine, and IOAccel2DContext2::blit (0x2fd2) only calls these
 * after wiring the surface; returning does not error the submission.
 */
void
Beringia2DContext::blitCopy(IOAccelEvent *, IOAccelResource2 *, IOAccelResource2 *,
    IOAccel2DBlitRectStruc *, unsigned int)
{
}

void
Beringia2DContext::blitFill(IOAccelEvent *, unsigned int, IOAccelResource2 *,
    IOAccel2DBlitRectStruc *, unsigned int)
{
}

/* ------------------------------------------------- IOAccelSubmitter2 local slots (vtable 0x729f0) */

/* IOAF2 0x39bc; APGPU 0xd20. */
void
IOAccelSubmitter2::retireCommandBuffer(IOAccelEventFence *)
{
}

/* IOAF2 0x39c2; APGPU 0xd26. */
void
IOAccelSubmitter2::setSubmissionError(unsigned int)
{
}

/* IOAF2 0x39c8; APGPU 0xd2c. */
bool
IOAccelSubmitter2::isOpportunisticWorkload() const
{
	return false;
}

/* ------------------------------------------------ IOAccelContext2 local slots (vtable 0x6d760) */

/* IOAF2 0x3994; APGPU 0xcf8: return *(void **)(this + 0x578). */
void *
IOAccelContext2::getOwningTask() const
{
	return *(void * const volatile *)((const UInt8 *)this + 0x578);
}

/* IOAF2 0x39a2; APGPU 0xd06: return *(void **)(this + 0x598). */
void *
IOAccelContext2::getGPUTask() const
{
	return *(void * const volatile *)((const UInt8 *)this + 0x598);
}

/* IOAF2 0x39b0; APGPU 0xd14: return *(uint32_t *)(this + 0x580). */
unsigned int
IOAccelContext2::getOwningTaskPid() const
{
	return *(volatile const unsigned int *)((const UInt8 *)this + 0x580);
}

/* IOAF2 0x39d0; APGPU 0xd34. */
void
IOAccelContext2::postTokenSanityCheck(IOAccelCommandStreamInfo &)
{
}

/* IOAF2 0x39d6; APGPU 0xd3a. */
void
IOAccelContext2::getDataBufferPrivate(IOAccelResource2 *, IOAccelResourcePrivate *, unsigned long long)
{
}

/* IOAF2 0x39dc; APGPU 0xd40. */
bool
IOAccelContext2::validateDataBuffer(unsigned long long, IOBufferMemoryDescriptor *, IOAccelResource2 *)
{
	return false;
}

/* IOAF2 0x39e4; APGPU 0xd48. */
void
IOAccelContext2::invalidate()
{
}

/* IOAF2 0x39ea; APGPU 0xd4e. */
unsigned long long
IOAccelContext2::getFrameDelimiter()
{
	return 0;
}
