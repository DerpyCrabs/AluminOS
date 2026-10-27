#ifndef ALUMINOS_BROWSER_ENTRY_V1_H
#define ALUMINOS_BROWSER_ENTRY_V1_H
#include <stdint.h>
#include <stddef.h>
#include <aluminos/interaction-v1.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Owner thread only, outside callbacks; native libc/TLS/constructors already live.
 * Single attempt/lifetime. /res must match resources.lock.json, backed by native
 * file/mapping services. URL borrowed for call, UTF-8 HTTPS, 1..8192 bytes.
 * OK means navigation submitted, never page loaded/rendered/network success. */
enum AluminosBrowserEntryStatus {
    ALUMINOS_BROWSER_ENTRY_OK = 0, ALUMINOS_BROWSER_ENTRY_ARGUMENT = 1,
    ALUMINOS_BROWSER_ENTRY_STATE = 2, ALUMINOS_BROWSER_ENTRY_RESOURCE = 3,
    ALUMINOS_BROWSER_ENTRY_FONT = 4, ALUMINOS_BROWSER_ENTRY_PALETTE = 5,
    ALUMINOS_BROWSER_ENTRY_ENGINE = 6, ALUMINOS_BROWSER_ENTRY_QUEUE_FULL = 7,
    ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR = 8
};
uint32_t aluminos_browser_entry_v1_start(const uint8_t *url, size_t length, uint32_t width, uint32_t height, uint64_t view_id);
uint32_t aluminos_browser_entry_v1_navigate(const uint8_t *url, size_t length);
uint32_t aluminos_browser_entry_v1_resize(uint32_t width, uint32_t height);
/* Up to 64 native dispatches. Each dispatch may wait: count bound, NOT deadline.
 * Stops on component quit and returns STATE; parent can query quit_requested.
 * A zero count does not drain. Stop producers and dispatch once more before
 * releasing capture dependencies. Parent may use its queue. Never recurse. */
uint32_t aluminos_browser_entry_v1_pump(uint32_t count);
/* Maximum 256 pending inputs. Key is pinned upstream KeyCode, checked against
 * its enumerated values; modifiers bits: Alt=1 Ctrl=2 Shift=4 Super=8 Keypad=16.
 * Use interaction_key for system text/composition; do not also send its text
 * through this legacy key path. Unicode scalar 0 means no text. */
uint32_t aluminos_browser_entry_v1_key(uint32_t down, uint32_t key, uint32_t modifiers, uint32_t scalar, uint32_t repeat);
/* kind: down=0 up=1 move=2 leave=3 wheel=4 doubleclick=5.
 * buttons bits: primary=1 secondary=2 middle=4 back=8 forward=16.
 * Coordinates device pixels, wheel deltas signed upstream units. */
uint32_t aluminos_browser_entry_v1_pointer(uint32_t kind, int32_t x, int32_t y, uint32_t button, uint32_t buttons, uint32_t modifiers, int32_t wheel_x, int32_t wheel_y);
/* Owner-only, nonrecursive observation between event dispatches. Caller supplies
 * authentic writable output[capacity] and written, disjoint for the whole call.
 * capacity <= 1 MiB; null output allowed only at zero capacity. No pointer is
 * retained; UTF-8 JSON is copied without a trailing NUL. kind0 observes actual
 * title/URL/readiness; kind1 exports completed upstream Speedometer metrics.
 * Returns 0=written, 1=pending, 2=engine/error, 3=invalid arguments, 4=oversize.
 * written is zero on pending/error, required byte length on oversize. This bounds
 * exported bytes, not intermediate JS allocation. Never invoke from callbacks.
 */
uint32_t aluminos_browser_entry_v1_observe(uint32_t kind, uint8_t *output, size_t capacity, size_t *written);
uint32_t aluminos_browser_entry_v1_status(void);
/* Closes view and drops genuine GC root; not VM/thread/service shutdown.
 * Parent must still drain/cancel owned tasks and release presented frames. */
uint32_t aluminos_browser_entry_v1_close(void);
/* Owner-only synchronous system Interaction. No queued edit batches. Key OK
 * means consumed; PASSTHROUGH requires original non-text browser key handling
 * (notably Enter/Tab after committing composition). Pump pending browser input
 * before calling; BUSY is retry-after-pump, not permission to drop a key.
 * Call cancel before explicit caret movement; pointer/legacy key wrappers do so.
 * Snapshot preedit has an owned release callback. Snapshot after every pump to
 * refresh focus/caret/overlay, including script-driven changes. */
/* Parent deactivates this frontend BEFORE handing system focus to another
 * window/client, and activates it on return. This does not change DOM focus. */
uint32_t aluminos_browser_entry_v1_interaction_focus(uint32_t active);
uint32_t aluminos_browser_entry_v1_interaction_sync(void);
uint32_t aluminos_browser_entry_v1_interaction_key(AluminosInteractionKeyEvent);
uint32_t aluminos_browser_entry_v1_interaction_command(uint32_t command);
uint32_t aluminos_browser_entry_v1_interaction_commit(void);
uint32_t aluminos_browser_entry_v1_interaction_cancel(void);
uint32_t aluminos_browser_entry_v1_interaction_undo(uint32_t redo);
uint32_t aluminos_browser_entry_v1_interaction_snapshot(AluminosInteractionFrontendState *out);
#ifdef __cplusplus
}
#endif
#endif
