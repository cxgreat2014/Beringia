// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-presenter: Route C's native Windows presenter for several captured surfaces.
 *
 * The relay (vail-relay2) writes every live window surface into one VAIL v2 section. This process
 * maps that section read-only, creates one borderless topmost Win32 window and one D3D11 flip
 * swapchain per surface, presents the newest complete frame, and ACKs {surface_id, frame, epoch}
 * only after Present returned. Surface 0 is the reserved full-screen display ring: it is never in
 * the section and this process never creates a window for it.
 *
 * A record is read with the vail_pool_v2.h seqlock: publish_seq must be even before the
 * latest_frame/latest_slot read and unchanged after it, otherwise the read is retried. The pixels
 * are copied only once the record is stable, and the writer cannot reuse that slot until this
 * process ACKs the frame, so a torn frame is never presented. Exception: the relay's 500 ms stall
 * policy (--stall-ms) releases a slot whose frame was not ACKed in time (a crashed or hung
 * presenter) and forwards it upstream as a release; that frame may then be overwritten without
 * this process's ACK. A stable record whose frame/epoch is already on screen is skipped, so polling
 * cannot turn one published frame into repeated ACKs.
 *
 * The control channel is AF_HYPERV in production (--control-port PORT --vm GUID).
 * --control-tcp HOST:PORT accepts the same 32-byte struct vail2_control records (and the 64-byte
 * VAIL2_CTRL_INPUT records) from a TCP socket
 * and exists only for the fake-producer test, which has no VM; the present/ACK path is identical.
 *
 * usage: beringia-presenter --section NAME
 *            (--control-port PORT --vm GUID | --control-tcp HOST:PORT)
 *            [--seconds N] [--sync0] [--capture-compat]
 */
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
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
#include <mmsystem.h>
#include <windowsx.h>
#include "input_bridge.h"
#include "vail_pool_v2.h"
#include "window_manager.h"

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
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
	std::fprintf(stderr, "presenter: %s: HRESULT 0x%08lx\n", what, (unsigned long)hr);
	return true;
}

unsigned int parse_uint(const char *s, const char *option, bool allow_zero)
{
	char *end = nullptr;
	unsigned long n = std::strtoul(s, &end, 0);
	if (!s[0] || (end && *end) || (!allow_zero && !n) || n > 0xfffffffful) {
		std::fprintf(stderr, "presenter: bad %s: %s\n", option, s);
		std::exit(2);
	}
	return (unsigned int)n;
}

template <typename T> T load_acquire(const T *p)
{
	return __atomic_load_n(p, __ATOMIC_ACQUIRE);
}

SOCKET connect_hvsock_control(unsigned int port, const std::string &vm_id)
{
	GUID vm;
	if (UuidFromStringA(reinterpret_cast<RPC_CSTR>(const_cast<char *>(vm_id.c_str())), &vm) != RPC_S_OK) {
		std::fprintf(stderr, "presenter: --vm requires a GUID\n");
		return INVALID_SOCKET;
	}
	SOCKET socket = WSASocketW(AF_HYPERV, SOCK_STREAM, HV_PROTOCOL_RAW, nullptr, 0, 0);
	ULONG enable = 1, timeout = 5000;
	if (socket == INVALID_SOCKET ||
	    setsockopt(socket, HV_PROTOCOL_RAW, HVSOCKET_CONNECTED_SUSPEND,
	        reinterpret_cast<const char *>(&enable), sizeof(enable)) == SOCKET_ERROR ||
	    setsockopt(socket, HV_PROTOCOL_RAW, HVSOCKET_CONNECT_TIMEOUT,
	        reinterpret_cast<const char *>(&timeout), sizeof(timeout)) == SOCKET_ERROR) {
		std::fprintf(stderr, "presenter: cannot configure AF_HYPERV (WSA %d)\n", WSAGetLastError());
		if (socket != INVALID_SOCKET)
			closesocket(socket);
		return INVALID_SOCKET;
	}
	SOCKADDR_HV address = {};
	address.Family = AF_HYPERV;
	address.VmId = HV_GUID_WILDCARD;
	address.ServiceId = HV_GUID_WILDCARD;
	if (bind(socket, reinterpret_cast<sockaddr *>(&address), sizeof(address)) == SOCKET_ERROR) {
		std::fprintf(stderr, "presenter: AF_HYPERV wildcard bind failed (WSA %d)\n", WSAGetLastError());
		closesocket(socket);
		return INVALID_SOCKET;
	}
	address.VmId = vm;
	address.ServiceId = HV_GUID_VSOCK_TEMPLATE;
	address.ServiceId.Data1 = port;
	if (connect(socket, reinterpret_cast<sockaddr *>(&address), sizeof(address)) == SOCKET_ERROR) {
		std::fprintf(stderr, "presenter: AF_HYPERV control connect to port %u failed (WSA %d)\n",
		    port, WSAGetLastError());
		closesocket(socket);
		return INVALID_SOCKET;
	}
	setsockopt(socket, SOL_SOCKET, SO_UPDATE_CONNECT_CONTEXT, nullptr, 0);
	return socket;
}

