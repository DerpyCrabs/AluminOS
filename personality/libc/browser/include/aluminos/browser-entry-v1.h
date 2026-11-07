#ifndef ALUMINOS_CURRENT_BROWSER_ENTRY_V1_H
#define ALUMINOS_CURRENT_BROWSER_ENTRY_V1_H
#include <stddef.h>
#include <stdint.h>
#include <aluminos/interaction-v1.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Current BrowserOwner entry ABI. Calls belong to the owner thread after
 * native services/TLS/constructors are ready. Success submits navigation;
 * it does not assert that a page has loaded or rendered. Numeric status values
 * are shared with the native Rust entry adapter. */
enum AluminosBrowserEntryStatus {
    ALUMINOS_BROWSER_ENTRY_OK = 0, ALUMINOS_BROWSER_ENTRY_ARGUMENT = 1,
    ALUMINOS_BROWSER_ENTRY_STATE = 2, ALUMINOS_BROWSER_ENTRY_RESOURCE = 3,
    ALUMINOS_BROWSER_ENTRY_FONT = 4, ALUMINOS_BROWSER_ENTRY_PALETTE = 5,
    ALUMINOS_BROWSER_ENTRY_ENGINE = 6, ALUMINOS_BROWSER_ENTRY_QUEUE_FULL = 7,
    ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR = 8
};
uint32_t aluminos_browser_entry_v1_start(const uint8_t *, size_t, uint32_t, uint32_t, uint64_t);
uint32_t aluminos_browser_entry_v1_navigate(const uint8_t *, size_t);
uint32_t aluminos_browser_entry_v1_resize(uint32_t, uint32_t);
/* At most 64 owner dispatches; not a wall-clock deadline. */
uint32_t aluminos_browser_entry_v1_pump(uint32_t);
uint32_t aluminos_browser_entry_v1_status(void);
/* Stops frontend services; the caller still owns native component retirement. */
uint32_t aluminos_browser_entry_v1_close(void);
uint32_t aluminos_browser_entry_v1_key(uint32_t, uint32_t, uint32_t, uint32_t, uint32_t);
uint32_t aluminos_browser_entry_v1_pointer(uint32_t, int32_t, int32_t, uint32_t, uint32_t, uint32_t, int32_t, int32_t);
uint32_t aluminos_browser_entry_v1_interaction_focus(uint32_t);
uint32_t aluminos_browser_entry_v1_interaction_key(AluminosInteractionKeyEvent);
uint32_t aluminos_browser_entry_v1_interaction_snapshot(AluminosInteractionFrontendState *);
#ifdef __cplusplus
}
#endif
#endif
