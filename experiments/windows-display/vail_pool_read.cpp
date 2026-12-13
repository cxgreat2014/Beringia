// SPDX-License-Identifier: GPL-2.0-only
/* B5 consumer: host-paced VAIL fixed-slot coherence and single-clock visibility benchmark. */
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define _WIN32_WINNT 0x0a00
#include <winsock2.h>
#ifndef AF_HYPERV
#define AF_HYPERV 34
#endif
#include <mswsock.h>
#include <windows.h>
#include <hvsocket.h>
#include <rpc.h>
#include <rpcdce.h>
#include <winternl.h>
#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>
#include "vail_pool.h"

using NtOpenSectionFn = NTSTATUS (NTAPI *)(PHANDLE, ACCESS_MASK, POBJECT_ATTRIBUTES);

struct observed_frame {
	uint64_t frame = 0;
	uint64_t publish_monotonic_ns = 0;
	uint32_t slot = 0;
};

static uint32_t load32(volatile uint32_t *value)
{
	/* An RMW such as InterlockedCompareExchange faults on this read-only VAIL mapping. */
	return __atomic_load_n((const volatile uint32_t *)value, __ATOMIC_ACQUIRE);
}

static uint64_t qpc()
{
	LARGE_INTEGER value;
	QueryPerformanceCounter(&value);
	return (uint64_t)value.QuadPart;
}

static uint64_t qpf()
{
	LARGE_INTEGER value;
	QueryPerformanceFrequency(&value);
	return (uint64_t)value.QuadPart;
}

static bool socket_write_all(SOCKET socket, const void *buffer, size_t size)
{
	const unsigned char *p = (const unsigned char *)buffer;
	while (size) {
		int n = send(socket, (const char *)p, (int)size, 0);
		if (n <= 0)
			return false;
		p += n;
		size -= (size_t)n;
	}
	return true;
}

static bool send_control(SOCKET control, std::mutex &mutex, uint32_t type, uint32_t slot, uint64_t frame)
{
	vail_control_message message = { type, slot, frame };
	std::lock_guard<std::mutex> lock(mutex);
	return socket_write_all(control, &message, sizeof(message));
}

static SOCKET connect_control_vsock(const std::string &vm_id, uint32_t port)
{
	GUID vm;
	if (UuidFromStringA((RPC_CSTR)const_cast<char *>(vm_id.c_str()), &vm) != RPC_S_OK) {
		std::fprintf(stderr, "vail-pool-read: invalid VM GUID\n");
		return INVALID_SOCKET;
	}
	WSADATA wsa;
	if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0)
		return INVALID_SOCKET;
	SOCKET socket = WSASocketW(AF_HYPERV, SOCK_STREAM, HV_PROTOCOL_RAW, nullptr, 0, 0);
	ULONG enable = 1, timeout = 5000;
	if (socket == INVALID_SOCKET ||
	    setsockopt(socket, HV_PROTOCOL_RAW, HVSOCKET_CONNECTED_SUSPEND, (const char *)&enable, sizeof(enable)) ==
		    SOCKET_ERROR ||
	    setsockopt(socket, HV_PROTOCOL_RAW, HVSOCKET_CONNECT_TIMEOUT, (const char *)&timeout, sizeof(timeout)) ==
		    SOCKET_ERROR) {
		std::fprintf(stderr, "vail-pool-read: AF_HYPERV setup failed (WSA %d)\n", WSAGetLastError());
		if (socket != INVALID_SOCKET)
			closesocket(socket);
		WSACleanup();
		return INVALID_SOCKET;
	}
	SOCKADDR_HV address = {};
	address.Family = AF_HYPERV;
	address.VmId = HV_GUID_WILDCARD;
	address.ServiceId = HV_GUID_WILDCARD;
	if (bind(socket, (sockaddr *)&address, sizeof(address)) == SOCKET_ERROR) {
		std::fprintf(stderr, "vail-pool-read: AF_HYPERV bind failed (WSA %d)\n", WSAGetLastError());
		closesocket(socket);
		WSACleanup();
		return INVALID_SOCKET;
	}
	address.VmId = vm;
	address.ServiceId = HV_GUID_VSOCK_TEMPLATE;
	address.ServiceId.Data1 = port;
	if (connect(socket, (sockaddr *)&address, sizeof(address)) == SOCKET_ERROR) {
		std::fprintf(stderr, "vail-pool-read: AF_HYPERV connect port %u failed (WSA %d)\n", port,
			     WSAGetLastError());
		closesocket(socket);
		WSACleanup();
		return INVALID_SOCKET;
	}
	setsockopt(socket, SOL_SOCKET, SO_UPDATE_CONNECT_CONTEXT, nullptr, 0);
	setsockopt(socket, SOL_SOCKET, SO_RCVTIMEO, (const char *)&timeout, sizeof(timeout));
	return socket;
}

