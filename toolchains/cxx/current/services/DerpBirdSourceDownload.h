// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Base64.h>
#include <AK/Hex.h>
#include <openssl/evp.h>
#include <AK/JsonObject.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <LibHTTP/HeaderList.h>
#include <LibRequests/Request.h>
#include <LibRequests/RequestClient.h>
#include <LibURL/Parser.h>
#include <LibWebView/Application.h>

namespace AluminOS {
class DerpBirdSourceDownload final : public RefCounted<DerpBirdSourceDownload>, public Weakable<DerpBirdSourceDownload> {
public:
    using Completion = Function<void(ErrorOr<JsonValue>)>;
    DerpBirdSourceDownload(URL::URL url, Completion complete, size_t limit = 2 * MiB, bool binary = false, bool allow_redirects = true)
        : m_url(move(url)), m_complete(move(complete)), m_limit(limit), m_binary(binary), m_allow_redirects(allow_redirects),
          m_timer(Core::Timer::create_single_shot(AK::Duration::from_seconds(25), [this] { finish(Error::from_errno(ETIMEDOUT)); }))
    {
        m_integrity = MUST(String::from_utf8(m_url.fragment().value_or(StringView {})));
        m_url.set_fragment({});
    }
    static bool valid(URL::URL const& url)
    {
        return url.scheme().is_one_of("http"sv, "https"sv) && !url.serialized_host().is_empty() && !url.includes_credentials();
    }
    void start()
    {
        m_timer->start();
        fetch();
    }
    void cancel() { finish(Error::from_errno(ECANCELED)); }
private:
    ErrorOr<void> verify_dependency() const
    {
        if (!m_binary || m_integrity.is_empty()) return {};
        EVP_MD const* digest = nullptr;
        StringView expected;
        auto fragment = m_integrity.bytes_as_string_view();
        while (!fragment.is_empty()) {
            size_t end = 0;
            while (end < fragment.length() && fragment[end] != ',' && fragment[end] != ';') ++end;
            auto part = fragment.substring_view(0, end);
            fragment = end == fragment.length() ? StringView {} : fragment.substring_view(end + 1);
            size_t split = 0;
            while (split < part.length() && part[split] != '-' && part[split] != '=') ++split;
            if (split + 1 >= part.length()) continue;
            auto name = part.substring_view(0, split);
            EVP_MD const* candidate = nullptr;
            if (name == "md5"sv) candidate = EVP_md5();
            else if (name == "sha1"sv) candidate = EVP_sha1();
            else if (name == "sha256"sv) candidate = EVP_sha256();
            else if (name == "sha384"sv) candidate = EVP_sha384();
            else if (name == "sha512"sv) candidate = EVP_sha512();
            if (candidate) {
                digest = candidate;
                expected = part.substring_view(split + 1);
            }
        }
        if (!digest) return Error::from_string_literal("Unsupported userscript dependency hash");
        u8 bytes[EVP_MAX_MD_SIZE];
        unsigned count = 0;
        if (EVP_Digest(m_body.data(), m_body.size(), bytes, &count, digest, nullptr) != 1)
            return Error::from_errno(EIO);
        ReadonlyBytes result { bytes, count };
        auto hex = encode_hex(result);
        if (expected.equals_ignoring_ascii_case(hex.view()) || expected == TRY(encode_base64(result)))
            return {};
        return Error::from_string_literal("Userscript dependency hash mismatch");
    }
    void finish(ErrorOr<JsonValue> result)
    {
        if (!m_complete) return;
        NonnullRefPtr<DerpBirdSourceDownload> keep_alive(*this);
        auto complete = move(m_complete);
        m_timer->stop();
        auto request = move(m_request);
        if (request) request->stop();
        complete(move(result));
    }
    void fetch()
    {
        auto client = WebView::Application::request_server_client();
        if (client.is_error()) { finish(client.release_error()); return; }
        m_ok = false;
        m_body.clear();
        m_request = client.value()->start_request("GET"sv, m_url, HTTP::Cookie::SameSiteContext {}, {}, {},
            HTTP::CacheMode::NoStore, HTTP::Cookie::IncludeCredentials::No, Requests::RequestClient::TransferLease::No,
            {}, Requests::RequestClient::CacheMissNotification::No, 0, {}, true);
        if (!m_request) { finish(Error::from_errno(EIO)); return; }
        auto active = [weak = make_weak_ptr(), serial = ++m_serial]() -> RefPtr<DerpBirdSourceDownload> {
            if (!weak || !weak->m_complete || weak->m_serial != serial) return {};
            return weak.ptr();
        };
        m_request->set_unbuffered_request_callbacks(
            [active](auto headers, Optional<u32> status, auto const&, Requests::CacheState) {
                auto self = active();
                if (!self) return;
                if (status == 301u || status == 302u || status == 303u || status == 307u || status == 308u) {
                    auto location = headers->get("Location"sv);
                    auto next = location.has_value() ? URL::Parser::basic_parse(*location, self->m_url) : Optional<URL::URL> {};
                    if (!self->m_allow_redirects || !next.has_value() || !valid(*next) || ++self->m_redirects > 10
                        || (self->m_url.scheme() == "https"sv && next->scheme() != "https"sv)) {
                        self->finish(Error::from_string_literal("Invalid source redirect"));
                        return;
                    }
                    self->m_url = next.release_value();
                    self->m_url.set_fragment({});
                    ++self->m_serial;
                    self->m_request->stop();
                    Core::deferred_invoke([self] { if (self->m_complete) self->fetch(); });
                    return;
                }
                auto content_type = headers->get("Content-Type"sv).value_or("application/octet-stream"sv);
                auto mime = String::from_utf8(content_type.view());
                if (mime.is_error()) { self->finish(mime.release_error()); return; }
                self->m_content_type = mime.release_value();
                self->m_ok = status.has_value() && *status >= 200 && *status < 300;
                if (!self->m_ok) self->finish(Error::from_string_literal("Source URL returned an unsuccessful HTTP status"));
            },
            [active](Requests::ResponseData chunk) { if (auto self = active()) self->append(chunk.bytes()); },
            [active](Core::ImmutableBytes chunk) { if (auto self = active()) self->append(chunk.bytes()); },
            [active](u64, auto const&, Optional<Requests::NetworkError> error) {
                auto self = active();
                if (!self) return;
                if (error.has_value() || !self->m_ok) { self->finish(Error::from_errno(EIO)); return; }
                if (auto integrity = self->verify_dependency(); integrity.is_error()) {
                    self->finish(integrity.release_error()); return;
                }
                auto text = self->m_binary ? encode_base64(self->m_body.bytes()) : String::from_utf8(StringView(self->m_body.bytes()));
                if (text.is_error()) { self->finish(text.release_error()); return; }
                if (text.value().bytes_as_string_view().contains('\0')) { self->finish(Error::from_errno(EINVAL)); return; }
                JsonObject result;
                result.set("url"sv, self->m_url.serialize());
                result.set(self->m_binary ? "body"sv : "source"sv, text.release_value());
                result.set("contentType"sv, self->m_content_type);
                self->finish(JsonValue(move(result)));
            });
    }
    void append(ReadonlyBytes bytes)
    {
        if (bytes.size() > m_limit - m_body.size()) { finish(Error::from_errno(EFBIG)); return; }
        if (auto result = m_body.try_append(bytes); result.is_error()) finish(result.release_error());
    }
    URL::URL m_url;
    Completion m_complete;
    size_t m_limit;
    bool m_binary;
    bool m_allow_redirects;
    String m_content_type;
    String m_integrity;
    NonnullRefPtr<Core::Timer> m_timer;
    RefPtr<Requests::Request> m_request;
    ByteBuffer m_body;
    unsigned m_serial {};
    unsigned m_redirects {};
    bool m_ok { false };
};
}
