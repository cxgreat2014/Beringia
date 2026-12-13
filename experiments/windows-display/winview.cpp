// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-winview: stage H1 of the 144 Hz display experiment.
 *
 * A native Windows/D3D11 endpoint, independent of WSLg/Weston/RDP. This first
 * version generates a changing 32-bit frame on the CPU, uploads it and presents
 * it through a vsync'd swapchain. --fullscreen checks an exact display mode,
 * enters exclusive fullscreen and restores the previous mode on every exit.
 * The frame feed will replace the generator after the endpoint itself reaches
 * the requested refresh rate; this is not the remote-Metal implementation.
 */
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#include <winsock2.h>
#ifndef AF_HYPERV
#define AF_HYPERV 34 /* Windows SDK; MinGW 11's ws2def.h does not expose it. */
#endif
#include <mswsock.h>
#include <windows.h>
#include <hvsocket.h>
#include <rpc.h>
#include <rpcdce.h>
#include <winternl.h>
#include <d3d11.h>
#include <dxgi.h>
#include <d3dcompiler.h>
#include "feed_protocol.h"
#include "shm_protocol.h"
#include "vail_pool.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace {

template <typename T> void release(T **p)
{
	if (*p) {
		(*p)->Release();
		*p = nullptr;
	}
}

bool failed(HRESULT hr, const char *what)
{
	if (SUCCEEDED(hr))
		return false;
	std::fprintf(stderr, "winview: %s: HRESULT 0x%08lx\n", what, (unsigned long)hr);
	return true;
}

unsigned int number(const char *s, const char *option)
{
	char *end = nullptr;
	unsigned long n = std::strtoul(s, &end, 0);
	if (!s[0] || (end && *end) || !n) {
		std::fprintf(stderr, "winview: bad %s: %s\n", option, s);
		std::exit(2);
	}
	return (unsigned int)n;
}

bool receive_all(SOCKET socket, void *data, size_t len)
{
	uint8_t *p = static_cast<uint8_t *>(data);
	while (len) {
		int n = recv(socket, reinterpret_cast<char *>(p), int(std::min<size_t>(len, 1u << 30)), 0);
		if (n <= 0)
			return false;
		p += n;
		len -= size_t(n);
	}
	return true;
}

SOCKET connect_feed(unsigned int port, bgr_feed_header &header)
{
	WSADATA wsa;
	if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0)
		return INVALID_SOCKET;
	SOCKET socket = ::socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
	sockaddr_in address = {};
	address.sin_family = AF_INET;
	address.sin_port = htons(static_cast<uint16_t>(port));
	address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	if (socket == INVALID_SOCKET || connect(socket, reinterpret_cast<sockaddr *>(&address), sizeof(address)) != 0) {
		std::fprintf(stderr, "winview: cannot connect to fake gpud at 127.0.0.1:%u (WSA %d)\n",
		    port, WSAGetLastError());
		return INVALID_SOCKET;
	}
	int buffer = 16 * 1024 * 1024;
	setsockopt(socket, SOL_SOCKET, SO_RCVBUF, reinterpret_cast<const char *>(&buffer), sizeof(buffer));
	uint8_t header_block[BGR_FEED_HEADER_BYTES];
	if (!receive_all(socket, header_block, sizeof(header_block))) {
		std::fprintf(stderr, "winview: feed closed before its first header\n");
		return INVALID_SOCKET;
	}
	std::memcpy(&header, header_block, sizeof(header));
	if (header.magic != BGR_FEED_MAGIC || header.version != BGR_FEED_VERSION || !header.width ||
	    !header.height || header.stride != header.width * 4 || header.payload != header.stride * header.height ||
	    header.width > 16384 || header.height > 16384) {
		std::fprintf(stderr, "winview: invalid feed header/geometry\n");
		return INVALID_SOCKET;
	}
	return socket;
}

SOCKET connect_hvsock(unsigned int port, const std::string &vm_id, bgr_feed_header &header)
{
	GUID vm;
	if (UuidFromStringA(reinterpret_cast<RPC_CSTR>(const_cast<char *>(vm_id.c_str())), &vm) != RPC_S_OK) {
		std::fprintf(stderr, "winview: --vm requires a GUID\n");
		return INVALID_SOCKET;
	}
	WSADATA wsa;
	if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0)
		return INVALID_SOCKET;
	SOCKET socket = WSASocketW(AF_HYPERV, SOCK_STREAM, HV_PROTOCOL_RAW, nullptr, 0, 0);
	ULONG enable = 1, timeout = 5000;
	if (socket == INVALID_SOCKET ||
	    setsockopt(socket, HV_PROTOCOL_RAW, HVSOCKET_CONNECTED_SUSPEND,
	        reinterpret_cast<const char *>(&enable), sizeof(enable)) == SOCKET_ERROR ||
	    setsockopt(socket, HV_PROTOCOL_RAW, HVSOCKET_CONNECT_TIMEOUT,
	        reinterpret_cast<const char *>(&timeout), sizeof(timeout)) == SOCKET_ERROR) {
		std::fprintf(stderr, "winview: cannot configure AF_HYPERV (WSA %d)\n", WSAGetLastError());
		return INVALID_SOCKET;
	}
	SOCKADDR_HV address = {};
	address.Family = AF_HYPERV;
	address.VmId = HV_GUID_WILDCARD;
	address.ServiceId = HV_GUID_WILDCARD;
	if (bind(socket, reinterpret_cast<sockaddr *>(&address), sizeof(address)) == SOCKET_ERROR) {
		std::fprintf(stderr, "winview: AF_HYPERV wildcard bind failed (WSA %d)\n", WSAGetLastError());
		return INVALID_SOCKET;
	}
	address.VmId = vm;
	address.ServiceId = HV_GUID_VSOCK_TEMPLATE;
	address.ServiceId.Data1 = port;
	if (connect(socket, reinterpret_cast<sockaddr *>(&address), sizeof(address)) == SOCKET_ERROR) {
		std::fprintf(stderr, "winview: AF_HYPERV connect to port %u failed (WSA %d)\n", port, WSAGetLastError());
		return INVALID_SOCKET;
	}
	setsockopt(socket, SOL_SOCKET, SO_UPDATE_CONNECT_CONTEXT, nullptr, 0);
	int buffer = 16 * 1024 * 1024;
	setsockopt(socket, SOL_SOCKET, SO_RCVBUF, reinterpret_cast<const char *>(&buffer), sizeof(buffer));
	uint8_t header_block[BGR_FEED_HEADER_BYTES];
	if (!receive_all(socket, header_block, sizeof(header_block))) {
		std::fprintf(stderr, "winview: Hyper-V feed closed before its first header\n");
		return INVALID_SOCKET;
	}
	std::memcpy(&header, header_block, sizeof(header));
	if (header.magic != BGR_FEED_MAGIC || header.version != BGR_FEED_VERSION || !header.width ||
	    !header.height || header.stride != header.width * 4 || header.payload != header.stride * header.height ||
	    header.width > 16384 || header.height > 16384) {
		std::fprintf(stderr, "winview: invalid Hyper-V feed header/geometry\n");
		return INVALID_SOCKET;
	}
	return socket;
}

struct SharedPool {
	HANDLE file = INVALID_HANDLE_VALUE;
	HANDLE mapping = nullptr;
	uint8_t *base = nullptr;
	bgr_shm_header *header = nullptr;
	size_t total = 0;
};

