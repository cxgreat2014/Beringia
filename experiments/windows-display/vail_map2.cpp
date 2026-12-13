// SPDX-License-Identifier: GPL-2.0-only
/*
 * Route C / B3: read-only mapper for the VAIL v2 section frozen in vail_pool_v2.h.
 *
 * NAME is either a WSLg object path (WSL\<VM-GUID>\wslg\{pool-GUID}) or a bare name, both of which
 * are opened below the current session's BaseNamedObjects; the bare form is what the fake producer
 * test creates. The mapper never writes the section. It validates the layout before printing it:
 * magic, version, total size, the live surface count, and each live surface's geometry and two
 * 4 KiB-aligned slots inside the mapped bytes.
 */
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <winternl.h>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include "vail_pool_v2.h"

using NtOpenSectionFn = NTSTATUS (NTAPI *)(PHANDLE, ACCESS_MASK, POBJECT_ATTRIBUTES);

static int usage()
{
	std::fprintf(stderr, "usage: vail-map2.exe --section NAME\n");
	return 2;
}

static int close_and_fail(void *base, HANDLE section)
{
	UnmapViewOfFile(base);
	CloseHandle(section);
	return 1;
}

int main(int argc, char **argv)
{
	const char *section_name = nullptr;
	for (int i = 1; i < argc; i++) {
		if (!std::strcmp(argv[i], "--section") && i + 1 < argc)
			section_name = argv[++i];
		else
			return usage();
	}
	if (!section_name || !*section_name)
		return usage();

	std::wstring path;
	for (const char *p = section_name; *p; p++)
		path.push_back((unsigned char)*p);
	if (path.size() > 0x7ff0) {
		std::fprintf(stderr, "vail-map2: section name is too long\n");
		return 2;
	}
	/* A bare name (the fake producer's) lives beside the WSLg pool objects in BaseNamedObjects. */
	if (path[0] != L'\\') {
		DWORD session = 0;
		if (!ProcessIdToSessionId(GetCurrentProcessId(), &session)) {
			std::fprintf(stderr, "vail-map2: ProcessIdToSessionId: error %lu\n", GetLastError());
			return 1;
		}
		std::wstring prefix = session ? L"\\Sessions\\" + std::to_wstring(session) + L"\\BaseNamedObjects\\" :
		    L"\\BaseNamedObjects\\";
		path = prefix + path;
	}

	UNICODE_STRING name = {};
	name.Buffer = path.data();
	name.Length = (USHORT)(path.size() * sizeof(wchar_t));
	name.MaximumLength = name.Length + sizeof(wchar_t);
	OBJECT_ATTRIBUTES attributes = {};
	InitializeObjectAttributes(&attributes, &name, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
	HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
	auto open_section = (NtOpenSectionFn)GetProcAddress(ntdll, "NtOpenSection");
	if (!open_section) {
		std::fprintf(stderr, "vail-map2: ntdll!NtOpenSection is unavailable\n");
		return 1;
	}
	HANDLE section = nullptr;
	NTSTATUS status = open_section(&section, SECTION_MAP_READ, &attributes);
	if (status < 0) {
		std::fprintf(stderr, "vail-map2: NtOpenSection %ls: %#lx\n", path.c_str(),
			     (unsigned long)status);
		return 1;
	}
	void *base = MapViewOfFile(section, FILE_MAP_READ, 0, 0, 0);
	if (!base) {
		std::fprintf(stderr, "vail-map2: MapViewOfFile: error %lu\n", GetLastError());
		CloseHandle(section);
		return 1;
	}
	MEMORY_BASIC_INFORMATION info = {};
	if (VirtualQuery(base, &info, sizeof(info)) != sizeof(info)) {
		std::fprintf(stderr, "vail-map2: VirtualQuery: error %lu\n", GetLastError());
		UnmapViewOfFile(base);
		CloseHandle(section);
		return 1;
	}
	const size_t region = info.RegionSize;
	if (region < VAIL2_GLOBAL_BYTES) {
		std::fprintf(stderr, "vail-map2: mapped region is %zu bytes, smaller than the header\n", region);
		return close_and_fail(base, section);
	}
	const auto *global = static_cast<const vail2_global *>(base);
	if (global->magic != VAIL2_MAGIC) {
		std::fprintf(stderr, "vail-map2: bad magic %#x, wanted %#x\n", global->magic, VAIL2_MAGIC);
		return close_and_fail(base, section);
	}
	if (global->version != VAIL2_VERSION) {
		std::fprintf(stderr, "vail-map2: unsupported version %u, wanted %u\n", global->version,
			     VAIL2_VERSION);
		return close_and_fail(base, section);
	}
	const uint64_t bytes = global->bytes;
	if (bytes < VAIL2_DATA_OFF || bytes > VAIL2_MAX_BYTES) {
		std::fprintf(stderr, "vail-map2: section size %llu is outside %u..%u\n",
			     (unsigned long long)bytes, VAIL2_DATA_OFF, VAIL2_MAX_BYTES);
		return close_and_fail(base, section);
	}
	if (bytes > region) {
		std::fprintf(stderr, "vail-map2: section size %llu exceeds the %zu mapped bytes\n",
			     (unsigned long long)bytes, region);
		return close_and_fail(base, section);
	}
	if (global->surfaces > VAIL2_MAX_SURFACES) {
		std::fprintf(stderr, "vail-map2: surface count %u exceeds %u\n", global->surfaces,
			     VAIL2_MAX_SURFACES);
		return close_and_fail(base, section);
	}

	std::printf("vail-map2: section name=%s region=%zu bytes=%llu surfaces=%u publishes=%llu stop=%u\n",
		    section_name, region, (unsigned long long)bytes, global->surfaces,
		    (unsigned long long)global->publishes, global->stop);

	const auto *table = reinterpret_cast<const vail2_surface *>(
	    static_cast<const uint8_t *>(base) + VAIL2_SURFACE_OFF);
	unsigned live = 0;
	int result = 0;
	for (unsigned i = 0; i < VAIL2_MAX_SURFACES; i++) {
		const vail2_surface &surface = table[i];
		if (!(surface.flags & VAIL2_SURFACE_LIVE))
			continue;
		live++;
		const uint64_t payload = (uint64_t)surface.stride * surface.height;
		bool ok = true;
		if (!surface.width || !surface.height || !surface.stride) {
			std::fprintf(stderr,
				     "vail-map2: surface id=%u has zero geometry %ux%u stride %u\n",
				     surface.id, surface.width, surface.height, surface.stride);
			ok = false;
		} else if (surface.latest_slot >= VAIL2_SLOTS) {
			std::fprintf(stderr, "vail-map2: surface id=%u latest_slot=%u is not a slot\n",
				     surface.id, surface.latest_slot);
			ok = false;
		} else if (surface.slot_size < payload || surface.slot_size % 4096) {
			std::fprintf(stderr,
				     "vail-map2: surface id=%u slot_size %llu cannot hold %llu bytes aligned\n",
				     surface.id, (unsigned long long)surface.slot_size,
				     (unsigned long long)payload);
			ok = false;
		}
		for (int k = 0; k < (int)VAIL2_SLOTS && ok; k++) {
			const uint64_t offset = surface.slot_off[k];
			if (offset < VAIL2_DATA_OFF || offset % 4096 || offset > bytes ||
			    surface.slot_size > bytes - offset) {
				std::fprintf(stderr,
					     "vail-map2: surface id=%u slot_off[%d]=0x%llx is outside the %llu-byte section\n",
					     surface.id, k, (unsigned long long)offset,
					     (unsigned long long)bytes);
				ok = false;
			}
		}
		if (ok && surface.slot_off[1] != surface.slot_off[0] + surface.slot_size) {
			std::fprintf(stderr, "vail-map2: surface id=%u slot pair is not contiguous\n",
				     surface.id);
			ok = false;
		}
		if (!ok) {
			result = 1;
			continue;
		}
		std::printf("vail-map2: surface index=%u id=%u window_id=%u win_x=%d win_y=%d epoch=%llu "
			    "width=%u height=%u stride=%u format=0x%08x latest_frame=%llu latest_slot=%u flags=0x%x "
			    "slot_off0=0x%llx slot_off1=0x%llx slot_size=%llu publish_seq=%llu\n",
			    i, surface.id, surface.window_id, (int)surface.window_x, (int)surface.window_y,
			    (unsigned long long)surface.epoch,
			    surface.width, surface.height, surface.stride, surface.format,
			    (unsigned long long)surface.latest_frame, surface.latest_slot, surface.flags,
			    (unsigned long long)surface.slot_off[0],
			    (unsigned long long)surface.slot_off[1],
			    (unsigned long long)surface.slot_size,
			    (unsigned long long)surface.publish_seq);
	}
	if (result) {
		UnmapViewOfFile(base);
		CloseHandle(section);
		return 1;
	}
	std::printf("vail-map2: OK bytes=%llu surfaces=%u live=%u\n", (unsigned long long)bytes,
		    global->surfaces, live);
	UnmapViewOfFile(base);
	CloseHandle(section);
	return 0;
}
