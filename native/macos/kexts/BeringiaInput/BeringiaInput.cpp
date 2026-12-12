// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaHIDDevice: the synthetic HID transport for the hosted kernel (from the P2 input design, 2026-11-28).
 *
 * Registry: the personality in Info.plist matches IOResources, so the kext's
 * start runs without a new device-tree node.  IOHIDDevice::start() calls
 * handleStart(), fetches the descriptor through newReportDescriptor(), creates
 * one IOHIDInterface per DeviceUsagePairs entry and registers.  Apple's
 * IOHIDEventDriver (added to the collection at integration time) matches the
 * keyboard interface, parses the whole descriptor and dispatches keyboard,
 * absolute-pointer and scroll wheel events to WindowServer through IOHIDSystem's
 * legacy nubs.
 *
 * Input: BERINGIA_CALL_INPUT_READ (call 36, native/include/beringia/abi.h) drains the host's ring into
 * one physically contiguous request page; a repeating thread call runs at
 * 8 ms.  Reports are sent with the inherited IOHIDDevice::handleReport().
 */
#include "BeringiaInput.h"

#include <IOKit/IOLib.h>
#include <IOKit/hid/IOHIDKeys.h>
#include <IOKit/hid/IOHIDDeviceKeys.h>
#include <kern/clock.h>
#include <kern/task.h>
#include <mach/kmod.h>
#include <pexpert/pexpert.h>

static const UInt8 kReportDescriptor[] = {	/* ---- keyboard: 6KRO boot-style, report ID 1, 8-byte input report ---- */
	0x05, 0x01,        /* Usage Page (Generic Desktop) */
	0x09, 0x06,        /* Usage (Keyboard) */
	0xA1, 0x01,        /* Collection (Application) */
	0x85, 0x01,        /*   Report ID (1) */
	0x05, 0x07,        /*   Usage Page (Keyboard/Keypad) */
	0x19, 0xE0,        /*   Usage Minimum (0xE0) */
	0x29, 0xE7,        /*   Usage Maximum (0xE7) */
	0x15, 0x00,        /*   Logical Minimum (0) */
	0x25, 0x01,        /*   Logical Maximum (1) */
	0x75, 0x01,        /*   Report Size (1) */
	0x95, 0x08,        /*   Report Count (8) */
	0x81, 0x02,        /*   Input (Data, Variable, Absolute): modifiers */
	0x75, 0x08,        /*   Report Size (8) */
	0x95, 0x01,        /*   Report Count (1) */
	0x81, 0x01,        /*   Input (Constant): reserved byte */
	0x15, 0x00,        /*   Logical Minimum (0) */
	0x25, 0x65,        /*   Logical Maximum (0x65) */
	0x05, 0x07,        /*   Usage Page (Keyboard/Keypad) */
	0x19, 0x00,        /*   Usage Minimum (0) */
	0x29, 0x65,        /*   Usage Maximum (0x65) */
	0x75, 0x08,        /*   Report Size (8) */
	0x95, 0x06,        /*   Report Count (6) */
	0x81, 0x00,        /*   Input (Data, Array): 6 key codes */
	0xC0,              /* End Collection */

	/* ---- absolute pointer with a wheel: report ID 2, 8-byte input report (QEMU's usb-tablet with a tilt wheel) ---- */
	0x05, 0x01,        /* Usage Page (Generic Desktop) */
	0x09, 0x02,        /* Usage (Mouse) */
	0xA1, 0x01,        /* Collection (Application) */
	0x85, 0x02,        /*   Report ID (2) */
	0x09, 0x01,        /*   Usage (Pointer) */
	0xA1, 0x00,        /*   Collection (Physical) */
	0x05, 0x09,        /*     Usage Page (Button) */
	0x19, 0x01,        /*     Usage Minimum (1) */
	0x29, 0x03,        /*     Usage Maximum (3) */
	0x15, 0x00,        /*     Logical Minimum (0) */
	0x25, 0x01,        /*     Logical Maximum (1) */
	0x75, 0x01,        /*     Report Size (1) */
	0x95, 0x03,        /*     Report Count (3) */
	0x81, 0x02,        /*     Input (Data, Variable, Absolute): buttons */
	0x75, 0x05,        /*     Report Size (5) */
	0x95, 0x01,        /*     Report Count (1) */
	0x81, 0x01,        /*     Input (Constant): padding */
	0x05, 0x01,        /*     Usage Page (Generic Desktop) */
	0x09, 0x30,        /*     Usage (X) */
	0x09, 0x31,        /*     Usage (Y) */
	0x15, 0x00,        /*     Logical Minimum (0) */
	0x26, 0xFF, 0x7F,  /*     Logical Maximum (32767) */
	0x75, 0x10,        /*     Report Size (16) */
	0x95, 0x02,        /*     Report Count (2) */
	0x81, 0x02,        /*     Input (Data, Variable, Absolute) */
	/* Relative wheel axes: the HID event driver (on 25A353 the DriverKit AppleUserHIDEventDriver opens this device)
	 * takes a relative Wheel (vertical) and Consumer AC Pan (horizontal) as the device's scroll elements and posts
	 * scroll wheel events, as for any USB mouse. One count is one notch. */
	0x09, 0x38,        /*     Usage (Wheel) */
	0x15, 0x81,        /*     Logical Minimum (-127) */
	0x25, 0x7F,        /*     Logical Maximum (127) */
	0x75, 0x08,        /*     Report Size (8) */
	0x95, 0x01,        /*     Report Count (1) */
	0x81, 0x06,        /*     Input (Data, Variable, Relative) */
	0x05, 0x0C,        /*     Usage Page (Consumer) */
	0x0A, 0x38, 0x02,  /*     Usage (AC Pan) */
	0x15, 0x81,        /*     Logical Minimum (-127) */
	0x25, 0x7F,        /*     Logical Maximum (127) */
	0x75, 0x08,        /*     Report Size (8) */
	0x95, 0x01,        /*     Report Count (1) */
	0x81, 0x06,        /*     Input (Data, Variable, Relative) */
	0xC0,              /*   End Collection */
	0xC0,              /* End Collection */
};

