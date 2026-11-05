// SPDX-License-Identifier: MIT
#include "NativeWebUI.h"
#include "NativeBrowser.h"
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/WebContentClient.h>
#include <LibWebView/WebContentPage.h>
#include <LibURL/URL.h>

namespace AluminOS {
ErrorOr<void> NativeBrowserView::attach_native_bindings(NonnullRefPtr<NativeDocumentBindings> bindings)
{
    if (bindings->view() != m_native_id) return Error::from_errno(EINVAL);
    if (!page().is_open() || traversable().has_uncommitted_navigation() || url() != URL::about_srcdoc())
        return Error::from_errno(EINVAL);
    auto document = traversable().active_document().id();
    if (m_native_bindings_document == document) return Error::from_errno(EALREADY);
    m_native_bindings_document = document;
    page().client().async_install_native_document_bindings(page().id(), document, move(bindings));
    return {};
}
NativeWebUI::NativeWebUI(WebView::WebContentClient& client, Web::PageId page, NonnullOwnPtr<IPC::Transport> transport,
    Web::HTML::CrossProcessId document, Handler handler)
    : WebUI(client, page, move(transport), "aluminos-embedded"_string), m_document(document), m_handler(move(handler))
{
}
ErrorOr<NonnullRefPtr<NativeWebUI>> NativeWebUI::attach(NativeBrowserView& view, Handler handler)
{
    if (!handler || view.page().web_ui() || !view.page().is_open() || view.traversable().has_uncommitted_navigation()
        || view.url() != URL::about_srcdoc()) return Error::from_errno(EINVAL);
    auto document = view.traversable().active_document().id();
    if (view.m_web_ui_document == document) return Error::from_errno(EALREADY);
    auto pair = TRY(IPC::Transport::create_paired());
    auto ui = adopt_ref(*new NativeWebUI(view.page().client(), view.page().id(), move(pair.local), document, move(handler)));
    view.m_web_ui_document = document;
    view.page().set_web_ui(ui);
    view.page().client().async_connect_to_native_web_ui(view.page().id(), document, move(pair.remote_handle));
    return ui;
}
bool NativeWebUI::is_current() const
{
    VERIFY(m_owner.is_current_thread());
    if (!has_client()) return false;
    auto* page = client().page(page_id());
    return page && page->web_ui().ptr() == this && page->is_open() && !page->traversable().has_uncommitted_navigation()
        && page->traversable().active_document().id() == m_document;
}
void NativeWebUI::received_message(String name, JsonValue data)
{
    NonnullRefPtr protector { *this };
    if (is_current()) m_handler(*this, move(name), move(data));
}
bool NativeWebUI::send(String name, JsonValue data)
{
    if (!is_current()) return false;
    async_send_message(move(name), move(data));
    return true;
}
}
