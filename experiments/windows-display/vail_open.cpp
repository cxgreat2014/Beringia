// SPDX-License-Identifier: GPL-2.0-only
/* B5: open a WSLg VAIL section by its full NT object path and observe a controlled frame. */
#include <windows.h>
#include <winternl.h>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>

using NtOpenSectionFn = NTSTATUS (NTAPI *)(PHANDLE, ACCESS_MASK, POBJECT_ATTRIBUTES);

int main(int argc, char **argv)
{
	if (argc != 2) {
		std::fprintf(stderr, "usage: vail-open.exe \\WSL\\VM-GUID\\wslg\\{POOL-GUID}\n");
		return 2;
	}
	std::wstring path;
	for (const char *p = argv[1]; *p; p++)
		path.push_back((unsigned char)*p);
	if (path.empty() || path.size() > 0x7fff) {
		std::fprintf(stderr, "vail-open: invalid path length\n");
		return 2;
	}
	UNICODE_STRING name = {};
	name.Buffer = path.data();
	name.Length = (USHORT)(path.size() * sizeof(wchar_t));
	name.MaximumLength = name.Length + sizeof(wchar_t);
	OBJECT_ATTRIBUTES attributes = {};
	InitializeObjectAttributes(&attributes, &name, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
	HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
	auto open_section = (NtOpenSectionFn)GetProcAddress(ntdll, "NtOpenSection");
	if (!open_section)
		return 1;
	HANDLE section = nullptr;
	NTSTATUS status = open_section(&section, SECTION_MAP_READ, &attributes);
	if (status < 0) {
		std::fprintf(stderr, "vail-open: NtOpenSection: %#lx\n", (unsigned long)status);
		return 1;
	}
	void *base = MapViewOfFile(section, FILE_MAP_READ, 0, 0, 0);
	if (!base) {
		std::fprintf(stderr, "vail-open: MapViewOfFile: error %lu\n", GetLastError());
		CloseHandle(section);
		return 1;
	}
	MEMORY_BASIC_INFORMATION info = {};
	if (VirtualQuery(base, &info, sizeof(info)) != sizeof(info)) {
		std::fprintf(stderr, "vail-open: VirtualQuery: error %lu\n", GetLastError());
		UnmapViewOfFile(base);
		CloseHandle(section);
		return 1;
	}
	unsigned char before[4], after[4];
	std::memcpy(before, base, sizeof(before));
	Sleep(50);
	std::memcpy(after, base, sizeof(after));
	std::printf("vail-open: MAPPED region %zu bytes; first pixel %02x%02x%02x%02x -> %02x%02x%02x%02x (%s)\n",
		    info.RegionSize, before[0], before[1], before[2], before[3], after[0], after[1], after[2], after[3],
		    std::memcmp(before, after, sizeof(before)) ? "changed" : "unchanged");
	UnmapViewOfFile(base);
	CloseHandle(section);
	return std::memcmp(before, after, sizeof(before)) ? 0 : 3;
}