bool open_shared_pool(const char *path, SharedPool &pool)
{
	pool.file = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
	    nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
	if (pool.file == INVALID_HANDLE_VALUE) {
		std::fprintf(stderr, "winview: cannot open shared pool %s (Win32 %lu)\n", path, GetLastError());
		return false;
	}
	pool.mapping = CreateFileMappingA(pool.file, nullptr, PAGE_READONLY, 0, 0, nullptr);
	if (!pool.mapping)
		return false;
	pool.base = static_cast<uint8_t *>(MapViewOfFile(pool.mapping, FILE_MAP_READ, 0, 0, 0));
	if (!pool.base)
		return false;
	pool.header = reinterpret_cast<bgr_shm_header *>(pool.base);
	for (int tries = 0; tries < 5000 && pool.header->magic != BGR_SHM_MAGIC; tries++)
		Sleep(1);
	const auto *h = pool.header;
	if (h->magic != BGR_SHM_MAGIC || h->version != BGR_SHM_VERSION || h->nslots != BGR_SHM_SLOTS ||
	    !h->width || !h->height || h->stride != h->width * 4 || h->slot_size != size_t(h->stride) * h->height) {
		std::fprintf(stderr, "winview: shared pool is not ready or has invalid geometry\n");
		return false;
	}
	pool.total = BGR_SHM_HEADER_BYTES + BGR_SHM_SLOTS * h->slot_size;
	LARGE_INTEGER file_size;
	if (!GetFileSizeEx(pool.file, &file_size) || file_size.QuadPart < LONGLONG(pool.total)) {
		std::fprintf(stderr, "winview: shared pool file is shorter than its header requires\n");
		return false;
	}
	return true;
}

int read_shared_frame(SharedPool &pool, void *destination, uint64_t last_frame, uint64_t &got_frame)
{
	static_assert(std::atomic<uint64_t>::is_always_lock_free, "cross-VM seqlock requires lock-free u64");
	auto *h = pool.header;
	auto *seqlock = reinterpret_cast<std::atomic<uint64_t> *>(&h->seqlock);
	for (int tries = 0; tries < 4; tries++) {
		uint64_t before = seqlock->load(std::memory_order_acquire);
		if (before & 1) {
			YieldProcessor();
			continue;
		}
		uint32_t slot = reinterpret_cast<std::atomic<uint32_t> *>(&h->slot)->load(std::memory_order_relaxed);
		uint64_t frame = reinterpret_cast<std::atomic<uint64_t> *>(&h->frame)->load(std::memory_order_acquire);
		if (slot >= h->nslots || frame == last_frame)
			return 0;
		const uint8_t *source = pool.base + BGR_SHM_HEADER_BYTES + size_t(slot) * h->slot_size;
		std::memcpy(destination, source, h->slot_size);
		uint64_t after = seqlock->load(std::memory_order_acquire);
		if (before == after && !(after & 1)) {
			got_frame = frame;
			return 1;
		}
	}
	return 0;
}

struct VailPool {
	HANDLE section = nullptr;
	uint8_t *base = nullptr;
	volatile vail_pool_global *header = nullptr;
	size_t total = 0;
	SOCKET control = INVALID_SOCKET;
	std::mutex control_mutex;
	uint64_t acked_frame[4] = {};
};

struct VailLocalBuffer {
	std::vector<uint32_t> pixels;
	uint64_t frame = 0;
	uint64_t display_seq = 0, display_vbl = 0;
	uint32_t slot = 0;
	bool acked = false;
	bool uploaded = false;
};

using NtOpenSectionFn = NTSTATUS (NTAPI *)(PHANDLE, ACCESS_MASK, POBJECT_ATTRIBUTES);

uint32_t vail_load32(volatile uint32_t *value)
{
	return __atomic_load_n((const volatile uint32_t *)value, __ATOMIC_ACQUIRE);
}

SOCKET connect_vail_control(unsigned int port, const std::string &vm_id)
{
	GUID vm;
	if (UuidFromStringA(reinterpret_cast<RPC_CSTR>(const_cast<char *>(vm_id.c_str())), &vm) != RPC_S_OK)
		return INVALID_SOCKET;
	WSADATA wsa;
	if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0)
		return INVALID_SOCKET;
	SOCKET socket = WSASocketW(AF_HYPERV, SOCK_STREAM, HV_PROTOCOL_RAW, nullptr, 0, 0);
	ULONG enable = 1, timeout = 5000;
	if (socket == INVALID_SOCKET ||
	    setsockopt(socket, HV_PROTOCOL_RAW, HVSOCKET_CONNECTED_SUSPEND,
		reinterpret_cast<const char *>(&enable), sizeof(enable)) == SOCKET_ERROR ||
	    setsockopt(socket, HV_PROTOCOL_RAW, HVSOCKET_CONNECT_TIMEOUT,
		reinterpret_cast<const char *>(&timeout), sizeof(timeout)) == SOCKET_ERROR) {
		if (socket != INVALID_SOCKET)
			closesocket(socket);
		WSACleanup();
		return INVALID_SOCKET;
	}
	SOCKADDR_HV address = {};
	address.Family = AF_HYPERV;
	address.VmId = HV_GUID_WILDCARD;
	address.ServiceId = HV_GUID_WILDCARD;
	if (bind(socket, reinterpret_cast<sockaddr *>(&address), sizeof(address)) == SOCKET_ERROR) {
		closesocket(socket);
		WSACleanup();
		return INVALID_SOCKET;
	}
	address.VmId = vm;
	address.ServiceId = HV_GUID_VSOCK_TEMPLATE;
	address.ServiceId.Data1 = port;
	if (connect(socket, reinterpret_cast<sockaddr *>(&address), sizeof(address)) == SOCKET_ERROR) {
		std::fprintf(stderr, "winview: VAIL control connect failed (WSA %d)\n", WSAGetLastError());
		closesocket(socket);
		WSACleanup();
		return INVALID_SOCKET;
	}
	setsockopt(socket, SOL_SOCKET, SO_UPDATE_CONNECT_CONTEXT, nullptr, 0);
	return socket;
}

void close_vail_pool(VailPool &pool)
{
	if (pool.control != INVALID_SOCKET) {
		closesocket(pool.control);
		WSACleanup();
		pool.control = INVALID_SOCKET;
	}
	if (pool.base)
		UnmapViewOfFile(pool.base);
	if (pool.section)
		CloseHandle(pool.section);
	pool.base = nullptr;
	pool.section = nullptr;
	pool.header = nullptr;
}

bool send_vail_control_locked(VailPool &pool, uint32_t type, uint32_t slot, uint64_t frame)
{
	vail_control_message message = { type, slot, frame };
	const uint8_t *p = reinterpret_cast<const uint8_t *>(&message);
	size_t remaining = sizeof(message);
	while (remaining) {
		int n = send(pool.control, reinterpret_cast<const char *>(p), int(remaining), 0);
		if (n <= 0)
			return false;
		p += n;
		remaining -= size_t(n);
	}
	return true;
}

bool send_vail_control(VailPool &pool, uint32_t type, uint32_t slot, uint64_t frame)
{
	std::lock_guard<std::mutex> lock(pool.control_mutex);
	return send_vail_control_locked(pool, type, slot, frame);
}

bool ack_vail_control(VailPool &pool, uint32_t slot, uint64_t frame, bool *sent_now = nullptr)
{
	if (sent_now)
		*sent_now = false;
	if (!frame || slot >= 4)
		return false;
	std::lock_guard<std::mutex> lock(pool.control_mutex);
	if (pool.acked_frame[slot] == frame)
		return true;
	if (!send_vail_control_locked(pool, VAIL_CONTROL_ACK, slot, frame))
		return false;
	pool.acked_frame[slot] = frame;
	if (sent_now)
		*sent_now = true;
	return true;
}

