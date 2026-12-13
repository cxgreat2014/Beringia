// SPDX-License-Identifier: GPL-2.0-only
/* Minimal B4 producer: create a real D3D12 texture in WSL and share it to VAIL with the public virtualization interface.
 * The printed 64-bit value is a VAIL NT handle, not a Linux fd. Keep this process alive while vail-import.exe opens it.
 */
#include <unknwn.h>
#include <d3d12.h>
#include <dxcore.h>
#include <dxguids/dxguids.h>
#include <cinttypes>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <unistd.h>

static const IID IID_DEVICE = { 0x189819f1, 0x1db6, 0x4b57, { 0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7 } };
static const IID IID_RESOURCE = { 0x696442be, 0xa72e, 0x4059, { 0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad } };
static const IID IID_HEAP = { 0x6b3b2502, 0x6e51, 0x45b3, { 0x90, 0xee, 0x98, 0x84, 0x26, 0x5e, 0x8d, 0xf3 } };
static const IID IID_FENCE = { 0x0a753dcf, 0xc4d8, 0x4b91, { 0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76 } };
static const IID IID_VIRTUALIZATION = { 0xbc66d368, 0x7373, 0x4943, { 0x87, 0x57, 0xfc, 0x87, 0xdc, 0x79, 0xe4, 0x76 } };
static const GUID D3D12_GRAPHICS_ATTRIBUTE = { 0x0c9ece4d, 0x2f6e, 0x4f01, { 0x8c, 0x96, 0xe8, 0x9e, 0x33, 0x1b, 0x47, 0xb1 } };

static bool failed(HRESULT hr, const char *what)
{
	if (SUCCEEDED(hr))
		return false;
	std::fprintf(stderr, "vail-share: %s: HRESULT %#08lx\n", what, (unsigned long)hr);
	return true;
}

template <typename T> static void release(T *p)
{
	if (p)
		p->Release();
}

static HRESULT create_device(ID3D12Device **device)
{
	IDXCoreAdapterFactory *factory = nullptr;
	IDXCoreAdapterList *list = nullptr;
	IDXCoreAdapter *adapter = nullptr;
	HRESULT hr = DXCoreCreateAdapterFactory(IID_PPV_ARGS(&factory));
	if (FAILED(hr))
		return hr;
	hr = factory->CreateAdapterList(1, &D3D12_GRAPHICS_ATTRIBUTE, IID_PPV_ARGS(&list));
	if (FAILED(hr))
		goto out;
	for (uint32_t i = 0; i < list->GetAdapterCount(); i++) {
		bool hardware = false;
		hr = list->GetAdapter(i, IID_PPV_ARGS(&adapter));
		if (FAILED(hr))
			goto out;
		hr = adapter->GetProperty(DXCoreAdapterProperty::IsHardware, &hardware);
		if (FAILED(hr))
			goto out;
		if (hardware)
			break;
		release(adapter);
	}
	if (!adapter) {
		hr = E_FAIL;
		goto out;
	}
	hr = D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0, IID_DEVICE, (void **)device);
out:
	release(adapter);
	release(list);
	release(factory);
	return hr;
}

#ifdef VAIL_ERROR_LOG_DEBUG
static void print_d3d12_errors(void)
{
	Dl_info info = {};
	void *library = dlopen("libd3d12core.so", RTLD_NOW | RTLD_GLOBAL);
	void *entry = library ? dlsym(library, "D3D12GetInterface") : nullptr;
	if (!entry || !dladdr(entry, &info))
		return;
	const unsigned char *base = (const unsigned char *)info.dli_fbase;
	uint32_t counter;
	std::memcpy(&counter, base + 0x696f00, sizeof(counter));
	for (unsigned int i = 0; i < 64; i++) {
		const unsigned char *record = base + 0x694f00 + ((counter - i) & 63) * 128;
		uint32_t code;
		std::memcpy(&code, record, sizeof(code));
		if (record[0x40])
			std::fprintf(stderr, "vail-d3d12: code %#x: %s\n", code, (const char *)record + 0x40);
	}
}
#endif

