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
 * process ACKs the frame, so a torn frame is never presented. A stable record whose frame/epoch is
 * already on screen is skipped, so polling cannot turn one published frame into repeated ACKs.
 *
 * The control channel is AF_HYPERV in production (--control-port PORT --vm GUID).
 * --control-tcp HOST:PORT accepts the same 32-byte struct vail2_control records from a TCP socket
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
#include "vail_pool_v2.h"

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

bool send_all(SOCKET socket, const void *data, size_t len)
{
	const uint8_t *p = static_cast<const uint8_t *>(data);
	while (len) {
		int n = send(socket, reinterpret_cast<const char *>(p), int(len), 0);
		if (n <= 0)
			return false;
		p += n;
		len -= size_t(n);
	}
	return true;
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

const wchar_t window_class[] = L"BeringiaPresenterV2";

struct SurfaceWindow {
	uint32_t id = 0;
	uint32_t position = 0;
	uint32_t width = 0, height = 0;
	uint64_t epoch = 0;
	HWND hwnd = nullptr;
	IDXGISwapChain *swap = nullptr;
	ID3D11RenderTargetView *rtv = nullptr;
	ID3D11Texture2D *image = nullptr;
	ID3D11ShaderResourceView *srv = nullptr;
	std::vector<uint8_t> pixels;
	bool presented = false;
	uint64_t last_frame = 0, last_epoch = 0;
	uint64_t acked = 0;

	void destroy()
	{
		release(&rtv);
		release(&srv);
		release(&image);
		release(&swap);
		if (hwnd) {
			DestroyWindow(hwnd);
			hwnd = nullptr;
		}
		pixels.clear();
		presented = false;
		last_frame = last_epoch = 0;
	}
	~SurfaceWindow() { destroy(); }
};

struct Presenter {
	ID3D11Device *device = nullptr;
	ID3D11DeviceContext *context = nullptr;
	IDXGIFactory *factory = nullptr;
	ID3D11VertexShader *vs = nullptr;
	ID3D11PixelShader *ps = nullptr;
	ID3D11SamplerState *sampler = nullptr;
	HINSTANCE instance = nullptr;
	bool sync0 = false;
	bool capture_compat = false;
	std::vector<std::unique_ptr<SurfaceWindow>> windows;
	uint32_t next_position = 0;

	bool init_d3d();
	void shutdown();
	SurfaceWindow *create_window(uint32_t id, const Snapshot &snapshot, std::string &error);
	bool rebuild_window(SurfaceWindow &window, const Snapshot &snapshot, std::string &error);
	bool create_swapchain(SurfaceWindow &window, DXGI_FORMAT format);
	bool attach_window(SurfaceWindow &window, std::string &error);
	bool present(SurfaceWindow &window, const Snapshot &snapshot, const Section &section);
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
	windows.clear();
	release(&sampler);
	release(&ps);
	release(&vs);
	release(&factory);
	release(&context);
	release(&device);
}

bool Presenter::create_swapchain(SurfaceWindow &window, DXGI_FORMAT format)
{
	DXGI_SWAP_CHAIN_DESC desc = {};
	desc.BufferDesc.Width = window.width;
	desc.BufferDesc.Height = window.height;
	desc.BufferDesc.Format = format;
	desc.SampleDesc.Count = 1;
	desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
	desc.BufferCount = 2;
	desc.OutputWindow = window.hwnd;
	desc.Windowed = TRUE;
	desc.SwapEffect = capture_compat ? DXGI_SWAP_EFFECT_DISCARD : DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL;
	desc.Flags = DXGI_SWAP_CHAIN_FLAG_ALLOW_MODE_SWITCH;
	return SUCCEEDED(factory->CreateSwapChain(device, &desc, &window.swap));
}

bool Presenter::attach_window(SurfaceWindow &window, std::string &error)
{
	const std::wstring title = L"Beringia surface " + std::to_wstring(window.id);
	const int x = 64 + int(window.position) * 32;
	const int y = 64 + int(window.position) * 32;
	window.hwnd = CreateWindowExW(WS_EX_TOPMOST, window_class, title.c_str(), WS_POPUP | WS_VISIBLE,
	    x, y, int(window.width), int(window.height), nullptr, nullptr, instance, nullptr);
	if (!window.hwnd) {
		error = "CreateWindowExW: error " + std::to_string(GetLastError());
		return false;
	}
	if (!create_swapchain(window, DXGI_FORMAT_B8G8R8A8_UNORM) &&
	    !create_swapchain(window, DXGI_FORMAT_R8G8B8A8_UNORM)) {
		error = "CreateSwapChain failed for both BGRA and RGBA";
		return false;
	}
	ID3D11Texture2D *back = nullptr;
	if (failed(window.swap->GetBuffer(0, __uuidof(ID3D11Texture2D),
	    reinterpret_cast<void **>(&back)), "GetBuffer")) {
		error = "swapchain has no back buffer";
		return false;
	}
	HRESULT hr = device->CreateRenderTargetView(back, nullptr, &window.rtv);
	release(&back);
	if (failed(hr, "CreateRenderTargetView")) {
		error = "cannot create the render target view";
		return false;
	}
	D3D11_TEXTURE2D_DESC texture = {};
	texture.Width = window.width;
	texture.Height = window.height;
	texture.MipLevels = 1;
	texture.ArraySize = 1;
	texture.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
	texture.SampleDesc.Count = 1;
	texture.Usage = D3D11_USAGE_DEFAULT;
	texture.BindFlags = D3D11_BIND_SHADER_RESOURCE;
	if (failed(device->CreateTexture2D(&texture, nullptr, &window.image), "CreateTexture2D") ||
	    failed(device->CreateShaderResourceView(window.image, nullptr, &window.srv),
	        "CreateShaderResourceView")) {
		error = "cannot create the frame texture";
		return false;
	}
	window.pixels.resize(size_t(window.width) * window.height * 4);
	ShowWindow(window.hwnd, SW_SHOW);
	return true;
}

SurfaceWindow *Presenter::create_window(uint32_t id, const Snapshot &snapshot, std::string &error)
{
	auto owned = std::make_unique<SurfaceWindow>();
	SurfaceWindow &window = *owned;
	window.id = id;
	window.position = next_position++;
	window.width = snapshot.width;
	window.height = snapshot.height;
	window.epoch = snapshot.epoch;
	if (!attach_window(window, error))
		return nullptr;
	std::printf("presenter: surface id=%u epoch=%llu window=0x%llx geometry=%ux%u slot=%u\n",
	    id, (unsigned long long)snapshot.epoch, (unsigned long long)(uintptr_t)window.hwnd,
	    window.width, window.height, snapshot.slot);
	std::fflush(stdout);
	windows.push_back(std::move(owned));
	return windows.back().get();
}

bool Presenter::rebuild_window(SurfaceWindow &window, const Snapshot &snapshot, std::string &error)
{
	window.destroy();
	window.width = snapshot.width;
	window.height = snapshot.height;
	window.epoch = snapshot.epoch;
	if (!attach_window(window, error))
		return false;
	std::printf("presenter: surface id=%u epoch=%llu window=0x%llx geometry=%ux%u (resize)\n",
	    window.id, (unsigned long long)snapshot.epoch,
	    (unsigned long long)(uintptr_t)window.hwnd, window.width, window.height);
	std::fflush(stdout);
	return true;
}

bool Presenter::present(SurfaceWindow &window, const Snapshot &snapshot, const Section &section)
{
	const uint8_t *source = section.base + snapshot.offset;
	const size_t row_bytes = size_t(window.width) * 4;
	if (snapshot.stride == row_bytes) {
		std::memcpy(window.pixels.data(), source, row_bytes * window.height);
	} else {
		for (uint32_t y = 0; y < window.height; y++)
			std::memcpy(window.pixels.data() + size_t(y) * row_bytes,
			    source + size_t(y) * snapshot.stride, row_bytes);
	}
	ID3D11ShaderResourceView *unbind = nullptr;
	context->PSSetShaderResources(0, 1, &unbind);
	context->UpdateSubresource(window.image, 0, nullptr, window.pixels.data(),
	    UINT(row_bytes), 0);
	D3D11_VIEWPORT viewport = {};
	viewport.Width = float(window.width);
	viewport.Height = float(window.height);
	viewport.MaxDepth = 1.0f;
	context->RSSetViewports(1, &viewport);
	context->OMSetRenderTargets(1, &window.rtv, nullptr);
	context->PSSetShaderResources(0, 1, &window.srv);
	context->Draw(3, 0);
	HRESULT hr = window.swap->Present(sync0 ? 0 : 1, 0);
	if (failed(hr, "Present"))
		return false;
	return true;
}

/* ---- Win32 ---- */

LRESULT CALLBACK window_proc(HWND hwnd, UINT message, WPARAM wp, LPARAM lp)
{
	switch (message) {
	case WM_NCHITTEST:
		/* Borderless but movable: the whole client area is the drag handle. */
		return HTCAPTION;
	case WM_KEYDOWN:
		if (wp == VK_ESCAPE) {
			PostQuitMessage(0);
			return 0;
		}
		break;
	case WM_CLOSE:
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
	bool sync0 = false;
	bool capture_compat = false;
};

int usage()
{
	std::fprintf(stderr,
	    "usage: beringia-presenter --section NAME\n"
	    "           (--control-port PORT --vm GUID | --control-tcp HOST:PORT)\n"
	    "           [--seconds N] [--sync0] [--capture-compat]\n"
	    "  --section NAME: the VAIL v2 section the relay published.\n"
	    "  --control-port PORT --vm GUID: AF_HYPERV control (production).\n"
	    "  --control-tcp HOST:PORT: TCP control with the same 32-byte records (test only).\n"
	    "  --seconds N: exit cleanly after N seconds (0 runs until ESC/close).\n"
	    "  --sync0: present without vsync (throughput only).\n"
	    "  --capture-compat: use the discard swap effect for screenshot compatibility.\n");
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
	if (options.seconds > 3600)
		return false;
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
	presenter.sync0 = options.sync0;
	presenter.capture_compat = options.capture_compat;
	WNDCLASSW wc = {};
	wc.lpfnWndProc = window_proc;
	wc.hInstance = presenter.instance;
	wc.lpszClassName = window_class;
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
			TranslateMessage(&msg);
			DispatchMessageW(&msg);
		}
		if (!running)
			break;

		/* Scan the frozen table; a window is created the first time a live surface appears. */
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
			SurfaceWindow *window = nullptr;
			for (auto &candidate : presenter.windows) {
				if (candidate->id == id) {
					window = candidate.get();
					break;
				}
			}
			std::string error;
			if (!window) {
				window = presenter.create_window(id, snapshot, error);
				if (!window) {
					std::fprintf(stderr, "presenter: surface id=%u: %s\n", id,
					    error.c_str());
					running = false;
					result = 1;
					break;
				}
			} else if (window->width != snapshot.width ||
			    window->height != snapshot.height) {
				if (!presenter.rebuild_window(*window, snapshot, error)) {
					std::fprintf(stderr, "presenter: surface id=%u resize: %s\n", id,
					    error.c_str());
					running = false;
					result = 1;
					break;
				}
			} else if (window->epoch != snapshot.epoch) {
				window->epoch = snapshot.epoch;
				window->presented = false;
			}
			if (window->presented && window->last_frame == snapshot.frame &&
			    window->last_epoch == snapshot.epoch)
				continue;
			if (!presenter.present(*window, snapshot, section)) {
				running = false;
				result = 1;
				break;
			}
			/* ACK only after Present returned, and only for the frame that was presented. */
			vail2_control ack = { VAIL2_CONTROL_ACK, id, 0, 0, snapshot.frame,
				snapshot.epoch };
			if (!send_all(control, &ack, sizeof(ack))) {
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

		/* A surface the relay unmapped no longer gets a window. */
		for (auto it = presenter.windows.begin(); it != presenter.windows.end();) {
			if (std::find(live.begin(), live.end(), (*it)->id) == live.end()) {
				std::printf("presenter: surface id=%u gone, closing its window\n", (*it)->id);
				it = presenter.windows.erase(it);
			} else {
				++it;
			}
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

	for (const auto &window : presenter.windows)
		std::printf("presenter: surface id=%u presented=%llu\n", window->id,
		    (unsigned long long)window->acked);
	std::fflush(stdout);
	presenter.shutdown();
	closesocket(control);
	WSACleanup();
	close_section(section);
	timeEndPeriod(1);
	return result;
}
