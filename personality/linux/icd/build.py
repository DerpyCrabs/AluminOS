"""Generate typed C entry points from the same registry as the Vulkan headers."""

import argparse
import os
from pathlib import Path
import platform
import shlex
import subprocess
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
OUT = HERE.parents[2] / "target/derpl-verify/linux-vulkan-icd"
REGISTRY = Path("/usr/share/vulkan/registry/vk.xml")
LIBRARY = "libvulkan_aluminos.so"
FLAGS = ["-std=gnu11", "-O2", "-Wall", "-Wextra", "-Werror"]

EXTENSIONS = set("""
VK_KHR_surface VK_KHR_wayland_surface VK_KHR_swapchain VK_KHR_get_surface_capabilities2
VK_KHR_present_wait VK_KHR_shared_presentable_image VK_EXT_swapchain_maintenance1
VK_KHR_swapchain_maintenance1 VK_KHR_present_wait2 VK_KHR_device_group
VK_KHR_external_memory_fd VK_KHR_external_semaphore_fd VK_KHR_external_fence_fd
VK_EXT_image_drm_format_modifier VK_EXT_external_memory_host VK_EXT_debug_utils
VK_KHR_push_descriptor VK_KHR_fragment_shading_rate VK_EXT_vertex_input_dynamic_state
VK_EXT_extended_dynamic_state2 VK_EXT_device_fault VK_EXT_host_image_copy
VK_EXT_shader_object VK_KHR_cooperative_matrix VK_NV_optical_flow
VK_KHR_map_memory2 VK_KHR_maintenance5 VK_KHR_maintenance6
""".split())

CUSTOM = set("""
vkGetInstanceProcAddr vkGetDeviceProcAddr vkCreateInstance vkDestroyInstance
vkCreateDevice vkDestroyDevice vkEnumeratePhysicalDevices vkGetDeviceQueue vkGetDeviceQueue2
vkAllocateCommandBuffers vkFreeCommandBuffers vkDestroyCommandPool vkCmdExecuteCommands
vkSetDebugUtilsObjectNameEXT vkSetDebugUtilsObjectTagEXT
""".split())

SCOPES = {"VkInstance": "INSTANCE", "VkPhysicalDevice": "PHYSICAL_DEVICE",
          "VkDevice": "DEVICE_SCOPE", "VkCommandBuffer": "DEVICE_SCOPE", "VkQueue": "DEVICE_SCOPE"}


def vulkan(node):
    return "vulkan" in node.get("api", "vulkan").split(",")


def commands(feature):
    return {c.attrib["name"] for req in feature.findall("require") if vulkan(req)
            for c in req.findall("command") if vulkan(c)}


def device_chain_sizes(root, types):
    # Only the prefix before a device group needs copying.
    yield "static size_t chain_size(VkStructureType type) { switch (type) {"
    yield "case VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO: return sizeof(VkLayerDeviceCreateInfo);"
    for t in root.findall("types/type"):
        if not vulkan(t) or "VkDeviceCreateInfo" not in t.get("structextends", "").split(","):
            continue
        name = t.attrib["name"]
        stype = t.find("member").get("values")
        if name in types:
            yield f"case {stype}: return sizeof({name});"
    yield "default: return 0; } }"


def argument(param):
    name = param.findtext("name")
    if param.findtext("type") == "float" and not param.get("len") and "[" not in "".join(param.itertext()):
        return f"float_bits({name})"
    if name == "objectHandle":
        return "raw_object(objectType, objectHandle)"
    return f"U64({name})"


