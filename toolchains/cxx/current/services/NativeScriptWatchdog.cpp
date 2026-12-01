// SPDX-License-Identifier: MIT
#include "NativeScriptWatchdog.h"
#include "NativeShellDocuments.h"
#include <LibCore/EventLoop.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/Page/Page.h>
#include <errno.h>

namespace AluminOS {
static thread_local NativeScriptWatchdog* s_watchdog;

NativeScriptWatchdog::NativeScriptWatchdog(JS::VM& vm)
    : m_vm(vm)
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
    m_account_depth = m_depth;
    m_allocation_start = m_vm.heap().total_allocated_bytes();
    m_document = GC::make_root(*document);
    GC::NativeStorageBudget::set_active(&document->page().native_storage_budget());
    pthread_mutex_lock(&m_mutex);
    VERIFY(clock_gettime(CLOCK_MONOTONIC, &m_deadline) == 0);
    m_deadline.tv_nsec += 100'000'000;
    if (m_deadline.tv_nsec >= 1'000'000'000) {
        ++m_deadline.tv_sec;
        m_deadline.tv_nsec -= 1'000'000'000;
    }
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
                    auto* window = Web::HTML::window_from_global_object(realm.global_object());
                    return window && &window->associated_document().page() == &document->page();
                });
                document->page().native_storage_budget().measured_live_objects(bytes);
                if (bytes > GC::NativeStorageBudget::limit)
                    document->page().discard();
            });
        }
        return;
    }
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
    pthread_cond_destroy(&m_changed);
    pthread_mutex_destroy(&m_mutex);
}
}
