// SPDX-License-Identifier: GPL-2.0-only
/*
 * input_bridge: translate a surface window's Win32 input messages into VAIL v2 control records.
 *
 * Every event is one 64-byte struct vail2_input (a 32-byte control header carrying
 * VAIL2_CTRL_INPUT and the surface id, then a 32-byte input_event_wire) on the presenter's existing
 * control connection. The relay validates the event and writes its 32 bytes to --input-device; the
 * client area hence needs no second socket or protocol.
 */
#ifndef BERINGIA_INPUT_BRIDGE_H
#define BERINGIA_INPUT_BRIDGE_H

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <winsock2.h>

#include <cstddef>
#include <cstdint>

#include "vail_pool_v2.h"

/* Send exactly len bytes, retrying short sends; false on a closed/erroring socket. */
bool vail2_send_all(SOCKET socket, const void *data, size_t len);

/* The HID Keyboard/Keypad page usage for a Win32 virtual-key code, or 0 when unmapped. */
uint32_t input_bridge_hid_usage(unsigned int vk);

class InputBridge {
public:
	explicit InputBridge(SOCKET control) : control_(control) {}

	bool pointer(uint32_t surface_id, int32_t x, int32_t y, uint32_t buttons);
	bool key(uint32_t surface_id, uint32_t usage, bool down);
	bool scroll(uint32_t surface_id, int32_t dx, int32_t dy);
	bool send(uint32_t surface_id, const struct input_event_wire &event);

	uint64_t sent() const { return sent_; }
	uint64_t errors() const { return errors_; }

private:
	SOCKET control_;
	uint64_t sent_ = 0;
	uint64_t errors_ = 0;
};

#endif /* BERINGIA_INPUT_BRIDGE_H */