SOCKET connect_tcp_control(const std::string &endpoint)
{
	size_t colon = endpoint.rfind(':');
	if (colon == std::string::npos || colon + 1 >= endpoint.size()) {
		std::fprintf(stderr, "presenter: --control-tcp wants HOST:PORT\n");
		return INVALID_SOCKET;
	}
	std::string host = endpoint.substr(0, colon);
	std::string service = endpoint.substr(colon + 1);
	if (host.empty())
		host = "127.0.0.1";
	addrinfo hints = {};
	hints.ai_family = AF_UNSPEC;
	hints.ai_socktype = SOCK_STREAM;
	hints.ai_protocol = IPPROTO_TCP;
	addrinfo *addresses = nullptr;
	int status = getaddrinfo(host.c_str(), service.c_str(), &hints, &addresses);
	if (status != 0) {
		std::fprintf(stderr, "presenter: cannot resolve %s: %s\n", endpoint.c_str(),
		    gai_strerrorA(status));
		return INVALID_SOCKET;
	}
	SOCKET socket = INVALID_SOCKET;
	for (addrinfo *it = addresses; it; it = it->ai_next) {
		socket = ::socket(it->ai_family, it->ai_socktype, it->ai_protocol);
		if (socket == INVALID_SOCKET)
			continue;
		if (connect(socket, it->ai_addr, int(it->ai_addrlen)) == 0)
			break;
		closesocket(socket);
		socket = INVALID_SOCKET;
	}
	freeaddrinfo(addresses);
	if (socket == INVALID_SOCKET)
		std::fprintf(stderr, "presenter: cannot connect to --control-tcp %s (WSA %d)\n",
		    endpoint.c_str(), WSAGetLastError());
	else {
		BOOL nodelay = TRUE;
		setsockopt(socket, IPPROTO_TCP, TCP_NODELAY,
		    reinterpret_cast<const char *>(&nodelay), sizeof(nodelay));
	}
	return socket;
}

/* ---- the VAIL v2 section ---- */

struct Section {
	HANDLE handle = nullptr;
	uint8_t *base = nullptr;
	size_t region = 0;
	const vail2_global *global = nullptr;
	const vail2_surface *table = nullptr;
	uint64_t bytes = 0;
};

void close_section(Section &section)
{
	if (section.base)
		UnmapViewOfFile(section.base);
	if (section.handle)
		CloseHandle(section.handle);
	section = {};
}

using NtOpenSectionFn = NTSTATUS (NTAPI *)(PHANDLE, ACCESS_MASK, POBJECT_ATTRIBUTES);

