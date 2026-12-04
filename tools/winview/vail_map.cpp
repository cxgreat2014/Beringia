// SPDX-License-Identifier: GPL-2.0-only
/* B5: open a WSLg virtiofs/DAX GUID section natively and verify its mapped bytes. */
#include <windows.h>
#include <cstdio>
#include <cstring>
#include <string>

int main(int argc, char **argv)
{
	if (argc != 2) {
		std::fprintf(stderr, "usage: vail-map.exe {GUID}\n");
		return 2;
	}
	std::wstring name;
	for (const char *p = argv[1]; *p; p++)
		name.push_back((unsigned char)*p);
	HANDLE section = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, FALSE, name.c_str());
	if (!section) {
		std::fprintf(stderr, "vail-map: OpenFileMappingW: error %lu\n", GetLastError());
		return 1;
	}
	constexpr size_t size = 1920 * 1080 * 4;
	void *base = MapViewOfFile(section, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, size);
	if (!base) {
		std::fprintf(stderr, "vail-map: MapViewOfFile: error %lu\n", GetLastError());
		CloseHandle(section);
		return 1;
	}
	MEMORY_BASIC_INFORMATION info = {};
	size_t queried = VirtualQuery(base, &info, sizeof(info));
	std::printf("vail-map: MAPPED %zu bytes, region %zu bytes\n", queried ? size : 0, info.RegionSize);
	const char expected[] = "BERINGIA-VAIL-OK";
	if (queried < sizeof(info) || info.RegionSize < size || std::memcmp(base, expected, sizeof(expected) - 1)) {
		std::fprintf(stderr, "vail-map: WRONG size or signature\n");
		UnmapViewOfFile(base);
		CloseHandle(section);
		return 1;
	}
	std::printf("vail-map: signature OK\n");
	UnmapViewOfFile(base);
	CloseHandle(section);
	return 0;
}
