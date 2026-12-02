// SPDX-License-Identifier: MIT
#ifndef ALUMINOS_WORKLOAD_ROOT
#define ALUMINOS_WORKLOAD_ROOT "/native"
#endif
#include "EventLoop.h"
#include <AluminOSNativeRuntime/NativeStorageProfile.h>
#include <LibCore/EventLoop.h>
#include <LibHTTP/Cookie/ParsedCookie.h>
#include <LibURL/Parser.h>
#include <LibWebView/HistoryVisitTransition.h>
#include <errno.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

#define CHECK(condition) do { if (!(condition)) { fprintf(stderr,"current-storage: failed line=%u errno=%d\n",__LINE__,errno); return __LINE__; } } while (0)
static uint32_t qualify(bool write)
{
    using AluminOS::NativeStorageProfile;
    auto opened = NativeStorageProfile::create_persistent(ALUMINOS_WORKLOAD_ROOT "/profile-a", ByteString(ALUMINOS_WORKLOAD_ROOT "/session-a"));
    CHECK(!opened.is_error());
    auto profile = opened.release_value();
    auto isolated = NativeStorageProfile::create_persistent(ALUMINOS_WORKLOAD_ROOT "/profile-b");
    CHECK(!isolated.is_error());
    auto other = isolated.release_value();
    CHECK(profile->id() != other->id());
    if (write) {
        CHECK(profile->inspector_dock() == "right"sv);
        CHECK(!profile->save_inspector_dock("bottom"_string).is_error());
    }
    CHECK(profile->save_inspector_dock("invalid"_string).is_error());
    CHECK(profile->inspector_dock() == "bottom"sv);
    CHECK(other->inspector_dock() == "right"sv);
    auto const endpoint = WebView::StorageEndpointType::LocalStorage;
    auto const origin = "https://a.example"_string;
    auto const key = Utf16String::from_utf8("key"sv);
    auto const value = Utf16String::from_utf8("persistent-value"sv);
    auto parsed_url = URL::Parser::basic_parse("https://a.example/"sv);
    CHECK(parsed_url.has_value());
    auto url = parsed_url.release_value();
    CHECK(profile->values() && profile->credentials());
    auto vault = profile->credential_secrets();
    CHECK(!vault.is_error());
    auto secret_id = "fixture-secret"_string;
    if (write) {
        CHECK(!profile->credentials()->prepare_secret(secret_id).is_error());
        CHECK(!vault.value()->put(secret_id, "fixture password"sv.bytes()).is_error());
        WebView::DerpBirdCredentialStore::Entry entry { "fixture-entry"_string, origin, "fixture-user"_string, secret_id };
        CHECK(!profile->credentials()->put(entry, 0).is_error());
    }
    auto credential = profile->credentials()->get("fixture-entry"_string, url);
    CHECK(!credential.is_error() && credential.value().has_value());
    auto recovered = vault.value()->get(credential.value()->secret_id);
    CHECK(!recovered.is_error() && recovered.value() == "fixture password"sv);
    CHECK(other->credential_secrets().is_error());
    if (write) {
        profile->history().record_visit(url, "Fixture history"_string, UnixDateTime::now(), WebView::HistoryVisitTransition::Omnibox);
        CHECK(!profile->credentials()->set_save_exception(url, true).is_error());
        auto result = profile->local_storage().set_item(endpoint, origin, key, value);
        CHECK(!result.has<WebView::StorageOperationError>());
        auto cookie = HTTP::Cookie::parse_cookie(url, "token=owned; Max-Age=86400; Path=/; Secure; HttpOnly"sv);
        CHECK(cookie.has_value());
        profile->cookies().set_cookie(url, *cookie, HTTP::Cookie::Source::Http, {}, HTTP::Cookie::SameSiteContext::same_site());
        profile->session().hsts_store->store_policy("a.example"_string, { .max_age = AK::Duration::from_seconds(86400), .include_sub_domains = true });
    }
    auto matches = profile->history().autocomplete_entries("a.example"_string, 8);
    CHECK(matches.size() == 1 && matches[0].url == url.serialize());
    CHECK(other->history().autocomplete_entries("a.example"_string, 8).is_empty());
    auto blocked = profile->credentials()->save_suggestions_blocked(url);
    auto isolated_blocked = other->credentials()->save_suggestions_blocked(url);
    CHECK(!blocked.is_error() && blocked.value());
    CHECK(!isolated_blocked.is_error() && !isolated_blocked.value());
    auto item = profile->local_storage().get_item(endpoint, origin, key);
    CHECK(item.has_value() && *item == value);
    CHECK(!profile->local_storage().get_item(endpoint, "https://b.example"_string, key).has_value());
    CHECK(!other->local_storage().get_item(endpoint, origin, key).has_value());
    CHECK(profile->cookies().get_cookie(url, HTTP::Cookie::Source::Http, {}, HTTP::Cookie::SameSiteContext::same_site()) == "token=owned"sv);
    CHECK(other->cookies().get_cookie(url, HTTP::Cookie::Source::Http, {}, HTTP::Cookie::SameSiteContext::same_site()).is_empty());
    CHECK(profile->session().hsts_store->is_known_hsts_host("sub.a.example"sv));
    CHECK(!profile->session().hsts_store->is_known_hsts_host("other.example"sv));
    CHECK(!other->session().hsts_store->is_known_hsts_host("a.example"sv));
    // Destroy on the owning thread: upstream cookie/HSTS destructors flush
    // dirty entries and stop their timers before the event loop is destroyed.
    return 0;
}
extern "C" uint32_t aluminos_profile_ext4_entry_v1()
{
    install_probe_event_loop();
    Core::EventLoop loop;
    CHECK(AluminOS::NativeStorageProfile::create_persistent("relative").is_error());
    CHECK(mkdir(ALUMINOS_WORKLOAD_ROOT "/not-private", 0755) == 0);
    CHECK(AluminOS::NativeStorageProfile::create_persistent(ALUMINOS_WORKLOAD_ROOT "/not-private").is_error());
    CHECK(rmdir(ALUMINOS_WORKLOAD_ROOT "/not-private") == 0);
    struct stat state {};
    int exists = stat(ALUMINOS_WORKLOAD_ROOT "/profile-a/Storage.db", &state);
    CHECK(exists == 0 || errno == ENOENT);
    if (auto error = qualify(exists != 0)) return error;
    // Reopen in the same guest too, after all stores have released their DB.
    if (auto error = qualify(false)) return error;
    if (exists == 0) {
        CHECK(unlink(ALUMINOS_WORKLOAD_ROOT "/session-a/Keys.db") == 0);
        CHECK(rmdir(ALUMINOS_WORKLOAD_ROOT "/session-a") == 0);
        CHECK(unlink(ALUMINOS_WORKLOAD_ROOT "/profile-a/History.db") == 0);
        CHECK(unlink(ALUMINOS_WORKLOAD_ROOT "/profile-b/History.db") == 0);
        CHECK(unlink(ALUMINOS_WORKLOAD_ROOT "/profile-a/DerpBird.db") == 0);
        CHECK(unlink(ALUMINOS_WORKLOAD_ROOT "/profile-b/DerpBird.db") == 0);
        CHECK(unlink(ALUMINOS_WORKLOAD_ROOT "/profile-a/Storage.db") == 0 && rmdir(ALUMINOS_WORKLOAD_ROOT "/profile-a") == 0);
        CHECK(unlink(ALUMINOS_WORKLOAD_ROOT "/profile-b/Storage.db") == 0 && rmdir(ALUMINOS_WORKLOAD_ROOT "/profile-b") == 0);
    }
    fprintf(stderr,"current-storage: cookies=verified local-storage=verified hsts=verified profile-isolation=verified origin-isolation=verified phase=%s\n",exists == 0 ? "reopened" : "persisted");
    return 0;
}
