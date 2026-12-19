"""Run a Linux Vulkan loader client with a simulated ioctl device."""

import json
import os
from pathlib import Path
import platform
import subprocess

from build import FLAGS, HERE, LIBRARY, build


OUT = HERE.parents[2] / "target/derpl-verify/linux_audio/icd"

# Exercise the loader when neither WSI extension nor the Wayland query is in the device table.
PROBE = r"""
#define VK_USE_PLATFORM_WAYLAND_KHR
#include <assert.h>
#include <fcntl.h>
#include <dlfcn.h>
#include <stdarg.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <vulkan/vulkan.h>
#include "aluminos_vk_abi.h"

int open(const char *name, int flags, ...) {
    mode_t mode = 0;
    if (flags & O_CREAT) {
        va_list args;
        va_start(args, flags);
        mode = va_arg(args, int);
        va_end(args);
    }
    return syscall(SYS_openat, AT_FDCWD, !strcmp(name, ALUMINOS_VK_DEVICE) ? "/dev/null" : name, flags, mode);
}

int ioctl(int fd, unsigned long op, ...) {
    va_list args;
    va_start(args, op);
    void *data = va_arg(args, void *);
    va_end(args);
    if (op == ALUMINOS_VK_IOC_INFO) {
        *(struct aluminos_vk_info *)data = (struct aluminos_vk_info){.abi_version=1, .flags=1};
        return 0;
    }
    if (op == ALUMINOS_VK_IOC_HAS_PROC)
        return 0;
    if (op != ALUMINOS_VK_IOC_CALL)
        return syscall(SYS_ioctl, fd, op, data);
    struct aluminos_vk_call *c = data;
    const char *name = (void *)c->name_ptr;
    uint32_t *n = (void *)c->args[0];
    if (!strcmp(name, "vkEnumerateInstanceExtensionProperties"))
        *(uint32_t *)c->args[1] = 0;
    else if (!strcmp(name, "vkEnumerateInstanceVersion"))
        *n = VK_API_VERSION_1_3;
    else if (!strcmp(name, "vkCreateInstance")) {
        assert(!((VkInstanceCreateInfo *)n)->enabledExtensionCount);
        *(uint64_t *)c->args[2] = 1;
    } else if (!strcmp(name, "vkEnumeratePhysicalDevices")) {
        *n = 1;
        if (c->args[1]) *(uint64_t *)c->args[1] = 2;
    } else if (!strcmp(name, "vkGetPhysicalDeviceQueueFamilyProperties")) {
        assert(c->handle == 2);
        VkQueueFamilyProperties *q = (void *)c->args[1];
        if (!q) *n = 2;
        else for (uint32_t i = 0; i < *n; i++)
            q[i] = (VkQueueFamilyProperties){.queueCount=1, .queueFlags=i ? VK_QUEUE_GRAPHICS_BIT : VK_QUEUE_TRANSFER_BIT};
    } else if (!strcmp(name, "vkEnumerateDeviceExtensionProperties"))
        *(uint32_t *)c->args[1] = 0;
    else if (!strcmp(name, "vkGetPhysicalDeviceProperties"))
        *(VkPhysicalDeviceProperties *)n = (VkPhysicalDeviceProperties){.apiVersion=VK_API_VERSION_1_3};
    else
        assert(!strcmp(name, "vkDestroyInstance"));
    return 0;
}

int main(int argc, char **argv) {
    assert(argc == 2);
    void *lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    assert(lib);
    PFN_vkGetInstanceProcAddr icd = (PFN_vkGetInstanceProcAddr)dlsym(lib, "vk_icdGetInstanceProcAddr");
    assert(icd && !icd(NULL, "vkGetPhysicalDeviceWaylandPresentationSupportKHR"));
    PFN_vkEnumerateInstanceExtensionProperties enumerate =
        (PFN_vkEnumerateInstanceExtensionProperties)icd(NULL, "vkEnumerateInstanceExtensionProperties");
    VkExtensionProperties list[2];
    uint32_t n = 0;
    assert(enumerate && enumerate(NULL, &n, NULL) == VK_SUCCESS && n == 2);
    n = 1;
    assert(enumerate(NULL, &n, list) == VK_INCOMPLETE && n == 1);
    n = 2;
    assert(enumerate(NULL, &n, list) == VK_SUCCESS && n == 2);
    assert(!strcmp(list[0].extensionName, VK_KHR_SURFACE_EXTENSION_NAME));
    assert(!strcmp(list[1].extensionName, VK_KHR_WAYLAND_SURFACE_EXTENSION_NAME));
    dlclose(lib);

    const char *ext[] = {"VK_KHR_surface", "VK_KHR_wayland_surface"};
    VkInstanceCreateInfo ci = {.sType=VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                               .enabledExtensionCount=2, .ppEnabledExtensionNames=ext};
    VkInstance inst;
    assert(vkCreateInstance(&ci, NULL, &inst) == VK_SUCCESS);
    uint32_t count = 1;
    VkPhysicalDevice gpu;
    assert(vkEnumeratePhysicalDevices(inst, &count, &gpu) == VK_SUCCESS && count == 1);
    PFN_vkGetPhysicalDeviceWaylandPresentationSupportKHR query =
        (PFN_vkGetPhysicalDeviceWaylandPresentationSupportKHR)
        vkGetInstanceProcAddr(inst, "vkGetPhysicalDeviceWaylandPresentationSupportKHR");
    assert(query && query(gpu, 1, (void *)&ci) == VK_TRUE);
    assert(query(gpu, 0, (void *)&ci) == VK_FALSE);
    assert(query(gpu, 2, (void *)&ci) == VK_FALSE);
    vkDestroyInstance(inst, NULL);
}
"""


def main():
    build(OUT, platform.machine())
    loader = Path("/usr/lib/libvulkan.so.1")
    print(f"Testing {loader.resolve(strict=True)}", flush=True)
    mock = OUT / "mock.so"
    client = OUT / "loader_test"
    subprocess.run(["cc", *FLAGS, "-shared", "-fPIC", HERE / "mock.c", "-o", mock], check=True)
    subprocess.run(["cc", *FLAGS, HERE / "loader_test.c", loader, "-o", client], check=True)
    manifest = json.loads((HERE / "aluminos_icd.json").read_text())
    assert manifest["ICD"]["library_path"] == "/usr/lib/" + LIBRARY
    manifest["ICD"]["library_path"] = str(OUT / LIBRARY)
    config = OUT / "aluminos_icd.json"
    config.write_text(json.dumps(manifest))
    env = {k: v for k, v in os.environ.items() if not k.startswith(("VK_", "LD_"))}
    env.update(VK_ICD_FILENAMES=str(config), VK_LOADER_DEBUG="error,warn")
    probe = OUT / "wayland"
    subprocess.run(["cc", *FLAGS, "-rdynamic", "-I", HERE, "-x", "c", "-", "-x", "none",
                    loader, "-o", probe], input=PROBE, text=True, check=True)
    run = subprocess.run([probe, OUT / LIBRARY], cwd=OUT, env=env, stderr=subprocess.PIPE, text=True, timeout=15)
    if run.stderr or run.returncode:
        raise SystemExit(f"Wayland query exited with {run.returncode}\n{run.stderr}")
    env.update(LD_PRELOAD=str(mock))
    run = subprocess.run([client], cwd=OUT, env=env, stderr=subprocess.PIPE, text=True, timeout=15)
    if run.stderr or run.returncode:
        raise SystemExit(f"Loader client exited with {run.returncode}\n{run.stderr}")


if __name__ == "__main__":
    main()
