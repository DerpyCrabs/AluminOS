// SPDX-License-Identifier: MIT
#pragma once
#include <AluminOSNativeRuntime/NativeStorageProfile.h>
#include <AK/Hex.h>

extern "C" bool aluminos_derpbird_save_secret(void*, bool (*)(void*, u8));

namespace AluminOS {
using CredentialCatalog = WebView::DerpBirdCredentialStore;

inline JsonValue credential_metadata(CredentialCatalog::Entry const& entry)
{
    JsonObject result;
    result.set("id"sv, entry.id);
    result.set("origin"sv, entry.origin);
    result.set("username"sv, entry.username);
    result.set("revision"sv, String::number(entry.revision));
    return result;
}

inline ErrorOr<String> new_credential_id()
{
    Array<u8, 16> random {};
    if (getentropy(random.data(), random.size()) != 0) return Error::from_errno(errno);
    auto hex = encode_hex(random.span());
    return String::from_utf8(hex.view());
}

inline ErrorOr<JsonValue> manage_credentials(NativeStorageProfile& profile, JsonObject const& request)
{
    auto* catalog = profile.credentials();
    if (!catalog) return Error::from_errno(ENOENT);
    auto type = request.get_string("type"sv);
    if (type == "credentials.list"sv) {
        JsonArray entries;
        for (auto const& entry : TRY(catalog->all())) TRY(entries.append(credential_metadata(entry)));
        JsonObject result;
        result.set("items"sv, move(entries));
        return result;
    }
    if (type == "credentials.exceptions"sv || type == "credentials.allow-origin"sv) {
        if (type == "credentials.allow-origin"sv) {
            auto origin = request.get_string("origin"sv);
            if (!origin.has_value()) return Error::from_errno(EINVAL);
            auto url = URL::Parser::basic_parse(*origin);
            if (!url.has_value() || TRY(CredentialCatalog::origin_for(*url)) != *origin) return Error::from_errno(EINVAL);
            TRY(catalog->set_save_exception(*url, false));
        }
        JsonArray origins;
        for (auto const& origin : TRY(catalog->save_exceptions())) TRY(origins.append(origin));
        JsonObject result;
        result.set("origins"sv, move(origins));
        return result;
    }
    auto origin = request.get_string("origin"sv);
    auto id = request.get_string("id"sv);
    auto revision_text = request.get_string("revision"sv);
    if (!origin.has_value() || !id.has_value() || !revision_text.has_value()) return Error::from_errno(EINVAL);
    auto revision = revision_text->to_number<i64>();
    if (!revision.has_value() || *revision < 0 || String::number(*revision) != *revision_text
        || id->is_empty() != (*revision == 0)) return Error::from_errno(EINVAL);
    auto url = URL::Parser::basic_parse(*origin);
    if (!url.has_value() || TRY(CredentialCatalog::origin_for(*url)) != *origin) return Error::from_errno(EINVAL);
    Optional<CredentialCatalog::Entry> entry;
    if (!id->is_empty()) {
        entry = TRY(catalog->get(*id, *url));
        if (!entry.has_value() || entry->revision != *revision) return Error::from_errno(EAGAIN);
    }
    // Retired metadata owns its encrypted row through the cascading foreign key.
    for (auto const& retired : TRY(catalog->garbage())) TRY(catalog->forget_garbage(retired));
    if (type == "credentials.remove"sv && entry.has_value()) {
        TRY(catalog->remove(*id, *url, *revision));
        return JsonValue {};
    }
    auto& secrets = *TRY(profile.credential_secrets());
    if (type == "credentials.reveal"sv && entry.has_value()) {
        JsonObject result;
        result.set("password"sv, TRY(secrets.get(entry->secret_id)));
        return result;
    }
    if (type != "credentials.save"sv) return Error::from_errno(EINVAL);
    auto username = request.get_string("username"sv);
    auto password = request.get_string("password"sv);
    if (!username.has_value() || username->bytes().size() > 1024 || !password.has_value()
        || password->bytes().size() > NativeCredentialSecrets::max_password) return Error::from_errno(EINVAL);
    auto secret_id = TRY(new_credential_id());
    CredentialCatalog::Entry saved { id->is_empty() ? TRY(new_credential_id()) : *id, *origin, *username, secret_id };
    auto apply = [&](u8 step) -> ErrorOr<void> {
        switch (step) {
        case 0: return catalog->prepare_secret(secret_id);
        case 1: return secrets.put(secret_id, password->bytes());
        case 2:
            saved.revision = TRY(catalog->put(saved, *revision));
            return {};
        case 3: return catalog->abandon_secret(secret_id);
        default: VERIFY_NOT_REACHED();
        }
    };
    Optional<Error> error;
    auto run = [&](u8 step) {
        auto result = apply(step);
        if (!result.is_error()) return true;
        error = result.release_error();
        return false;
    };
    if (!aluminos_derpbird_save_secret(&run, [](void* context, u8 step) {
        return (*static_cast<decltype(run)*>(context))(step);
    })) return error.release_value();
    return credential_metadata(saved);
}
}
