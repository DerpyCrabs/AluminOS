// SPDX-License-Identifier: MIT
#pragma once
#include <AK/AtomicRefCounted.h>
#include <AK/NonnullRefPtr.h>
#include <AK/Atomic.h>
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
    static bool is_derpbird_chrome(URL::URL const& url)
    {
        return url.scheme() == "about"sv && url.serialize() == "about:derpbird"sv;
    }
    static bool is_desktop_document(URL::URL const& url)
    {
        return url.serialize(URL::ExcludeFragment::Yes).is_one_of(
            "resource://ladybird/desktop/index.html"sv,
            "resource://ladybird/desktop/group.html"sv,
            "resource://ladybird/desktop/context-menu.html"sv);
    }
    static ErrorOr<NonnullRefPtr<NativeDocumentBindings>> create_for_url(u64 view, Installer installer, URL::URL const& url)
    {
        if (!view || !installer || (!is_derpbird_chrome(url) && !is_desktop_document(url) && (url.scheme() != "https"sv || url.serialized_host().is_empty())))
            return Error::from_errno(EINVAL);
        return adopt_ref(*new NativeDocumentBindings(view, installer, url));
    }
    NonnullRefPtr<NativeDocumentBindings> for_recovered_document() const
    {
        return adopt_ref(*new NativeDocumentBindings(m_view, m_installer, m_url));
    }
    bool allows(URL::URL const& url) const { return url == m_url; }
    u64 view() const { return m_view; }
    bool install(JS::Realm& realm, JS::Object& global)
    {
        if (m_used.exchange(true)) return false;
        m_installer(realm, global, m_view);
        return true;
    }
private:
    NativeDocumentBindings(u64 view, Installer installer, URL::URL url) : m_view(view), m_installer(installer), m_url(move(url)) { }
    u64 m_view;
    Installer m_installer;
    URL::URL const m_url;
    Atomic<bool> m_used { false };
};
}
