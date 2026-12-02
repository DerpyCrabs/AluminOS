// SPDX-License-Identifier: MIT
#pragma once
#include "DerpBirdCredentials.h"
#include <AK/Tuple.h>
#include <LibCore/EventLoop.h>
#include <LibWebView/CanonicalSessionHistoryEntry.h>
#include <LibCore/Timer.h>
#include <LibWebView/CanonicalBrowsingContext.h>
#include <LibWebView/CanonicalDocument.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/WebContentPage.h>

namespace AluminOS {
class DerpBirdCredentialFields final : public RefCounted<DerpBirdCredentialFields>, public Weakable<DerpBirdCredentialFields> {
public:
    using Completion = Function<void(ErrorOr<JsonValue>)>;
    using Authority = Function<bool()>;
    static RefPtr<WebView::CanonicalDocument> focused_document(WebView::ViewImplementation& view)
    {
        auto& root = view.traversable();
        auto focused = root.focused_navigable_id();
        RefPtr<WebView::CanonicalDocument> document;
        if (!focused.has_value()) return root.active_document();
        root.for_each_in_inclusive_subtree([&](auto& navigable) {
            if (navigable.id() != *focused) return IterationDecision::Continue;
            if (navigable.active_session_history_entry() && navigable.active_session_history_entry()->document_state->document)
                document = navigable.active_document();
            return IterationDecision::Break;
        });
        return document;
    }
    DerpBirdCredentialFields(WebView::CanonicalDocument& document, NativeStorageProfile& profile,
        JsonObject request, Authority current, Completion complete)
        : m_document(document), m_page(document.host()), m_profile(profile), m_request(move(request)),
          m_current(move(current)), m_complete(move(complete)), m_origin(document.origin().serialize()),
          m_timer(Core::Timer::create_single_shot(AK::Duration::from_seconds(25), [this] { finish(Error::from_errno(ETIMEDOUT)); }))
    {
    }
    void start()
    {
        if (!valid() || m_page->on_derpbird_credential_result) { finish(Error::from_errno(EBUSY)); return; }
        m_page->on_derpbird_credential_result = [weak = make_weak_ptr()](auto document, u64 id, JsonValue value, Optional<String> error) {
            if (!weak || document != weak->m_document->id() || id != weak->m_request_id) return;
            Core::deferred_invoke([weak, id, value = move(value), error = move(error)]() mutable {
                if (!weak || !weak->m_complete || weak->m_request_id != id) return;
                if (error.has_value() || !weak->valid()) { weak->finish(Error::from_errno(EACCES)); return; }
                weak->receive(move(value));
            });
        };
        m_installed = true;
        m_timer->start();
        m_request_id = next_request();
        m_page->async_request_derpbird_credential_fields(m_document->id(), m_request_id);
    }
    ~DerpBirdCredentialFields() { detach(); }
    void cancel() { finish(Error::from_errno(ECANCELED)); }
    static bool current_document(WebView::CanonicalDocument& document)
    {
        auto page = document.host();
        return page && page->is_open() && !document.browsing_context().has_been_discarded()
            && document.browsing_context().active_document().ptr() == &document
            && page->hosted_document_with_id(document.id()).ptr() == &document
            && !document.origin().is_opaque() && document.creation_url().scheme().is_one_of("https"sv, "http"sv);
    }
private:
    bool valid() const
    {
        return m_current() && m_page && m_document->host() == m_page
            && current_document(*m_document) && m_document->origin().serialize() == m_origin;
    }
    static u64 next_request()
    {
        static u64 next = 1;
        VERIFY(next);
        return next++;
    }
    void receive(JsonValue value)
    {
        bool capture = m_request.get_string("type"sv) == "credentials.capture"sv;
        if (m_ticket) {
            if (!capture) { finish(JsonValue {}); return; }
            if (!value.is_object()) { finish(Error::from_errno(EINVAL)); return; }
            auto username = value.as_object().get_string("username"sv);
            auto password = value.as_object().get_string("password"sv);
            if (!username.has_value() || !password.has_value() || username->bytes().size() > 1024
                || password->bytes().size() > NativeCredentialSecrets::max_password) { finish(Error::from_errno(EINVAL)); return; }
            value.as_object().set("origin"sv, m_origin);
            finish(move(value));
            return;
        }
        if (!value.is_object()) { finish(Error::from_errno(EINVAL)); return; }
        auto const& selection = value.as_object();
        m_ticket = selection.get_string("ticket"sv).value_or(String {}).to_number<u64>().value_or(0);
        auto kind = selection.get_string("kind"sv);
        if (!m_ticket || (kind != "login"sv && !(capture && kind == "new-password"sv))) { finish(Error::from_errno(EINVAL)); return; }
        m_request_id = next_request();
        if (capture) {
            m_page->async_capture_derpbird_credential_fields(m_document->id(), m_request_id, m_ticket, m_origin);
            return;
        }
        if (m_request.get_string("origin"sv) != m_origin) { finish(Error::from_errno(EACCES)); return; }
        auto fields = read_saved_fields();
        if (fields.is_error()) { finish(fields.release_error()); return; }
        m_page->async_fill_derpbird_credential_fields(m_document->id(), m_request_id, m_ticket, m_origin,
            fields.value().get<0>(), fields.value().get<1>());
    }
    ErrorOr<Tuple<String,String>> read_saved_fields()
    {
        auto* catalog = m_profile->credentials();
        auto id = m_request.get_string("id"sv);
        if (!catalog || !id.has_value()) return Error::from_errno(EINVAL);
        auto entry = TRY(catalog->get(*id, m_document->creation_url()));
        if (!entry.has_value() || entry->origin != m_origin || m_request.get_string("revision"sv) != String::number(entry->revision))
            return Error::from_errno(EAGAIN);
        auto& secrets = *TRY(m_profile->credential_secrets());
        return Tuple<String,String> { entry->username, TRY(secrets.get(entry->secret_id)) };
    }
    void detach()
    {
        m_timer->stop();
        if (m_installed) {
            m_page->on_derpbird_credential_result = nullptr;
            m_installed = false;
        }
        if (m_ticket && m_page->is_open())
            m_page->async_cancel_derpbird_credential_fields(m_document->id(), exchange(m_ticket, 0));
    }
    void finish(ErrorOr<JsonValue> value)
    {
        if (!m_complete) return;
        NonnullRefPtr<DerpBirdCredentialFields> guard(*this);
        detach();
        auto complete = move(m_complete);
        complete(move(value));
    }
    NonnullRefPtr<WebView::CanonicalDocument> m_document;
    RefPtr<WebView::WebContentPage> m_page;
    NonnullRefPtr<NativeStorageProfile> m_profile;
    JsonObject m_request;
    Authority m_current;
    Completion m_complete;
    String m_origin;
    NonnullRefPtr<Core::Timer> m_timer;
    u64 m_request_id {}, m_ticket {};
    bool m_installed {};
};
}