bool open_section(const char *name, Section &section)
{
	std::wstring path;
	for (const char *p = name; *p; p++)
		path.push_back((unsigned char)*p);
	if (path.size() > 0x7ff0) {
		std::fprintf(stderr, "presenter: section name is too long\n");
		return false;
	}
	/* A bare name (what the relay and the fake producer create) lives in this session's
	 * BaseNamedObjects; a full NT path is used as given, like vail-map2. */
	if (path[0] != L'\\') {
		DWORD session = 0;
		if (!ProcessIdToSessionId(GetCurrentProcessId(), &session)) {
			std::fprintf(stderr, "presenter: ProcessIdToSessionId: error %lu\n", GetLastError());
			return false;
		}
		std::wstring prefix = session ? L"\\Sessions\\" + std::to_wstring(session) +
		    L"\\BaseNamedObjects\\" : L"\\BaseNamedObjects\\";
		path = prefix + path;
	}
	UNICODE_STRING unicode = {};
	unicode.Buffer = path.data();
	unicode.Length = (USHORT)(path.size() * sizeof(wchar_t));
	unicode.MaximumLength = unicode.Length + sizeof(wchar_t);
	OBJECT_ATTRIBUTES attributes = {};
	InitializeObjectAttributes(&attributes, &unicode, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
	HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
	auto open = (NtOpenSectionFn)GetProcAddress(ntdll, "NtOpenSection");
	if (!open) {
		std::fprintf(stderr, "presenter: ntdll!NtOpenSection is unavailable\n");
		return false;
	}
	NTSTATUS open_status = open(&section.handle, SECTION_MAP_READ, &attributes);
	if (open_status < 0) {
		std::fprintf(stderr, "presenter: NtOpenSection %ls: %#lx\n", path.c_str(),
		    (unsigned long)open_status);
		section.handle = nullptr;
		return false;
	}
	section.base = static_cast<uint8_t *>(MapViewOfFile(section.handle, FILE_MAP_READ, 0, 0, 0));
	if (!section.base) {
		std::fprintf(stderr, "presenter: MapViewOfFile: error %lu\n", GetLastError());
		close_section(section);
		return false;
	}
	MEMORY_BASIC_INFORMATION info = {};
	if (VirtualQuery(section.base, &info, sizeof(info)) != sizeof(info)) {
		std::fprintf(stderr, "presenter: VirtualQuery: error %lu\n", GetLastError());
		close_section(section);
		return false;
	}
	section.region = info.RegionSize;
	if (section.region < VAIL2_GLOBAL_BYTES) {
		std::fprintf(stderr, "presenter: mapped region %zu is smaller than the header\n",
		    section.region);
		close_section(section);
		return false;
	}
	section.global = reinterpret_cast<const vail2_global *>(section.base);
	if (section.global->magic != VAIL2_MAGIC || section.global->version != VAIL2_VERSION) {
		std::fprintf(stderr, "presenter: bad VAIL v2 magic/version %#x/%u\n",
		    section.global->magic, section.global->version);
		close_section(section);
		return false;
	}
	section.bytes = section.global->bytes;
	if (section.bytes < VAIL2_DATA_OFF || section.bytes > VAIL2_MAX_BYTES ||
	    section.bytes > section.region) {
		std::fprintf(stderr, "presenter: section size %llu is outside %u..%zu\n",
		    (unsigned long long)section.bytes, VAIL2_DATA_OFF, section.region);
		close_section(section);
		return false;
	}
	if (section.global->surfaces > VAIL2_MAX_SURFACES) {
		std::fprintf(stderr, "presenter: surface count %u exceeds %u\n",
		    section.global->surfaces, VAIL2_MAX_SURFACES);
		close_section(section);
		return false;
	}
	section.table = reinterpret_cast<const vail2_surface *>(section.base + VAIL2_SURFACE_OFF);
	return true;
}

struct Snapshot {
	uint32_t width = 0, height = 0, stride = 0, format = 0, slot = 0;
	uint32_t window_id = 0;
	int32_t window_x = 0, window_y = 0;
	uint64_t epoch = 0, frame = 0, slot_size = 0;
	uint64_t slot_off[VAIL2_SLOTS] = {};
	uint64_t offset = 0; /* slot_off[slot], captured with the record */
};

bool valid_snapshot(const Snapshot &s, uint64_t bytes)
{
	if (!s.width || !s.height || s.width > 16384 || s.height > 16384)
		return false;
	if (s.format != VAIL2_FMT_BGRA)
		return false;
	if (s.stride < uint64_t(s.width) * 4u)
		return false;
	const uint64_t payload = uint64_t(s.stride) * s.height;
	if (s.slot_size < payload || (s.slot_size % 4096))
		return false;
	if (s.slot_off[1] != s.slot_off[0] + s.slot_size)
		return false;
	for (int k = 0; k < int(VAIL2_SLOTS); k++) {
		const uint64_t offset = s.slot_off[k];
		if (offset < VAIL2_DATA_OFF || (offset % 4096) || offset > bytes ||
		    s.slot_size > bytes - offset)
			return false;
	}
	return true;
}

bool record_geometry_valid(const vail2_surface &surface, uint64_t bytes)
{
	Snapshot plain;
	plain.width = surface.width;
	plain.height = surface.height;
	plain.stride = surface.stride;
	plain.format = surface.format;
	plain.slot_size = surface.slot_size;
	plain.slot_off[0] = surface.slot_off[0];
	plain.slot_off[1] = surface.slot_off[1];
	return valid_snapshot(plain, bytes);
}

/* Seqlock read: an even, unchanged publish_seq brackets every field the copy depends on. */
bool read_latest(const vail2_surface &surface, uint64_t bytes, Snapshot &snapshot)
{
	auto *sequence = reinterpret_cast<const std::atomic<uint64_t> *>(&surface.publish_seq);
	for (int attempt = 0; attempt < 64; attempt++) {
		const uint64_t before = sequence->load(std::memory_order_acquire);
		if (before & 1) {
			YieldProcessor();
			continue;
		}
		if (!(load_acquire(&surface.flags) & VAIL2_SURFACE_LIVE))
			return false;
		Snapshot candidate;
		candidate.width = load_acquire(&surface.width);
		candidate.height = load_acquire(&surface.height);
		candidate.stride = load_acquire(&surface.stride);
		candidate.format = load_acquire(&surface.format);
		candidate.window_id = load_acquire(&surface.window_id);
		candidate.window_x = load_acquire(&surface.window_x);
		candidate.window_y = load_acquire(&surface.window_y);
		candidate.epoch = load_acquire(&surface.epoch);
		candidate.frame = load_acquire(&surface.latest_frame);
		candidate.slot = load_acquire(&surface.latest_slot);
		candidate.slot_size = load_acquire(&surface.slot_size);
		candidate.slot_off[0] = load_acquire(&surface.slot_off[0]);
		candidate.slot_off[1] = load_acquire(&surface.slot_off[1]);
		const uint64_t after = sequence->load(std::memory_order_acquire);
		if (before != after || (after & 1))
			continue;
		if (candidate.slot >= VAIL2_SLOTS || !candidate.frame)
			continue;
		if (!valid_snapshot(candidate, bytes))
			return false;
		candidate.offset = candidate.slot_off[candidate.slot];
		snapshot = candidate;
		return true;
	}
	return false;
}

/* ---- D3D11 ---- */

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
	HRESULT hr = D3DCompile(source, std::strlen(source), "presenter-inline", nullptr, nullptr,
	    "main", target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, &errors);
	if (FAILED(hr)) {
		std::fprintf(stderr, "presenter: shader %s: 0x%08lx: %s\n", target, (unsigned long)hr,
		    errors ? (const char *)errors->GetBufferPointer() : "no compiler diagnostic");
		release(&errors);
		return nullptr;
	}
	release(&errors);
	return code;
}