static_assert(sizeof(beringia_input_event) == 32, "ABI record layout");
static_assert(sizeof(beringia_input_req) == 16 + BERINGIA_INPUT_MAX_BATCH * 32,
    "ABI request layout");

/* SysV host-call stub, same convention as BeringiaDisk and osfmk/x86_64/beringia.c. */
static long
hostCall(UInt64 hook, unsigned long nr, unsigned long a1, unsigned long a2)
{
	long result;

	__asm__ volatile("call *%[hook]"
	    : "=a"(result), "+D"(nr), "+S"(a1), "+d"(a2)
	    : [hook] "r"(hook)
	    : "rcx", "r8", "r9", "r10", "r11", "memory", "cc");
	return result;
}

OSDefineMetaClassAndStructors(BeringiaHIDDevice, IOHIDDevice)

static void
addUsagePair(OSArray *pairs, UInt32 page, UInt32 usage)
{
	OSDictionary *dict = OSDictionary::withCapacity(2);
	OSNumber *pageNumber = OSNumber::withNumber((unsigned long long)page, 32);
	OSNumber *usageNumber = OSNumber::withNumber((unsigned long long)usage, 32);

	if (dict && pageNumber && usageNumber) {
		dict->setObject(kIOHIDDeviceUsagePageKey, pageNumber);
		dict->setObject(kIOHIDDeviceUsageKey, usageNumber);
		pairs->setObject(dict);
	}
	if (usageNumber)
		usageNumber->release();
	if (pageNumber)
		pageNumber->release();
	if (dict)
		dict->release();
}

