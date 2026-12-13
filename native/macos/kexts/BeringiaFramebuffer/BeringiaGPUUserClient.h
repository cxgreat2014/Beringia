/* SPDX-License-Identifier: MIT */
/*
 * The remote Metal device's user client (ADR 0008, stage 1): the interface between BeringiaMetalAccelerator's
 * AGXDeviceUserClient (APSL-2.0) and the macOS client library (gpu/dxg, GPL-2.0-or-later). Plain C, includes nothing;
 * the ring itself is struct beringia_gpu_ring_hdr in native/include/beringia/abi.h.
 *
 * A process finds the IOAccelerator carrying BERINGIA_RING_DEVICE_KEY (BeringiaAccelerator on the display, or
 * BeringiaMetalAccelerator on IOResources) and opens its user client with IOServiceOpen type
 * BERINGIA_GPU_CONNECT_TYPE (any other type gets no client: Metal itself opens accelerators), calls OPEN, maps the ring
 * with IOConnectMapMemory64(BERINGIA_GPU_MEMORY_RING), and then moves bytes in the mapped ring by itself. It calls into
 * the kernel only to ring the host (KICK, when the header says the host sleeps) and to sleep (WAIT, after spinning).
 * Closing the connection, or the process dying, closes the ring: the kext makes BERINGIA_CALL_GPU_CLOSE and frees the
 * pages once the host says the ring is closed (in a kernel-only word: the ring's header is the process's to write).
 */
#ifndef BERINGIA_GPU_USER_CLIENT_H
#define BERINGIA_GPU_USER_CLIENT_H

#define BERINGIA_RING_DEVICE_KEY    "BeringiaRingDevice" /* IOAccelerator property: serves this connect type */
#define BERINGIA_GPU_CONNECT_TYPE   0x4247524eu     /* IOServiceOpen type: 'BGRN' */
#define BERINGIA_GPU_MEMORY_RING    0               /* IOConnectMapMemory64 type: the whole ring, read-write */

/* IOConnectCallScalarMethod selectors */
enum beringia_gpu_method {
	/* in: data_size (0: the default, 1 MiB; else a power of two, 64 KiB to 4 MiB)
	 * out: id, data_size, ring size, flags (BERINGIA_GPU_FLAG_*)
	 * One ring per connection. kIOReturnUnsupported: no remote device here (no host call entry, or a host without
	 * calls 39-41, which answers -ENOSYS): use the CPU device. kIOReturnNotAttached: the host has no daemon (-ENODEV).
	 * kIOReturnNoMemory: no contiguous memory, even for the smallest ring. */
	BERINGIA_GPU_METHOD_OPEN = 0,
	/* in: nothing. BERINGIA_CALL_GPU_KICK: the process produced into or consumed from its ring and the header's
	 * host_sleeping was set. kIOReturnNotAttached: the ring is dead. */
	BERINGIA_GPU_METHOD_KICK = 1,
	/* in: which (BERINGIA_GPU_WAIT_*), the value of that counter the caller last saw, a timeout in microseconds (0:
	 * none). While it sleeps, guest_sleeping has the bit of what it waits for (native/include/beringia/ring.h: BGR_WAIT_DATA for
	 * WAIT_RX, BGR_WAIT_SPACE for WAIT_TX). Returns kIOReturnSuccess once the counter differs, kIOReturnTimeout,
	 * kIOReturnAborted (a signal), or kIOReturnNotAttached once the ring's state is no longer OPEN. */
	BERINGIA_GPU_METHOD_WAIT = 2,
	/* in: data_size, flags (only BERINGIA_GPU_OPEN_CAPTURE, abi.h), as OPEN's data_size; out: id, data_size, ring
	 * size, flags (BERINGIA_GPU_FLAG_*). The capture agent's ring (Route C, native/include/beringia/capture.h) is opened this way;
	 * a flag the host does not know, or 0 (that is OPEN), is kIOReturnBadArgument. */
	BERINGIA_GPU_METHOD_OPEN_FLAGS = 3,
	BERINGIA_GPU_METHOD_COUNT
};

#define BERINGIA_GPU_WAIT_RX        0               /* wait for rx_head to move: the host produced */
#define BERINGIA_GPU_WAIT_TX        1               /* wait for tx_tail to move: the host consumed (room to write) */

#define BERINGIA_GPU_FLAG_EVENTS    1u              /* device events wake WAIT; without them WAIT polls every 1 ms */

#endif /* BERINGIA_GPU_USER_CLIENT_H */
