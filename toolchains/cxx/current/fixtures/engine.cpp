// SPDX-License-Identifier: MIT
#include "EventLoop.h"
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <LibCore/ThreadEventQueue.h>
#include <AK/ScopeGuard.h>
#include <LibGC/Root.h>
#include <LibGC/BlockAllocator.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibJS/Script.h>
#include <stdint.h>
#include <stdio.h>
#include <errno.h>

#ifdef ALUMINOS_CURRENT_GRAPHICS
uint32_t current_graphics_probe();
#endif
#ifdef ALUMINOS_CURRENT_WEB
extern "C" uint32_t aluminos_current_wasm_probe();
uint32_t current_ipc_probe();
uint32_t current_component_probe();
uint32_t current_loader_probe();
#endif
#ifdef ALUMINOS_CURRENT_SERVICES
uint32_t current_process_probe();
uint32_t current_request_body_probe();
uint32_t current_request_service_probe();
uint32_t current_kernel_http_probe();
uint32_t current_webcontent_probe(bool dedicated);
uint32_t current_fonts_probe();
uint32_t current_resources_probe();
uint32_t current_native_display_list_probe();
uint32_t current_native_video_surface_probe();
uint32_t current_filesystem_probe();
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
uint32_t current_compositor_probe();
uint32_t current_images_probe();
uint32_t current_request_control_probe();
uint32_t current_browser_probe();
#endif
#endif
#ifdef ALUMINOS_CURRENT_PAGE
class NativeSkiaBackend;
uint32_t current_page_probe(NativeSkiaBackend* = nullptr);
#endif
#ifdef ALUMINOS_CURRENT_GPU_PAGE
bool current_gpu_page_verified();
#endif

extern "C" uint32_t aluminos_native_entry_v1()
{
    install_probe_event_loop();
    {
    Core::EventLoop loop;
    auto& queue = Core::ThreadEventQueue::current();
#ifdef ALUMINOS_CURRENT_GPU_PAGE
    if (queue.has_pending_events()) return 61;
#endif
    bool cancelled_called = false;
    unsigned released = 0;
    struct Capture {
        AK_ALLOC_WITH_KMALLOC;
        unsigned& released;
        ~Capture() { ++released; }
    };
    queue.deferred_invoke([capture = make<Capture>(released), &cancelled_called] { cancelled_called = true; });
    queue.discard_pending_events();
    if (cancelled_called || released != 1 || queue.has_pending_events()) return 62;
    // Regression: captures in an already-taken process() batch (both earlier
    // completed events and later pending events, including outer nested batches)
    // must be destroyed before discard_pending_events() returns, while the VM
    // they reference is still alive, and later batch events must never run.
    bool vm_alive = true;
    bool stale_ran = false;
    bool released_while_dead = false;
    unsigned batch_released = 0;
    struct VmCapture {
        AK_ALLOC_WITH_KMALLOC;
        bool const& vm_alive;
        bool& released_while_dead;
        unsigned& count;
        ~VmCapture()
        {
            if (!vm_alive) released_while_dead = true;
            ++count;
        }
    };
    queue.deferred_invoke([c = make<VmCapture>(vm_alive, released_while_dead, batch_released)] { });
    queue.deferred_invoke([&] {
        // Nested batch with its own teardown call.
        queue.deferred_invoke([&] {
            queue.discard_pending_events();
            vm_alive = false;
        });
        queue.deferred_invoke([c = make<VmCapture>(vm_alive, released_while_dead, batch_released), &stale_ran] {
            stale_ran = true;
        });
        queue.process();
    });
    queue.deferred_invoke([c = make<VmCapture>(vm_alive, released_while_dead, batch_released), &stale_ran] {
        stale_ran = true;
    });
    queue.process();
    if (stale_ran || released_while_dead || batch_released != 3 || queue.has_pending_events()) return 63;
    bool timer_fired = false;
    auto timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(5), [&] { timer_fired = true; loop.quit(0); });
    timer->start();
    if (loop.exec() != 0 || !timer_fired) return 5;
    }
    Core::EventLoop loop;
    ScopeGuard stop_worker = [] { GC::BlockAllocator::shutdown_background_worker(); };
#ifdef ALUMINOS_CURRENT_SERVICES
    if (auto error = current_resources_probe()) { fprintf(stderr, "current-resources: failure=%u\n", error); return error; }
    if (auto error = current_native_display_list_probe()) return error;
    if (auto error = current_native_video_surface_probe()) return error;
#endif
#ifdef ALUMINOS_CURRENT_GRAPHICS
    if (auto error = current_graphics_probe()) return error;
#endif
#ifdef ALUMINOS_CURRENT_WEB
    if (auto error = aluminos_current_wasm_probe()) return error;
    if (auto error = current_ipc_probe()) return error;
    if (auto error = current_component_probe()) return error;
    for (unsigned lifetime = 0; lifetime < 2; ++lifetime)
        if (auto error = current_loader_probe()) return error;
#endif
#ifdef ALUMINOS_CURRENT_SERVICES
    if (auto error = current_process_probe()) return error;
    if (auto error = current_request_body_probe()) return error;
    if (auto error = current_request_service_probe()) return error;
    if (auto error = current_kernel_http_probe()) return error;
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
    if (auto error = current_request_control_probe()) return error;
#endif
    if (auto error = current_filesystem_probe()) { fprintf(stderr, "current-filesystem: failure=%u errno=%d\n", error, errno); return error; }
    if (auto error = current_fonts_probe()) { fprintf(stderr, "current-fonts: failure=%u errno=%d\n", error, errno); return error; }
    for (unsigned lifetime = 0; lifetime < 4; ++lifetime)
        if (auto error = current_webcontent_probe(lifetime % 2 == 1)) return error;
#endif
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
    if (auto error = current_compositor_probe()) return error;
    if (auto error = current_images_probe()) return error;
    if (auto error = current_browser_probe()) return error;
#endif
    auto run_js = []() -> uint32_t {
    auto vm = JS::VM::create();
    auto initialized = JS::Realm::initialize_host_defined_realm(*vm, nullptr, nullptr);
    if (initialized.is_error()) return 1;
    auto context = initialized.release_value();
    ScopeGuard pop_context = [&] { vm->pop_execution_context(); };
    auto parsed = JS::Script::parse(u"(() => { const b = new ArrayBuffer(8192, {maxByteLength: 16384}); new Uint8Array(b)[0] = 73; b.resize(4096); b.resize(8192); if (new Uint8Array(b)[0] !== 73 || new Uint8Array(b)[4096] !== 0) return -1; if (new Intl.NumberFormat('en-US').format(12345.5) !== '12,345.5') return -2; return [1,2,3].map(x => x * 7).reduce((a,b) => a+b, 0); })()"sv,
        *context->realm, "native-current-js"sv);
    if (parsed.is_error()) return 2;
    GC::Root script { parsed.release_value() };
    auto result = vm->run(*script);
    if (result.is_error()) return 3;
    auto value = result.release_value();
    return value.is_number() && value.as_double() == 42 ? 0 : 4;
    };
    if (auto error = run_js()) return error;
#ifdef ALUMINOS_CURRENT_GPU_PAGE
    // The page ran while the native scene's VkDevice was alive. A CPU-only
    // invocation of this package must fail instead of silently skipping it.
    return current_gpu_page_verified() ? 0 : 56;
#elif defined(ALUMINOS_CURRENT_PAGE)
    return current_page_probe();
#else
    return 0;
#endif
}