bool
BeringiaHIDDevice::handleStart(IOService *provider)
{
	OSArray *pairs;

	/* Properties must exist before IOHIDDevice::start publishes them. */
	setProperty(kIOHIDTransportKey, "Virtual");
	setProperty(kIOHIDVendorIDKey, (unsigned long long)0x1209, 32);
	setProperty(kIOHIDProductIDKey, (unsigned long long)0x0001, 32);
	setProperty(kIOHIDManufacturerKey, "Beringia");
	setProperty(kIOHIDProductKey, "Beringia synthetic keyboard and pointer");
	setProperty(kIOHIDPrimaryUsagePageKey, (unsigned long long)1, 32);
	setProperty(kIOHIDPrimaryUsageKey, (unsigned long long)6, 32);
	setProperty(kIOHIDReportIntervalKey, (unsigned long long)8000, 32);

	pairs = OSArray::withCapacity(2);
	if (pairs) {
		addUsagePair(pairs, 1, 6);      /* Generic Desktop / Keyboard */
		addUsagePair(pairs, 1, 2);      /* Generic Desktop / Mouse    */
		setProperty(kIOHIDDeviceUsagePairsKey, pairs);
		pairs->release();
	}

	if (!IOHIDDevice::handleStart(provider))
		return false;

	/* Host injection is optional: without it the device still exists. */
	if (!PE_parse_boot_argn(BERINGIA_HOSTCALL_BOOT_ARG, &fHostCall, sizeof(fHostCall)) ||
	    !fHostCall) {
		IOLog("BeringiaHIDDevice: no %s boot argument; input injection disabled\n",
		    BERINGIA_HOSTCALL_BOOT_ARG);
		return true;
	}

	fDMA = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn,
	    sizeof(beringia_input_req), ~(mach_vm_address_t)0);
	if (!fDMA) {
		IOLog("BeringiaHIDDevice: no input DMA page\n");
		return true;
	}
	fReq = static_cast<beringia_input_req *>(fDMA->getBytesNoCopy());
	{
		IOByteCount segmentLength = 0;

		fReqPA = fDMA->getPhysicalSegment(0, &segmentLength, kIOMemoryMapperNone);
		if (!fReq || !fReqPA || segmentLength < sizeof(beringia_input_req)) {
			IOLog("BeringiaHIDDevice: input page not physically contiguous\n");
			OSSafeReleaseNULL(fDMA);
			fReq = NULL;
			fReqPA = 0;
			return true;
		}
	}
	fReq->max = BERINGIA_INPUT_MAX_BATCH;

	fPoll = thread_call_allocate(&BeringiaHIDDevice::poll, this);
	if (fPoll)
		schedulePoll();
	else
		IOLog("BeringiaHIDDevice: no thread call; input injection disabled\n");
	return true;
}

void
BeringiaHIDDevice::schedulePoll(void)
{
	AbsoluteTime deadline;

	clock_interval_to_deadline(8, kMillisecondScale, &deadline);
	thread_call_enter_delayed(fPoll, deadline);
}

void
BeringiaHIDDevice::poll(thread_call_param_t self, thread_call_param_t unused)
{
	BeringiaHIDDevice *device = static_cast<BeringiaHIDDevice *>(self);

	if (device->fStopping)
		return;
	device->drain();
	if (!device->fStopping)
		device->schedulePoll();
}

