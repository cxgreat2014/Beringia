// SPDX-License-Identifier: GPL-2.0-only
#include "input_bridge.h"

#include <cstring>

namespace {

int32_t scale_axis(int32_t guest, int32_t extent)
{
	int64_t scaled = int64_t(guest) * INPUT_HID_MAX;

	if (scaled <= 0)
		return 0;               /* the top-left of the display, and negative points, clamp */
	scaled = (scaled + extent / 2) / extent;      /* round to nearest */
	if (scaled > INPUT_HID_MAX)
		return INPUT_HID_MAX;
	return int32_t(scaled);
}

} // namespace

int32_t input_bridge_scale_x(int32_t guest_x)
{
	return scale_axis(guest_x, INPUT_DISPLAY_WIDTH);
}

int32_t input_bridge_scale_y(int32_t guest_y)
{
	return scale_axis(guest_y, INPUT_DISPLAY_HEIGHT);
}

bool vail2_send_all(SOCKET socket, const void *data, size_t len)
{
	const uint8_t *p = static_cast<const uint8_t *>(data);
	while (len) {
		int n = send(socket, reinterpret_cast<const char *>(p), int(len), 0);
		if (n <= 0)
			return false;
		p += n;
		len -= size_t(n);
	}
	return true;
}

uint32_t input_bridge_hid_usage(unsigned int vk)
{
	if (vk >= 'A' && vk <= 'Z')
		return 0x04u + (vk - 'A');
	if (vk >= '1' && vk <= '9')
		return 0x1Eu + (vk - '1');
	if (vk == '0')
		return 0x27u;
	if (vk >= VK_F1 && vk <= VK_F12)
		return 0x3Au + (vk - VK_F1);
	switch (vk) {
	case VK_RETURN: return 0x28;
	case VK_ESCAPE: return 0x29;
	case VK_BACK: return 0x2A;
	case VK_TAB: return 0x2B;
	case VK_SPACE: return 0x2C;
	case VK_OEM_MINUS: return 0x2D;
	case VK_OEM_PLUS: return 0x2E;
	case VK_OEM_4: return 0x2F;
	case VK_OEM_6: return 0x30;
	case VK_OEM_5: return 0x31;
	case VK_OEM_1: return 0x33;
	case VK_OEM_7: return 0x34;
	case VK_OEM_3: return 0x35;
	case VK_OEM_COMMA: return 0x36;
	case VK_OEM_PERIOD: return 0x37;
	case VK_OEM_2: return 0x38;
	case VK_CAPITAL: return 0x39;
	case VK_INSERT: return 0x49;
	case VK_HOME: return 0x4A;
	case VK_PRIOR: return 0x4B;
	case VK_DELETE: return 0x4C;
	case VK_END: return 0x4D;
	case VK_NEXT: return 0x4E;
	case VK_RIGHT: return 0x4F;
	case VK_LEFT: return 0x50;
	case VK_DOWN: return 0x51;
	case VK_UP: return 0x52;
	case VK_NUMLOCK: return 0x53;
	case VK_LCONTROL:
	case VK_CONTROL: return 0xE0;
	case VK_LSHIFT:
	case VK_SHIFT: return 0xE1;
	case VK_LMENU:
	case VK_MENU: return 0xE2;
	case VK_LWIN: return 0xE3;
	case VK_RCONTROL: return 0xE4;
	case VK_RSHIFT: return 0xE5;
	case VK_RMENU: return 0xE6;
	case VK_RWIN: return 0xE7;
	default:
		return 0;
	}
}

bool InputBridge::send(uint32_t surface_id, const struct input_event_wire &event)
{
	struct vail2_input record;
	std::memset(&record, 0, sizeof(record));
	record.control.type = VAIL2_CTRL_INPUT;
	/* V1 carries the surface id but does not route by it: the relay writes the event to the
	 * global input device and the guest's own focus decides which window receives it (see the
	 * README's V1 limits). The field is here for a later per-surface router. */
	record.control.surface_id = surface_id;
	record.event = event;
	if (!vail2_send_all(control_, &record, sizeof(record))) {
		errors_++;
		return false;
	}
	sent_++;
	return true;
}

bool InputBridge::pointer(uint32_t surface_id, int32_t guest_x, int32_t guest_y, uint32_t buttons)
{
	struct input_event_wire event;
	std::memset(&event, 0, sizeof(event));
	event.type = VAIL2_INPUT_POINTER;
	event.x = input_bridge_scale_x(guest_x);
	event.y = input_bridge_scale_y(guest_y);
	event.buttons = buttons;
	return send(surface_id, event);
}

bool InputBridge::key(uint32_t surface_id, uint32_t usage, bool down)
{
	struct input_event_wire event;
	std::memset(&event, 0, sizeof(event));
	event.type = VAIL2_INPUT_KEY;
	event.code = usage;
	event.down = down ? 1u : 0u;
	return send(surface_id, event);
}

bool InputBridge::scroll(uint32_t surface_id, int32_t dx, int32_t dy)
{
	struct input_event_wire event;
	std::memset(&event, 0, sizeof(event));
	event.type = VAIL2_INPUT_SCROLL;
	event.x = dx;
	event.y = dy;
	return send(surface_id, event);
}