bool open_vail_pool(VailPool &pool, const std::string &relative_path, unsigned int control_port,
    const std::string &vm_id)
{
	std::wstring path;
	for (char c : relative_path)
		path.push_back((unsigned char)c);
	if (path.empty() || path.size() > 0x7ff0)
		return false;
	if (path[0] != L'\\') {
		DWORD session = 0;
		if (!ProcessIdToSessionId(GetCurrentProcessId(), &session))
			return false;
		std::wstring prefix = session ? L"\\Sessions\\" + std::to_wstring(session) + L"\\BaseNamedObjects\\" :
		    L"\\BaseNamedObjects\\";
		path = prefix + path;
	}
	UNICODE_STRING name = {};
	name.Buffer = path.data();
	name.Length = USHORT(path.size() * sizeof(wchar_t));
	name.MaximumLength = name.Length + sizeof(wchar_t);
	OBJECT_ATTRIBUTES attributes = {};
	InitializeObjectAttributes(&attributes, &name, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
	HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
	auto open_section = (NtOpenSectionFn)GetProcAddress(ntdll, "NtOpenSection");
	if (!open_section)
		return false;
	NTSTATUS status = open_section(&pool.section, SECTION_MAP_READ, &attributes);
	if (status < 0) {
		std::fprintf(stderr, "winview: NtOpenSection VAIL: %#lx\n", (unsigned long)status);
		return false;
	}
	pool.base = static_cast<uint8_t *>(MapViewOfFile(pool.section, FILE_MAP_READ, 0, 0, 0));
	if (!pool.base) {
		close_vail_pool(pool);
		return false;
	}
	MEMORY_BASIC_INFORMATION info = {};
	pool.header = reinterpret_cast<volatile vail_pool_global *>(pool.base);
	for (int tries = 0; tries < 5000 && !vail_load32(&pool.header->ready); tries++)
		Sleep(1);
	const auto *h = pool.header;
	if (VirtualQuery(pool.base, &info, sizeof(info)) != sizeof(info) || h->magic != VAIL_POOL_MAGIC ||
	    h->version != VAIL_POOL_VERSION || !h->slots || h->slots > 4 || h->width != VAIL_POOL_WIDTH ||
	    h->height != VAIL_POOL_HEIGHT || h->stride != VAIL_POOL_STRIDE ||
	    h->slot_bytes != VAIL_POOL_SLOT_BYTES || h->payload_bytes != VAIL_POOL_PAYLOAD_BYTES) {
		std::fprintf(stderr, "winview: VAIL pool is not ready or has an incompatible header\n");
		close_vail_pool(pool);
		return false;
	}
	pool.total = VAIL_POOL_GLOBAL_BYTES + size_t(h->slots) * VAIL_POOL_SLOT_BYTES;
	if (info.RegionSize < pool.total) {
		close_vail_pool(pool);
		return false;
	}
	pool.control = connect_vail_control(control_port, vm_id);
	if (pool.control == INVALID_SOCKET) {
		close_vail_pool(pool);
		return false;
	}
	return true;
}

int read_vail_frame(VailPool &pool, void *destination, uint64_t last_frame, uint64_t &got_frame,
    uint32_t &got_slot, uint64_t &got_display_seq, uint64_t &got_display_vbl)
{
	const uint32_t slots = pool.header->slots;
	for (int attempt = 0; attempt < 64; attempt++) {
		uint32_t best_slot = slots;
		uint64_t best_frame = 0;
		for (uint32_t i = 0; i < slots; i++) {
			auto *slot = reinterpret_cast<volatile vail_pool_slot_header *>(
			    pool.base + VAIL_POOL_GLOBAL_BYTES + size_t(i) * VAIL_POOL_SLOT_BYTES);
			uint32_t before = vail_load32(&slot->seqlock);
			if (before & 1)
				continue;
			uint64_t frame = slot->frame_seq;
			uint32_t after = vail_load32(&slot->seqlock);
			if (!(after & 1) && before == after && frame > best_frame) {
				best_frame = frame;
				best_slot = i;
			}
		}
		if (best_slot == slots) {
			YieldProcessor();
			continue;
		}
		if (best_frame <= last_frame)
			return 0;
		auto *slot = reinterpret_cast<volatile vail_pool_slot_header *>(
		    pool.base + VAIL_POOL_GLOBAL_BYTES + size_t(best_slot) * VAIL_POOL_SLOT_BYTES);
		uint32_t before = vail_load32(&slot->seqlock);
		if (before & 1 || slot->frame_seq != best_frame)
			continue;
		const volatile uint64_t *source = reinterpret_cast<volatile const uint64_t *>(slot + 1);
		uint64_t *target = static_cast<uint64_t *>(destination);
		uint64_t display_seq = slot->display_seq;
		uint64_t display_vbl = slot->display_vbl;
		static_assert(VAIL_POOL_PAYLOAD_BYTES % sizeof(uint64_t) == 0, "VAIL payload must be u64-aligned");
		for (size_t i = 0; i < VAIL_POOL_PAYLOAD_BYTES / sizeof(uint64_t); i++)
			target[i] = source[i];
		uint32_t after = vail_load32(&slot->seqlock);
		if (before == after && !(after & 1)) {
			got_frame = best_frame;
			got_slot = best_slot;
			got_display_seq = display_seq;
			got_display_vbl = display_vbl;
			return 1;
		}
	}
	return 0;
}

uint32_t retire_stale_vail_frames(VailPool &pool, uint64_t newest_frame, uint32_t newest_slot,
    uint64_t &merged)
{
	/* A producer can publish both slots before this receiver runs. Stable older
	 * slots will never be selected again, so retire them without a pixel copy;
	 * otherwise one forgotten slot permanently halves the producer's capacity. */
	uint32_t failures = 0;
	for (uint32_t i = 0; i < pool.header->slots; i++) {
		if (i == newest_slot)
			continue;
		auto *slot = reinterpret_cast<volatile vail_pool_slot_header *>(
			pool.base + VAIL_POOL_GLOBAL_BYTES + size_t(i) * VAIL_POOL_SLOT_BYTES);
		uint32_t before = vail_load32(&slot->seqlock);
		if (before & 1)
			continue;
		uint64_t frame = slot->frame_seq;
		uint32_t after = vail_load32(&slot->seqlock);
		if ((after & 1) || before != after || !frame || frame >= newest_frame)
			continue;
		bool sent = false;
		if (!ack_vail_control(pool, i, frame, &sent))
			failures++;
		else if (sent)
			merged++;
	}
	return failures;
}

const char *vs_source = R"(
struct VOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VOut main(uint id : SV_VertexID)
{
	float2 uv = float2((id << 1) & 2, id & 2);
	VOut o;
	o.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
	o.uv = uv;
	return o;
}
)";

const char *ps_source = R"(
Texture2D image : register(t0);
SamplerState image_sampler : register(s0);
float4 main(float4 pos : SV_Position, float2 uv : TEXCOORD0) : SV_Target
{
	return image.Sample(image_sampler, uv);
}
)";

ID3DBlob *compile(const char *source, const char *target)
{
	ID3DBlob *code = nullptr, *errors = nullptr;
	HRESULT hr = D3DCompile(source, std::strlen(source), "winview-inline", nullptr, nullptr,
	    "main", target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, &errors);
	if (FAILED(hr)) {
		std::fprintf(stderr, "winview: shader %s: 0x%08lx: %s\n", target, (unsigned long)hr,
		    errors ? (const char *)errors->GetBufferPointer() : "no compiler diagnostic");
		release(&errors);
		return nullptr;
	}
	release(&errors);
	return code;
}

struct Options {
	unsigned int width = 1920, height = 1080, refresh = 144, seconds = 10, tcp_port = 0, hvsock_port = 0;
	unsigned int vail_control_port = 0;
	bool fullscreen = false, sync0 = false, check_frame = false, capture_compat = false, vail_no_trigger = false;
	std::string shm_path, vm_id, vail_path;
};

LRESULT CALLBACK window_proc(HWND hwnd, UINT message, WPARAM wp, LPARAM lp)
{
	if (message == WM_DESTROY) {
		PostQuitMessage(0);
		return 0;
	}
	if (message == WM_KEYDOWN && wp == VK_ESCAPE) {
		DestroyWindow(hwnd);
		return 0;
	}
	return DefWindowProcW(hwnd, message, wp, lp);
}

struct FullscreenGuard {
	IDXGISwapChain *swap = nullptr;
	bool requested = false;
	bool restore_mode = false;
	std::wstring output_name;
	DEVMODEW original_mode = {};
	~FullscreenGuard()
	{
		if (swap && requested)
			swap->SetFullscreenState(FALSE, nullptr);
		if (requested && restore_mode)
			ChangeDisplaySettingsExW(output_name.c_str(), &original_mode, nullptr, 0, nullptr);
	}
};

