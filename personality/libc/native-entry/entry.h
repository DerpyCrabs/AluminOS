#pragma once
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Call only after native memory/thread services, mlibc TLS/canary and image
 * constructors are ready. Returns 0 on success, 1 on UTF-8/allocation failure,
 * 2 on parse failure, 3 on unexpected parsed fields. No C++ ownership escapes.
 * This is an ordinary callable function, NOT a boot/reset entry point. */
uint32_t aluminos_native_entry_v1(void);
#ifdef __cplusplus
}
#endif
