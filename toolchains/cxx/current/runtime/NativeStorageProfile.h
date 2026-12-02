// SPDX-License-Identifier: MIT
#pragma once
#include "NativeCredentialSecrets.h"
#include <AK/RefCounted.h>
#include <AK/JsonObject.h>
#include <AK/JsonArray.h>
#include <LibHTTP/Proxy.h>
#include <LibDatabase/Database.h>
#include <LibCore/Directory.h>
#include <AK/ThreadID.h>
#include <LibWebView/CookieJar.h>
#include <LibWebView/BrowsingSession.h>
#include <LibWebView/HSTSStore.h>
#include <LibWebView/HistoryStore.h>
#include <LibWebView/StorageJar.h>
#include <LibWebView/WebUI/DerpBirdCredentialStore.h>
#include <LibWebView/WebUI/DerpBirdValueStore.h>
namespace AluminOS {
// Frontend-owned storage, shared by the pages of one native application. This
// session is also the cookie/HSTS authority of its dedicated HTTP client.
class NativeStorageProfile final : public RefCounted<NativeStorageProfile> {
public:
    static NonnullRefPtr<NativeStorageProfile> create_transient(WebView::IsPrivate privacy = WebView::IsPrivate::No)
    {
        auto profile = adopt_ref(*new NativeStorageProfile(privacy));
        profile->m_history = WebView::HistoryStore::create();
        profile->m_session->cookie_jar = WebView::CookieJar::create();
        profile->m_session->storage_jar = WebView::StorageJar::create();
        profile->m_session->hsts_store = WebView::HSTSStore::create();
        return profile;
    }
    // The OS supplies the directory; document URLs never choose filesystem paths.
    // Failure is returned to the application, never replaced by transient jars.
    static ErrorOr<NonnullRefPtr<NativeStorageProfile>> create_persistent(ByteString const& directory, Optional<ByteString> session_directory = {})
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
        profile->m_session_directory = move(session_directory);
        auto history_db = TRY(DB::create(directory, "History"sv, DB::Options {
            .journal_mode = DB::JournalMode::Delete,
            .synchronous = DB::Synchronous::Extra,
        }));
        for (auto mode : { Database::MigrationMode::CheckOnly, Database::MigrationMode::Apply }) {
            if (TRY(WebView::FaviconStore::migrate_schema(*history_db, mode)) != Database::MigrationOutcome::Success
                || TRY(WebView::HistoryStore::migrate_schema(*history_db, mode)) != Database::MigrationOutcome::Success)
                return Error::from_errno(ENOTSUP);
        }
        profile->m_history = TRY(WebView::HistoryStore::create(*history_db));
        // The credential journal sets connection-wide durability pragmas.
        // Keep those settings independent of the cookie and DOM storage jars.
        auto webui = TRY(DB::create(directory, "DerpBird"sv, DB::Options {
            .journal_mode = DB::JournalMode::Delete,
            .synchronous = DB::Synchronous::Extra,
        }));
        TRY(webui->execute_raw("CREATE TABLE IF NOT EXISTS BrowserPreferences (id INTEGER PRIMARY KEY CHECK(id=1), settings TEXT NOT NULL)"sv));
        auto read_preferences = TRY(webui->prepare_statement("SELECT settings FROM BrowserPreferences WHERE id=1"sv));
        TRY(webui->try_execute_statement(read_preferences, [&](auto row) -> ErrorOr<void> {
            profile->m_preferences = webui->template result_column<String>(row,0);
            return {};
        }));
        profile->m_save_preferences = TRY(webui->prepare_statement("INSERT INTO BrowserPreferences VALUES(1,?) ON CONFLICT(id) DO UPDATE SET settings=excluded.settings"sv));
        TRY(webui->execute_raw("CREATE TABLE IF NOT EXISTS BookmarkLibrary (id INTEGER PRIMARY KEY CHECK(id=1), tree TEXT NOT NULL)"sv));
        auto read_bookmarks = TRY(webui->prepare_statement("SELECT tree FROM BookmarkLibrary WHERE id=1"sv));
        TRY(webui->try_execute_statement(read_bookmarks, [&](auto row) -> ErrorOr<void> {
            auto tree = TRY(JsonValue::from_string(webui->template result_column<String>(row, 0)));
            if (!tree.is_object() || !tree.as_object().get_array("items"sv).has_value()
                || !tree.as_object().template get_integer<u64>("sequence"sv).has_value()) return Error::from_errno(EINVAL);
            profile->m_bookmarks = tree.as_object();
            return {};
        }));
        profile->m_save_bookmarks = TRY(webui->prepare_statement("INSERT INTO BookmarkLibrary VALUES(1,?) ON CONFLICT(id) DO UPDATE SET tree=excluded.tree"sv));
        TRY(webui->execute_raw("CREATE TABLE IF NOT EXISTS UserStyles (id INTEGER PRIMARY KEY CHECK(id=1), snapshot TEXT NOT NULL)"sv));
        auto read_styles = TRY(webui->prepare_statement("SELECT snapshot FROM UserStyles WHERE id=1"sv));
        TRY(webui->try_execute_statement(read_styles, [&](auto row) -> ErrorOr<void> {
            auto state = TRY(JsonValue::from_string(webui->template result_column<String>(row, 0)));
            if (!state.is_object() || !state.as_object().get_array("items"sv).has_value()
                || !state.as_object().template get_integer<u64>("revision"sv).has_value()) return Error::from_errno(EINVAL);
            profile->m_styles = state.as_object();
            return {};
        }));
        profile->m_save_styles = TRY(webui->prepare_statement("INSERT INTO UserStyles VALUES(1,?) ON CONFLICT(id) DO UPDATE SET snapshot=excluded.snapshot"sv));
        TRY(webui->execute_raw("CREATE TABLE IF NOT EXISTS UserScripts (id INTEGER PRIMARY KEY CHECK(id=1), snapshot TEXT NOT NULL)"sv));
        auto read_scripts = TRY(webui->prepare_statement("SELECT snapshot FROM UserScripts WHERE id=1"sv));
        TRY(webui->try_execute_statement(read_scripts, [&](auto row) -> ErrorOr<void> {
            auto state = TRY(JsonValue::from_string(webui->template result_column<String>(row, 0)));
            if (!state.is_object() || !state.as_object().get_array("items"sv).has_value()
                || !state.as_object().template get_integer<u64>("revision"sv).has_value()) return Error::from_errno(EINVAL);
            profile->m_scripts = state.as_object();
            return {};
        }));
        profile->m_save_scripts = TRY(webui->prepare_statement("INSERT INTO UserScripts VALUES(1,?) ON CONFLICT(id) DO UPDATE SET snapshot=excluded.snapshot"sv));
        TRY(webui->execute_raw("CREATE TABLE IF NOT EXISTS InspectorSettings (id INTEGER PRIMARY KEY CHECK(id=1), dock TEXT NOT NULL)"sv));
        auto read_dock = TRY(webui->prepare_statement("SELECT dock FROM InspectorSettings WHERE id=1"sv));
        TRY(webui->try_execute_statement(read_dock, [&](auto row) -> ErrorOr<void> {
            auto dock = webui->template result_column<String>(row, 0);
            if (dock.is_one_of("left"sv, "right"sv, "bottom"sv, "window"sv)) profile->m_inspector_dock = move(dock);
            return {};
        }));
        profile->m_save_dock = TRY(webui->prepare_statement("INSERT INTO InspectorSettings VALUES(1,?) ON CONFLICT(id) DO UPDATE SET dock=excluded.dock"sv));
        profile->m_browser_database = webui;
        profile->m_values = TRY(WebView::DerpBirdValueStore::create(webui));
        profile->m_credentials = TRY(WebView::DerpBirdCredentialStore::create(webui));
        TRY(profile->m_credentials->recover_pending());
        profile->m_session->cookie_jar = move(cookies);
        profile->m_session->storage_jar = move(storage);
        profile->m_session->hsts_store = move(hsts);
        return profile;
    }
    ~NativeStorageProfile() { VERIFY(m_owner.is_current_thread()); }
    String const& inspector_dock() const { return m_inspector_dock; }
    ErrorOr<void> save_inspector_dock(String dock)
    {
        VERIFY(m_owner.is_current_thread());
        if (!dock.is_one_of("left"sv, "right"sv, "bottom"sv, "window"sv)) return Error::from_errno(EINVAL);
        if (m_inspector_dock == dock) return {};
        if (m_browser_database) TRY(m_browser_database->try_execute_statement(m_save_dock, {}, dock));
        m_inspector_dock = move(dock);
        return {};
    }
    String const& preferences() const { VERIFY(m_owner.is_current_thread()); return m_preferences; }
    ErrorOr<void> save_preferences(String value)
    {
        VERIFY(m_owner.is_current_thread());
        if (m_browser_database) TRY(m_browser_database->try_execute_statement(m_save_preferences, {}, value));
        m_preferences = move(value);
        return {};
    }
    WebView::HistoryStore& history() const { VERIFY(m_owner.is_current_thread()); return *m_history; }
    JsonObject const& styles() const { VERIFY(m_owner.is_current_thread()); return m_styles; }
    ErrorOr<void> save_styles(JsonObject state)
    {
        VERIFY(m_owner.is_current_thread());
        if (m_browser_database) TRY(m_browser_database->try_execute_statement(m_save_styles, {}, state.serialized()));
        m_styles = move(state);
        return {};
    }
    JsonObject const& scripts() const { VERIFY(m_owner.is_current_thread()); return m_scripts; }
    ErrorOr<void> save_scripts(JsonObject state)
    {
        VERIFY(m_owner.is_current_thread());
        if (m_browser_database) TRY(m_browser_database->try_execute_statement(m_save_scripts, {}, state.serialized()));
        m_scripts = move(state);
        return {};
    }
    JsonObject const& bookmarks() const { VERIFY(m_owner.is_current_thread()); return m_bookmarks; }
    ErrorOr<void> save_bookmarks(JsonObject tree)
    {
        VERIFY(m_owner.is_current_thread());
        if (m_browser_database) TRY(m_browser_database->try_execute_statement(m_save_bookmarks, {}, tree.serialized()));
        m_bookmarks = move(tree);
        return {};
    }
    static ErrorOr<HTTP::ProxyConfiguration> decode_proxy(JsonObject const& state)
    {
        auto active = state.get_string("active"sv);
        auto options = state.get_object("options"sv);
        if (!active.has_value() || !options.has_value()) return Error::from_errno(EINVAL);
        auto configuration = HTTP::ProxyConfiguration::from_environment();
        TRY(configuration.set_omega(*options, *active));
        return configuration;
    }
    u64 id() const { VERIFY(m_owner.is_current_thread()); return m_id; }
    WebView::CookieJar& cookies() const { VERIFY(m_owner.is_current_thread()); return *m_session->cookie_jar; }
    WebView::StorageJar& local_storage() const { VERIFY(m_owner.is_current_thread()); return *m_session->storage_jar; }
    WebView::DerpBirdValueStore* values() const { VERIFY(m_owner.is_current_thread()); return m_values.ptr(); }
    WebView::DerpBirdCredentialStore* credentials() const { VERIFY(m_owner.is_current_thread()); return m_credentials.ptr(); }
    ErrorOr<NativeCredentialSecrets*> credential_secrets()
    {
        VERIFY(m_owner.is_current_thread());
        if (m_secrets) return m_secrets.ptr();
        if (!m_browser_database || !m_session_directory.has_value()) return Error::from_errno(EACCES);
        auto folder = TRY(Core::Directory::create(*m_session_directory, Core::Directory::CreateDirectories::Yes, 0700));
        if ((TRY(folder.stat()).st_mode & 0777) != 0700) return Error::from_errno(EACCES);
        using DB = Database::Database;
        auto keys = TRY(DB::create(*m_session_directory, "Keys"sv, DB::Options {
            .journal_mode = DB::JournalMode::Delete,
            .synchronous = DB::Synchronous::Extra,
        }));
        TRY(keys->execute_raw("CREATE TABLE IF NOT EXISTS SessionKeys (name TEXT PRIMARY KEY, material BLOB NOT NULL CHECK(length(material)=32))"sv));
        auto read = TRY(keys->prepare_statement("SELECT material FROM SessionKeys WHERE name='derpbird'"sv));
        ByteBuffer key;
        ScopeGuard wipe = [&] { if (!key.is_empty()) OPENSSL_cleanse(key.data(), key.size()); };
        TRY(keys->transaction([&]() -> ErrorOr<void> {
            TRY(keys->try_execute_bound_statement(read, [](auto&) -> ErrorOr<void> { return {}; },
                [&](Database::ResultRow& row) -> ErrorOr<void> {
                    key = TRY(row.read_blob("material"sv, NativeCredentialSecrets::key_size));
                    if (key.size() != NativeCredentialSecrets::key_size) return Error::from_errno(EINVAL);
                    return {};
                }));
            if (!key.is_empty()) return {};
            if (!TRY(m_credentials->all()).is_empty())
                return Error::from_string_literal("Saved credential key is missing");
            key = TRY(ByteBuffer::create_uninitialized(NativeCredentialSecrets::key_size));
            if (getentropy(key.data(), key.size()) != 0) return Error::from_errno(errno);
            auto write = TRY(keys->prepare_statement("INSERT INTO SessionKeys VALUES('derpbird',:key)"sv));
            return keys->try_execute_bound_statement(write, [&](auto& bind) { return bind("key"sv, ReadonlyBytes(key.bytes())); });
        }));
        m_secrets = TRY(NativeCredentialSecrets::create(*m_browser_database, key.bytes()));
        return m_secrets.ptr();
    }
    WebView::BrowsingSession& session() const { VERIFY(m_owner.is_current_thread()); return *m_session; }
private:
    explicit NativeStorageProfile(WebView::IsPrivate privacy = WebView::IsPrivate::No)
        : m_session(WebView::BrowsingSession::create(privacy))
    {
        // Profiles are created on the one frontend owner thread.
        static u64 next_id = 1;
        VERIFY(next_id);
        m_id = next_id++;
        m_scripts.set("revision"sv, 0u);
        m_scripts.set("items"sv, JsonArray {});
        m_styles.set("revision"sv, 0u);
        m_styles.set("items"sv, JsonArray {});
        m_bookmarks.set("sequence"sv, 1u);
        m_bookmarks.set("items"sv, JsonArray {});
    }
    RefPtr<Database::Database> m_browser_database;
    Database::StatementID m_save_preferences {};
    String m_preferences;
    String m_inspector_dock { "right"_string };
    Database::StatementID m_save_dock {};
    Database::StatementID m_save_bookmarks {};
    JsonObject m_bookmarks;
    Database::StatementID m_save_scripts {};
    JsonObject m_scripts;
    JsonObject m_styles;
    Database::StatementID m_save_styles {};
    OwnPtr<WebView::HistoryStore> m_history;
    OwnPtr<WebView::DerpBirdValueStore> m_values;
    OwnPtr<WebView::DerpBirdCredentialStore> m_credentials;
    Optional<ByteString> m_session_directory;
    OwnPtr<NativeCredentialSecrets> m_secrets;
    u64 m_id;
    AK::ThreadID m_owner { AK::ThreadID::current() };
    NonnullRefPtr<WebView::BrowsingSession> m_session;
};
}
