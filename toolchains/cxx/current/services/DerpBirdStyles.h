// SPDX-License-Identifier: MIT
#pragma once
#include <LibURL/Parser.h>
#include <LibWeb/Page/DerpBirdStyleRule.h>
#include <AluminOSNativeRuntime/NativeStorageProfile.h>

namespace AluminOS {
inline ErrorOr<JsonArray> enabled_style_sections(JsonObject const& state)
{
    auto items = state.get_array("items"sv);
    if (!items.has_value()) return Error::from_errno(EINVAL);
    JsonArray all;
    JsonArray enabled;
    auto valid_address = [](String const& address, bool local) {
        if (address.bytes().size() > 8192) return false;
        auto url = URL::Parser::basic_parse(address);
        return url.has_value() && url->username().is_empty() && url->password().is_empty()
            && (local ? url->scheme() == "https"sv && url->serialized_host() == "derpbird-source.invalid"sv
                      : url->scheme().is_one_of("http"sv, "https"sv));
    };
    for (auto const& item : items->values()) {
        if (!item.is_object()) return Error::from_errno(EINVAL);
        auto const& data = item.as_object();
        auto id = data.get_string("id"sv);
        auto active = data.get_bool("enabled"sv);
        auto sections = data.get_array("sections"sv);
        if (!id.has_value() || !active.has_value() || !sections.has_value()) return Error::from_errno(EINVAL);
        if (data.has("sourceBaseURL"sv) && !valid_address(data.get_string("sourceBaseURL"sv).value_or(String {}), true))
            return Error::from_errno(EINVAL);
        if (auto imports = data.get_object("imports"sv); imports.has_value()) {
            bool valid = true;
            imports->for_each_member([&](auto const& address, auto const& entry) {
                valid &= valid_address(address, false) && entry.is_object()
                    && valid_address(entry.as_object().get_string("url"sv).value_or(String {}), false);
            });
            if (!valid) return Error::from_errno(EINVAL);
        }
        for (auto const& section : sections->values()) {
            if (!section.is_object()) return Error::from_errno(EINVAL);
            auto identified = section.as_object();
            identified.set("sourceId"sv, *id);
            if (*active) TRY(enabled.append(identified));
            TRY(all.append(move(identified)));
        }
    }
    TRY(Web::DerpBirdStyleSection::decode(all));
    return enabled;
}
}