template <typename T>
static double percentile_ms(std::vector<T> values, size_t percentile, uint64_t frequency)
{
	if (values.empty())
		return 0.0;
	std::sort(values.begin(), values.end());
	size_t index = (values.size() - 1) * percentile / 100;
	return (double)values[index] * 1000.0 / frequency;
}

static double percentile_age_ms(std::vector<int64_t> values, size_t percentile)
{
	if (values.empty())
		return 0.0;
	std::sort(values.begin(), values.end());
	size_t index = (values.size() - 1) * percentile / 100;
	return values[index] / 1e6;
}

/* Return 0 for a stable valid slot, 1 to retry, 2 for stable corruption, 3 for a stable zero page. */
static int validate_slot(volatile vail_pool_slot_header *slot, uint32_t slot_index, observed_frame *observed,
			 uint64_t *retries)
{
	for (unsigned attempt = 0; attempt < 64; attempt++) {
		uint32_t begin = load32(&slot->seqlock);
		if (begin & 1) {
			(*retries)++;
			YieldProcessor();
			continue;
		}
		uint64_t frame = slot->frame_seq;
		uint64_t publish = slot->publish_monotonic_ns;
		uint32_t words = slot->payload_words;
		volatile uint32_t *payload = (volatile uint32_t *)(slot + 1);
		uint32_t nonzero = 0;
		uint32_t bad_index = std::numeric_limits<uint32_t>::max();
		uint32_t actual = 0, expected = 0;
		for (uint32_t i = 0; i < VAIL_POOL_PAYLOAD_WORDS; i++) {
			uint32_t value = payload[i];
			nonzero |= value;
			uint32_t wanted = vail_pool_payload_word(frame, slot_index, i);
			if (value != wanted && bad_index == std::numeric_limits<uint32_t>::max()) {
				bad_index = i;
				actual = value;
				expected = wanted;
			}
		}
		uint32_t end = load32(&slot->seqlock);
		if ((end & 1) || end != begin) {
			(*retries)++;
			YieldProcessor();
			continue;
		}
		if (!nonzero) {
			std::fprintf(stderr, "VAIL_POOL_ZERO_PAGE slot=%u frame=%llu\n", slot_index,
				     (unsigned long long)frame);
			return 3;
		}
		if (words != VAIL_POOL_PAYLOAD_WORDS || bad_index != std::numeric_limits<uint32_t>::max()) {
			std::fprintf(stderr,
				     "VAIL_POOL_STABLE_BAD slot=%u frame=%llu words=%u bad_index=%u actual=%08x expected=%08x\n",
				     slot_index, (unsigned long long)frame, words, bad_index, actual, expected);
			return 2;
		}
		observed->frame = frame;
		observed->publish_monotonic_ns = publish;
		observed->slot = slot_index;
		return 0;
	}
	return 1;
}

static int validate_newest(unsigned char *base, uint32_t slots, uint64_t last_frame, observed_frame *observed,
			   uint64_t *retries)
{
	for (unsigned attempt = 0; attempt < 64; attempt++) {
		uint32_t best_slot = slots;
		uint64_t best_frame = 0;
		for (uint32_t i = 0; i < slots; i++) {
			volatile vail_pool_slot_header *slot = (volatile vail_pool_slot_header *)(
				base + VAIL_POOL_GLOBAL_BYTES + i * (size_t)VAIL_POOL_SLOT_BYTES);
			uint32_t begin = load32(&slot->seqlock);
			if (begin & 1)
				continue;
			uint64_t frame = slot->frame_seq;
			uint32_t end = load32(&slot->seqlock);
			if (!(end & 1) && end == begin && frame > best_frame) {
				best_frame = frame;
				best_slot = i;
			}
		}
		if (best_slot == slots) {
			(*retries)++;
			YieldProcessor();
			continue;
		}
		if (best_frame <= last_frame)
			return 0;
		volatile vail_pool_slot_header *slot = (volatile vail_pool_slot_header *)(
			base + VAIL_POOL_GLOBAL_BYTES + best_slot * (size_t)VAIL_POOL_SLOT_BYTES);
		int result = validate_slot(slot, best_slot, observed, retries);
		if (result != 1)
			return result;
	}
	return 1;
}

