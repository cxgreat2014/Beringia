/* SPDX-License-Identifier: GPL-2.0-only */
/* vk-probe: what the dzn Vulkan device offers for a zero-copy display path (ADR 0008 stage 3): the Wayland WSI and
 * external memory/semaphore handles. Read-only; run with VK_ICD_FILENAMES pointing at dzn's manifest. */
#include <stdio.h>
#include <string.h>
#include <vulkan/vulkan.h>

static int has_ext(const VkExtensionProperties *p, uint32_t n, const char *name)
{
	for (uint32_t i = 0; i < n; i++)
		if (!strcmp(p[i].extensionName, name))
			return 1;
	return 0;
}

int main(void)
{
	VkExtensionProperties iext[256];
	uint32_t ninst = 0;
	const char *want_inst[] = {
		VK_KHR_SURFACE_EXTENSION_NAME, VK_KHR_WAYLAND_SURFACE_EXTENSION_NAME,
		VK_KHR_GET_PHYSICAL_DEVICE_PROPERTIES_2_EXTENSION_NAME, NULL,
	};
	const char *want_dev[] = {
		VK_KHR_SWAPCHAIN_EXTENSION_NAME, VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME,
		VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME, VK_KHR_EXTERNAL_SEMAPHORE_FD_EXTENSION_NAME,
		VK_KHR_IMAGE_FORMAT_LIST_EXTENSION_NAME, VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME,
		VK_KHR_MAINTENANCE1_EXTENSION_NAME, NULL,
	};
	VkApplicationInfo ai = { .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_2 };
	VkInstanceCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &ai };
	VkInstance inst = VK_NULL_HANDLE;
	VkPhysicalDevice gpu[8];
	uint32_t ngpu = 0;

	vkEnumerateInstanceExtensionProperties(NULL, &ninst, NULL);
	if (ninst > 256)
		ninst = 256;
	vkEnumerateInstanceExtensionProperties(NULL, &ninst, iext);
	printf("instance extensions (%u):\n", ninst);
	for (const char **w = want_inst; *w; w++)
		printf("  %-40s %s\n", *w, has_ext(iext, ninst, *w) ? "yes" : "no");

	if (vkCreateInstance(&ci, NULL, &inst) != VK_SUCCESS) {
		printf("vkCreateInstance failed\n");
		return 1;
	}
	vkEnumeratePhysicalDevices(inst, &ngpu, NULL);
	if (ngpu > 8)
		ngpu = 8;
	vkEnumeratePhysicalDevices(inst, &ngpu, gpu);
	printf("devices: %u\n", ngpu);
	for (uint32_t d = 0; d < ngpu; d++) {
		VkPhysicalDeviceProperties props;
		VkExtensionProperties dev[512];
		uint32_t ndev = 0;

		vkGetPhysicalDeviceProperties(gpu[d], &props);
		vkEnumerateDeviceExtensionProperties(gpu[d], NULL, &ndev, NULL);
		if (ndev > 512)
			ndev = 512;
		vkEnumerateDeviceExtensionProperties(gpu[d], NULL, &ndev, dev);
		printf("device %u: %s (%u.%u.%u), %u extensions\n", d, props.deviceName,
		    VK_VERSION_MAJOR(props.apiVersion), VK_VERSION_MINOR(props.apiVersion),
		    VK_VERSION_PATCH(props.apiVersion), ndev);
		for (const char **w = want_dev; *w; w++)
			printf("  %-48s %s\n", *w, has_ext(dev, ndev, *w) ? "yes" : "no");

		for (uint32_t e = 0; e < ndev; e++)
			printf("  ext: %s\n", dev[e].extensionName);	}
	vkDestroyInstance(inst, NULL);
	return 0;
}
