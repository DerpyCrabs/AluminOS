#pragma once
#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
/* All members are uint64_t, in this order. Read the target's compiled descriptor;
 * never copy host sizeof/offsets into the native scheduler. TP_TCB_OFFSET is the
 * upstream ABI adjustment, not a register value. See RUNTIME-ABI.md. */
struct aluminos_libc_tcb_layout_v1 {
    uint64_t abi_version, size, alignment, upstream_tp_tcb_offset;
    uint64_t self_pointer, dtv_size, dtv_pointers, tid, did_exit, stack_canary;
    uint64_t cancel_bits, local_keys, stack_size, stack_address, guard_size;
    uint64_t cxa_thread_exit_handlers, local_key_size, local_key_count;
};
extern const struct aluminos_libc_tcb_layout_v1 aluminos_libc_tcb_layout_v1;
/* Construct upstream Tcb and LocalKey objects in caller-owned aligned storage.
 * One static TLS module: dtv_storage[0]=NULL, [1]=tls_image. Does not copy the TLS
 * image, set TP, allocate, or publish readiness. Storage must be fresh/unshared.
 * local_keys_bytes >= local_key_size*local_key_count, 8-byte aligned on this ABI.
 * tcb_bytes >= descriptor.size, dtv_count >= 2. Secure canary must be nonzero.
 * Returns EINVAL without writes on invalid inputs. Never reuse a live TCB. */
int aluminos_libc_construct_tcb_v1(void *tcb_storage, size_t tcb_bytes,
    void *local_keys, size_t local_keys_bytes, void **dtv_storage, size_t dtv_count,
    void *tls_image, uintptr_t canary);
/* Native Clone must enter this function on its own schedulable stack; PrepareStack
 * preserves entry/argument/TCB. This sets TP through the native TcbSet import,
 * waits for parent TID publication, invokes the upstream thread function and
 * performs mlibc thread exit. It never returns to the native trampoline. */
__attribute__((noreturn)) void aluminos_libc_thread_enter_v1(void *entry, void *argument, void *tcb);
/* Early, single-threaded gate AFTER the initial TCB/TLS/TP are initialized and
 * BEFORE protected frames or libc constructors. Nonzero fresh secure canary.
 * Returns EINVAL on invalid state or repeated publication; never runs the
 * constructors or pretends to initialize TLS. get_current_tcb requires valid TP. */
int aluminos_libc_publish_initial_tls_v1(void *expected_tcb, uintptr_t canary);
/* Native image lifecycle: execute registered .fini_array callbacks in reverse
 * exactly once, at an explicit whole-image shutdown boundary. Not kernel exit. */
void aluminos_libc_v1_Fini(void);
#ifdef __cplusplus
}
#endif
