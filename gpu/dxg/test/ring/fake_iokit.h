// SPDX-License-Identifier: GPL-2.0-or-later
// The IOKit and Mach calls xr_ring.c makes, answered on Linux by a stand-in for AGXDeviceUserClient (ring_test.c):
// enough to run the ring transport against a stand-in daemon in one process (gpu/dxg/test/ring/run.sh).
#ifndef FAKE_IOKIT_H
#define FAKE_IOKIT_H
#include <stdint.h>

typedef int kern_return_t;
typedef unsigned int io_service_t, io_connect_t, mach_port_t;
typedef uint64_t mach_vm_address_t, mach_vm_size_t;
typedef struct { uint32_t numer, denom; } mach_timebase_info_data_t;

#define KERN_SUCCESS                0
#define kIOMainPortDefault          0
#define kIOMapAnywhere              1
#define kIOReturnError              ((kern_return_t)0xe00002bc)
#define kIOReturnNoMemory           ((kern_return_t)0xe00002bd)
#define kIOReturnBadArgument        ((kern_return_t)0xe00002c2)
#define kIOReturnUnsupported        ((kern_return_t)0xe00002c7)
#define kIOReturnNotAttached        ((kern_return_t)0xe00002d0)
#define kIOReturnTimeout            ((kern_return_t)0xe00002d6)
#define kIOReturnNotOpen            ((kern_return_t)0xe00002cd)
#define kIOReturnAborted            ((kern_return_t)0xe00002eb)

struct FakeIOMatch;
typedef struct FakeIOMatch *CFMutableDictionaryRef;
#define CFSTR(s)                    (s)
extern const int fake_iokit_true;
#define kCFBooleanTrue              ((const void *)&fake_iokit_true)

CFMutableDictionaryRef IOServiceMatching(const char *name);
void CFDictionarySetValue(CFMutableDictionaryRef matching, const void *key, const void *value);
io_service_t IOServiceGetMatchingService(mach_port_t port, CFMutableDictionaryRef matching);
kern_return_t IOObjectRelease(io_service_t object);
kern_return_t IOServiceOpen(io_service_t service, mach_port_t task, uint32_t type, io_connect_t *connect);
kern_return_t IOServiceClose(io_connect_t connect);
kern_return_t IOConnectCallScalarMethod(io_connect_t connect, uint32_t selector, const uint64_t *input, uint32_t ninput,
    uint64_t *output, uint32_t *noutput);
kern_return_t IOConnectMapMemory64(io_connect_t connect, uint32_t type, mach_port_t task, mach_vm_address_t *address,
    mach_vm_size_t *size, uint32_t options);
mach_port_t mach_task_self(void);
uint64_t mach_absolute_time(void);
kern_return_t mach_timebase_info(mach_timebase_info_data_t *info);
#endif