struct Presenter {
	ID3D11Device *device = nullptr;
	ID3D11DeviceContext *context = nullptr;
	IDXGIFactory *factory = nullptr;
	ID3D11VertexShader *vs = nullptr;
	ID3D11PixelShader *ps = nullptr;
	ID3D11SamplerState *sampler = nullptr;
	HINSTANCE instance = nullptr;

	bool init_d3d();
	void shutdown();
};

bool Presenter::init_d3d()
{
	const D3D_FEATURE_LEVEL levels[] = { D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1,
		D3D_FEATURE_LEVEL_10_0 };
	const D3D_DRIVER_TYPE types[] = { D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP };
	HRESULT hr = E_FAIL;
	for (D3D_DRIVER_TYPE type : types) {
		D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_11_0;
		hr = D3D11CreateDevice(nullptr, type, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT, levels,
		    UINT(sizeof(levels) / sizeof(levels[0])), D3D11_SDK_VERSION, &device, &level,
		    &context);
		if (SUCCEEDED(hr))
			break;
		release(&context);
		release(&device);
	}
	if (failed(hr, "D3D11CreateDevice"))
		return false;
	IDXGIDevice1 *dxgi_device = nullptr;
	if (SUCCEEDED(device->QueryInterface(__uuidof(IDXGIDevice1),
	    reinterpret_cast<void **>(&dxgi_device)))) {
		dxgi_device->SetMaximumFrameLatency(1);
		release(&dxgi_device);
	}
	IDXGIDevice *dxgi = nullptr;
	IDXGIAdapter *adapter = nullptr;
	if (failed(device->QueryInterface(__uuidof(IDXGIDevice), reinterpret_cast<void **>(&dxgi)),
	    "QueryInterface(IDXGIDevice)") ||
	    failed(dxgi->GetAdapter(&adapter), "GetAdapter") ||
	    failed(adapter->GetParent(__uuidof(IDXGIFactory), reinterpret_cast<void **>(&factory)),
	        "GetParent(IDXGIFactory)")) {
		release(&adapter);
		release(&dxgi);
		return false;
	}
	release(&adapter);
	release(&dxgi);

	ID3DBlob *vs_code = compile(vs_source, "vs_4_0");
	ID3DBlob *ps_code = compile(ps_source, "ps_4_0");
	if (!vs_code || !ps_code) {
		release(&vs_code);
		release(&ps_code);
		return false;
	}
	bool ok = SUCCEEDED(device->CreateVertexShader(vs_code->GetBufferPointer(),
	    vs_code->GetBufferSize(), nullptr, &vs)) &&
	    SUCCEEDED(device->CreatePixelShader(ps_code->GetBufferPointer(),
	        ps_code->GetBufferSize(), nullptr, &ps));
	release(&vs_code);
	release(&ps_code);
	if (!ok) {
		std::fprintf(stderr, "presenter: cannot create the fullscreen shaders\n");
		return false;
	}
	D3D11_SAMPLER_DESC sampler_desc = {};
	sampler_desc.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
	sampler_desc.AddressU = sampler_desc.AddressV = sampler_desc.AddressW =
	    D3D11_TEXTURE_ADDRESS_CLAMP;
	sampler_desc.MaxLOD = D3D11_FLOAT32_MAX;
	if (failed(device->CreateSamplerState(&sampler_desc, &sampler), "CreateSamplerState"))
		return false;
	context->IASetInputLayout(nullptr);
	context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
	context->VSSetShader(vs, nullptr, 0);
	context->PSSetShader(ps, nullptr, 0);
	context->PSSetSamplers(0, 1, &sampler);
	return true;
}