int main(int argc, char **argv)
{
	setvbuf(stdout, nullptr, _IONBF, 0);
	setvbuf(stderr, nullptr, _IONBF, 0);
	if (argc < 6 || argc > 9) {
		std::fprintf(stderr,
			     "usage: vail-pool-read.exe WSL\\VM-GUID\\wslg\\{POOL-GUID} SLOTS SECONDS FPS VM_ID [VSOCK_PORT=47839] [DELAY_MS=0] [ACK_MODE=normal]\n");
		return 2;
	}
	unsigned long slots = strtoul(argv[2], nullptr, 0);
	unsigned long seconds = strtoul(argv[3], nullptr, 0);
	unsigned long fps = strtoul(argv[4], nullptr, 0);
	const std::string vm_id = argv[5];
	unsigned long vsock_port = argc >= 7 ? strtoul(argv[6], nullptr, 0) : 47839;
	unsigned long delay_ms = argc >= 8 ? strtoul(argv[7], nullptr, 0) : 0;
	const std::string ack_mode = argc == 9 ? argv[8] : "normal";
	if (slots < 1 || slots > 4 || seconds < 1 || seconds > 3600 || fps < 1 || fps > 240 || vsock_port < 1024 ||
	    vsock_port > 65535 || delay_ms > 1000 ||
	    (ack_mode != "normal" && ack_mode != "reorder" && ack_mode != "duplicate" && ack_mode != "drop" &&
	     ack_mode != "stale" && ack_mode != "timeout")) {
		std::fprintf(stderr, "vail-pool-read: SLOTS=1..4 SECONDS=1..3600 FPS=1..240 VSOCK_PORT=1024..65535\n");
		return 2;
	}
	std::wstring object_path;
	for (const char *p = argv[1]; *p; p++)
		object_path.push_back((unsigned char)*p);
	if (object_path.empty() || object_path.size() > 0x7ff0)
		return 2;
	if (object_path[0] != L'\\') {
		DWORD session = 0;
		if (!ProcessIdToSessionId(GetCurrentProcessId(), &session)) {
			std::fprintf(stderr, "vail-pool-read: ProcessIdToSessionId: error %lu\n", GetLastError());
			return 1;
		}
		std::wstring prefix = session ? L"\\Sessions\\" + std::to_wstring(session) + L"\\BaseNamedObjects\\"
					      : L"\\BaseNamedObjects\\";
		object_path = prefix + object_path;
	}
	UNICODE_STRING name = {};
	name.Buffer = object_path.data();
	name.Length = (USHORT)(object_path.size() * sizeof(wchar_t));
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
		std::fprintf(stderr, "vail-pool-read: NtOpenSection %ls: %#lx\n", object_path.c_str(),
			     (unsigned long)status);
		return 1;
	}
	void *base = MapViewOfFile(section, FILE_MAP_READ, 0, 0, 0);
	if (!base) {
		std::fprintf(stderr, "vail-pool-read: MapViewOfFile: error %lu\n", GetLastError());
		CloseHandle(section);
		return 1;
	}
	size_t expected_bytes = VAIL_POOL_GLOBAL_BYTES + slots * (size_t)VAIL_POOL_SLOT_BYTES;
	MEMORY_BASIC_INFORMATION info = {};
	if (VirtualQuery(base, &info, sizeof(info)) != sizeof(info) || info.RegionSize < expected_bytes) {
		std::fprintf(stderr, "vail-pool-read: mapped region %zu is smaller than %zu\n", info.RegionSize,
			     expected_bytes);
		UnmapViewOfFile(base);
		CloseHandle(section);
		return 1;
	}
	volatile vail_pool_global *global = (volatile vail_pool_global *)base;
	uint64_t frequency = qpf();
	uint64_t wait_started = qpc();
	while (!load32(&global->ready)) {
		if (qpc() - wait_started > frequency * 10) {
			std::fprintf(stderr, "vail-pool-read: ready timeout\n");
			UnmapViewOfFile(base);
			CloseHandle(section);
			return 1;
		}
		Sleep(1);
	}
	if (global->magic != VAIL_POOL_MAGIC || global->version != VAIL_POOL_VERSION || global->slots != slots ||
	    global->width != VAIL_POOL_WIDTH || global->height != VAIL_POOL_HEIGHT ||
	    global->stride != VAIL_POOL_STRIDE || global->slot_bytes != VAIL_POOL_SLOT_BYTES ||
	    global->payload_bytes != VAIL_POOL_PAYLOAD_BYTES) {
		std::fprintf(stderr, "vail-pool-read: incompatible global header\n");
		UnmapViewOfFile(base);
		CloseHandle(section);
		return 1;
	}
	std::printf("VAIL_POOL_MAPPED path=%ls region_bytes=%zu\n", object_path.c_str(), info.RegionSize);
	SOCKET control = connect_control_vsock(vm_id, (uint32_t)vsock_port);
	if (control == INVALID_SOCKET) {
		UnmapViewOfFile(base);
		CloseHandle(section);
		return 6;
	}
	uint64_t total = (uint64_t)seconds * fps;
	std::unique_ptr<std::atomic<uint64_t>[]> send_times(new std::atomic<uint64_t>[total + 1]);
	for (uint64_t i = 0; i <= total; i++)
		send_times[i].store(0, std::memory_order_relaxed);
	std::vector<int64_t> ages;
	std::vector<uint64_t> scans;
	ages.reserve(total);
	scans.reserve(total);
	uint64_t started = qpc();
	uint64_t hard_deadline = started + (uint64_t)(seconds + 5) * frequency;
	std::atomic<uint64_t> sent { 0 };
	std::atomic<bool> control_error { false }, abort_sender { false };
	std::mutex control_mutex;
	std::thread sender([&]() {
		for (uint64_t frame = 1; frame <= total && !abort_sender.load(std::memory_order_acquire) &&
		     !control_error.load(std::memory_order_acquire); frame++) {
			uint64_t deadline = started + (uint64_t)((long double)(frame - 1) * frequency / fps);
			while (qpc() < deadline && !abort_sender.load(std::memory_order_acquire))
				YieldProcessor();
			if (abort_sender.load(std::memory_order_acquire))
				break;
			send_times[frame].store(qpc(), std::memory_order_release);
			if (!send_control(control, control_mutex, VAIL_CONTROL_TRIGGER, 0, frame)) {
				control_error.store(true, std::memory_order_release);
				break;
			}
			sent.store(frame, std::memory_order_release);
		}
	});
	uint64_t latest = 0, retries = 0, old_seq = 0, gap_events = 0, gaps = 0;
	int failure = 0;
	uint32_t held_slot = 0;
	uint64_t held_frame = 0;
	auto send_ack = [&](uint32_t slot, uint64_t frame) {
		if (!send_control(control, control_mutex, VAIL_CONTROL_ACK, slot, frame))
			control_error.store(true, std::memory_order_release);
	};
	auto process_ack = [&](uint32_t slot, uint64_t frame) {
		if (ack_mode == "drop" && frame % 3 == 0)
			return;
		if (ack_mode == "stale" && frame % 3 == 0) {
			send_ack(slot, frame - 1);
			return;
		}
		if (ack_mode == "duplicate") {
			send_ack(slot, frame);
			send_ack(slot, frame);
			return;
		}
		if (ack_mode == "reorder") {
			if (frame % 4 == 2) {
				held_slot = slot;
				held_frame = frame;
				return;
			}
			send_ack(slot, frame);
			if (held_frame) {
				send_ack(held_slot, held_frame);
				held_frame = 0;
			}
			return;
		}
		send_ack(slot, frame);
	};
	while (latest < total && qpc() < hard_deadline && !failure && !control_error.load(std::memory_order_acquire)) {
		uint64_t scan_started = qpc();
		observed_frame newest;
		int result = validate_newest((unsigned char *)base, (uint32_t)slots, latest, &newest, &retries);
		if (result == 2 || result == 3) {
			failure = result;
			break;
		}
		if (newest.frame) {
			if (newest.frame < latest) {
				old_seq++;
			} else if (newest.frame > latest) {
				if (latest && newest.frame > latest + 1) {
					gap_events++;
					gaps += newest.frame - latest - 1;
				}
				uint64_t scan_finished = qpc();
				if (delay_ms) {
					Sleep(delay_ms);
					scan_finished = qpc();
				}
				if (ack_mode == "timeout" && newest.frame % 4 == 0) {
					Sleep(50);
					scan_finished = qpc();
				}
				uint64_t send_time = newest.frame <= total ? send_times[newest.frame].load(std::memory_order_acquire) : 0;
				if (send_time) {
					int64_t age_ns = (int64_t)((long double)(scan_finished - send_time) * 1000000000.0L / frequency);
					ages.push_back(age_ns);
					scans.push_back(scan_finished - scan_started);
					if (newest.frame / 144 != latest / 144)
						std::printf("VAIL_POOL_SAMPLE frame=%llu age_ms=%.3f\n",
							    (unsigned long long)newest.frame, age_ns / 1e6);
				}
				process_ack(newest.slot, newest.frame);
				latest = newest.frame;
			}
		}
	}
	abort_sender.store(true, std::memory_order_release);
	sender.join();
	if (held_frame)
		send_ack(held_slot, held_frame);
	if (!send_control(control, control_mutex, VAIL_CONTROL_STOP, 0, 0))
		control_error.store(true, std::memory_order_release);
	uint64_t sent_value = sent.load(std::memory_order_acquire);
	bool control_failed = control_error.load(std::memory_order_acquire);
	uint64_t finished = qpc();
	double elapsed = (finished - started) / (double)frequency;
	double trigger_fps = 0.0;
	uint64_t first_send = send_times[1].load(std::memory_order_acquire);
	uint64_t last_send = send_times[sent_value].load(std::memory_order_acquire);
	if (sent_value > 1 && last_send > first_send)
		trigger_fps = (sent_value - 1) * frequency / (double)(last_send - first_send);
	std::printf("VAIL_POOL_DONE elapsed=%.3f sent_frames=%llu new_frames=%zu observed_fps=%.3f "
		    "trigger_fps=%.3f delay_ms=%lu ack_mode=%s retries=%llu old_seq=%llu seq_gap_events=%llu seq_gaps=%llu "
		    "stable_bad=%d zero_pages=%d control_error=%d\n",
		    elapsed, (unsigned long long)sent_value, ages.size(), ages.size() / (double)seconds, trigger_fps,
		    delay_ms, ack_mode.c_str(), (unsigned long long)retries, (unsigned long long)old_seq,
		    (unsigned long long)gap_events, (unsigned long long)gaps, failure == 2 ? 1 : 0,
		    failure == 3 ? 1 : 0, control_failed ? 1 : 0);
	if (!ages.empty()) {
		std::printf("VAIL_POOL_AGE_MS p50=%.3f p95=%.3f p99=%.3f min=%.3f max=%.3f\n",
			    percentile_age_ms(ages, 50), percentile_age_ms(ages, 95), percentile_age_ms(ages, 99),
			    (double)*std::min_element(ages.begin(), ages.end()) / 1e6,
			    (double)*std::max_element(ages.begin(), ages.end()) / 1e6);
		std::printf("VAIL_POOL_SCAN_MS p50=%.3f p95=%.3f p99=%.3f\n", percentile_ms(scans, 50, frequency),
			    percentile_ms(scans, 95, frequency), percentile_ms(scans, 99, frequency));
	}
	closesocket(control);
	WSACleanup();
	UnmapViewOfFile(base);
	CloseHandle(section);
	if (failure)
		return 4;
	if (control_failed)
		return 7;
	if (sent_value != total)
		return 8;
	return ages.empty() ? 5 : 0;
}
