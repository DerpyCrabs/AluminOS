// SPDX-License-Identifier: MIT
#pragma once
#include <AK/AtomicRefCounted.h>
#include <AK/NonnullRefPtr.h>
#include <AK/ThreadID.h>
namespace JS { class Realm; class Object; }
namespace AluminOS {
// Created by the embedding on the Web/OS owner and transferred as a typed native
// capability. The installer has component lifetime and executes at most once.
class NativeDocumentBindings final : public AtomicRefCounted<NativeDocumentBindings> {
public:
    using Installer = void (*)(JS::Realm&, JS::Object&, u64 view);
    static NonnullRefPtr<NativeDocumentBindings> create(u64 view, Installer installer)
    {
        VERIFY(view && installer);
        return adopt_ref(*new NativeDocumentBindings(view, installer));
    }
    u64 view() const { return m_view; }
    bool install(JS::Realm& realm, JS::Object& global)
    {
        VERIFY(m_owner.is_current_thread());
        if (exchange(m_used, true)) return false;
        m_installer(realm, global, m_view);
        return true;
    }
private:
    NativeDocumentBindings(u64 view, Installer installer) : m_view(view), m_installer(installer) { }
    AK::ThreadID m_owner { AK::ThreadID::current() };
    u64 m_view;
    Installer m_installer;
    bool m_used { false };
};
}