void Presenter::shutdown()
{
	release(&sampler);
	release(&ps);
	release(&vs);
	release(&factory);
	release(&context);
	release(&device);
}

/* ---- Win32 ---- */

/* Set while the message loop runs; the window procedure forwards input for these. */
WindowManager *g_windows = nullptr;
InputBridge *g_input = nullptr;
bool g_control_failed = false;
/* F11 state machine: a forwarded bare down needs its up forwarded; a consumed Alt+F11 needs its up
 * consumed. The two are mutually exclusive, and auto-repeat never changes either. */
bool g_f11_down_forwarded = false;
bool g_f11_alt_consumed = false;
uint32_t g_buttons = 0;

/* Alt+drag moves the borderless window; without Alt the whole client area is guest input, so the
 * guest's own title-bar controls stay clickable. */
void send_pointer(WindowManager::Window &window, LPARAM lp, uint32_t buttons)
{
	if (!g_input)
		return;
	if (!g_input->pointer(window.id, window.origin_x + GET_X_LPARAM(lp),
	        window.origin_y + GET_Y_LPARAM(lp), buttons))
		g_control_failed = true;
}

LRESULT CALLBACK window_proc(HWND hwnd, UINT message, WPARAM wp, LPARAM lp)
{
	WindowManager::Window *window = g_windows ? g_windows->by_hwnd(hwnd) : nullptr;
	switch (message) {
	case WM_NCHITTEST:
		/* The async state is not stale on the first click of an unfocused window. */
		return (GetAsyncKeyState(VK_MENU) & 0x8000) ? HTCAPTION : HTCLIENT;
	case WM_MOUSEMOVE:
		if (window && !window->closed)
			send_pointer(*window, lp, g_buttons ? g_buttons : VAIL2_INPUT_KEEP);
		return 0;
	case WM_LBUTTONDOWN:
	case WM_RBUTTONDOWN:
	case WM_MBUTTONDOWN: {
		uint32_t bit = message == WM_LBUTTONDOWN ? 1u :
		    message == WM_RBUTTONDOWN ? 2u : 4u;
		g_buttons |= bit;
		if (window && !window->closed) {
			SetCapture(hwnd);
			send_pointer(*window, lp, g_buttons);
		}
		return 0;
	}
	case WM_LBUTTONUP:
	case WM_RBUTTONUP:
	case WM_MBUTTONUP: {
		uint32_t bit = message == WM_LBUTTONUP ? 1u :
		    message == WM_RBUTTONUP ? 2u : 4u;
		g_buttons &= ~bit;
		if (window && !window->closed) {
			send_pointer(*window, lp, g_buttons);
			if (!g_buttons)
				ReleaseCapture();
		}
		return 0;
	}
	case WM_MOUSEWHEEL:
		/* The wheel arrives at the focused window with screen coordinates; the surface is by HWND. */
		if (window && !window->closed && g_input &&
		    !g_input->scroll(window->id, 0, GET_WHEEL_DELTA_WPARAM(wp)))
			g_control_failed = true;
		return 0;
	case WM_MOUSEHWHEEL:
		if (window && !window->closed && g_input &&
		    !g_input->scroll(window->id, GET_WHEEL_DELTA_WPARAM(wp), 0))
			g_control_failed = true;
		return 0;
	case WM_KEYDOWN:
		if (wp == VK_ESCAPE) {
			PostQuitMessage(0);
			return 0;
		}
		if (wp == VK_F11) {
			/* Bare F11 is a guest key. A fresh down is forwarded and remembered; a repeat is
			 * forwarded only for a bare down that was, and is ignored while Alt consumed it. */
			const bool repeat = (lp & (1 << 30)) != 0;
			if (repeat) {
				if (g_f11_down_forwarded && window && !window->closed && g_input &&
				    !g_input->key(window->id, input_bridge_hid_usage(VK_F11), true))
					g_control_failed = true;
			} else if (window && !window->closed && g_input) {
				if (!g_input->key(window->id, input_bridge_hid_usage(VK_F11), true))
					g_control_failed = true;
				else {
					g_f11_down_forwarded = true;
					g_f11_alt_consumed = false;
				}
			}
			return 0;
		}
		if (window && !window->closed && g_input) {
			uint32_t usage = input_bridge_hid_usage(wp);
			if (usage && !g_input->key(window->id, usage, true))
				g_control_failed = true;
		}
		return 0;
	case WM_SYSKEYDOWN:
		/* Alt+F11 is the mode switch and is consumed whole; bare F11 is left to the guest (or to
		 * whichever application has focus). */
		if (wp == VK_F11) {
			/* A fresh Alt+F11 toggles and consumes the combination. An auto-repeat (bit 30) is
			 * ignored whole: it must not toggle and must not touch either F11 flag, or a bare
			 * F11 held across an Alt press would lose its release. */
			if (!(lp & (1 << 30))) {
				if (g_windows)
					g_windows->set_mode(g_windows->mode() == WM_MODE_WINDOWS ?
					    WM_MODE_FULLSCREEN : WM_MODE_WINDOWS);
				g_f11_alt_consumed = true;
				g_f11_down_forwarded = false;
			}
			return 0;
		}
		if (window && !window->closed && g_input) {
			uint32_t usage = input_bridge_hid_usage(wp);
			if (usage && !g_input->key(window->id, usage, true))
				g_control_failed = true;
		}
		return 0;
	case WM_KEYUP:
	case WM_SYSKEYUP: {
		if (wp == VK_ESCAPE)
			return 0;
		if (wp == VK_F11) {
			/* Balance whichever half was consumed or forwarded, even if Alt changed the release
			 * into WM_SYSKEYUP (or the down was a consumed Alt+F11). */
			if (g_f11_down_forwarded) {
				if (window && !window->closed && g_input &&
				    !g_input->key(window->id, input_bridge_hid_usage(VK_F11), false))
					g_control_failed = true;
				g_f11_down_forwarded = false;
				g_f11_alt_consumed = false;
			} else if (g_f11_alt_consumed) {
				g_f11_alt_consumed = false;
			}
			return 0;
		}
		uint32_t usage = input_bridge_hid_usage(wp);
		if (usage && window && !window->closed && g_input &&
		    !g_input->key(window->id, usage, false))
			g_control_failed = true;
		return 0;
	}
	case WM_CLOSE:
		/* V1 cannot stop the guest's capture stream: hide this surface and stop ACKing it. */
		if (window && g_windows) {
			g_windows->close(*window);
			return 0;
		}
		PostQuitMessage(0);
		return 0;
	default:
		break;
	}
	return DefWindowProcW(hwnd, message, wp, lp);
}

