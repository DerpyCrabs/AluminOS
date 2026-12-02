// SPDX-License-Identifier: MIT
#pragma once
#include "DerpBirdSourceDownload.h"
#include <AK/JsonArray.h>

namespace AluminOS {
class DerpBirdScriptInstall final : public RefCounted<DerpBirdScriptInstall>, public Weakable<DerpBirdScriptInstall> {
public:
    using Completion = Function<void(ErrorOr<JsonArray>)>;
    DerpBirdScriptInstall(JsonArray items, Completion complete)
        : m_items(move(items)), m_complete(move(complete)),
          m_timer(Core::Timer::create_single_shot(AK::Duration::from_seconds(25), [this] { finish(Error::from_errno(ETIMEDOUT)); }))
    {
    }

    void start()
    {
        m_timer->start();
        for (auto const& raw : m_items.values()) {
            auto const& item = raw.as_object();
            m_bytes += item.get_string("source"sv).value().bytes().size();
            for (auto key : { "requiredSources"sv, "cachedResources"sv }) {
                if (auto cache = item.get_array(key); cache.has_value()) {
                    for (auto const& entry : cache->values()) {
                        for (auto field : { "source"sv, "text"sv, "dataUrl"sv }) {
                            if (auto value = entry.as_object().get_string(field); value.has_value())
                                m_bytes += value->bytes().size();
                        }
                    }
                }
            }
        }
        next();
    }
    void cancel() { finish(Error::from_errno(ECANCELED)); }
private:
    void finish(ErrorOr<JsonArray> result)
    {
        if (!m_complete) return;
        NonnullRefPtr<DerpBirdScriptInstall> guard(*this);
        auto complete = move(m_complete);
        m_timer->stop();
        if (m_download) m_download->cancel();
        m_download = nullptr;
        complete(move(result));
    }
    void next()
    {
        if (!m_complete) return;
        if (m_bytes > max_total) { finish(Error::from_errno(EFBIG)); return; }
        while (m_item < m_items.size()) {
            auto& item = m_items.values()[m_item].as_object();
            auto cache = m_resource ? "cachedResources"sv : "requiredSources"sv;
            auto entries = item.get_object("metadata"sv)->get_array(m_resource ? "resources"sv : "requires"sv);
            if (!entries.has_value() || item.has(cache) || m_cache.size() == entries->size()) {
                if (!m_cache.is_empty()) item.set(cache, move(m_cache));
                m_cache = {};
                if (m_resource) ++m_item;
                m_resource = !m_resource;
                continue;
            }
            if (entries->size() > 32) { finish(Error::from_errno(EFBIG)); return; }
            auto const& entry = entries->at(m_cache.size());
            auto address = m_resource ? entry.as_object().get_string("url"sv).value() : entry.as_string();
            auto name = m_resource ? entry.as_object().get_string("name"sv).value() : String {};
            auto url = URL::Parser::basic_parse(address);
            if (!url.has_value() || !DerpBirdSourceDownload::valid(*url)) { finish(Error::from_errno(EINVAL)); return; }
            auto download = adopt_ref(*new DerpBirdSourceDownload(url.release_value(),
                [weak = make_weak_ptr(), address, name](ErrorOr<JsonValue> result) {
                    if (!weak || !weak->m_complete) return;
                    weak->m_download = nullptr;
                    if (result.is_error()) { weak->finish(result.release_error()); return; }
                    auto accepted = weak->accept(address, name, result.value().as_object());
                    if (accepted.is_error()) { weak->finish(accepted.release_error()); return; }
                    Core::deferred_invoke([weak] { if (weak) weak->next(); });
                }, min(2 * MiB, max_total - m_bytes), true));
            m_download = download;
            download->start();
            return;
        }
        finish(move(m_items));
    }
    ErrorOr<void> accept(String const& address, String const& name, JsonObject const& response)
    {
        auto body = response.get_string("body"sv).value();
        auto bytes = TRY(decode_base64(body));
        JsonObject dependency;
        dependency.set("url"sv, address);
        if (m_resource) {
            auto type = response.get_string("contentType"sv).value();
            auto mime = type.bytes_as_string_view().substring_view(0, type.find_byte_offset(';').value_or(type.bytes().size())).trim_whitespace();
            bool valid = !mime.is_empty() && mime.length() <= 128;
            for (auto ch : mime)
                valid &= is_ascii_alphanumeric(ch) || ch == '/' || ch == '-' || ch == '+' || ch == '.' || ch == '_';
            auto data = TRY(String::formatted("data:{};base64,{}", valid ? mime : "application/octet-stream"sv, body));
            auto text = String::from_utf8_with_replacement_character(StringView { bytes.bytes() });
            m_bytes += data.bytes().size() + text.bytes().size();
            dependency.set("name"sv, name);
            dependency.set("dataUrl"sv, move(data));
            dependency.set("text"sv, move(text));
        } else {
            auto source = TRY(String::from_utf8(StringView { bytes.bytes() }));
            m_bytes += bytes.size();
            dependency.set("source"sv, move(source));
        }
        if (m_bytes > max_total) return Error::from_errno(EFBIG);
        return m_cache.append(move(dependency));
    }
    static constexpr size_t max_total = 8 * MiB;
    JsonArray m_items;
    JsonArray m_cache;
    Completion m_complete;
    NonnullRefPtr<Core::Timer> m_timer;
    RefPtr<DerpBirdSourceDownload> m_download;
    size_t m_bytes {};
    size_t m_item {};
    bool m_resource {};
};
}
