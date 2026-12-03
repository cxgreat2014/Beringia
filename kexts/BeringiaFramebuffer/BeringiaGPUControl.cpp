// SPDX-License-Identifier: APSL-2.0
/*
 * The AGDC vendor attributes IOPresentment and GPUWrangler ask for. Selector numbers, buffer sizes and layouts are
 * in AppleGraphicsDeviceControl.h, reconstructed from the KDK's AppleGraphicsDeviceControl and AppleParavirtGPU.
 */
#include <IOKit/IOLib.h>
#include <libkern/libkern.h>
#include "BeringiaGPUControl.h"
#include "BeringiaFramebufferFactory.h"
#include "BeringiaPCI.h"

OSDefineMetaClassAndStructors(BeringiaGPUControl, AppleGraphicsDeviceControl);

void
BeringiaGPUControl::setFramebuffer(IOService *framebuffer)
{
	fFramebuffer = framebuffer;
}

bool
BeringiaGPUControl::start(IOService *provider)
{
	if (!AppleGraphicsDeviceControl::start(provider)) {
		return false;
	}
	/* AppleParavirtGPUControl::start publishes "model" on the control (AppleParavirtGPU 0x1030: the property is
	 * written before setupMMIO and the base start). The value is Beringia's own. */
	setProperty("model", "Beringia Virtual GPU");
	IOLog("BeringiaGPUControl: AGDC for PCI %04x:%04x under %s\n", BERINGIA_PCI_VENDOR, BERINGIA_PCI_DEVICE,
	    provider ? provider->getName() : "?");
	return true;
}

/* Little-endian stores into an answer buffer (the layouts are offsets, not structures we have names for) */
static void
put32(void *buf, unsigned off, UInt32 v)
{
	memcpy((UInt8 *)buf + off, &v, sizeof(v));
}

static void
put64(void *buf, unsigned off, UInt64 v)
{
	memcpy((UInt8 *)buf + off, &v, sizeof(v));
}

static UInt32
f32(float f)
{
	UInt32 v;

	memcpy(&v, &f, sizeof(v));
	return v;
}

/*
 * 0x921, the logical device. AppleParavirtGPUControl's block (AppleParavirtGPU 0x121c, selector 0x921 branch)
 * zeroes all 0xb0 bytes and writes +8 = 1, +0x1c = 0x500, +0x20 = 0x400, +0x44 = 0x500, +0x54 = 0x400,
 * +0x84 = 1. IOPresentment's __GatherAGDCLogicalDeviceCapabilities (0x7ff8150c9c1a, 25A353) reads bit 0 of
 * output +8 (the link-present bit that makes it ask 0x925) and copies +0x3c..+0xc6, so +0x44, +0x54 and +0x84
 * are the fields it actually consumes. The input (p1/p2, 0xb0 bytes from the caller) is not read on this path,
 * as in AppleParavirtGPUControl.
 */
IOReturn
BeringiaGPUControl::displayInfo(unsigned long *p3, unsigned long *p4)
{
	if (!p3 || !p4 || *p4 != 0xb0) {
		return kIOReturnBadArgument;
	}
	bzero(p3, 0xb0);
	put64(p3, 0x08, 1);
	put32(p3, 0x1c, 0x500);
	put32(p3, 0x20, 0x400);
	put32(p3, 0x44, 0x500);
	put32(p3, 0x54, 0x400);
	put32(p3, 0x84, 1);
	return kIOReturnSuccess;
}

/*
 * 0x3, kAGDCFramebufferInfo. AppleParavirtGPUControl's block (AppleParavirtGPU 0x121c, selector 3 branch) tests
 * for the output pair first: if *p4 == 4 and p3 is non-NULL, write the flags mask to *(u32 *)p3. Otherwise, if
 * p2 == 4 and p1 is non-NULL, the input carries the mask (flagsMask & *(u32 *)p1) and it creates the framebuffer(s)
 * for bit 0 and the accelerator for bit 1. The mask is a global (its bit 1 is cleared by the "-x" boot argument in
 * AppleParavirtGPUControl::start, 0x1030); Beringia's framebuffer and accelerator both exist already, so bits 0
 * and 1 are set and the SET branch only acknowledges. BeringiaDisplayHost builds the objects at start.
 */