void make_dpi_aware()
{
	HMODULE user32 = GetModuleHandleW(L"user32.dll");
	using SetContextFn = BOOL (WINAPI *)(HANDLE);
	auto set_context = (SetContextFn)GetProcAddress(user32, "SetProcessDpiAwarenessContext");
	/* DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 is (HANDLE)-4. */
	if (!set_context || !set_context((HANDLE)(intptr_t)-4))
		SetProcessDPIAware();
}

struct Options {
	std::string section;
	unsigned int control_port = 0;
	std::string vm;
	std::string control_tcp;
	unsigned int seconds = 0;
	unsigned int window_cap = VAIL2_MAX_SURFACES;
	bool sync0 = false;
	bool capture_compat = false;
};

int usage()
{
	std::fprintf(stderr,
	    "usage: beringia-presenter --section NAME\n"
	    "           (--control-port PORT --vm GUID | --control-tcp HOST:PORT)\n"
	    "           [--seconds N] [--sync0] [--capture-compat] [--window-cap N]\n"
	    "  --section NAME: the VAIL v2 section the relay published. With --vm, a bare NAME is\n"
	    "      read as WSL\\<VM-GUID>\\wslg\\NAME; the relay's READY path= can be passed instead.\n"
	    "  --control-port PORT --vm GUID: AF_HYPERV control (production).\n"
	    "  --control-tcp HOST:PORT: TCP control with the same records (test only).\n"
	    "  --seconds N: exit cleanly after N seconds (0 runs until ESC/close).\n"
	    "  --sync0: present without vsync (throughput only).\n"
	    "  --capture-compat: use the discard swap effect for screenshot compatibility.\n"
	    "  --window-cap N: lower the 16-window cap (test only).\n");
	return 2;
}

bool parse_options(int argc, char **argv, Options &options)
{
	for (int i = 1; i < argc; i++) {
		std::string a = argv[i];
		auto value = [&](const char *name) -> const char * {
			if (++i >= argc) {
				std::fprintf(stderr, "presenter: %s needs a value\n", name);
				std::exit(2);
			}
			return argv[i];
		};
		if (a == "--section")
			options.section = value("--section");
		else if (a == "--control-port")
			options.control_port = parse_uint(value("--control-port"), "--control-port", false);
		else if (a == "--vm")
			options.vm = value("--vm");
		else if (a == "--control-tcp")
			options.control_tcp = value("--control-tcp");
		else if (a == "--seconds")
			options.seconds = parse_uint(value("--seconds"), "--seconds", true);
		else if (a == "--window-cap")
			options.window_cap = parse_uint(value("--window-cap"), "--window-cap", false);
		else if (a == "--sync0")
			options.sync0 = true;
		else if (a == "--capture-compat")
			options.capture_compat = true;
		else
			return false;
	}
	if (options.section.empty())
		return false;
	const bool hvsock = options.control_port != 0 || !options.vm.empty();
	if (hvsock && !options.control_tcp.empty())
		return false;
	if (hvsock && (options.control_port == 0 || options.vm.empty()))
		return false;
	if (!hvsock && options.control_tcp.empty())
		return false;
	if (options.seconds > 3600 || options.window_cap == 0 ||
	    options.window_cap > VAIL2_MAX_SURFACES)
		return false;
	/* The relay creates the section under WSLg's shared-memory namespace: the Windows object is
	 * \Sessions\<n>\BaseNamedObjects\WSL\<VM-GUID>\wslg\<name>. A bare --section NAME with the
	 * production --vm is that relative WSL object; open_section() adds the session prefix. The
	 * relay's VAIL2_RELAY_READY line prints the same path=, which can be passed verbatim. */
	if (!options.vm.empty() && options.section.find('\\') == std::string::npos)
		options.section = "WSL\\" + options.vm + "\\wslg\\" + options.section;
	return true;
}

} // namespace

