// SPDX-License-Identifier: GPL-2.0-only
/* Capture the current desktop through IDXGIOutput1::DuplicateOutput for VAIL visual validation. */
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define _WIN32_WINNT 0x0a00
#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <cstdint>
#include <cstdio>
#include <vector>

template <typename T> static void release(T **p)
{
	if (*p) {
		(*p)->Release();
		*p = nullptr;
	}
}

int main(int argc, char **argv)
{
	if (argc != 2) {
		std::fprintf(stderr, "usage: dxgi-capture.exe OUTPUT.bgra\n");
		return 2;
	}
	ID3D11Device *device = nullptr;
	ID3D11DeviceContext *context = nullptr;
	D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_11_0;
	HRESULT hr = D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
		&level, 1, D3D11_SDK_VERSION, &device, nullptr, &context);
	if (FAILED(hr)) {
		std::fprintf(stderr, "dxgi-capture: D3D11CreateDevice %#lx\n", (unsigned long)hr);
		return 1;
	}
	IDXGIDevice *dxgi_device = nullptr;
	IDXGIAdapter *adapter = nullptr;
	IDXGIOutput *output = nullptr;
	IDXGIOutput1 *output1 = nullptr;
	IDXGIOutputDuplication *duplication = nullptr;
	IDXGIResource *resource = nullptr;
	ID3D11Texture2D *screen = nullptr, *staging = nullptr;
	D3D11_TEXTURE2D_DESC desc = {};
	DXGI_OUTDUPL_FRAME_INFO info = {};
	int result = 1;
	device->QueryInterface(__uuidof(IDXGIDevice), reinterpret_cast<void **>(&dxgi_device));
	if (dxgi_device)
		dxgi_device->GetAdapter(&adapter);
	if (adapter)
		adapter->EnumOutputs(0, &output);
	if (output)
		output->QueryInterface(__uuidof(IDXGIOutput1), reinterpret_cast<void **>(&output1));
	if (!output1) {
		std::fprintf(stderr, "dxgi-capture: no output\n");
		goto cleanup;
	}
	hr = output1->DuplicateOutput(device, &duplication);
	if (FAILED(hr)) {
		std::fprintf(stderr, "dxgi-capture: DuplicateOutput %#lx\n", (unsigned long)hr);
		goto cleanup;
	}
	for (int attempt = 0; attempt < 10; attempt++) {
		hr = duplication->AcquireNextFrame(2000, &info, &resource);
		if (FAILED(hr)) {
			std::fprintf(stderr, "dxgi-capture: AcquireNextFrame %#lx\n", (unsigned long)hr);
			goto cleanup;
		}
		if (info.AccumulatedFrames)
			break;
		duplication->ReleaseFrame();
		release(&resource);
		Sleep(10);
	}
	hr = resource->QueryInterface(__uuidof(ID3D11Texture2D), reinterpret_cast<void **>(&screen));
	if (FAILED(hr))
		goto release_frame;
	screen->GetDesc(&desc);
	desc.Usage = D3D11_USAGE_STAGING;
	desc.BindFlags = 0;
	desc.MiscFlags = 0;
	desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
	hr = device->CreateTexture2D(&desc, nullptr, &staging);
	if (FAILED(hr))
		goto release_frame;
	context->CopyResource(staging, screen);
	context->Flush();
	{
		D3D11_MAPPED_SUBRESOURCE mapped = {};
		hr = context->Map(staging, 0, D3D11_MAP_READ, 0, &mapped);
		if (FAILED(hr))
			goto release_frame;
		std::vector<uint8_t> pixels(size_t(desc.Width) * desc.Height * 4);
		size_t nonzero = 0;
		for (UINT y = 0; y < desc.Height; y++) {
			const uint8_t *source = static_cast<const uint8_t *>(mapped.pData) + size_t(y) * mapped.RowPitch;
			uint8_t *target = pixels.data() + size_t(y) * desc.Width * 4;
			for (UINT x = 0; x < desc.Width; x++) {
				uint32_t pixel = reinterpret_cast<const uint32_t *>(source)[x];
				nonzero += (pixel & 0x00ffffffu) != 0;
				reinterpret_cast<uint32_t *>(target)[x] = pixel;
			}
		}
		context->Unmap(staging, 0);
		FILE *file = std::fopen(argv[1], "wb");
		if (!file) {
			std::perror("dxgi-capture: fopen");
			goto release_frame;
		}
		bool written = std::fwrite(pixels.data(), 1, pixels.size(), file) == pixels.size();
		std::fclose(file);
		if (!written)
			goto release_frame;
		std::printf("dxgi-capture: %ux%u format %u RowPitch %u frames %u RGB nonzero %zu/%zu first %02x%02x%02x%02x\n",
			desc.Width, desc.Height, desc.Format, mapped.RowPitch, info.AccumulatedFrames, nonzero,
			size_t(desc.Width) * desc.Height, pixels[0], pixels[1], pixels[2], pixels[3]);
		result = 0;
	}
release_frame:
	if (duplication)
		duplication->ReleaseFrame();
cleanup:
	release(&staging);
	release(&screen);
	release(&resource);
	release(&duplication);
	release(&output1);
	release(&output);
	release(&adapter);
	release(&dxgi_device);
	release(&context);
	release(&device);
	return result;
}