IOReturn
BeringiaGPUControl::framebufferInfo(unsigned long *p1, unsigned long p2, unsigned long *p3, unsigned long *p4)
{
	if (p3 && p4 && *p4 == 4) {     /* GET: the mask, 4 bytes out */
		put32(p3, 0, 3);            /* bit 0: framebuffer, bit 1: accelerator */
		return kIOReturnSuccess;
	}
	if (p2 == 4) {                  /* SET: flagsMask & input, 4 bytes in */
		if (!p1) {
			return kIOReturnBadArgument;
		}
		return kIOReturnSuccess;
	}
	return kIOReturnBadArgument;
}

/*
 * 0x711, one block of the display pipeline's capabilities. The input's +0 is the framebuffer's index and +4 the
 * block type; the answer's +8 is the number of entries (1) followed by the entry. The layout and every value below
 * are AppleParavirtFramebuffer::doDeviceAttribute's block (AppleParavirtGPU 0x6788, 25A353), type by type; it also
 * requires the input index to equal its own framebuffer id (+0x1d0). Beringia has one framebuffer (index 0) and
 * does not repeat that check, so any index is answered. Type 2's +0x10 and +0x34 come from the framebuffer's
 * display-pipe index (+0x220, written by AppleParavirtFramebuffer::setDisplayPipe, 0x544e): Beringia's pipe is 0,
 * so both are zero. Type 0x10 is the display's mode: the detailed timing's vertical then horizontal active
 * (+0x50/+0x40 in AppleParavirtFramebuffer::getInformationForDisplayMode, 0x5b1c), which is height then width.
 */
