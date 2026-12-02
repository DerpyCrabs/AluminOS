// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Noncopyable.h>
#include <LibGC/Root.h>
#include <pthread.h>
#include <time.h>

namespace JS { class VM; }
namespace Web::DOM { class Document; }

namespace AluminOS {
class NativeScriptWatchdog {
    AK_MAKE_NONCOPYABLE(NativeScriptWatchdog);
    AK_MAKE_NONMOVABLE(NativeScriptWatchdog);
public:
    AK_ALLOC_WITH_KMALLOC;
    explicit NativeScriptWatchdog(JS::VM&);
    ~NativeScriptWatchdog();

private:
    void enter(Web::DOM::Document*);
    void leave();
    void monitor();

    JS::VM& m_vm;
    u64 m_cpu_clock;
    u64 m_cpu_start { 0 };
    // The WebContent owner alone accesses the document and nesting depth.
    GC::Root<Web::DOM::Document> m_document;
    unsigned m_depth { 0 };
    u64 m_allocation_start { 0 };
    unsigned m_account_depth { 0 };

    pthread_t m_thread {};
    pthread_mutex_t m_mutex = PTHREAD_MUTEX_INITIALIZER;
    pthread_cond_t m_changed {};
    timespec m_deadline {};
    bool m_armed { false };
    bool m_interrupted { false };
    bool m_stopping { false };
};
}
