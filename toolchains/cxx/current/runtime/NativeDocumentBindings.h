// SPDX-License-Identifier: MIT
#pragma once
#include <AK/AtomicRefCounted.h>
#include <AK/NonnullRefPtr.h>
#include <AK/ThreadID.h>
#include <LibURL/URL.h>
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
        return adopt_ref(*new NativeDocumentBindings(view, installer, URL::about_srcdoc()));
    }
    static ErrorOr<NonnullRefPtr<NativeDocumentBindings>> create_for_url(u64 view, Installer installer, URL::URL const& url)
    {
        if (!view || !installer || url.scheme() != "https"sv || url.serialized_host().is_empty())
            return Error::from_errno(EINVAL);
        return adopt_ref(*new NativeDocumentBindings(view, installer, url));
    }
    bool allows(URL::URL const& url) const { return url == m_url; }
    u64 view() const { return m_view; }
    bool install(JS::Realm& realm, JS::Object& global)
    {
        VERIFY(m_owner.is_current_thread());
        if (exchange(m_used, true)) return false;
        m_installer(realm, global, m_view);
        return true;
    }
private:
    NativeDocumentBindings(u64 view, Installer installer, URL::URL url) : m_view(view), m_installer(installer), m_url(move(url)) { }
    AK::ThreadID m_owner { AK::ThreadID::current() };
    u64 m_view;
    Installer m_installer;
    URL::URL const m_url;
    bool m_used { false };
};
}