IOReturn
BeringiaGPUControl::pipelineCapability(unsigned long *p1, unsigned long p2, unsigned long *p3, unsigned long *p4)
{
	enum { kSize = 0x196c };
	UInt32 index, type;
	UInt8 *out = (UInt8 *)p3;
	BeringiaFramebufferInfo info;

	if (!p1 || p2 != kSize || !p3 || !p4 || *p4 != kSize) {
		return kIOReturnBadArgument;
	}
	memcpy(&index, (UInt8 *)p1, 4);
	memcpy(&type, (UInt8 *)p1 + 4, 4);
	(void)index;            /* one framebuffer: AppleParavirtFramebuffer checks against its own id (+0x1d0) */
	switch (type) {
	case 0x1:
		put32(out, 0x08, 1);
		put32(out, 0x0c, 5);
		put64(out, 0x10, 0);
		put64(out, 0x18, 0x800000000);  /* +0x18 0, +0x1c 8 */
		put32(out, 0x20, 0);
		put64(out, 0x24, 0);
		put32(out, 0x2c, 0x30300);
		put32(out, 0x30, f32(-1.0f));
		put32(out, 0x34, f32(1.0f));
		return kIOReturnSuccess;
	case 0x2:
		put32(out, 0x08, 1);
		put32(out, 0x0c, 5);
		put64(out, 0x10, 0);            /* (fb +0x220 != 0): the pipe index, 0 here */
		put64(out, 0x18, 0x800000000);  /* +0x18 0, +0x1c 8 */
		put32(out, 0x20, 0);
		put64(out, 0x24, 0);
		put32(out, 0x2c, 0);
		put32(out, 0x30, f32(1.0f));
		put64(out, 0x34, 0);            /* fb +0x220: the pipe index, 0 here */
		return kIOReturnSuccess;
	case 0x4:
		put32(out, 0x08, 1);
		put64(out, 0x0c, 0);
		put64(out, 0x14, 0);
		put64(out, 0x1c, 0);
		put64(out, 0x24, 0);
		put64(out, 0x2c, 0);
		put64(out, 0x34, 0);
		return kIOReturnSuccess;
	case 0x8:
		put32(out, 0x08, 1);
		bzero(out + 0x0c, 0x32c);
		return kIOReturnSuccess;
	case 0x10:
		if (!fFramebuffer || !beringia_framebuffer_info(fFramebuffer, &info)) {
			return kIOReturnBadArgument;    /* AppleParavirtFramebuffer: no detailed timing -> 0xe00002bc */
		}
		put32(out, 0x08, 1);
		put64(out, 0x0c, 0);
		put64(out, 0x14, 0);
		put64(out, 0x1c, 0);
		put32(out, 0x24, 0);
		put64(out, 0x28, 1);
		put32(out, 0x30, info.height);
		put32(out, 0x34, info.width);
		put32(out, 0x38, info.height);
		put32(out, 0x3c, info.width);
		put32(out, 0x40, 0x10000);
		bzero(out + 0x44, 0x16c);
		put64(out, 0x1b0, 1);
		put32(out, 0x1b8, info.height);
		put32(out, 0x1bc, info.width);
		put32(out, 0x1c0, info.height);
		put32(out, 0x1c4, info.width);
		put32(out, 0x1c8, 0x10000);
		bzero(out + 0x1cc, 0x16c);
		return kIOReturnSuccess;
	case 0x20:
	case 0x200:
	case 0x400:
	case 0x800:
		put64(out, 0x08, 1);
		put64(out, 0x10, 0);
		return kIOReturnSuccess;
	case 0x80:
	case 0x100:
		put32(out, 0x08, 1);
		put64(out, 0x0c, 0);
		put64(out, 0x14, 0);
		put32(out, 0x1c, 0);
		return kIOReturnSuccess;
	case 0x1000:
	case 0x8000:
		put32(out, 0x08, 1);
		put64(out, 0x0c, 0);
		put64(out, 0x14, 0);
		put64(out, 0x1c, 0);
		put64(out, 0x24, 0);
		put64(out, 0x2c, 0);
		put32(out, 0x34, 0);
		return kIOReturnSuccess;
	case 0x2000:
	case 0x4000:
		put64(out, 0x08, 1);
		return kIOReturnSuccess;
	default:
		/* 0x40 and the other types AppleParavirtFramebuffer's block does not answer (0x6788, default:
		 * 0xe00002c7). */
		return kIOReturnUnsupported;
	}
}

