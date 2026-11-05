// SPDX-License-Identifier: MIT
#pragma once
#include <LibWebView/WebUI.h>
#include <AK/ThreadID.h>
#include <LibWebCommon/HTML/CrossProcessId.h>

namespace AluminOS {
class NativeBrowserView;
// Explicit embedding capability for immutable, trusted load_html content. Never
// grant this to user-supplied HTML. Call after that document finished loading.
// Handler and replies run on the UI owner; OS-owner work uses its own IPC path.
class NativeWebUI final : public WebView::WebUI {
public:
    using Handler = Function<void(NativeWebUI&, String, JsonValue)>;
    static ErrorOr<NonnullRefPtr<NativeWebUI>> attach(NativeBrowserView&, Handler);
    bool send(String name, JsonValue);
    bool is_current() const;
private:
    NativeWebUI(WebView::WebContentClient&, Web::PageId, NonnullOwnPtr<IPC::Transport>, Web::HTML::CrossProcessId, Handler);
    void received_message(String, JsonValue) override;
    Web::HTML::CrossProcessId m_document;
    Handler m_handler;
    AK::ThreadID m_owner { AK::ThreadID::current() };
};
}
