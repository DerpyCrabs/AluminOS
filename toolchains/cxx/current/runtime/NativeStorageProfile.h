// SPDX-License-Identifier: MIT
#pragma once
#include <AK/RefCounted.h>
#include <AK/ThreadID.h>
#include <LibWebView/CookieJar.h>
#include <LibWebView/StorageJar.h>
namespace AluminOS {
// Frontend-owned storage, shared by the pages of one native application. This
// does not configure HTTP clients: those need an explicit matching cookie route.
class NativeStorageProfile final : public RefCounted<NativeStorageProfile> {
public:
    static NonnullRefPtr<NativeStorageProfile> create() { return adopt_ref(*new NativeStorageProfile); }
    ~NativeStorageProfile() { VERIFY(m_owner.is_current_thread()); }
    u64 id() const { VERIFY(m_owner.is_current_thread()); return m_id; }
    WebView::CookieJar& cookies() const { VERIFY(m_owner.is_current_thread()); return *m_cookies; }
    WebView::StorageJar& local_storage() const { VERIFY(m_owner.is_current_thread()); return *m_local_storage; }
private:
    NativeStorageProfile()
    {
        // Profiles are created on the one frontend owner thread.
        static u64 next_id = 1;
        VERIFY(next_id);
        m_id = next_id++;
    }
    u64 m_id;
    AK::ThreadID m_owner { AK::ThreadID::current() };
    NonnullOwnPtr<WebView::CookieJar> m_cookies { WebView::CookieJar::create() };
    NonnullOwnPtr<WebView::StorageJar> m_local_storage { WebView::StorageJar::create() };
};
}
