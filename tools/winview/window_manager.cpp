// SPDX-License-Identifier: GPL-2.0-only
/*
 * window_manager.cpp: the surface -> Win32 window/swapchain lifecycle for the v2 presenter.
 *
 * Windows are borderless, topmost and exactly the surface's size. The whole client area is guest
 * input (the presenter's window procedure); WM_NCHITTEST returns HTCAPTION only while Alt is held,
 * so Alt+drag moves the window like a title bar and a plain drag/click goes to the guest.
 */
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "window_manager.h"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <memory>

namespace {

const wchar_t window_class[] = BERINGIA_WINDOW_CLASS;

void release_com(ID3D11RenderTargetView **p)
{
	if (*p) {
		(*p)->Release();
		*p = nullptr;
	}
}

void release_com(ID3D11ShaderResourceView **p)
{
	if (*p) {
		(*p)->Release();
		*p = nullptr;
	}
}

void release_com(ID3D11Texture2D **p)
{
	if (*p) {
		(*p)->Release();
		*p = nullptr;
	}
}

void release_com(IDXGISwapChain **p)
{
	if (*p) {
		(*p)->Release();
		*p = nullptr;
	}
}

} // namespace

WindowManager::Window::~Window()
{
	destroy();
}

void WindowManager::Window::destroy()
{
	release_com(&rtv);
	release_com(&srv);
	release_com(&image);
	release_com(&swap);
	if (hwnd) {
		DestroyWindow(hwnd);
		hwnd = nullptr;
	}
	pixels.clear();
	presented = false;
	last_frame = last_epoch = 0;
}

bool WindowManager::init(ID3D11Device *device, ID3D11DeviceContext *context,
			 IDXGIFactory *factory, HINSTANCE instance, unsigned cap,
			 bool discard_swap_effect, bool sync0)
{
	device_ = device;
	context_ = context;
	factory_ = factory;
	instance_ = instance;
	discard_ = discard_swap_effect;
	sync0_ = sync0;
	cap_ = cap ? cap : VAIL2_MAX_SURFACES;
	if (cap_ > VAIL2_MAX_SURFACES)
		cap_ = VAIL2_MAX_SURFACES;
	return true;
}

void WindowManager::shutdown()
{
	for (Window *window : windows_)
		delete window;
	windows_.clear();
	blocked_.clear();
	counted_.clear();
}

WindowManager::Window *WindowManager::find(uint32_t surface_id)
{
	for (Window *window : windows_)
		if (window->id == surface_id)
			return window;
	return nullptr;
}

WindowManager::Window *WindowManager::by_hwnd(HWND hwnd)
{
	for (Window *window : windows_)
		if (window->hwnd == hwnd)
			return window;
	return nullptr;
}

void WindowManager::update_info(Window &window, const window_surface_info &info)
{
	window.window_id = info.window_id;
	window.origin_x = info.origin_x;
	window.origin_y = info.origin_y;
}

WindowManager::Window *WindowManager::create(const window_surface_info &info, std::string &error)
{
	std::unique_ptr<Window> owned(new Window());
	Window &window = *owned;
	window.id = info.id;
	window.window_id = info.window_id;
	window.origin_x = info.origin_x;
	window.origin_y = info.origin_y;
	window.width = info.width;
	window.height = info.height;
	window.epoch = info.epoch;
	if (!attach(window, error))
		return nullptr;
	windows_.push_back(owned.release());
	created_++;
	std::printf("presenter: surface id=%u epoch=%llu window=0x%llx geometry=%ux%u\n",
	    window.id, (unsigned long long)window.epoch,
	    (unsigned long long)(uintptr_t)window.hwnd, window.width, window.height);
	std::fflush(stdout);
	return windows_.back();
}

window_ensure WindowManager::ensure(const window_surface_info &info, Window **out,
				    std::string &error)
{
	Window *window = find(info.id);
	if (window) {
		update_info(*window, info);
		*out = window;
		return WINDOW_ENSURE_OK;
	}
	if (blocked_.count(info.id))
		return WINDOW_ENSURE_REJECTED;
	if (windows_.size() >= cap_) {
		Window *victim = evict_victim();
		if (!victim) {
			blocked_.insert(info.id);
			if (!counted_.count(info.id)) {
				counted_.insert(info.id);
				rejected_++;
			}
			return WINDOW_ENSURE_REJECTED;
		}
		std::printf("presenter: window cap %u: evicting surface id=%u for surface id=%u\n",
		    cap_, victim->id, info.id);
		std::fflush(stdout);
		evicted_++;
		remove(victim);
	}
	window = create(info, error);
	if (!window)
		return WINDOW_ENSURE_ERROR;
	*out = window;
	return WINDOW_ENSURE_OK;
}

