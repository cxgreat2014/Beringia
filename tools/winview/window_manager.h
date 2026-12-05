// SPDX-License-Identifier: GPL-2.0-only
/*
 * window_manager: one borderless Win32 window and one D3D11 flip swapchain per VAIL v2 surface.
 *
 * The presenter feeds the manager the live surface table. A surface that appears gets a window; a
 * surface whose epoch or geometry changed gets its window/swapchain rebuilt (old-epoch frames are
 * forgotten); a surface that disappears gets its window destroyed. The V1 cap is 16 windows. When a
 * new surface would exceed it, the manager first evicts a closed, minimized or hidden window; if
 * none exists it rejects the surface and counts it (the relay's 500 ms stall policy bounds the
 * unACKed slot) until a window is freed.
 *
 * WM_MODE_FULLSCREEN hides the window surfaces but leaves them presenting and ACKing; surface 0 is
 * not managed here. A WM_CLOSE on a surface window only hides the Windows window and stops
 * presenting/ACKing that surface (V1 cannot stop the guest's capture stream; document this).
 */
#ifndef BERINGIA_WINDOW_MANAGER_H
#define BERINGIA_WINDOW_MANAGER_H

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <d3d11.h>
#include <dxgi.h>

#include <cstdint>
#include <string>
#include <unordered_set>
#include <vector>

#include "vail_pool_v2.h"

/* The Win32 class the presenter registers and the window manager creates. */
#define BERINGIA_WINDOW_CLASS L"BeringiaPresenterV2"

enum window_mode {
	WM_MODE_WINDOWS = 0,
	WM_MODE_FULLSCREEN = 1,
};

/* ensure() distinguishes "the cap refused this surface" from "window creation failed". */
enum window_ensure {
	WINDOW_ENSURE_OK = 0,
	WINDOW_ENSURE_REJECTED = 1,
	WINDOW_ENSURE_ERROR = 2,
};

/* What the VAIL v2 surface record says about one live window surface. */
struct window_surface_info {
	uint32_t id;
	uint32_t window_id;
	int32_t origin_x;
	int32_t origin_y;
	uint32_t width;
	uint32_t height;
	uint64_t epoch;
};

/* The stable seqlock snapshot the pixel copy and geometry depend on. */
struct window_frame {
	uint32_t width;
	uint32_t height;
	uint32_t stride;
	uint32_t format;
	uint32_t slot;
	uint64_t epoch;
	uint64_t frame;
	uint64_t slot_size;
	uint64_t slot_off[VAIL2_SLOTS];
	uint64_t offset;                /* slot_off[slot] */
};

class WindowManager {
public:
	struct Window {
		uint32_t id = 0;
		uint32_t window_id = 0;
		int32_t origin_x = 0;
		int32_t origin_y = 0;
		uint32_t width = 0;
		uint32_t height = 0;
		uint64_t epoch = 0;
		HWND hwnd = nullptr;
		IDXGISwapChain *swap = nullptr;
		ID3D11RenderTargetView *rtv = nullptr;
		ID3D11Texture2D *image = nullptr;
		ID3D11ShaderResourceView *srv = nullptr;
		std::vector<uint8_t> pixels;
		bool presented = false;
		bool closed = false;    /* a WM_CLOSE arrived: hidden, not presented, not ACKed */
		uint64_t last_frame = 0;
		uint64_t last_epoch = 0;
		uint64_t acked = 0;

		~Window();
		Window() = default;
		Window(const Window &) = delete;
		Window &operator=(const Window &) = delete;

	private:
		friend class WindowManager;
		void destroy();
	};

	bool init(ID3D11Device *device, ID3D11DeviceContext *context, IDXGIFactory *factory,
		  HINSTANCE instance, unsigned cap, bool discard_swap_effect, bool sync0);
	void shutdown();

	Window *find(uint32_t surface_id);
	Window *by_hwnd(HWND hwnd);
	const std::vector<Window *> &windows() const { return windows_; }

	/* Create the surface's window if it has none, obeying the cap. A rejected surface is counted;
	 * a real Win32/D3D creation failure returns WINDOW_ENSURE_ERROR and the caller must exit. */
	window_ensure ensure(const window_surface_info &info, Window **window, std::string &error);

	/* Destroy windows of surfaces no longer present, then retry surfaces the cap blocked. */
	void remove_missing(const std::vector<uint32_t> &live);

	/* Rebuild the window/swapchain when the epoch or geometry changed; forget the old frame. */
	bool prepare(Window &window, const window_frame &frame, std::string &error);

	/* Copy the snapshot's slot into the window's texture and Present it. */
	bool present(Window &window, const window_frame &frame, const uint8_t *section_base);

	void set_mode(window_mode mode);
	window_mode mode() const { return mode_; }
	void close(Window &window);
	bool presentable(const Window &window) const { return !window.closed; }

	unsigned cap() const { return cap_; }
	uint64_t created() const { return created_; }
	uint64_t rebuilt() const { return rebuilt_; }
	uint64_t evicted() const { return evicted_; }
	uint64_t rejected() const { return rejected_; }
	uint64_t counted_count() const { return counted_.size(); }   /* debug: stale ids must not stay */
	uint64_t closed_count() const { return closed_; }

private:
	Window *create(const window_surface_info &info, std::string &error);
	bool attach(Window &window, std::string &error);
	bool create_swapchain(Window &window, DXGI_FORMAT format);
	Window *evict_victim();
	void remove(Window *window);
	void drop_blocked_missing(const std::vector<uint32_t> &live);
	void prune_counted(const std::vector<uint32_t> &live);
	void apply_mode(Window &window);
	void update_info(Window &window, const window_surface_info &info);

	ID3D11Device *device_ = nullptr;
	ID3D11DeviceContext *context_ = nullptr;
	IDXGIFactory *factory_ = nullptr;
	HINSTANCE instance_ = nullptr;
	unsigned cap_ = VAIL2_MAX_SURFACES;
	bool discard_ = false;          /* --capture-compat: discard instead of flip for screenshots */
	bool sync0_ = false;            /* --sync0: present without vsync (throughput only) */
	unsigned next_position_ = 0;
	window_mode mode_ = WM_MODE_WINDOWS;
	std::vector<Window *> windows_;
	std::unordered_set<uint32_t> blocked_;   /* rejected ids; counted once each */
	std::unordered_set<uint32_t> counted_;   /* ids whose rejection was already counted */
	uint64_t created_ = 0;
	uint64_t rebuilt_ = 0;
	uint64_t evicted_ = 0;
	uint64_t rejected_ = 0;
	uint64_t closed_ = 0;
};

#endif /* BERINGIA_WINDOW_MANAGER_H */
