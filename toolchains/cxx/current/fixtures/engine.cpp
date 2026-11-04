// SPDX-License-Identifier: MIT
#include "EventLoop.h"
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <AK/ScopeGuard.h>
#include <LibGC/Root.h>
#include <LibGC/BlockAllocator.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibJS/Script.h>
#include <stdint.h>

#ifdef ALUMINOS_CURRENT_GRAPHICS
uint32_t current_graphics_probe();
#endif
#ifdef ALUMINOS_CURRENT_WEB
extern "C" uint32_t aluminos_current_wasm_probe();
#endif
#ifdef ALUMINOS_CURRENT_PAGE
uint32_t current_page_probe();
#endif

extern "C" uint32_t aluminos_native_entry_v1()
{
    install_probe_event_loop();
    {
    Core::EventLoop loop;
    bool timer_fired = false;
    auto timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(5), [&] { timer_fired = true; loop.quit(0); });
    timer->start();
    if (loop.exec() != 0 || !timer_fired) return 5;
    }
    Core::EventLoop loop;
    ScopeGuard stop_worker = [] { GC::BlockAllocator::shutdown_background_worker(); };
#ifdef ALUMINOS_CURRENT_GRAPHICS
    if (auto error = current_graphics_probe()) return error;
#endif
#ifdef ALUMINOS_CURRENT_WEB
    if (auto error = aluminos_current_wasm_probe()) return error;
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
#ifdef ALUMINOS_CURRENT_PAGE
    return current_page_probe();
#else
    return 0;
#endif
}