/*
 * A hidden, minimized or closed window is the first eviction candidate. In FULLSCREEN every window
 * is hidden, so the oldest surface is the one evicted; its guest stream keeps running and the relay's
 * stall policy releases its unACKed slots.
 */
WindowManager::Window *WindowManager::evict_victim()
{
	for (Window *window : windows_)
		if (window->closed)
			return window;
	for (Window *window : windows_)
		if (window->hwnd && IsIconic(window->hwnd))
			return window;
	for (Window *window : windows_)
		if (window->hwnd && !IsWindowVisible(window->hwnd))
			return window;
	return nullptr;
}

void WindowManager::remove(Window *window)
{
	for (auto it = windows_.begin(); it != windows_.end(); ++it) {
		if (*it == window) {
			windows_.erase(it);
			delete window;
			/* a window was freed: let the cap retry previously rejected surfaces. counted_ is
			 * pruned against the full live set by remove_missing(), which follows every scan and
			 * therefore every remove; pruning here, mid-scan, has no authoritative live set. */
			blocked_.clear();
			return;
		}
	}
}

void WindowManager::drop_blocked_missing(const std::vector<uint32_t> &live)
{
	for (auto it = blocked_.begin(); it != blocked_.end();) {
		if (std::find(live.begin(), live.end(), *it) == live.end())
			it = blocked_.erase(it);
		else
			++it;
	}
}

/*
 * Keep counted_ equal to the ids whose rejection must not be counted again: the ones the cap still
 * blocks and the ones still live. An id that left the live table is forgotten, so if it returns and
 * is rejected again that is a new rejection. Without this, an id rejected, accepted, removed and
 * rejected again kept its old counted_ entry and the new rejection was silently dropped.
 */
void WindowManager::prune_counted(const std::vector<uint32_t> &live)
{
	for (auto it = counted_.begin(); it != counted_.end();) {
		if (!blocked_.count(*it) && std::find(live.begin(), live.end(), *it) == live.end())
			it = counted_.erase(it);
		else
			++it;
	}
}

void WindowManager::remove_missing(const std::vector<uint32_t> &live)
{
	for (auto it = windows_.begin(); it != windows_.end();) {
		if (std::find(live.begin(), live.end(), (*it)->id) == live.end()) {
			std::printf("presenter: surface id=%u gone, closing its window\n", (*it)->id);
			std::fflush(stdout);
			delete *it;
			it = windows_.erase(it);
			blocked_.clear();
		} else {
			++it;
		}
	}
	drop_blocked_missing(live);
	prune_counted(live);
}

bool WindowManager::create_swapchain(Window &window, DXGI_FORMAT format)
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
	desc.SwapEffect = discard_ ? DXGI_SWAP_EFFECT_DISCARD : DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL;
	desc.Flags = DXGI_SWAP_CHAIN_FLAG_ALLOW_MODE_SWITCH;
	return SUCCEEDED(factory_->CreateSwapChain(device_, &desc, &window.swap));
}

