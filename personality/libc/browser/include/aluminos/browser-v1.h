#ifndef ALUMINOS_BROWSER_V1_H
#define ALUMINOS_BROWSER_V1_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Native browser personality/service adapter ABI, not kernel POSIX. Except
 * enqueue, all entry points and completions run on the engine owner thread. Parent workers
 * enqueue typed owned callbacks; they never access JS/GC/non-atomic AK objects.
 * These declarations do not provide a runtime or a network implementation. */
typedef struct { const uint8_t *data; size_t size; } AluminosBrowserBytes;
typedef struct { AluminosBrowserBytes name, value; } AluminosBrowserHeader;
typedef struct { void *capture; void (*run)(void *); void (*destroy)(void *); } AluminosBrowserTask;
/* Always takes ownership. Must enqueue (never run or destroy inline). Eventually run
 * then destroy, or destroy without running during shutdown, exactly once.
 * destroy also runs on the owner thread. enqueue is thread-safe: other threads
 * may transfer captures but must never access them after the call. No byte serialization. */
void aluminos_browser_v1_enqueue(AluminosBrowserTask);
void aluminos_browser_v1_assert_owner_thread(void);
/* Delayed tasks obey the same ownership rule. Nonzero token; cancel consumes it
 * and destroys without running. All scheduling/cancellation is owner-thread-only. */
uint64_t aluminos_browser_v1_enqueue_after(uint64_t milliseconds, AluminosBrowserTask);
/* Exact relative interval, including sub-millisecond deadlines; same ownership. */
uint64_t aluminos_browser_v1_enqueue_after_ns(uint64_t nanoseconds, AluminosBrowserTask);
void aluminos_browser_v1_cancel_task(uint64_t);
/* Nested owner pump; returns normally on irreversible component quit. When no
 * callback/destructor is active, drains queued captures without running them.
 * After quit, callers must stop producers and pump once more before releasing
 * capture dependencies. No callback or caller stack is abandoned by this API. */
void aluminos_browser_v1_dispatch_one(void);
void aluminos_browser_v1_dispatch_ready(void);
/* Sets component quit and wakes the owner; returns, never terminates the owner.
 * View close, VM cleanup, and thread shutdown remain caller responsibilities. */
void aluminos_browser_v1_request_quit(void);
/* Owner-only query: exactly 0 or 1. Loops must check it rather than repeatedly
 * pumping after quit. Web spin_until has a separate explicit terminal boundary. */
uint32_t aluminos_browser_v1_quit_requested(void);
enum AluminosBrowserPixelFormat { ALUMINOS_BROWSER_BGRA8888 = 1 };
enum AluminosBrowserAlphaType { ALUMINOS_BROWSER_PREMULTIPLIED = 1 };
typedef struct {
    uint64_t view_id;
    const uint8_t *pixels;
    uint32_t width, height;
    size_t stride;
    uint32_t format, alpha_type; /* explicit native enums above, not Gfx/Rust layout */
    void *owner;
    void (*release_on_engine_thread)(void *);
} AluminosBrowserFrame;
/* Takes ownership of immutable pixel snapshot. Parent eventually releases on
 * the engine thread, including rejection/shutdown. No anonymous-buffer fd. */
void aluminos_browser_v1_present(AluminosBrowserFrame);
typedef struct {
    uint64_t id;
    AluminosBrowserBytes method, url, body;
    const AluminosBrowserHeader *headers;
    size_t header_count;
    uint32_t cache_mode; /* 0 default, 1 no-store, 2 reload, 3 no-cache,
                        * 4 force-cache, 5 only-if-cached (miss MUST fail). */
} AluminosBrowserRequest;
/* Start borrows every descriptor only during the call: backend copies data it
 * needs. Returns 0 when accepted; otherwise a typed error below. No callback
 * may run inline. Accepted requests receive exactly one terminal completion.
 * Cancellation suppresses delivery in the adapter, including already queued
 * events; backend must stop work and release its own captures. IDs never reuse. */
enum AluminosBrowserNetworkError { ALUMINOS_BROWSER_NETWORK_OK=0,
    ALUMINOS_BROWSER_NETWORK_DNS=1, ALUMINOS_BROWSER_NETWORK_CONNECT=2,
    ALUMINOS_BROWSER_NETWORK_TIMEOUT=3, ALUMINOS_BROWSER_NETWORK_TLS=4,
    ALUMINOS_BROWSER_NETWORK_CERTIFICATE=5, ALUMINOS_BROWSER_NETWORK_CANCELLED=6,
    ALUMINOS_BROWSER_NETWORK_UNSUPPORTED=7, ALUMINOS_BROWSER_NETWORK_OTHER=8,
    ALUMINOS_BROWSER_NETWORK_INCOMPLETE=9 };
uint32_t aluminos_browser_v1_request_start(const AluminosBrowserRequest *);
void aluminos_browser_v1_request_cancel(uint64_t);
/* Completions are exported by C++ and called by parent-owned tasks on the owner
 * thread. Payloads are borrowed for the call. Adapter consumes/copies before
 * return. In-order headers, chunks, terminal completion; late IDs are ignored.
 * TLS verification and HTTP decoding are backend responsibilities, never fake. */
void aluminos_browser_v1_response_headers(uint64_t, uint32_t, const AluminosBrowserHeader *, size_t);
void aluminos_browser_v1_response_chunk(uint64_t, AluminosBrowserBytes);
void aluminos_browser_v1_response_finish(uint64_t, uint32_t);
#ifdef __cplusplus
}
#endif
#endif
