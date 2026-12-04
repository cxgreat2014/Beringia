// SPDX-License-Identifier: GPL-2.0-only
/* Minimal B4 consumer: open the VAIL NT handle printed by WSL vail-share with native D3D12. */
#include <d3d12.h>
#include <cstdio>
#include <cstdlib>

static bool failed(HRESULT hr, const char *what)
{
	if (SUCCEEDED(hr))
		return false;
	std::fprintf(stderr, "vail-import: %s: HRESULT %#08lx\n", what, (unsigned long)hr);
	return true;
}

int main(int argc, char **argv)
{
	ID3D12Device *device = nullptr;
	ID3D12Heap *heap = nullptr;
	ID3D12Resource *texture = nullptr;
	if (argc != 2) {
		std::fprintf(stderr, "usage: vail-import.exe VAIL_HANDLE (for example 0x1234)\n");
		return 2;
	}
	HANDLE handle = (HANDLE)(uintptr_t)std::strtoull(argv[1], nullptr, 0);
	if (!handle) {
		std::fprintf(stderr, "vail-import: invalid zero handle\n");
		return 2;
	}
	if (failed(D3D12CreateDevice(nullptr, D3D_FEATURE_LEVEL_11_0, IID_PPV_ARGS(&device)), "D3D12CreateDevice"))
		return 1;
	LUID luid = device->GetAdapterLuid();
	std::printf("vail-import: adapter LUID %08x:%08x, handle %p\n", (unsigned int)luid.LowPart,
		    (unsigned int)luid.HighPart, handle);
	HRESULT hr = device->OpenSharedHandle(handle, IID_PPV_ARGS(&heap));
	if (failed(hr, "OpenSharedHandle(ID3D12Heap)")) {
		device->Release();
		return 1;
	}
	D3D12_HEAP_DESC heap_desc = heap->GetDesc();
	std::printf("vail-import: OPENED heap %llu bytes flags %#llx\n", (unsigned long long)heap_desc.SizeInBytes,
		    (unsigned long long)heap_desc.Flags);
	D3D12_RESOURCE_DESC desc = {};
	desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
	desc.Width = 1920;
	desc.Height = 1080;
	desc.DepthOrArraySize = 1;
	desc.MipLevels = 1;
	desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
	desc.SampleDesc.Count = 1;
	desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
	desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER;
	hr = device->CreatePlacedResource(heap, 0, &desc, D3D12_RESOURCE_STATE_COMMON, nullptr, IID_PPV_ARGS(&texture));
	if (failed(hr, "CreatePlacedResource(imported heap)")) {
		heap->Release();
		device->Release();
		return 1;
	}
	std::printf("vail-import: CREATED %llux%u format %u flags %#x\n", (unsigned long long)desc.Width,
		    desc.Height, desc.Format, desc.Flags);
	texture->Release();
	heap->Release();
	device->Release();
	return 0;
}