bool WindowManager::attach(Window &window, std::string &error)
{
	const std::wstring title = L"Beringia surface " + std::to_wstring(window.id);
	/* Cascade over a bounded set of offsets: epoch rebuilds must not walk the window off screen. */
	const int offset = int(next_position_ % 8u) * 32;
	const int x = 64 + offset;
	const int y = 64 + offset;
	DWORD style = WS_POPUP;
	if (mode_ == WM_MODE_WINDOWS)
		style |= WS_VISIBLE;
	window.hwnd = CreateWindowExW(WS_EX_TOPMOST, window_class, title.c_str(), style,
	    x, y, int(window.width), int(window.height), nullptr, nullptr, instance_, nullptr);
	if (!window.hwnd) {
		error = "CreateWindowExW: error " + std::to_string(GetLastError());
		return false;
	}
	next_position_++;
	if (!create_swapchain(window, DXGI_FORMAT_B8G8R8A8_UNORM) &&
	    !create_swapchain(window, DXGI_FORMAT_R8G8B8A8_UNORM)) {
		error = "CreateSwapChain failed for both BGRA and RGBA";
		return false;
	}
	/* Alt+Enter must not take a surface window exclusive-fullscreen (and change the display mode):
	 * it goes to the guest like any other key. Every surface HWND gets the association. */
	if (FAILED(factory_->MakeWindowAssociation(window.hwnd, DXGI_MWA_NO_ALT_ENTER))) {
		error = "MakeWindowAssociation(DXGI_MWA_NO_ALT_ENTER) failed";
		return false;
	}
	ID3D11Texture2D *back = nullptr;
	HRESULT hr = window.swap->GetBuffer(0, __uuidof(ID3D11Texture2D),
	    reinterpret_cast<void **>(&back));
	if (FAILED(hr) || !back) {
		error = "swapchain has no back buffer";
		return false;
	}
	hr = device_->CreateRenderTargetView(back, nullptr, &window.rtv);
	release_com(&back);
	if (FAILED(hr)) {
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
	if (FAILED(device_->CreateTexture2D(&texture, nullptr, &window.image)) ||
	    FAILED(device_->CreateShaderResourceView(window.image, nullptr, &window.srv))) {
		error = "cannot create the frame texture";
		return false;
	}
	window.pixels.resize(size_t(window.width) * window.height * 4);
	return true;
}

bool WindowManager::prepare(Window &window, const window_frame &frame, std::string &error)
{
	if (window.closed)
		return true;
	if (window.epoch == frame.epoch && window.width == frame.width &&
	    window.height == frame.height)
		return true;
	window.destroy();
	window.width = frame.width;
	window.height = frame.height;
	if (!attach(window, error))
		return false;
	window.epoch = frame.epoch;
	window.presented = false;
	window.last_frame = window.last_epoch = 0;
	rebuilt_++;
	std::printf("presenter: surface id=%u epoch=%llu window=0x%llx geometry=%ux%u (rebuilt)\n",
	    window.id, (unsigned long long)window.epoch,
	    (unsigned long long)(uintptr_t)window.hwnd, window.width, window.height);
	std::fflush(stdout);
	return true;
}

bool WindowManager::present(Window &window, const window_frame &frame,
			    const uint8_t *section_base)
{
	const uint8_t *source = section_base + frame.offset;
	const size_t row_bytes = size_t(frame.width) * 4;
	if (frame.stride == row_bytes) {
		std::memcpy(window.pixels.data(), source, row_bytes * frame.height);
	} else {
		for (uint32_t y = 0; y < frame.height; y++)
			std::memcpy(window.pixels.data() + size_t(y) * row_bytes,
			    source + size_t(y) * frame.stride, row_bytes);
	}
	ID3D11ShaderResourceView *unbind = nullptr;
	context_->PSSetShaderResources(0, 1, &unbind);
	context_->UpdateSubresource(window.image, 0, nullptr, window.pixels.data(),
	    UINT(row_bytes), 0);
	D3D11_VIEWPORT viewport = {};
	viewport.Width = float(frame.width);
	viewport.Height = float(frame.height);
	viewport.MaxDepth = 1.0f;
	context_->RSSetViewports(1, &viewport);
	context_->OMSetRenderTargets(1, &window.rtv, nullptr);
	context_->PSSetShaderResources(0, 1, &window.srv);
	context_->Draw(3, 0);
	return SUCCEEDED(window.swap->Present(sync0_ ? 0 : 1, 0));
}

void WindowManager::apply_mode(Window &window)
{
	if (!window.hwnd || window.closed)
		return;
	if (mode_ == WM_MODE_WINDOWS)
		ShowWindow(window.hwnd, SW_SHOWNOACTIVATE);
	else
		ShowWindow(window.hwnd, SW_HIDE);
}

void WindowManager::set_mode(window_mode mode)
{
	mode_ = mode;
	for (Window *window : windows_)
		apply_mode(*window);
	std::printf("presenter: mode=%s\n", mode_ == WM_MODE_WINDOWS ? "windows" : "fullscreen");
	std::fflush(stdout);
}

void WindowManager::close(Window &window)
{
	if (window.closed)
		return;
	window.closed = true;
	closed_++;
	if (window.hwnd)
		ShowWindow(window.hwnd, SW_HIDE);
	std::printf("presenter: surface id=%u close request: hidden, stream stopped (guest keeps "
	    "capturing)\n", window.id);
	std::fflush(stdout);
}
