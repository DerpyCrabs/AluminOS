// SPDX-License-Identifier: MIT
#include "NativeScriptWatchdog.h"
#include "NativeShellDocuments.h"
#include "../runtime/NativeDocumentBindings.h"
#include <LibCore/EventLoop.h>
#include <LibJS/Runtime/HostObject.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/Page/Page.h>
#include <errno.h>

extern "C" u64 aluminos_script_clock_acquire();
extern "C" u64 aluminos_script_clock_read(u64);
extern "C" void aluminos_script_clock_release(u64);

namespace AluminOS {
static constexpr u64 script_budget_ns = 100'000'000;

static timespec next_sample(u64 remaining)
{
    timespec deadline {};
    VERIFY(clock_gettime(CLOCK_MONOTONIC, &deadline) == 0);
    deadline.tv_nsec += max<u64>(remaining, 1'000'000);
    if (deadline.tv_nsec >= 1'000'000'000) {
        ++deadline.tv_sec;
        deadline.tv_nsec -= 1'000'000'000;
    }
    return deadline;
}

static thread_local NativeScriptWatchdog* s_watchdog;

NativeScriptWatchdog::NativeScriptWatchdog(JS::VM& vm)
    : m_vm(vm)
    , m_cpu_clock(aluminos_script_clock_acquire())
{
    VERIFY(!s_watchdog);
    pthread_condattr_t attr;
    VERIFY(pthread_condattr_init(&attr) == 0);
    VERIFY(pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) == 0);
    VERIFY(pthread_cond_init(&m_changed, &attr) == 0);
    VERIFY(pthread_condattr_destroy(&attr) == 0);
    VERIFY(pthread_create(&m_thread, nullptr, [](void* self) -> void* {
        static_cast<NativeScriptWatchdog*>(self)->monitor();
        return nullptr;
    }, this) == 0);
    s_watchdog = this;
    Web::HTML::set_native_script_observer([](Web::DOM::Document* document, bool entering) {
        if (entering)
            s_watchdog->enter(document);
        else
            s_watchdog->leave();
    });
}

void NativeScriptWatchdog::enter(Web::DOM::Document* document)
{
    ++m_depth;
    if (m_document || !document || NativeShellDocuments::current().is_trusted_shell(*document))
        return;
    if (NativeDocumentBindings::is_derpbird_chrome(document->url())
        && document->is_fully_active() && document->page().client().owns_web_ui_document(*document))
        return;
    m_account_depth = m_depth;
    m_allocation_start = m_vm.heap().total_allocated_bytes();
    m_document = GC::make_root(*document);
    GC::NativeStorageBudget::set_active(&document->page().native_storage_budget());
    pthread_mutex_lock(&m_mutex);
    m_cpu_start = aluminos_script_clock_read(m_cpu_clock);
    m_deadline = next_sample(script_budget_ns);
    m_armed = true;
    pthread_cond_signal(&m_changed);
    pthread_mutex_unlock(&m_mutex);
}

void NativeScriptWatchdog::monitor()
{
    pthread_mutex_lock(&m_mutex);
    while (!m_stopping) {
        if (!m_armed) {
            pthread_cond_wait(&m_changed, &m_mutex);
            continue;
        }
        auto deadline = m_deadline;
        auto status = pthread_cond_timedwait(&m_changed, &m_mutex, &deadline);
        VERIFY(status == 0 || status == ETIMEDOUT);
        if (status == ETIMEDOUT && m_armed && deadline.tv_sec == m_deadline.tv_sec
            && deadline.tv_nsec == m_deadline.tv_nsec) {
            auto consumed = aluminos_script_clock_read(m_cpu_clock) - m_cpu_start;
            if (consumed < script_budget_ns) {
                m_deadline = next_sample(script_budget_ns - consumed);
                continue;
            }
            m_interrupted = true;
            m_armed = false;
            m_vm.interrupt_native_script();
        }
    }
    pthread_mutex_unlock(&m_mutex);
}

void NativeScriptWatchdog::leave()
{
    VERIFY(m_depth);
    if (m_depth-- != m_account_depth || !m_document)
        return;
    pthread_mutex_lock(&m_mutex);
    m_armed = false;
    bool interrupted = exchange(m_interrupted, false);
    pthread_cond_signal(&m_changed);
    pthread_mutex_unlock(&m_mutex);
    m_account_depth = 0;
    auto document = move(m_document);
    GC::NativeStorageBudget::set_active(nullptr);
    if (interrupted)
        m_vm.resume_after_native_script();
    else if (!document->page().native_storage_budget().exceeded()) {
        auto allocated = m_vm.heap().total_allocated_bytes() - m_allocation_start;
        if (document->page().native_storage_budget().should_measure_live_objects(allocated)) {
            Core::deferred_invoke([document = move(document)] {
                if (!document->is_fully_active() || !document->window())
                    return;
                auto bytes = document->heap().live_bytes_matching([&](GC::Cell& cell) {
                    if (cell.cell_kind() != GC::CellKind::Object)
                        return false;
                    auto& realm = reinterpret_cast<JS::Object&>(cell).shape().realm();
                    auto& global = realm.global_object();
                    Web::HTML::Window* window = nullptr;
                    if (global.is_platform_object() && JS::HostObject::is_engine_class_of(global)) {
                        auto wrappable = static_cast<JS::HostObject const&>(global).wrappable();
                        if (wrappable && GC::cell_was_allocated_from(*wrappable, Web::HTML::Window::cell_allocator))
                            window = static_cast<Web::HTML::Window*>(wrappable.ptr());
                    }
                    return window && &window->associated_document().page() == &document->page();
                });
                document->page().native_storage_budget().measured_live_objects(bytes);
                if (bytes > GC::NativeStorageBudget::limit) {
                    dbgln("AluminOS: discarding document={} live-object bytes={}", document->id(), bytes);
                    document->page().discard();
                }
            });
        }
        return;
    }
    dbgln("AluminOS: discarding document={} script-timeout={} storage-quota={}", document->id(), interrupted, document->page().native_storage_budget().exceeded());
    Core::deferred_invoke([document = move(document)] {
        if (document->is_fully_active())
            document->page().discard();
    });
}

NativeScriptWatchdog::~NativeScriptWatchdog()
{
    VERIFY(!m_depth && s_watchdog == this);
    Web::HTML::set_native_script_observer(nullptr);
    s_watchdog = nullptr;
    pthread_mutex_lock(&m_mutex);
    m_stopping = true;
    pthread_cond_signal(&m_changed);
    pthread_mutex_unlock(&m_mutex);
    VERIFY(pthread_join(m_thread, nullptr) == 0);
    aluminos_script_clock_release(m_cpu_clock);
    pthread_cond_destroy(&m_changed);
    pthread_mutex_destroy(&m_mutex);
}
}