double seconds_since(const LARGE_INTEGER &a, const LARGE_INTEGER &b, long long frequency)
{
	return double(b.QuadPart - a.QuadPart) / double(frequency);
}

} // namespace

int main(int argc, char **argv)
{
	Options opt;
	for (int i = 1; i < argc; i++) {
		std::string a = argv[i];
		auto value = [&](const char *name) -> unsigned int {
			if (++i >= argc) {
				std::fprintf(stderr, "winview: %s needs a value\n", name);
				std::exit(2);
			}
			return number(argv[i], name);
		};
		if (a == "--width") opt.width = value("--width");
		else if (a == "--height") opt.height = value("--height");
		else if (a == "--refresh") opt.refresh = value("--refresh");
		else if (a == "--seconds") opt.seconds = value("--seconds");
		else if (a == "--tcp") opt.tcp_port = value("--tcp");
		else if (a == "--hvsock") opt.hvsock_port = value("--hvsock");
		else if (a == "--vail-control") opt.vail_control_port = value("--vail-control");
		else if (a == "--vm") {
			if (++i >= argc) return 2;
			opt.vm_id = argv[i];
		}
		else if (a == "--shm") {
			if (++i >= argc) {
				std::fprintf(stderr, "winview: --shm needs a Windows file path\n");
				return 2;
			}
			opt.shm_path = argv[i];
		}
		else if (a == "--vail") {
			if (++i >= argc) {
				std::fprintf(stderr, "winview: --vail needs an NT object path\n");
				return 2;
			}
			opt.vail_path = argv[i];
		}
		else if (a == "--fullscreen") opt.fullscreen = true;
		else if (a == "--sync0") opt.sync0 = true;
		else if (a == "--check-frame") opt.check_frame = true;
		else if (a == "--capture-compat") opt.capture_compat = true;
		else if (a == "--vail-no-trigger") opt.vail_no_trigger = true;
		else {
			std::fprintf(stderr,
			    "usage: beringia-winview [--width N] [--height N] [--refresh N] [--seconds N]"
			    " [--fullscreen] [--sync0] [--check-frame] [--capture-compat] [--vail-no-trigger] [--tcp PORT] [--hvsock PORT --vm GUID] [--shm PATH]\n"
			    " [--vail PATH --vail-control PORT --vm GUID]\n"
			    "  --fullscreen: verify and enter an exact exclusive mode; ESC exits and restores.\n"
			    "  --sync0: present without vsync (throughput only, not a display-rate test).\n"
			    "  --tcp PORT: receive feed_protocol.h frames from fake gpud on localhost.\n"
			    "  --hvsock: receive the same frames directly over Hyper-V sockets.\n"
			    "  --shm PATH: read the latest frame from shm_protocol.h's file-backed pool.\n"
			    "  --vail PATH: read an ACK-owned VAIL pool; --vail-control selects its trigger/ACK port.\n");
			return 2;
		}
	}
	SOCKET feed = INVALID_SOCKET;
	bgr_feed_header feed_header = {};
	SharedPool shared;
	VailPool vail;
	if (!opt.shm_path.empty()) {
		if (opt.tcp_port || opt.hvsock_port || !open_shared_pool(opt.shm_path.c_str(), shared))
			return 1;
		opt.width = shared.header->width;
		opt.height = shared.header->height;
		std::printf("winview: fake gpud shared pool: %ux%u stride %u, %u slots\n",
		    opt.width, opt.height, shared.header->stride, shared.header->nslots);
	}
	if (!opt.vail_path.empty()) {
		if (!opt.shm_path.empty() || opt.tcp_port || opt.hvsock_port || !opt.vail_control_port || opt.vm_id.empty() ||
		    !open_vail_pool(vail, opt.vail_path, opt.vail_control_port, opt.vm_id))
			return 1;
		opt.width = vail.header->width;
		opt.height = vail.header->height;
		std::printf("winview: VAIL pool: %ux%u stride %u, %u slots\n", opt.width, opt.height,
		    vail.header->stride, vail.header->slots);
	}
	if (opt.tcp_port || opt.hvsock_port) {
		if (opt.tcp_port && opt.hvsock_port)
			return 2;
		feed = opt.hvsock_port ? connect_hvsock(opt.hvsock_port, opt.vm_id, feed_header) :
		    connect_feed(opt.tcp_port, feed_header);
		if (feed == INVALID_SOCKET)
			return 1;
		opt.width = feed_header.width;
		opt.height = feed_header.height;
		std::printf("winview: fake gpud feed: %ux%u stride %u, first seq %llu\n",
		    opt.width, opt.height, feed_header.stride, (unsigned long long)feed_header.seq);
	}
	if (opt.width > 16384 || opt.height > 16384 || opt.refresh > 1000 || opt.seconds > 3600) {
		std::fprintf(stderr, "winview: unreasonable geometry, refresh or duration\n");
		return 2;
	}

	SetProcessDPIAware();
	const wchar_t class_name[] = L"BeringiaWinview144";
	WNDCLASSW wc = {};
	wc.lpfnWndProc = window_proc;
	wc.hInstance = GetModuleHandleW(nullptr);
	wc.lpszClassName = class_name;
	wc.hCursor = LoadCursor(nullptr, IDC_ARROW);
	if (!RegisterClassW(&wc)) {
		std::fprintf(stderr, "winview: RegisterClassW failed\n");
		return 1;
	}
	HWND hwnd = CreateWindowExW(0, class_name, L"Beringia 144 Hz experiment", WS_OVERLAPPEDWINDOW,
	    CW_USEDEFAULT, CW_USEDEFAULT, opt.width, opt.height, nullptr, nullptr, wc.hInstance, nullptr);
	if (!hwnd) {
		std::fprintf(stderr, "winview: CreateWindowExW failed\n");
		return 1;
	}
	ShowWindow(hwnd, SW_SHOW);
	SetForegroundWindow(hwnd);
	UpdateWindow(hwnd);

	DXGI_SWAP_CHAIN_DESC sd = {};
	sd.BufferDesc.Width = opt.width;
	sd.BufferDesc.Height = opt.height;
	sd.BufferDesc.RefreshRate.Numerator = opt.refresh;
	sd.BufferDesc.RefreshRate.Denominator = 1;
	sd.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
	sd.SampleDesc.Count = 1;
	sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
	sd.BufferCount = 2;
	sd.OutputWindow = hwnd;
	sd.Windowed = TRUE;
	sd.SwapEffect = opt.capture_compat ? DXGI_SWAP_EFFECT_DISCARD : DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL;
	sd.Flags = DXGI_SWAP_CHAIN_FLAG_ALLOW_MODE_SWITCH;

	ID3D11Device *device = nullptr;
	ID3D11DeviceContext *context = nullptr;
	IDXGISwapChain *swap = nullptr;
	D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_11_0;
	HRESULT hr = D3D11CreateDeviceAndSwapChain(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
	    D3D11_CREATE_DEVICE_BGRA_SUPPORT, &level, 1, D3D11_SDK_VERSION, &sd, &swap, &device,
	    nullptr, &context);
	if (failed(hr, "D3D11CreateDeviceAndSwapChain")) {
		DestroyWindow(hwnd);
		return 1;
	}
	IDXGIDevice1 *dxgi_device = nullptr;
	if (SUCCEEDED(device->QueryInterface(__uuidof(IDXGIDevice1), reinterpret_cast<void **>(&dxgi_device)))) {
		dxgi_device->SetMaximumFrameLatency(1);
		release(&dxgi_device);
	}
	FullscreenGuard fullscreen;
	fullscreen.swap = swap;
	fullscreen.requested = opt.fullscreen;

	IDXGIOutput *output = nullptr;
	IDXGIAdapter *adapter = nullptr;
	DXGI_OUTPUT_DESC output_desc = {};
	DXGI_ADAPTER_DESC adapter_desc = {};
	DXGI_MODE_DESC selected_mode = sd.BufferDesc;
	if (FAILED(swap->GetContainingOutput(&output))) {
		std::fprintf(stderr, "winview: GetContainingOutput failed\n");
		return 1;
	}
	if (SUCCEEDED(output->GetDesc(&output_desc)) && SUCCEEDED(output->GetParent(__uuidof(IDXGIAdapter),
	    reinterpret_cast<void **>(&adapter))) && SUCCEEDED(adapter->GetDesc(&adapter_desc))) {
		std::fprintf(stderr, "winview: adapter: %ls\nwinview: output: %ls\n",
		    adapter_desc.Description, output_desc.DeviceName);
	}
	if (opt.fullscreen) {
		UINT count = 0;
		if (failed(output->GetDisplayModeList(sd.BufferDesc.Format, 0, &count, nullptr),
		    "GetDisplayModeList(count)"))
			return 1;
		std::vector<DXGI_MODE_DESC> modes(count);
		if (failed(output->GetDisplayModeList(sd.BufferDesc.Format, 0, &count, modes.data()),
		    "GetDisplayModeList"))
			return 1;
		bool found = false;
		for (const auto &m : modes) {
			if (m.Width == opt.width && m.Height == opt.height &&
			    m.RefreshRate.Numerator >= opt.refresh * m.RefreshRate.Denominator &&
			    m.RefreshRate.Numerator <= (opt.refresh + 1) * m.RefreshRate.Denominator) {
				selected_mode = m;
				found = true;
				break;
			}
		}
		if (!found) {
			std::fprintf(stderr, "winview: %ux%u @ %u Hz is not an enumerated mode; no mode changed\n",
			    opt.width, opt.height, opt.refresh);
			return 1;
		}
		std::printf("winview: selected mode %ux%u @ %u/%u Hz\n", selected_mode.Width,
		    selected_mode.Height, selected_mode.RefreshRate.Numerator, selected_mode.RefreshRate.Denominator);
		DEVMODEW original = {};
		original.dmSize = sizeof(original);
		if (EnumDisplaySettingsW(output_desc.DeviceName, ENUM_CURRENT_SETTINGS, &original)) {
			fullscreen.original_mode = original;
			fullscreen.output_name = output_desc.DeviceName;
			fullscreen.restore_mode = true;
		}
		if (failed(swap->ResizeTarget(&selected_mode), "ResizeTarget") ||
		    failed(swap->SetFullscreenState(TRUE, nullptr), "SetFullscreenState(TRUE)"))
			return 1;
		DEVMODEW dm = {};
		dm.dmSize = sizeof(dm);
		if (EnumDisplaySettingsW(output_desc.DeviceName, ENUM_CURRENT_SETTINGS, &dm))
			std::printf("winview: current display: %lux%lu @ %lu Hz\n", dm.dmPelsWidth,
			    dm.dmPelsHeight, dm.dmDisplayFrequency);
	}
	release(&adapter);
	release(&output);

	ID3D11Texture2D *back = nullptr;
	ID3D11RenderTargetView *rtv = nullptr;
	ID3D11Texture2D *image = nullptr;
	ID3D11Texture2D *check_texture = nullptr;
	ID3D11ShaderResourceView *srv = nullptr;
	ID3D11VertexShader *vs = nullptr;
	ID3D11PixelShader *ps = nullptr;
	ID3D11SamplerState *sampler = nullptr;
	ID3DBlob *vs_code = nullptr, *ps_code = nullptr;

	hr = swap->GetBuffer(0, __uuidof(ID3D11Texture2D), reinterpret_cast<void **>(&back));
	if (failed(hr, "GetBuffer") || failed(device->CreateRenderTargetView(back, nullptr, &rtv),
	    "CreateRenderTargetView"))
		return 1;

	D3D11_TEXTURE2D_DESC td = {};
	td.Width = opt.width;
	td.Height = opt.height;
	td.MipLevels = 1;
	td.ArraySize = 1;
	td.Format = sd.BufferDesc.Format;
	td.SampleDesc.Count = 1;
	td.Usage = D3D11_USAGE_DEFAULT;
	td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
	if (failed(device->CreateTexture2D(&td, nullptr, &image), "CreateTexture2D") ||
	    failed(device->CreateShaderResourceView(image, nullptr, &srv), "CreateShaderResourceView"))
		return 1;
	if (opt.check_frame) {
		td.Usage = D3D11_USAGE_STAGING;
		td.BindFlags = 0;
		td.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
		if (failed(device->CreateTexture2D(&td, nullptr, &check_texture), "CreateTexture2D(staging check)"))
			return 1;
	}
	vs_code = compile(vs_source, "vs_4_0");
	ps_code = compile(ps_source, "ps_4_0");
	if (!vs_code || !ps_code)
		return 1;
	if (failed(device->CreateVertexShader(vs_code->GetBufferPointer(), vs_code->GetBufferSize(), nullptr, &vs),
	    "CreateVertexShader") ||
	    failed(device->CreatePixelShader(ps_code->GetBufferPointer(), ps_code->GetBufferSize(), nullptr, &ps),
	    "CreatePixelShader"))
		return 1;
	release(&vs_code);
	release(&ps_code);

	D3D11_SAMPLER_DESC sampler_desc = {};
	sampler_desc.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
	sampler_desc.AddressU = sampler_desc.AddressV = sampler_desc.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
	sampler_desc.MaxLOD = D3D11_FLOAT32_MAX;
	if (failed(device->CreateSamplerState(&sampler_desc, &sampler), "CreateSamplerState"))
		return 1;

	std::vector<uint32_t> pixels(size_t(opt.width) * opt.height);
	if (feed == INVALID_SOCKET && !shared.base && !vail.base) {
		for (size_t i = 0; i < pixels.size(); i++)
			pixels[i] = 0xff000000u | uint32_t((i * 17u) & 0x00ffff00u);
	}
	std::vector<uint8_t> hv_wire;
	std::vector<uint8_t> hv_wire_second;
	if (opt.hvsock_port) {
		hv_wire.resize(BGR_FEED_HEADER_BYTES + pixels.size() * 4);
		hv_wire_second.resize(hv_wire.size());
	}
	uint8_t *hv_ready = hv_wire.data();
	uint8_t *hv_receive = hv_wire_second.data();
	std::mutex hv_mutex;
	std::atomic<uint64_t> hv_generation{0};
	std::thread hv_receiver;
	VailLocalBuffer vail_first, vail_second;
	VailLocalBuffer *vail_ready = &vail_first, *vail_receive = &vail_second;
	std::mutex vail_mutex;
	std::atomic<uint64_t> vail_generation { 0 };
	std::atomic<bool> vail_stop { false };
	std::thread vail_receiver;
	uint64_t vail_seen = 0, vail_dropped = 0, vail_source_merged = 0;
	if (vail.base) {
		vail_first.pixels.resize(pixels.size());
		vail_second.pixels.resize(pixels.size());
	}

	D3D11_VIEWPORT viewport = {};
	viewport.Width = float(opt.width);
	viewport.Height = float(opt.height);
	viewport.MaxDepth = 1.0f;
	context->RSSetViewports(1, &viewport);
	context->IASetInputLayout(nullptr);
	context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
	context->VSSetShader(vs, nullptr, 0);
	context->PSSetShader(ps, nullptr, 0);
	context->PSSetShaderResources(0, 1, &srv);
	context->PSSetSamplers(0, 1, &sampler);
	context->OMSetRenderTargets(1, &rtv, nullptr);

	LARGE_INTEGER frequency, start, previous, current;
	QueryPerformanceFrequency(&frequency);
	QueryPerformanceCounter(&start);
	previous = start;
	std::vector<double> intervals;
	std::vector<double> receive_times;
	intervals.reserve(opt.seconds * opt.refresh + opt.refresh);
	receive_times.reserve(opt.seconds * opt.refresh + opt.refresh);
	uint64_t frame = 0;
	uint64_t shared_last = 0, shared_new_frames = 0;
	uint64_t hv_seen = 0, hv_new_frames = 0, hv_received_frames = 0;
	uint64_t vail_last = 0, vail_new_frames = 0, vail_uploaded = 0, vail_gaps = 0;
	uint64_t vail_display_last = 0, vail_display_gaps = 0, vail_display_vbl = 0, vail_received = 0;
	uint64_t vail_receive_first = 0, vail_receive_last = 0, vail_upload_first = 0, vail_upload_last = 0;
	std::atomic<uint64_t> vail_sent { 0 }, vail_ack_failures { 0 };
	std::atomic<bool> vail_abort { false };
	std::thread vail_trigger;
	std::unique_ptr<std::atomic<uint64_t>[]> vail_send_times;
	std::vector<double> vail_upload_ages, vail_present_ages;
	const uint64_t vail_total = uint64_t(opt.seconds) * opt.refresh;
	vail_upload_ages.reserve(vail_total);
	vail_present_ages.reserve(vail_total);
	uint64_t vail_window_qpc = uint64_t(start.QuadPart), vail_window_upload = 0, vail_window_link = 0;
	uint64_t vail_window_display = 0, vail_window_gaps = 0;
	bool running = true;
	std::printf("winview: presenting %ux%u, target %u Hz, %u s, %s, sync interval %u, source %s\n",
	    opt.width, opt.height, opt.refresh, opt.seconds, opt.fullscreen ? "exclusive fullscreen" : "windowed",
	    opt.sync0 ? 0 : 1, feed != INVALID_SOCKET ? (opt.hvsock_port ? "fake gpud AF_HYPERV" : "fake gpud TCP") : vail.base ? (opt.vail_no_trigger ? "VAIL relay" : "VAIL") : shared.base ? "fake gpud shared mmap" : "generator");
	std::fflush(stdout);

	if (opt.hvsock_port) {
		const size_t payload = pixels.size() * 4;
		hv_receiver = std::thread([&, payload]() {
			bool first = true;
			for (;;) {
				bgr_feed_header next;
				LARGE_INTEGER receive_start, receive_end;
				QueryPerformanceCounter(&receive_start);
				if (first) {
					next = feed_header;
					std::memcpy(hv_receive, &next, sizeof(next));
					if (!receive_all(feed, hv_receive + BGR_FEED_HEADER_BYTES, payload))
						break;
				} else {
					if (!receive_all(feed, hv_receive, BGR_FEED_HEADER_BYTES + payload))
						break;
					std::memcpy(&next, hv_receive, sizeof(next));
				}
				if (next.magic != BGR_FEED_MAGIC || next.version != BGR_FEED_VERSION ||
				    next.width != opt.width || next.height != opt.height || next.stride != opt.width * 4 ||
				    next.payload != payload) {
					std::fprintf(stderr, "winview: receiver rejected a Hyper-V frame\n");
					break;
				}
				QueryPerformanceCounter(&receive_end);
				receive_times.push_back(seconds_since(receive_start, receive_end, frequency.QuadPart));
				hv_received_frames++;
				{
					std::lock_guard<std::mutex> lock(hv_mutex);
					std::swap(hv_ready, hv_receive);
					hv_generation.fetch_add(1, std::memory_order_release);
				}
				first = false;
			}
		});
	}

	if (vail.base) {
		vail_receiver = std::thread([&]() {
			uint64_t read_last = 0;
			while (!vail_stop.load(std::memory_order_acquire)) {
				LARGE_INTEGER receive_start, receive_end;
				uint64_t got = 0, got_display_seq = 0, got_display_vbl = 0;
				uint32_t got_slot = 0;
				QueryPerformanceCounter(&receive_start);
				if (read_vail_frame(vail, vail_receive->pixels.data(), read_last, got, got_slot,
				    got_display_seq, got_display_vbl) <= 0) {
					YieldProcessor();
					continue;
				}
				read_last = got;
				if (opt.vail_no_trigger)
					vail_ack_failures.fetch_add(
						retire_stale_vail_frames(vail, got, got_slot, vail_source_merged), std::memory_order_relaxed);
				vail_receive->frame = got;
				vail_receive->display_seq = got_display_seq;
				vail_receive->display_vbl = got_display_vbl;
				vail_receive->slot = got_slot;
				vail_receive->acked = false;
				vail_receive->uploaded = false;
				{
					std::lock_guard<std::mutex> lock(vail_mutex);
					std::swap(vail_ready, vail_receive);
					vail_generation.fetch_add(1, std::memory_order_release);
				}
				/* The old ready buffer is now receive-only. It can be released even if merged. */
				if (vail_receive->frame && !vail_receive->acked) {
					uint64_t old_frame = vail_receive->frame;
					uint32_t old_slot = vail_receive->slot;
					bool dropped = !vail_receive->uploaded;
					vail_receive->acked = true;
					vail_receive->frame = 0;
					if (!ack_vail_control(vail, old_slot, old_frame))
						vail_ack_failures.fetch_add(1, std::memory_order_relaxed);
					if (dropped)
						vail_dropped++;
				} else {
					vail_receive->frame = 0;
				}
				QueryPerformanceCounter(&receive_end);
				receive_times.push_back(seconds_since(receive_start, receive_end, frequency.QuadPart));
				vail_received++;
				if (!vail_receive_first)
					vail_receive_first = uint64_t(receive_end.QuadPart);
				vail_receive_last = uint64_t(receive_end.QuadPart);
			}
		});
		if (!opt.vail_no_trigger) {
			vail_send_times.reset(new std::atomic<uint64_t>[vail_total + 1]);
		for (uint64_t i = 0; i <= vail_total; i++)
			vail_send_times[i].store(0, std::memory_order_relaxed);
		vail_trigger = std::thread([&]() {
			for (uint64_t seq = 1; seq <= vail_total && !vail_abort.load(std::memory_order_acquire); seq++) {
				uint64_t deadline = uint64_t(start.QuadPart) + (seq - 1) * uint64_t(frequency.QuadPart) / opt.refresh;
				LARGE_INTEGER tick;
				do {
					QueryPerformanceCounter(&tick);
				} while (uint64_t(tick.QuadPart) < deadline && !vail_abort.load(std::memory_order_acquire));
				if (vail_abort.load(std::memory_order_acquire))
					break;
				vail_send_times[seq].store(uint64_t(tick.QuadPart), std::memory_order_release);
				if (!send_vail_control(vail, VAIL_CONTROL_TRIGGER, 0, seq)) {
					vail_ack_failures.fetch_add(1, std::memory_order_relaxed);
					break;
				}
				vail_sent.store(seq, std::memory_order_release);
			}
		});
		}
	}

	while (running) {
		MSG msg;
		while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
			if (msg.message == WM_QUIT)
				running = false;
			TranslateMessage(&msg);
			DispatchMessageW(&msg);
		}
		if (!running)
			break;
		const void *upload_source = pixels.data();
		uint32_t vail_ack_slot = 0;
		uint64_t vail_ack_frame = 0, vail_upload_display_seq = 0, vail_upload_display_vbl = 0;
		if (opt.hvsock_port) {
			uint64_t generation = hv_generation.load(std::memory_order_acquire);
			if (generation != hv_seen) {
				std::lock_guard<std::mutex> lock(hv_mutex);
				generation = hv_generation.load(std::memory_order_relaxed);
				if (generation != hv_seen) {
					context->UpdateSubresource(image, 0, nullptr, hv_ready + BGR_FEED_HEADER_BYTES,
					    opt.width * 4, 0);
					hv_seen = generation;
					hv_new_frames++;
				}
			}
		} else if (vail.base) {
			uint64_t generation = vail_generation.load(std::memory_order_acquire);
			if (generation != vail_seen) {
				std::lock_guard<std::mutex> lock(vail_mutex);
				generation = vail_generation.load(std::memory_order_relaxed);
				if (generation != vail_seen) {
					context->UpdateSubresource(image, 0, nullptr, vail_ready->pixels.data(), opt.width * 4, 0);
					vail_ack_slot = vail_ready->slot;
					vail_ack_frame = vail_ready->frame;
					vail_upload_display_seq = vail_ready->display_seq;
					vail_upload_display_vbl = vail_ready->display_vbl;
					vail_ready->uploaded = true;
					vail_ready->acked = true;
					vail_seen = generation;
					vail_new_frames++;
					if (vail_last && vail_ack_frame > vail_last + 1)
						vail_gaps += vail_ack_frame - vail_last - 1;
					vail_last = vail_ack_frame;
					if (vail_upload_display_seq) {
						if (vail_display_last && vail_upload_display_seq > vail_display_last + 1)
							vail_display_gaps += vail_upload_display_seq - vail_display_last - 1;
						vail_display_last = vail_upload_display_seq;
					}
					vail_display_vbl = vail_upload_display_vbl;
				}
			}
		} else if (feed != INVALID_SOCKET) {
			bgr_feed_header next = feed_header;
			LARGE_INTEGER receive_start, receive_end;
			QueryPerformanceCounter(&receive_start);
			if (opt.hvsock_port && frame) {
				if (!receive_all(feed, hv_wire.data(), hv_wire.size())) {
					std::fprintf(stderr, "winview: Hyper-V feed ended after %llu frames\n",
					    (unsigned long long)frame);
					break;
				}
				std::memcpy(&next, hv_wire.data(), sizeof(next));
				upload_source = hv_wire.data() + BGR_FEED_HEADER_BYTES;
			} else if (frame) {
				uint8_t header_block[BGR_FEED_HEADER_BYTES];
				if (!receive_all(feed, header_block, sizeof(header_block))) {
					std::fprintf(stderr, "winview: feed ended after %llu frames\n", (unsigned long long)frame);
					break;
				}
				std::memcpy(&next, header_block, sizeof(next));
			}
			bool payload_ok = opt.hvsock_port && frame ? true : receive_all(feed, pixels.data(), pixels.size() * 4);
			if (next.magic != BGR_FEED_MAGIC || next.version != BGR_FEED_VERSION ||
			    next.width != opt.width || next.height != opt.height || next.stride != opt.width * 4 ||
			    next.payload != pixels.size() * 4 || !payload_ok) {
				std::fprintf(stderr, "winview: bad or short feed frame at seq %llu\n",
				    (unsigned long long)next.seq);
				break;
			}
			QueryPerformanceCounter(&receive_end);
			receive_times.push_back(seconds_since(receive_start, receive_end, frequency.QuadPart));
			feed_header = next;
		} else if (shared.base) {
			LARGE_INTEGER receive_start, receive_end;
			uint64_t got = 0;
			QueryPerformanceCounter(&receive_start);
			if (read_shared_frame(shared, pixels.data(), shared_last, got) > 0) {
				shared_last = got;
				shared_new_frames++;
				QueryPerformanceCounter(&receive_end);
				receive_times.push_back(seconds_since(receive_start, receive_end, frequency.QuadPart));
			}
		} else {
			for (size_t i = 0; i < pixels.size(); i++)
				pixels[i] = (pixels[i] & 0xffffff00u) | ((i + frame) & 0xffu);
		}
		if (!opt.hvsock_port && !vail.base)
			context->UpdateSubresource(image, 0, nullptr, upload_source, opt.width * 4, 0);
		if (vail_ack_frame) {
			LARGE_INTEGER upload_done;
			QueryPerformanceCounter(&upload_done);
			if (!vail_upload_first)
				vail_upload_first = uint64_t(upload_done.QuadPart);
			vail_upload_last = uint64_t(upload_done.QuadPart);
			uint64_t sent = vail_send_times && vail_ack_frame <= vail_total ? vail_send_times[vail_ack_frame].load(std::memory_order_acquire) : 0;
			if (sent) {
				LARGE_INTEGER triggered = {};
				triggered.QuadPart = sent;
				vail_upload_ages.push_back(seconds_since(triggered, upload_done, frequency.QuadPart) * 1000.0);
			}
			if (!ack_vail_control(vail, vail_ack_slot, vail_ack_frame))
				vail_ack_failures.fetch_add(1, std::memory_order_relaxed);
			vail_uploaded++;
		}
		context->Draw(3, 0);
		if (frame == 0 && opt.check_frame) {
			context->CopyResource(check_texture, back);
			D3D11_MAPPED_SUBRESOURCE mapped = {};
			hr = context->Map(check_texture, 0, D3D11_MAP_READ, 0, &mapped);
			if (!failed(hr, "Map(backbuffer check)")) {
				size_t nonzero = 0, rgb_nonzero = 0, bright = 0;
				uint32_t samples[4] = {};
				for (unsigned int y = 0; y < opt.height; y++) {
					const uint32_t *row = reinterpret_cast<const uint32_t *>(
					    static_cast<const uint8_t *>(mapped.pData) + size_t(y) * mapped.RowPitch);
					for (unsigned int x = 0; x < opt.width; x++) {
						if (y == 0 && x < 4)
							samples[x] = row[x];
						nonzero += row[x] != 0;
						rgb_nonzero += (row[x] & 0x00ffffffu) != 0;
						bright += (row[x] & 0x00fff000u) != 0;
					}
				}
				std::printf("winview: backbuffer nonzero %zu/%zu, RGB nonzero %zu, bright %zu, first pixels %08x %08x %08x %08x\n",
				    nonzero, size_t(opt.width) * opt.height, rgb_nonzero, bright,
				    samples[0], samples[1], samples[2], samples[3]);
				context->Unmap(check_texture, 0);
			}
		}
		hr = swap->Present(opt.sync0 ? 0 : 1, 0);
		if (failed(hr, "Present"))
			break;
		QueryPerformanceCounter(&current);
		if (vail_ack_frame) {
			uint64_t sent = vail_send_times && vail_ack_frame <= vail_total ? vail_send_times[vail_ack_frame].load(std::memory_order_acquire) : 0;
			if (sent) {
				LARGE_INTEGER triggered = {};
				triggered.QuadPart = sent;
				vail_present_ages.push_back(seconds_since(triggered, current, frequency.QuadPart) * 1000.0);
			}
		}
		if (frame)
			intervals.push_back(seconds_since(previous, current, frequency.QuadPart));
		previous = current;
		frame++;
		if (vail.base && uint64_t(current.QuadPart) - vail_window_qpc >= uint64_t(frequency.QuadPart) * 10) {
			double window_s = (uint64_t(current.QuadPart) - vail_window_qpc) / double(frequency.QuadPart);
			uint64_t uploaded = vail_uploaded - vail_window_upload;
			uint64_t link_delta = vail_last - vail_window_link;
			uint64_t display_delta = vail_display_last >= vail_window_display ?
				vail_display_last - vail_window_display : 0;
			uint64_t gap_delta = vail_gaps - vail_window_gaps;
			std::printf("winview: VAIL_WINDOW at %.3f s (%.3f s): uploaded %llu (%.2f/s), link seq +%llu, display seq +%llu, gaps +%llu\n",
			    seconds_since(start, current, frequency.QuadPart), window_s, (unsigned long long)uploaded,
			    uploaded / window_s, (unsigned long long)link_delta, (unsigned long long)display_delta,
			    (unsigned long long)gap_delta);
			std::fflush(stdout);
			vail_window_qpc = uint64_t(current.QuadPart);
			vail_window_upload = vail_uploaded;
			vail_window_link = vail_last;
			vail_window_display = vail_display_last;
			vail_window_gaps = vail_gaps;
		}
		if (seconds_since(start, current, frequency.QuadPart) >= opt.seconds) {
			double elapsed = seconds_since(start, current, frequency.QuadPart);
			if (!vail.base || opt.vail_no_trigger ||
			    (vail_last >= vail_total && vail_sent.load(std::memory_order_acquire) >= vail_total) ||
			    elapsed >= opt.seconds + 5)
				break;
		}
	}

	if (opt.hvsock_port) {
		if (feed != INVALID_SOCKET)
			shutdown(feed, SD_BOTH);
		if (hv_receiver.joinable())
			hv_receiver.join();
	}

	if (vail.base) {
		vail_stop.store(true, std::memory_order_release);
		if (vail_receiver.joinable())
			vail_receiver.join();
		vail_abort.store(true, std::memory_order_release);
		if (vail_trigger.joinable())
			vail_trigger.join();
		for (VailLocalBuffer *buffer : { vail_ready, vail_receive }) {
			if (buffer->frame && !buffer->acked) {
				if (!ack_vail_control(vail, buffer->slot, buffer->frame))
					vail_ack_failures.fetch_add(1, std::memory_order_relaxed);
				buffer->acked = true;
			}
			buffer->frame = 0;
		}
		if (!send_vail_control(vail, VAIL_CONTROL_STOP, 0, 0))
			vail_ack_failures.fetch_add(1, std::memory_order_relaxed);
	}

	double elapsed = seconds_since(start, previous, frequency.QuadPart);
	double vail_receive_active_s = vail_received > 1 ?
		(vail_receive_last - vail_receive_first) / double(frequency.QuadPart) : 0;
	double vail_upload_active_s = vail_uploaded > 1 ?
		(vail_upload_last - vail_upload_first) / double(frequency.QuadPart) : 0;
	std::sort(intervals.begin(), intervals.end());
	double p50 = intervals.empty() ? 0 : intervals[intervals.size() / 2] * 1000;
	double p95 = intervals.empty() ? 0 : intervals[size_t(intervals.size() * .95)] * 1000;
	double p99 = intervals.empty() ? 0 : intervals[size_t(intervals.size() * .99)] * 1000;
	std::sort(receive_times.begin(), receive_times.end());
	double receive_p50 = receive_times.empty() ? 0 : receive_times[receive_times.size() / 2] * 1000;
	double receive_p95 = receive_times.empty() ? 0 : receive_times[size_t(receive_times.size() * .95)] * 1000;
	std::sort(vail_upload_ages.begin(), vail_upload_ages.end());
	std::sort(vail_present_ages.begin(), vail_present_ages.end());
	auto age_percentile = [](const std::vector<double> &values, double fraction) {
		return values.empty() ? 0.0 : values[size_t(values.size() * fraction)];
	};
	size_t slow = 0;
	for (double v : intervals)
		if (v > 1.5 / opt.refresh)
			slow++;
	std::printf("winview: window visible=%d iconic=%d foreground=%d\n",
	    IsWindowVisible(hwnd), IsIconic(hwnd), GetForegroundWindow() == hwnd);
	std::printf("winview: RESULT %llu presents in %.3f s = %.2f fps; frame interval p50 %.3f ms p95 %.3f ms p99 %.3f ms; >1.5 target: %zu/%zu\n",
	    (unsigned long long)frame, elapsed, elapsed > 0 ? frame / elapsed : 0, p50, p95, p99, slow, intervals.size());
	std::printf("winview: uploaded %.3f GB of RGBA pixels\n",
	    double(opt.hvsock_port ? hv_new_frames : vail.base ? vail_uploaded : frame) * pixels.size() * 4 / 1e9);
	if (opt.hvsock_port)
		std::printf("winview: Hyper-V received %llu frames (%.2f fps), uploaded %llu (%.2f fps), receive p50 %.3f ms p95 %.3f ms; received payload %.3f GB/s\n",
		    (unsigned long long)hv_received_frames, hv_received_frames / elapsed,
		    (unsigned long long)hv_new_frames, hv_new_frames / elapsed, receive_p50, receive_p95,
		    double(hv_received_frames) * pixels.size() * 4 / elapsed / 1e9);
	else if (vail.base) {
		if (opt.vail_no_trigger)
			std::printf("winview: VAIL relay uploaded %llu new frames (%.2f fps), last seq %llu, gaps %llu, merged %llu (source %llu), ACK failures %llu; receive p50 %.3f ms p95 %.3f ms; trigger ages n/a\n",
			    (unsigned long long)vail_uploaded, vail_uploaded / elapsed, (unsigned long long)vail_last,
			    (unsigned long long)vail_gaps, vail_dropped, vail_source_merged,
			    (unsigned long long)vail_ack_failures.load(std::memory_order_acquire), receive_p50, receive_p95);
		else
			std::printf("winview: VAIL triggers %llu, uploaded %llu new frames (%.2f fps), last seq %llu, gaps %llu, merged %llu (source %llu), ACK failures %llu; receive p50 %.3f ms p95 %.3f ms; upload age p50 %.3f ms p95 %.3f ms; present age p50 %.3f ms p95 %.3f ms\n",
			    (unsigned long long)vail_sent.load(std::memory_order_acquire),
			    (unsigned long long)vail_uploaded, vail_uploaded / elapsed, (unsigned long long)vail_last,
			    (unsigned long long)vail_gaps, vail_dropped, vail_source_merged,
			    (unsigned long long)vail_ack_failures.load(std::memory_order_acquire), receive_p50, receive_p95,
			    age_percentile(vail_upload_ages, .50), age_percentile(vail_upload_ages, .95),
			    age_percentile(vail_present_ages, .50), age_percentile(vail_present_ages, .95));
		std::printf("winview: VAIL active receive %.3f s = %.2f fps, upload %.3f s = %.2f fps; display last seq %llu, display gaps %llu, VBL %llu\n",
		    vail_receive_active_s, vail_receive_active_s > 0 ? (vail_received - 1) / vail_receive_active_s : 0,
		    vail_upload_active_s, vail_upload_active_s > 0 ? (vail_uploaded - 1) / vail_upload_active_s : 0,
		    (unsigned long long)vail_display_last, (unsigned long long)vail_display_gaps,
		    (unsigned long long)vail_display_vbl);
		std::printf("winview: VAIL timing QPC start %lld, receive %llu -> %llu (%llu frames), upload %llu -> %llu, last present %lld\n",
		    start.QuadPart, (unsigned long long)vail_receive_first, (unsigned long long)vail_receive_last,
		    (unsigned long long)vail_received, (unsigned long long)vail_upload_first,
		    (unsigned long long)vail_upload_last, previous.QuadPart);
	}
	else if (shared.base)
		std::printf("winview: shared source %llu new frames (%.2f fps), last seq %llu; receive p50 %.3f ms p95 %.3f ms; payload %.3f GB/s\n",
		    (unsigned long long)shared_new_frames, shared_new_frames / elapsed,
		    (unsigned long long)shared_last, receive_p50, receive_p95,
		    double(shared_new_frames) * pixels.size() * 4 / elapsed / 1e9);
	else if (!receive_times.empty())
		std::printf("winview: feed receive p50 %.3f ms p95 %.3f ms; mean payload %.3f GB/s\n",
		    receive_p50, receive_p95, double(frame) * pixels.size() * 4 / elapsed / 1e9);
	std::fflush(stdout);

	if (vail.base || vail.section || vail.control != INVALID_SOCKET)
		close_vail_pool(vail);
	if (shared.base)
		UnmapViewOfFile(shared.base);
	if (shared.mapping)
		CloseHandle(shared.mapping);
	if (shared.file != INVALID_HANDLE_VALUE)
		CloseHandle(shared.file);
	if (feed != INVALID_SOCKET) {
		closesocket(feed);
		WSACleanup();
	}
	context->ClearState();
	release(&sampler);
	release(&ps);
	release(&vs);
	release(&srv);
	release(&check_texture);
	release(&image);
	release(&rtv);
	release(&back);
	if (fullscreen.swap && fullscreen.requested)
		fullscreen.swap->SetFullscreenState(FALSE, nullptr);
	fullscreen.swap = nullptr;
	release(&swap);
	release(&context);
	release(&device);
	DestroyWindow(hwnd);
	return 0;
}
