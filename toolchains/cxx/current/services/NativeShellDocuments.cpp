// SPDX-License-Identifier: MIT
#include "NativeShellDocuments.h"
#include <LibGC/Root.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>

namespace AluminOS {
NativeShellDocuments::~NativeShellDocuments() { clear(); }
ErrorOr<void> NativeShellDocuments::bind(u64 view, JS::Object& global, URL::URL const& authorized_url)
{
    VERIFY(m_owner.is_current_thread());
    auto* window = Web::Bindings::window_from_global_object(global);
    if (!view || !window) return Error::from_errno(EINVAL);
    auto& document = window->associated_document();
    if (!document.is_fully_active() || document.url() != authorized_url)
        return Error::from_errno(EACCES);
    if (m_documents.contains(view)) return Error::from_errno(EALREADY);
    m_documents.set(view, GC::Weak<Web::DOM::Document>(document));
    return {};
}
GC::Ptr<Web::DOM::Document> NativeShellDocuments::document(u64 view)
{
    VERIFY(m_owner.is_current_thread());
    auto entry = m_documents.find(view);
    if (entry == m_documents.end()) return nullptr;
    auto document = entry->value.ptr();
    return document && document->is_fully_active() ? document : nullptr;
}
ErrorOr<u32> NativeShellDocuments::invoke(u64 view, u32 (*callback)(u64, JS::VM&))
{
    VERIFY(m_owner.is_current_thread());
    if (!callback) return Error::from_errno(EINVAL);
    auto retained = GC::make_root(document(view));
    if (!retained) return Error::from_errno(ENOENT);
    auto& realm = retained->window()->principal_realm();
    // Keep the document rooted across the callback and upstream microtask
    // checkpoint, even if that callback revokes its own native association.
    Web::HTML::TemporaryExecutionContext context(realm, Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    return callback(view, realm.vm());
}
void NativeShellDocuments::revoke(u64 view)
{
    VERIFY(m_owner.is_current_thread());
    m_documents.remove(view);
}
void NativeShellDocuments::clear()
{
    VERIFY(m_owner.is_current_thread());
    m_documents.clear();
}
}