int main(int argc, char **argv)
{
	bool fence_mode = argc > 1 && !std::strcmp(argv[1], "--fence");
	int seconds = argc > (fence_mode ? 2 : 1) ? std::atoi(argv[fence_mode ? 2 : 1]) : 120;
	ID3D12Device *device = nullptr;
	ID3D12Heap *shared_heap = nullptr;
	ID3D12Resource *texture = nullptr;
	ID3D12Fence *fence = nullptr;
	ID3D12DeviceChild *target = nullptr;
	ID3D12VirtualizationGuestDevice *virtualization = nullptr;
	D3D12_HEAP_PROPERTIES heap = {};
	D3D12_HEAP_DESC heap_desc = {};
	D3D12_RESOURCE_DESC desc = {};
	D3D12_HEAP_PROPERTIES actual_heap = {};
	D3D12_HEAP_FLAGS actual_flags = D3D12_HEAP_FLAG_NONE;
	LUID luid = {};
	HANDLE handle = nullptr;
	HRESULT share_result = E_FAIL;
	int rc = 1;

	if (seconds < 1 || seconds > 3600) {
		std::fprintf(stderr, "usage: vail-share [--fence] [SECONDS=120]\n");
		return 2;
	}
	if (failed(create_device(&device), "D3D12CreateDevice(DXCore hardware adapter)"))
		return 1;
	if (fence_mode) {
		if (failed(device->CreateFence(0, D3D12_FENCE_FLAG_SHARED, IID_FENCE, (void **)&fence), "CreateFence(shared)"))
			goto out;
		target = fence;
	} else {
		heap.Type = D3D12_HEAP_TYPE_DEFAULT;
		desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
		desc.Width = 1920;
		desc.Height = 1080;
		desc.DepthOrArraySize = 1;
		desc.MipLevels = 1;
		desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
		desc.SampleDesc.Count = 1;
		desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
		desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER;
		heap_desc.Properties = heap;
		heap_desc.SizeInBytes = 16 * 1024 * 1024;
		heap_desc.Alignment = D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT;
		heap_desc.Flags = D3D12_HEAP_FLAG_SHARED | D3D12_HEAP_FLAG_SHARED_CROSS_ADAPTER;
		if (failed(device->CreateHeap(&heap_desc, IID_HEAP, (void **)&shared_heap), "CreateHeap(cross-adapter shared)")) {
#ifdef VAIL_ERROR_LOG_DEBUG
			print_d3d12_errors();
#endif
			goto out;
		}
		if (failed(device->CreatePlacedResource(shared_heap, 0, &desc, D3D12_RESOURCE_STATE_COMMON,
						      nullptr, IID_RESOURCE, (void **)&texture), "CreatePlacedResource")) {
#ifdef VAIL_ERROR_LOG_DEBUG
			print_d3d12_errors();
#endif
			goto out;
		}
		target = shared_heap;
	}
	if (failed(device->QueryInterface(IID_VIRTUALIZATION, (void **)&virtualization), "QueryInterface(VirtualizationGuestDevice)"))
		goto out;
	if (texture) {
		texture->GetHeapProperties(&actual_heap, &actual_flags);
		std::printf("vail-share: resource heap type %d, heap flags %#x, resource flags %#x\n",
			    actual_heap.Type, actual_flags, desc.Flags);
	}
	share_result = virtualization->ShareWithHost(target, &handle);
#ifdef VAIL_ERROR_LOG_DEBUG
	print_d3d12_errors();
#endif
	if (failed(share_result, "ShareWithHost"))
		goto out;
	luid = device->GetAdapterLuid();
	std::printf("vail-share: %s, adapter LUID %08x:%08x\n", fence_mode ? "shared fence" : "1920x1080 BGRA8 heap",
		    (unsigned int)luid.LowPart, (unsigned int)luid.HighPart);
	std::printf("VAIL_HANDLE=%#" PRIxPTR "\n", (uintptr_t)handle);
	std::fflush(stdout);
	sleep((unsigned int)seconds);
	rc = 0;
out:
	release(virtualization);
	release(fence);
	release(texture);
	release(shared_heap);
	release(device);
	return rc;
}