void
BeringiaHIDDevice::drain(void)
{
	unsigned int i;
	long result;

	if (!fHostCall || !fReq)
		return;
	fReq->max = BERINGIA_INPUT_MAX_BATCH;
	fReq->count = 0;
	result = hostCall(fHostCall, BERINGIA_CALL_INPUT_READ, fReqPA, 0);
	if (result != 0) {
		/* a loader without the call (-ENOSYS) or a bad request page: stop polling (one log line, not 125/s);
		 * the device stays, idle */
		if (!fNoHostCallLogged) {
			fNoHostCallLogged = true;
			IOLog("BeringiaHIDDevice: input host call failed (%ld); input from the host is off\n", result);
		}
		fStopping = true;
		return;
	}
	if (fReq->count > BERINGIA_INPUT_MAX_BATCH)
		fReq->count = BERINGIA_INPUT_MAX_BATCH;
	if (fReq->count && !fFirstRecordLogged) {
		fFirstRecordLogged = true;
		IOLog("BeringiaHIDDevice: first input record (type %u code %#x x %d y %d buttons %#x down %u)\n",
		    fReq->ev[0].type, fReq->ev[0].code, fReq->ev[0].x, fReq->ev[0].y, fReq->ev[0].buttons, fReq->ev[0].down);
	}
	for (i = 0; i < fReq->count; i++)
		apply(&fReq->ev[i]);
}

void
BeringiaHIDDevice::apply(const beringia_input_event *event)
{
	if (event->type == BERINGIA_INPUT_KEY) {
		UInt32 usage = event->code;

		if (usage >= 0xE0 && usage <= 0xE7) {
			UInt8 bit = (UInt8)(1u << (usage - 0xE0));

			if (event->down)
				fModifiers |= bit;
			else
				fModifiers &= (UInt8)~bit;
		} else if (event->down) {
			unsigned int slot;

			for (slot = 0; slot < sizeof(fKeys); slot++) {
				if (fKeys[slot] == usage)
					break;
				if (fKeys[slot] == 0) {
					fKeys[slot] = (UInt8)usage;
					break;
				}
			}
		} else {
			unsigned int slot;

			for (slot = 0; slot < sizeof(fKeys); slot++) {
				if (fKeys[slot] == usage)
					fKeys[slot] = 0;
			}
		}
		sendKeyboard();
	} else if (event->type == BERINGIA_INPUT_POINTER) {
		if (event->x >= 0) {
			if (event->x > 32767)
				fX = 32767;
			else
				fX = (UInt16)event->x;
		}
		if (event->y >= 0) {
			if (event->y > 32767)
				fY = 32767;
			else
				fY = (UInt16)event->y;
		}
		if (event->buttons != BERINGIA_INPUT_KEEP)
			fButtons = (UInt8)(event->buttons & 0x7);
		sendPointer(0, 0);
	} else if (event->type == BERINGIA_INPUT_SCROLL) {
		SInt32 wheel = notches(&fWheelRest, event->y), pan = notches(&fPanRest, event->x);

		if (!fFirstScrollLogged) {
			fFirstScrollLogged = true;
			IOLog("BeringiaHIDDevice: first scroll record (x %d y %d: %d, %d notches)\n", event->x, event->y,
			    (int)pan, (int)wheel);
		}

		/* the report carries at most 127 notches per axis: a bigger turn goes out as several reports */
		while (wheel || pan) {
			SInt32 w = wheel > 127 ? 127 : wheel < -127 ? -127 : wheel;
			SInt32 p = pan > 127 ? 127 : pan < -127 ? -127 : pan;

			sendPointer((SInt8)w, (SInt8)p);
			wheel -= w;
			pan -= p;
		}
	}
}

/* Whole notches in *rest plus delta (BERINGIA_INPUT_WHEEL_NOTCH units); the fraction stays in *rest for the next
 * record, so a touchpad's small steps add up. A turn the other way drops the fraction left from the last one: it would
 * otherwise swallow most of the first notch back. */
SInt32
BeringiaHIDDevice::notches(SInt32 *rest, int delta)
{
	SInt32 n;

	if ((delta > 0 && *rest < 0) || (delta < 0 && *rest > 0))
		*rest = 0;
	*rest += delta;		/* the host bounds a record's delta to 2^20: no overflow */
	n = *rest / BERINGIA_INPUT_WHEEL_NOTCH;
	*rest -= n * BERINGIA_INPUT_WHEEL_NOTCH;
	return n;
}

