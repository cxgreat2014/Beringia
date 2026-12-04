// SPDX-License-Identifier: GPL-2.0-only
/* Read-only B5 diagnostic: list named section handles owned by this user's msrdc.exe. */
#include <windows.h>
#include <tlhelp32.h>
#include <winternl.h>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

using NtQuerySystemInformationFn = NTSTATUS (NTAPI *)(ULONG, PVOID, ULONG, PULONG);
using NtQueryObjectFn = NTSTATUS (NTAPI *)(HANDLE, ULONG, PVOID, ULONG, PULONG);

int main()
{
	DWORD rdp_pid = 0;
	HANDLE rdp = nullptr;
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
		std::fprintf(stderr, "vail-sections: no msrdc.exe\n");
		return 1;
	}
	rdp = OpenProcess(PROCESS_DUP_HANDLE, FALSE, rdp_pid);
	if (!rdp) {
		std::fprintf(stderr, "vail-sections: OpenProcess(msrdc): error %lu\n", GetLastError());
		return 1;
	}
	HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
	auto query_system = (NtQuerySystemInformationFn)GetProcAddress(ntdll, "NtQuerySystemInformation");
	auto query_object = (NtQueryObjectFn)GetProcAddress(ntdll, "NtQueryObject");
	if (!query_system || !query_object)
		return 1;
	/* Create this before the snapshot so its handle is present in the result. */
	HANDLE dummy = CreateFileMappingW(INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE, 0, 4096, nullptr);
	if (!dummy)
		return 1;
	ULONG size = 0;
	std::vector<unsigned char> buffer;
	NTSTATUS status = query_system(SystemHandleInformation, nullptr, 0, &size);
	if (status != (NTSTATUS)0xc0000004L && status < 0) {
		std::fprintf(stderr, "vail-sections: initial NtQuerySystemInformation: %#lx\n",
			     (unsigned long)status);
		CloseHandle(dummy);
		return 1;
	}
	ULONG capacity = size + 65536;
	for (int attempt = 0; attempt < 8; attempt++) {
		buffer.resize(capacity);
		ULONG required = 0;
		status = query_system(SystemHandleInformation, buffer.data(), capacity, &required);
		std::fprintf(stderr,
			     "vail-sections: query attempt %d status %#lx capacity %lu required %lu\n",
			     attempt, (unsigned long)status, capacity, required);
		if (status != (NTSTATUS)0xc0000004L)
			break;
		/* Handle counts change between queries; grow instead of chasing an exact size. */
		capacity = required > capacity ? required + 65536 : capacity + capacity / 2 + 65536;
	}
	if (status < 0) {
		std::fprintf(stderr, "vail-sections: NtQuerySystemInformation: %#lx\n", (unsigned long)status);
		CloseHandle(dummy);
		return 1;
	}
	/* Learn this Windows version's Section type index with our temporary section. */
	int section_type = -1;
	auto *handles = (SYSTEM_HANDLE_INFORMATION *)buffer.data();
	auto *entries = handles->Handle;
	for (ULONG i = 0; i < handles->Count; i++) {
		if (entries[i].OwnerPid == GetCurrentProcessId() && entries[i].HandleValue == (USHORT)(uintptr_t)dummy) {
			section_type = entries[i].ObjectType;
			break;
		}
	}
	CloseHandle(dummy);
	if (section_type < 0) {
		std::fprintf(stderr, "vail-sections: cannot identify the Section object type\n");
		return 1;
	}
	std::printf("vail-sections: msrdc pid %lu, Section type %d\n", rdp_pid, section_type);
	for (ULONG i = 0; i < handles->Count; i++) {
		if (entries[i].OwnerPid != rdp_pid || entries[i].ObjectType != section_type)
			continue;
		HANDLE local = nullptr;
		if (!DuplicateHandle(rdp, (HANDLE)(uintptr_t)entries[i].HandleValue, GetCurrentProcess(), &local,
				     0, FALSE, DUPLICATE_SAME_ACCESS))
			continue;
		wchar_t name_buffer[1024];
		ULONG returned = 0;
		status = query_object(local, ObjectNameInformation, name_buffer, sizeof(name_buffer), &returned);
		if (status >= 0) {
			auto *name = (UNICODE_STRING *)name_buffer;
			if (name->Buffer && name->Length >= 4) {
				std::wstring text(name->Buffer, name->Length / sizeof(wchar_t));
				std::printf("vail-sections: handle %#x %ls\n", entries[i].HandleValue, text.c_str());
			}
		}
		CloseHandle(local);
	}
	CloseHandle(rdp);
	return 0;
}
