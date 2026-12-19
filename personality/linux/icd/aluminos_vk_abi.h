#ifndef ALUMINOS_VK_ABI_H
#define ALUMINOS_VK_ABI_H

#include <stddef.h>
#include <stdint.h>
#include <sys/ioctl.h>

#define ALUMINOS_VK_DEVICE "/dev/aluminos-vulkan"
#define ALUMINOS_VK_ABI_VERSION 1u
#define ALUMINOS_VK_IOC_MAGIC 0x56

enum aluminos_vk_flags {
    ALUMINOS_VK_GPU_READY = 1u << 0,
    ALUMINOS_VK_H264 = 1u << 1,
    ALUMINOS_VK_H265 = 1u << 2,
    ALUMINOS_VK_AV1 = 1u << 3,
    ALUMINOS_VK_VP9 = 1u << 4,
};

enum aluminos_vk_scope {
    ALUMINOS_VK_GLOBAL,
    ALUMINOS_VK_INSTANCE,
    ALUMINOS_VK_PHYSICAL_DEVICE,
    ALUMINOS_VK_DEVICE_SCOPE,
};

struct aluminos_vk_info {
    uint32_t abi_version, api_version;
    uint32_t render_major, render_minor;
    uint32_t flags, reserved;
    uint64_t driver_id;
};

/* handle holds the first dispatchable argument, or zero for global calls.
 * args starts after that argument. Floats occupy the low 32 bits as IEEE bits.
 * All user addresses, including name_ptr, are borrowed for this ioctl only.
 * A successful ioctl writes ret, including negative Vulkan results. */
struct aluminos_vk_call {
    uint64_t name_ptr, handle;
    uint64_t args[12];
    uint64_t ret;
    uint32_t arg_count, op_id;
};

struct aluminos_vk_has_proc {
    uint64_t handle, name_ptr;
    uint32_t scope, supported;
    uint64_t reserved; /* The request encodes 32 bytes. */
};

#define ALUMINOS_VK_IOC_INFO _IOR(ALUMINOS_VK_IOC_MAGIC, 1, struct aluminos_vk_info)
#define ALUMINOS_VK_IOC_CALL _IOWR(ALUMINOS_VK_IOC_MAGIC, 2, struct aluminos_vk_call)
#define ALUMINOS_VK_IOC_HAS_PROC _IOWR(ALUMINOS_VK_IOC_MAGIC, 3, struct aluminos_vk_has_proc)

_Static_assert(ALUMINOS_VK_IOC_INFO == 0x80205601UL, "info ABI");
_Static_assert(ALUMINOS_VK_IOC_CALL == 0xc0805602UL, "call ABI");
_Static_assert(ALUMINOS_VK_IOC_HAS_PROC == 0xc0205603UL, "query ABI");
_Static_assert(offsetof(struct aluminos_vk_info, driver_id) == 24, "driver ID");
_Static_assert(offsetof(struct aluminos_vk_call, ret) == 112, "result");
_Static_assert(offsetof(struct aluminos_vk_call, op_id) == 124, "opcode");
_Static_assert(offsetof(struct aluminos_vk_has_proc, supported) == 20, "query result");

#endif
