#ifndef ALUMINOS_SURFACE_V1_H
#define ALUMINOS_SURFACE_V1_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* In-process native CPU surfaces: no fd, IPC, pixel serialization or foreign
 * destructor in the compositor. BGRA8 premultiplied, stride in bytes.
 * create and begin grant exclusive pixel access to the calling cooperative task.
 * Before finish, all raster work must complete and all temporary wrappers must
 * stop accessing pixels. No pointer may be dereferenced after finish. A fresh
 * pointer is issued on each begin. Metadata-only producer wrappers may retain
 * the address as an opaque identity until release; they must never rasterize.
 * Native retained readers prevent the next begin. Publication runs on the UI
 * owner. Other calls require the authenticated native cooperative context.
 * Violations terminate the component; this ABI is for trusted native adapters.
 */
typedef struct {
    uint64_t handle;
    uint8_t* pixels;
    uint32_t width, height;
    size_t stride;
} AluminosSurfaceWriteView;
/* On rejected geometry, stale view, or insufficient memory, create returns
 * an all-zero view. Only bind or write a surface with a nonzero handle. */
AluminosSurfaceWriteView aluminos_surface_v1_create(uint64_t view, uint32_t width, uint32_t height);
/* Bind an immutable, unique producer identity; never dereferenced by the OS. */
void aluminos_surface_v1_bind(uint64_t handle, uintptr_t producer);
AluminosSurfaceWriteView aluminos_surface_v1_begin(uintptr_t producer);
void aluminos_surface_v1_finish(uint64_t handle);
void aluminos_surface_v1_release(uint64_t handle);
/* address identifies a registered surface; it is not imported/read as a pointer. */
void aluminos_surface_v1_present(uint64_t view, uintptr_t address);
#ifdef __cplusplus
}
#endif
#endif
