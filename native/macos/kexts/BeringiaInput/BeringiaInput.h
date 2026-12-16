// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaHIDDevice: one synthetic HID transport (IOHIDDevice) presenting a 6-key-rollover keyboard and an absolute
 * pointer with a scroll wheel (vertical and horizontal). Apple's IOHIDEventDriver, attached to the IOHIDInterfaces this
 * device publishes, parses the report descriptor and turns the reports fed here into keyboard, pointer and scroll
 * events for IOHIDSystem and WindowServer.
 *
 * Records come from the host through BERINGIA_CALL_INPUT_READ (native/include/beringia/abi.h); Linux user space writes
 * them to /dev/beringia-input (native/linux/host/input.c; `beringia input`, crates/cli/src/input.rs).
 */
#ifndef _BERINGIA_INPUT_H_
#define _BERINGIA_INPUT_H_

#include <IOKit/IOMemoryDescriptor.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/hid/IOHIDDevice.h>
#include <kern/thread_call.h>

extern "C" {
#include <beringia/abi.h>
}

class BeringiaHIDDevice : public IOHIDDevice
{
	OSDeclareDefaultStructors(BeringiaHIDDevice)

	UInt64 fHostCall;                       /* beringia_hc boot argument, 0: none */
	IOBufferMemoryDescriptor *fDMA;         /* one physically contiguous request page */
	beringia_input_req *fReq;
	UInt64 fReqPA;
	thread_call_t fPoll;
	volatile bool fStopping;                /* set before the poll is cancelled: a running poll does not re-arm */
	bool fNoHostCallLogged;
	bool fFirstRecordLogged;
	bool fFirstScrollLogged;

	/* current HID state, sent as a full report after every change */
	UInt8 fModifiers;
	UInt8 fKeys[6];
	UInt16 fX, fY;
	UInt8 fButtons;
	SInt32 fWheelRest, fPanRest;            /* fractions of a notch not sent yet (BERINGIA_INPUT_WHEEL_NOTCH units) */

	void schedulePoll(void);
	static void poll(thread_call_param_t self, thread_call_param_t unused);
	void drain(void);
	void apply(const beringia_input_event *event);
	void sendKeyboard(void);
	static SInt32 notches(SInt32 *rest, int delta);
	void sendPointer(SInt8 wheel, SInt8 pan);
	IOReturn sendReport(const void *report, IOByteCount length);

public:
	virtual bool handleStart(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual void stop(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual void free(void) APPLE_KEXT_OVERRIDE;
	virtual IOReturn newReportDescriptor(IOMemoryDescriptor **descriptor) const APPLE_KEXT_OVERRIDE;
	/* IOHIDDevice::start() publishes the device identity from these, over properties set before it (as xnulinux's
	 * XnuInput does): vendor 0x1209 (pid.codes, open source), product 1. Keyboard Setup Assistant identifies the
	 * keyboard by "<product>-<vendor>-0" (beringia image patch hosted-settings records its type as ANSI). */
	virtual OSString *newTransportString() const APPLE_KEXT_OVERRIDE;
	virtual OSString *newManufacturerString() const APPLE_KEXT_OVERRIDE;
	virtual OSString *newProductString() const APPLE_KEXT_OVERRIDE;
	virtual OSNumber *newVendorIDNumber() const APPLE_KEXT_OVERRIDE;
	virtual OSNumber *newProductIDNumber() const APPLE_KEXT_OVERRIDE;
	virtual OSNumber *newLocationIDNumber() const APPLE_KEXT_OVERRIDE;
};

#endif /* _BERINGIA_INPUT_H_ */