int main(int argc, char **argv)
{
	Options options;
	if (!parse_options(argc, argv, options))
		return usage();

	WSADATA wsa;
	if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
		std::fprintf(stderr, "presenter: WSAStartup failed\n");
		return 1;
	}
	timeBeginPeriod(1);

	Section section;
	if (!open_section(options.section.c_str(), section)) {
		WSACleanup();
		timeEndPeriod(1);
		return 1;
	}
	SOCKET control = options.control_tcp.empty() ?
	    connect_hvsock_control(options.control_port, options.vm) :
	    connect_tcp_control(options.control_tcp);
	if (control == INVALID_SOCKET) {
		close_section(section);
		WSACleanup();
		timeEndPeriod(1);
		return 1;
	}
	std::printf("presenter: section=%s bytes=%llu surfaces=%u control=%s\n",
	    options.section.c_str(), (unsigned long long)section.bytes, section.global->surfaces,
	    options.control_tcp.empty() ? "AF_HYPERV" : "tcp");
	std::fflush(stdout);

	make_dpi_aware();
	Presenter presenter;
	presenter.instance = GetModuleHandleW(nullptr);
	WNDCLASSW wc = {};
	wc.lpfnWndProc = window_proc;
	wc.hInstance = presenter.instance;
	wc.lpszClassName = BERINGIA_WINDOW_CLASS;
	wc.hCursor = LoadCursor(nullptr, IDC_ARROW);
	if (!RegisterClassW(&wc)) {
		std::fprintf(stderr, "presenter: RegisterClassW failed\n");
		closesocket(control);
		close_section(section);
		WSACleanup();
		timeEndPeriod(1);
		return 1;
	}
	if (!presenter.init_d3d()) {
		closesocket(control);
		close_section(section);
		WSACleanup();
		timeEndPeriod(1);
		return 1;
	}

	WindowManager windows;
	windows.init(presenter.device, presenter.context, presenter.factory, presenter.instance,
	    options.window_cap, options.capture_compat, options.sync0);
	InputBridge input(control);
	g_windows = &windows;
	g_input = &input;
	g_control_failed = false;
	g_buttons = 0;
	g_f11_down_forwarded = false;
	g_f11_alt_consumed = false;
	/* FULLSCREEN hides every window, so Alt+F11 must still reach the process: a thread hotkey posts
	 * WM_HOTKEY while the window procedure handles a directly posted Alt+F11 (tests, or no hotkey).
	 * Bare F11 is deliberately not grabbed; other applications keep it. */
	const bool hotkey = RegisterHotKey(nullptr, 1, MOD_ALT | MOD_NOREPEAT, VK_F11) != 0;
	if (!hotkey)
		std::fprintf(stderr, "presenter: Alt+F11 hotkey unavailable; use a focused window\n");

	LARGE_INTEGER frequency, start, now;
	QueryPerformanceFrequency(&frequency);
	QueryPerformanceCounter(&start);
	std::vector<uint32_t> warned;
	bool warned_zero = false;
	bool running = true;
	int result = 0;

	while (running) {
		MSG msg;
		while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
			if (msg.message == WM_QUIT) {
				running = false;
				break;
			}
			if (msg.message == WM_HOTKEY && msg.wParam == 1) {
				windows.set_mode(windows.mode() == WM_MODE_WINDOWS ?
				    WM_MODE_FULLSCREEN : WM_MODE_WINDOWS);
				continue;
			}
			TranslateMessage(&msg);
			DispatchMessageW(&msg);
		}
		if (!running)
			break;

		/* Scan the frozen table; the manager creates/rebuilds/evicts windows per live surface. */
		std::vector<uint32_t> live;
		for (unsigned i = 0; i < VAIL2_MAX_SURFACES && running; i++) {
			const vail2_surface &record = section.table[i];
			if (!(load_acquire(&record.flags) & VAIL2_SURFACE_LIVE))
				continue;
			const uint32_t id = record.id;
			if (id == 0) {
				if (!warned_zero) {
					std::fprintf(stderr, "presenter: ignoring the reserved full-screen "
					    "surface 0 (not a VAIL v2 window surface)\n");
					warned_zero = true;
				}
				continue;
			}
			live.push_back(id);
			Snapshot snapshot;
			if (!read_latest(record, section.bytes, snapshot)) {
				if (!record_geometry_valid(record, section.bytes) &&
				    std::find(warned.begin(), warned.end(), id) == warned.end()) {
					std::fprintf(stderr, "presenter: surface id=%u has invalid geometry; "
					    "skipping it\n", id);
					warned.push_back(id);
				}
				continue;
			}
			window_surface_info info;
			info.id = id;
			info.window_id = snapshot.window_id;
			info.origin_x = snapshot.window_x;
			info.origin_y = snapshot.window_y;
			info.width = snapshot.width;
			info.height = snapshot.height;
			info.epoch = snapshot.epoch;
			std::string error;
			WindowManager::Window *window = nullptr;
			window_ensure status = windows.ensure(info, &window, error);
			if (status == WINDOW_ENSURE_REJECTED)
				continue;       /* the window cap refused this surface; it is counted */
			if (status == WINDOW_ENSURE_ERROR) {
				std::fprintf(stderr, "presenter: surface id=%u: %s\n", id,
				    error.c_str());
				running = false;
				result = 1;
				break;
			}
			if (!windows.presentable(*window))
				continue;       /* a close request stopped this surface's ACKs */
			window_frame frame;
			frame.width = snapshot.width;
			frame.height = snapshot.height;
			frame.stride = snapshot.stride;
			frame.format = snapshot.format;
			frame.slot = snapshot.slot;
			frame.epoch = snapshot.epoch;
			frame.frame = snapshot.frame;
			frame.slot_size = snapshot.slot_size;
			frame.slot_off[0] = snapshot.slot_off[0];
			frame.slot_off[1] = snapshot.slot_off[1];
			frame.offset = snapshot.offset;
			if (!windows.prepare(*window, frame, error)) {
				std::fprintf(stderr, "presenter: surface id=%u rebuild: %s\n", id,
				    error.c_str());
				running = false;
				result = 1;
				break;
			}
			if (window->presented && window->last_frame == snapshot.frame &&
			    window->last_epoch == snapshot.epoch)
				continue;
			if (!windows.present(*window, frame, section.base)) {
				running = false;
				result = 1;
				break;
			}
			/* ACK only after Present returned, and only for the frame that was presented. */
			vail2_control ack = { VAIL2_CONTROL_ACK, id, 0, 0, snapshot.frame,
				snapshot.epoch };
			if (!vail2_send_all(control, &ack, sizeof(ack))) {
				std::fprintf(stderr, "presenter: control send failed (WSA %d)\n",
				    WSAGetLastError());
				running = false;
				result = 1;
				break;
			}
			window->presented = true;
			window->last_frame = snapshot.frame;
			window->last_epoch = snapshot.epoch;
			window->acked++;
		}

		windows.remove_missing(live);
		if (g_control_failed) {
			std::fprintf(stderr, "presenter: input control send failed\n");
			running = false;
			result = 1;
			break;
		}

		if (!running)
			break;
		QueryPerformanceCounter(&now);
		if (options.seconds &&
		    double(now.QuadPart - start.QuadPart) / double(frequency.QuadPart) >=
		        double(options.seconds))
			break;
		MsgWaitForMultipleObjectsEx(0, nullptr, 1, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
	}

	for (WindowManager::Window *window : windows.windows())
		std::printf("presenter: surface id=%u presented=%llu closed=%d\n", window->id,
		    (unsigned long long)window->acked, window->closed ? 1 : 0);
	std::printf("presenter: summary created=%llu rebuilt=%llu evicted=%llu rejected=%llu "
	    "counted=%llu closed=%llu input=%llu input_errors=%llu mode=%s\n",
	    (unsigned long long)windows.created(), (unsigned long long)windows.rebuilt(),
	    (unsigned long long)windows.evicted(), (unsigned long long)windows.rejected(),
	    (unsigned long long)windows.counted_count(),
	    (unsigned long long)windows.closed_count(), (unsigned long long)input.sent(),
	    (unsigned long long)input.errors(),
	    windows.mode() == WM_MODE_WINDOWS ? "windows" : "fullscreen");
	std::fflush(stdout);
	if (hotkey)
		UnregisterHotKey(nullptr, 1);
	g_windows = nullptr;
	g_input = nullptr;
	windows.shutdown();
	presenter.shutdown();
	closesocket(control);
	WSACleanup();
	close_section(section);
	timeEndPeriod(1);
	return result;
}
