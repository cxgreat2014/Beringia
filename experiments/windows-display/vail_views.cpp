// SPDX-License-Identifier: GPL-2.0-only
/* Read-only B5 diagnostic: list memory-mapped object names in this user's msrdc.exe. */
#include <windows.h>
#include <tlhelp32.h>
#include <winternl.h>
#include <psapi.h>
#include <cstdint>
#include <cstdio>
#include <cwchar>
#include <string>
#include <set>

using NtQueryVirtualMemoryFn = NTSTATUS (NTAPI *)(HANDLE, PVOID, ULONG, PVOID, SIZE_T, PSIZE_T);
constexpr ULONG memory_mapped_filename_information = 2;

int main()
{
	DWORD rdp_pid = 0;
	HANDLE snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
	if (snapshot == INVALID_HANDLE_VALUE)
		return 1;
	PROCESSENTRY32W process = {};
	process.dwSize = sizeof(process);
	for (BOOL ok = Process32FirstW(snapshot, &process); ok; ok = Process32NextW(snapshot, &process)) {
		if (!_wcsicmp(process.szExeFile, L"msrdc.exe")) {
			rdp_pid = process.th32ProcessID;
			break;
		}
	}
	CloseHandle(snapshot);
	if (!rdp_pid) {
		std::fprintf(stderr, "vail-views: no msrdc.exe\n");
		return 1;
	}
	HANDLE rdp = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, FALSE, rdp_pid);
	if (!rdp) {
		std::fprintf(stderr, "vail-views: OpenProcess(msrdc): error %lu\n", GetLastError());
		return 1;
	}
	HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
	auto query_virtual = (NtQueryVirtualMemoryFn)GetProcAddress(ntdll, "NtQueryVirtualMemory");
	if (!query_virtual) {
		std::fprintf(stderr, "vail-views: NtQueryVirtualMemory is unavailable\n");
		CloseHandle(rdp);
		return 1;
	}
	SYSTEM_INFO system_info = {};
	GetSystemInfo(&system_info);
	std::set<std::wstring> seen;
	uintptr_t address = 0;
	const uintptr_t maximum = (uintptr_t)system_info.lpMaximumApplicationAddress;
	unsigned long mapped_regions = 0, unnamed_regions = 0;
	while (address < maximum) {
		MEMORY_BASIC_INFORMATION info = {};
		if (VirtualQueryEx(rdp, (const void *)address, &info, sizeof(info)) != sizeof(info)) {
			std::fprintf(stderr, "vail-views: VirtualQueryEx(%p): error %lu\n", (void *)address,
				     GetLastError());
			CloseHandle(rdp);
			return 1;
		}
		if (info.State == MEM_COMMIT && info.Type == MEM_MAPPED) {
			mapped_regions++;
			std::wstring text;
			unsigned char name_buffer[4096];
			SIZE_T returned = 0;
			NTSTATUS status = query_virtual(rdp, info.BaseAddress, memory_mapped_filename_information,
						       name_buffer, sizeof(name_buffer), &returned);
			if (status >= 0) {
				auto *name = (UNICODE_STRING *)name_buffer;
				uintptr_t begin = (uintptr_t)name_buffer;
				uintptr_t end = begin + sizeof(name_buffer);
				uintptr_t data = (uintptr_t)name->Buffer;
				if (name->Length && data >= begin && data <= end && name->Length <= end - data)
					text.assign(name->Buffer, name->Length / sizeof(wchar_t));
			}
			if (text.empty()) {
				wchar_t name[2048];
				DWORD length = GetMappedFileNameW(rdp, info.BaseAddress, name,
								  (DWORD)(sizeof(name) / sizeof(name[0])));
				if (length)
					text.assign(name, length);
			}
			if (!text.empty()) {
				if (seen.insert(text).second)
					std::printf("vail-views: %ls\n", text.c_str());
			} else {
				unnamed_regions++;
			}
		}
		uintptr_t next = (uintptr_t)info.BaseAddress + info.RegionSize;
		if (next <= address) {
			std::fprintf(stderr, "vail-views: non-advancing region at %p\n", (void *)address);
			CloseHandle(rdp);
			return 1;
		}
		address = next;
	}
	std::fprintf(stderr, "vail-views: msrdc pid %lu: %lu mapped regions, %lu without a name, %zu unique names\n",
		     rdp_pid, mapped_regions, unnamed_regions, seen.size());
	CloseHandle(rdp);
	return 0;
}
