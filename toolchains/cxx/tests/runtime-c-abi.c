#include <aluminos/runtime-v1.h>
#include <aluminos/startup-v1.h>
_Static_assert(sizeof(bool) == 1 && sizeof(size_t) == 8, "native C ABI widths");
_Static_assert(sizeof(pid_t) == 4 && sizeof(off_t) == 8, "personality C ABI widths");
_Static_assert(sizeof(struct aluminos_libc_tcb_layout_v1) == 18 * 8, "layout ABI v1");
_Static_assert(offsetof(struct aluminos_libc_tcb_layout_v1, local_key_count) == 17 * 8, "layout order");
#if defined(__linux__) || !defined(__aluminos__)
#error Wrong target OS
#endif