void
BeringiaHIDDevice::sendKeyboard(void)
{
	UInt8 report[9];            /* report ID + 8-byte keyboard input report */

	report[0] = 0x01;           /* Report ID */
	report[1] = fModifiers;
	report[2] = 0;              /* reserved */
	report[3] = fKeys[0];
	report[4] = fKeys[1];
	report[5] = fKeys[2];
	report[6] = fKeys[3];
	report[7] = fKeys[4];
	report[8] = fKeys[5];
	(void)sendReport(report, sizeof(report));
}

void
BeringiaHIDDevice::sendPointer(SInt8 wheel, SInt8 pan)
{
	UInt8 report[8];

	report[0] = 0x02;           /* Report ID */
	report[1] = fButtons;
	report[2] = (UInt8)(fX & 0xFF);
	report[3] = (UInt8)(fX >> 8);
	report[4] = (UInt8)(fY & 0xFF);
	report[5] = (UInt8)(fY >> 8);
	report[6] = (UInt8)wheel;   /* relative: 0 in a move or button report */
	report[7] = (UInt8)pan;
	(void)sendReport(report, sizeof(report));
}

IOReturn
BeringiaHIDDevice::sendReport(const void *report, IOByteCount length)
{
	IOBufferMemoryDescriptor *descriptor;
	IOReturn result;

	descriptor = IOBufferMemoryDescriptor::withCapacity(length, kIODirectionIn, false);
	if (!descriptor)
		return kIOReturnNoMemory;
	memcpy(descriptor->getBytesNoCopy(), report, length);
	result = handleReport(descriptor, kIOHIDReportTypeInput, 0);
	descriptor->release();
	return result;
}

IOReturn
BeringiaHIDDevice::newReportDescriptor(IOMemoryDescriptor **descriptor) const
{
	*descriptor = IOBufferMemoryDescriptor::withBytes(kReportDescriptor,
	    sizeof(kReportDescriptor), kIODirectionIn, false);
	return *descriptor ? kIOReturnSuccess : kIOReturnNoMemory;
}

OSString *
BeringiaHIDDevice::newTransportString(void) const
{
	return OSString::withCString("Virtual");
}

OSString *
BeringiaHIDDevice::newManufacturerString(void) const
{
	return OSString::withCString("Beringia");
}

OSString *
BeringiaHIDDevice::newProductString(void) const
{
	return OSString::withCString("Beringia Keyboard and Pointer");
}

OSNumber *
BeringiaHIDDevice::newVendorIDNumber(void) const
{
	return OSNumber::withNumber(0x1209ULL, 32);
}

OSNumber *
BeringiaHIDDevice::newProductIDNumber(void) const
{
	return OSNumber::withNumber(0x0001ULL, 32);
}

OSNumber *
BeringiaHIDDevice::newLocationIDNumber(void) const
{
	return OSNumber::withNumber(0x42520001ULL, 32);    /* "BR", device 1 */
}

void
BeringiaHIDDevice::stop(IOService *provider)
{
	/* a running poll sees fStopping and does not re-arm; cancel_wait returns once it has finished */
	fStopping = true;
	if (fPoll)
		thread_call_cancel_wait(fPoll);
	IOHIDDevice::stop(provider);
}

void
BeringiaHIDDevice::free(void)
{
	fStopping = true;
	fHostCall = 0;
	if (fPoll) {
		thread_call_cancel_wait(fPoll);
		thread_call_free(fPoll);
		fPoll = NULL;
	}
	fReq = NULL;
	OSSafeReleaseNULL(fDMA);
	fReqPA = 0;
	IOHIDDevice::free();
}

extern "C" {
kern_return_t
beringia_input_start(kmod_info_t *, void *)
{
	return KERN_SUCCESS;
}

kern_return_t
beringia_input_stop(kmod_info_t *, void *)
{
	return KERN_SUCCESS;
}

KMOD_EXPLICIT_DECL(com.beringia.input, "1.0.0",
    beringia_input_start, beringia_input_stop)
}