def trampoline(name, base, command, scope):
    result = command.findtext("proto/type")
    params = [p for p in command.findall("param") if vulkan(p)]
    signature = ", ".join(" ".join("".join(p.itertext()).split()) for p in params)
    yield f"static {result} entry_{name}({signature}) {{"
    if base in ("vkQueueSubmit", "vkQueueSubmit2", "vkEnumeratePhysicalDeviceGroups"):
        args = ", ".join(p.findtext("name") for p in params)
        yield f'    return bridge_{base}("{name}", {args});'
    else:
        handle = "NULL" if scope == "GLOBAL" else params.pop(0).findtext("name")
        if len(params) > 12 or any(p.findtext("type") in SCOPES for p in params):
            raise ValueError(f"{name} requires explicit argument handling")
        values = [argument(p) for p in params]
        call = f'CALL({handle}, "{name}", ' + ", ".join(values) + ")"
        if result == "void":
            yield f"    (void){call};"
        elif result == "VkResult":
            yield f"    return (VkResult){call};"
        else:
            yield f"    return ({result})VALUE({handle}, \"{name}\", {', '.join(values)});"
    yield "}"


def generate(directory):
    root = ET.parse(os.environ.get("VK_XML", REGISTRY))
    definitions = {c.get("name") or c.findtext("proto/name"): c
                   for c in root.findall("commands/command") if vulkan(c)}
    core = set()
    for feature in root.findall("feature"):
        if vulkan(feature) and feature.get("number") in ("1.0", "1.1", "1.2", "1.3"):
            core.update(commands(feature))
    names = core.copy()
    for ext in root.findall("extensions/extension"):
        key = ext.attrib["name"]
        if key in EXTENSIONS or key.startswith("VK_KHR_video_"):
            names.update(commands(ext))
    names.update(n for n, c in definitions.items()
                 if c.get("alias") in core and n.endswith(("KHR", "EXT")))
    if len(core) != 215 or "vkCmdDecodeVideoKHR" not in names:
        raise ValueError("Expected the Vulkan 1.3 registry with Vulkan Video")
    entries = []
    with (directory / "entries.inc").open("w") as out:
        for name in sorted(names):
            base = definitions[name].get("alias", name)
            command = definitions[base]
            scope = SCOPES.get(command.findtext("param/type"), "GLOBAL")
            if name == "vkGetInstanceProcAddr":
                scope = "GLOBAL"
            if name not in CUSTOM:
                for line in trampoline(name, base, command, scope):
                    print(line, file=out)
            print(f'_Static_assert(_Generic(&entry_{name}, PFN_{name}: 1, default: 0), "{name}");', file=out)
            extension = int(name not in core)
            entries.append(f'    {{"{name}", (PFN_vkVoidFunction)entry_{name}, ALUMINOS_VK_{scope}, {extension}}},')
        print("static const struct procedure procedures[] = {", *entries, "};", sep="\n", file=out)
    return root, len(names)


def build(out, arch):
    out.mkdir(parents=True, exist_ok=True)
    root, count = generate(out)
    native = arch == platform.machine()
    compiler = shlex.split(os.environ.get("CC", "cc" if native else arch + "-linux-gnu-gcc"))
    flags = [*FLAGS, *shlex.split(os.environ.get("CFLAGS", "")), "-I", str(out)]
    macros = subprocess.check_output([*compiler, *flags, "-dM", "-E", "-include", "vulkan/vulkan_core.h",
                                      "-x", "c", "/dev/null"], text=True)
    if f"#define __{arch}__ " not in macros:
        raise ValueError(f"CC does not target {arch}")
    types = {t.attrib["name"] for section in [*root.findall("feature"), *root.findall("extensions/extension")]
             if vulkan(section) and (section.tag == "feature" or f"#define {section.attrib['name']} 1\n" in macros)
             for req in section.findall("require") if vulkan(req)
             for t in req.findall("type") if vulkan(t)}
    with (out / "chain.inc").open("w") as chain:
        print(*device_chain_sizes(root, types), sep="\n", file=chain)
    library = out / LIBRARY
    subprocess.run([*compiler, *flags, "-shared", "-fPIC", "-fvisibility=hidden", "-pthread",
                    "-Wl,-z,defs", "-Wl,-soname," + LIBRARY, str(HERE / "vulkan_aluminos.c"),
                    "-o", str(library)], check=True)
    print(f"{library} ({arch}, {count} commands)", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=("x86_64", "aarch64"), default=platform.machine())
    parser.add_argument("--out", type=Path, default=OUT)
    options = parser.parse_args()
    build(options.out.resolve(), options.arch)
