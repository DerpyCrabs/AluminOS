// SPDX-License-Identifier: MIT
#pragma once
#include <AK/RefCounted.h>
#include <AK/ThreadID.h>
#include <LibWebView/CookieJar.h>
#include <LibWebView/BrowsingSession.h>
#include <LibWebView/HSTSStore.h>
#include <LibWebView/StorageJar.h>
namespace AluminOS {
// Frontend-owned storage, shared by the pages of one native application. This
// session is also the cookie/HSTS authority of its dedicated HTTP client.
class NativeStorageProfile final : public RefCounted<NativeStorageProfile> {
public:
    static NonnullRefPtr<NativeStorageProfile> create() { return adopt_ref(*new NativeStorageProfile); }
    ~NativeStorageProfile() { VERIFY(m_owner.is_current_thread()); }
    u64 id() const { VERIFY(m_owner.is_current_thread()); return m_id; }
    WebView::CookieJar& cookies() const { VERIFY(m_owner.is_current_thread()); return *m_session->cookie_jar; }
    WebView::StorageJar& local_storage() const { VERIFY(m_owner.is_current_thread()); return *m_session->storage_jar; }
    WebView::BrowsingSession& session() const { VERIFY(m_owner.is_current_thread()); return *m_session; }
private:
    NativeStorageProfile()
    {
        // Profiles are created on the one frontend owner thread.
        static u64 next_id = 1;
        VERIFY(next_id);
        m_id = next_id++;
        m_session->cookie_jar = WebView::CookieJar::create();
        m_session->storage_jar = WebView::StorageJar::create();
        m_session->hsts_store = WebView::HSTSStore::create();
    }
    u64 m_id;
    AK::ThreadID m_owner { AK::ThreadID::current() };
    NonnullRefPtr<WebView::BrowsingSession> m_session { WebView::BrowsingSession::create(WebView::IsPrivate::No) };
};
}