IOReturn
BeringiaGPUControl::vendor_doDeviceAttribute(unsigned int selector, unsigned long *p1, unsigned long p2,
    unsigned long *p3, unsigned long *p4, IOExternalMethodArguments *args)
{
	IOReturn ret;

	switch (selector) {
	case kAGDCFramebufferInfo:
		ret = framebufferInfo(p1, p2, p3, p4);
		break;
	case kAGDCDisplayInfo:
		ret = displayInfo(p3, p4);
		break;
	case kAGDCPipelineCapability:
		ret = pipelineCapability(p1, p2, p3, p4);
		break;
	default:
		ret = kIOReturnInvalid;
		break;
	}
	if (ret != kIOReturnInvalid) {
		static unsigned logged;
		if (logged++ < 40) {
			UInt32 index = 0, type = 0;

			if (selector == kAGDCPipelineCapability && p1 && p2 >= 8) {
				memcpy(&index, (UInt8 *)p1, 4);
				memcpy(&type, (UInt8 *)p1 + 4, 4);
			}
			IOLog("BeringiaGPUControl: attribute %#x (index %u, type %#x, in %lu, out %lu) -> %#x\n", selector, index,
			    type, p2, p4 ? *p4 : 0, ret);
		}
		return ret;
	}
	switch (selector) {
	case kAGDCVendorInfo: {
		/* AppleParavirtGPUControl's selector 1 branch (AppleParavirtGPU 0x121c) writes version 0x00010000,
		 * a name, platformID = vendor | device << 16 (its 0xEEEE106B) and iface = 2. IOPresentment's map
		 * builder (0x7ff8150bc730) reads platformID at +0x24 and iface at +0x28; iface 2 is taken as-is,
		 * while 1 goes through ioPresentmentValidatePlatformIDt (0x7ff8150c2cd2), which requires vendor
		 * 0x106b and a recognised board-id. Our vendor is 0x106b and iface 2 matches Apple's answer. */
		AGDCVendorInfo *info;

		if (!p3 || !p4 || *p4 != sizeof(AGDCVendorInfo)) {  /* AppleParavirtGPUControl: exactly 0x2c */
			return kIOReturnBadArgument;
		}
		info = (AGDCVendorInfo *)p3;
		bzero(info, sizeof(*info));
		info->version = 0x00010000;
		memcpy(info->name, "Beringia", sizeof("Beringia"));
		info->platformID = BERINGIA_PCI_VENDOR | ((UInt32)BERINGIA_PCI_DEVICE << 16);
		info->iface = 2;
		*p4 = sizeof(*info);
		return kIOReturnSuccess;
	}
	case kAGDCGPUCapability: {
		AGDCGPUCapability *caps;

		if (!p3 || !p4 || *p4 != sizeof(AGDCGPUCapability)) {  /* AppleParavirtGPUControl: exactly 0xdc */
			return kIOReturnBadArgument;
		}
		caps = (AGDCGPUCapability *)p3;
		bzero(caps, sizeof(*caps));
		/*
		 * AppleParavirtGPUControl's selector 0x980 branch (AppleParavirtGPU 0x121c) writes
		 * mask[i] = ((1 << displayPortCount) - 1) << 1 (one framebuffer -> 2) and displayPortCount in
		 * +0x20..+0x2c and +0x30, then getProvider() in +0x34 and the framebuffer services in +0x3c.
		 * The base class (AppleGraphicsDeviceControl::filtered_doDeviceAttribute 0x17be, 0x980 case)
		 * converts the +0x34 object and up to eight +0x3c entries to registry entry IDs with
		 * getRegistryEntryID() before copying them to the caller; this is why they must be services, not
		 * IDs (run 20261128-121204 faulted when an ID was passed as the object). IOPresentment reads the
		 * count at +0x30 and the IDs at +0x3c (0x7ff8150bc730).
		 */
		caps->mask[0] = caps->mask[1] = caps->mask[2] = caps->mask[3] = 2;
		caps->count20 = 1;
		caps->count24 = 1;
		caps->count28 = 1;
		caps->count2c = 1;
		caps->framebufferCount = fFramebuffer ? 1 : 0;
		caps->providerID = (UInt64)(uintptr_t)getProvider();
		if (fFramebuffer) {
			caps->fbIDs[0] = (UInt64)(uintptr_t)fFramebuffer;
		}
		*p4 = sizeof(*caps);
		return kIOReturnSuccess;
	}
	default: {
		/*
		 * 0x2001 (kAGDCGPUDeviceInfo) is answered with kIOReturnUnsupported by AppleParavirtGPUControl's
		 * block too (0x121c: selector 0x2001 returns 0xe00002c7). 0x925 is a framebuffer-level selector:
		 * AppleParavirtGPUControl forwards unknown selectors to AppleParavirtFramebuffer::doDeviceAttribute,
		 * whose block (0x6788) answers it from the framebuffer's connection byte (fb +0x1e0, set by its
		 * start; getAttributeForConnection reads the same byte) only when the 12-byte input names that
		 * framebuffer. IOPresentment sends the stream address from 0x921 (+0xa4), which AppleParavirt's
		 * 0x921 leaves zero; Beringia's framebuffer has no equivalent forwarding hook, and IOPresentment
		 * skips 0x988 and the link capabilities when 0x925 fails. Each unanswered selector is logged a few
		 * times.
		 */
		static unsigned logged;
		if (logged++ < 40) {
			IOLog("BeringiaGPUControl: attribute %#x unanswered (in %lu, out %lu)\n", selector, p2, p4 ? *p4 : 0);
		}
		return kIOReturnUnsupported;
	}
	}
}
