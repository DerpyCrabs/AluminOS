#ifndef ALUMINOS_LIBC_NATIVE_H
#define ALUMINOS_LIBC_NATIVE_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Personality C FFI, not kernel/native service entry points.
 * Entropy/stack wrappers call runtime-v1.h; path is implemented by the
 * personality adapter above typed native services. See RUNTIME-ABI.md.
 * Return zero on success, otherwise a positive mlibc errno value.
 * Entropy: fill the entire buffer with cryptographically secure random bytes.
 * Stack: report the current executor thread's usable stack base and byte length;
 * guard pages are excluded. Both outputs are valid only on success.
 */
int aluminos_libc_getentropy(void *buffer, size_t length);
int aluminos_libc_stack_bounds(void **base, size_t *length);
/* Capacity of a live allocation from this personality; null has capacity zero. */
size_t aluminos_libc_allocation_size(void const *pointer);
int aluminos_libc_file_size(int descriptor, uint64_t *output);
int aluminos_libc_thread_create(size_t stack, void *(*entry)(void *), void *argument, void **output);
/* Current component image resource path, NUL-terminated on success.
 * Return ENAMETOOLONG rather than truncating; no /proc or Unix PID lookup. */
int aluminos_libc_executable_path(char *buffer, size_t capacity);
#ifdef __cplusplus
}
#endif
#endif
