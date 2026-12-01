// SPDX-License-Identifier: MIT
#pragma once
#include <AK/RefCounted.h>
#include <LibDatabase/Database.h>
#include <LibCore/Directory.h>
#include <AK/ThreadID.h>
#include <LibWebView/CookieJar.h>
#include <LibWebView/BrowsingSession.h>
#include <LibWebView/HSTSStore.h>
#include <LibWebView/StorageJar.h>
#include <LibWebView/WebUI/DerpBirdCredentialStore.h>
#include <LibWebView/WebUI/DerpBirdValueStore.h>
namespace AluminOS {
// Frontend-owned storage, shared by the pages of one native application. This
// session is also the cookie/HSTS authority of its dedicated HTTP client.
class NativeStorageProfile final : public RefCounted<NativeStorageProfile> {
public:
    static NonnullRefPtr<NativeStorageProfile> create_transient()
    {
        auto profile = adopt_ref(*new NativeStorageProfile);
        profile->m_session->cookie_jar = WebView::CookieJar::create();
        profile->m_session->storage_jar = WebView::StorageJar::create();
        profile->m_session->hsts_store = WebView::HSTSStore::create();
        return profile;
    }
    // The OS supplies the directory; document URLs never choose filesystem paths.
    // Failure is returned to the application, never replaced by transient jars.
    static ErrorOr<NonnullRefPtr<NativeStorageProfile>> create_persistent(ByteString const& directory)
    {
        if (!directory.starts_with('/') || directory.contains('\0')) return Error::from_errno(EINVAL);
        auto folder = TRY(Core::Directory::create(directory, Core::Directory::CreateDirectories::Yes, 0700));
        auto stat = TRY(folder.stat());
        if ((stat.st_mode & 0777) != 0700) return Error::from_errno(EACCES);
        using DB = Database::Database;
        auto database = TRY(DB::create(directory, "Storage"sv, DB::Options {
            .journal_mode = DB::JournalMode::Delete,
            .synchronous = DB::Synchronous::Extra,
        }));
        if (database->options().journal_mode != DB::JournalMode::Delete) return Error::from_errno(ENOTSUP);
        using Migration = ErrorOr<Database::MigrationOutcome> (*)(DB&, Database::MigrationMode);
        Migration migrations[] = { &WebView::CookieJar::migrate_schema, &WebView::StorageJar::migrate_schema, &WebView::HSTSStore::migrate_schema };
        // Preflight every store before any schema upgrade. A too-new schema or
        // failed migration prevents publication of the entire profile.
        for (auto mode : { Database::MigrationMode::CheckOnly, Database::MigrationMode::Apply }) {
            for (auto migrate : migrations) {
                if (TRY(migrate(*database, mode)) != Database::MigrationOutcome::Success)
                    return Error::from_errno(ENOTSUP);
            }
        }
        auto cookies = TRY(WebView::CookieJar::create(*database));
        auto storage = TRY(WebView::StorageJar::create(*database));
        auto hsts = TRY(WebView::HSTSStore::create(*database));
        auto profile = adopt_ref(*new NativeStorageProfile);
        // The credential journal sets connection-wide durability pragmas.
        // Keep those settings independent of the cookie and DOM storage jars.
        auto webui = TRY(DB::create(directory, "DerpBird"sv, DB::Options {
            .journal_mode = DB::JournalMode::Delete,
            .synchronous = DB::Synchronous::Extra,
        }));
        profile->m_values = TRY(WebView::DerpBirdValueStore::create(webui));
        profile->m_credentials = TRY(WebView::DerpBirdCredentialStore::create(webui));
        TRY(profile->m_credentials->recover_pending());
        profile->m_session->cookie_jar = move(cookies);
        profile->m_session->storage_jar = move(storage);
        profile->m_session->hsts_store = move(hsts);
        return profile;
    }
    ~NativeStorageProfile() { VERIFY(m_owner.is_current_thread()); }
    u64 id() const { VERIFY(m_owner.is_current_thread()); return m_id; }
    WebView::CookieJar& cookies() const { VERIFY(m_owner.is_current_thread()); return *m_session->cookie_jar; }
    WebView::StorageJar& local_storage() const { VERIFY(m_owner.is_current_thread()); return *m_session->storage_jar; }
    WebView::DerpBirdValueStore* values() const { VERIFY(m_owner.is_current_thread()); return m_values.ptr(); }
    WebView::DerpBirdCredentialStore* credentials() const { VERIFY(m_owner.is_current_thread()); return m_credentials.ptr(); }
    WebView::BrowsingSession& session() const { VERIFY(m_owner.is_current_thread()); return *m_session; }
private:
    NativeStorageProfile()
    {
        // Profiles are created on the one frontend owner thread.
        static u64 next_id = 1;
        VERIFY(next_id);
        m_id = next_id++;
    }
    OwnPtr<WebView::DerpBirdValueStore> m_values;
    OwnPtr<WebView::DerpBirdCredentialStore> m_credentials;
    u64 m_id;
    AK::ThreadID m_owner { AK::ThreadID::current() };
    NonnullRefPtr<WebView::BrowsingSession> m_session { WebView::BrowsingSession::create(WebView::IsPrivate::No) };
};
}
