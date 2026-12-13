// SPDX-License-Identifier: MIT
#include "NativeShellDocuments.h"
#include "../runtime/NativeDocumentBindings.h"
#include <LibGC/Root.h>
#include <LibJS/Runtime/HostObject.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibWeb/Page/DerpBirdScriptBindings.h>

namespace AluminOS {
NativeShellDocuments& NativeShellDocuments::current()
{
    static thread_local NativeShellDocuments documents;
    return documents;
}
NativeShellDocuments::~NativeShellDocuments() { clear(); }
ErrorOr<void> NativeShellDocuments::bind(u64 view, JS::Object& global, URL::URL const& authorized_url)
{
    VERIFY(m_owner.is_current_thread());
    Web::HTML::Window* window = nullptr;
    if (global.is_platform_object() && JS::HostObject::is_engine_class_of(global)) {
        auto wrappable = static_cast<JS::HostObject const&>(global).wrappable();
        if (wrappable && GC::cell_was_allocated_from(*wrappable, Web::HTML::Window::cell_allocator))
            window = static_cast<Web::HTML::Window*>(wrappable.ptr());
    }
    if (!view || !window) return Error::from_errno(EINVAL);
    auto& document = window->associated_document();
    if (!document.is_fully_active() || document.url() != authorized_url)
        return Error::from_errno(EACCES);
    if (m_documents.contains(view)) return Error::from_errno(EALREADY);
    m_documents.set(view, Grant { GC::Weak<Web::DOM::Document>(document), authorized_url });
    return {};
}
GC::Ptr<Web::DOM::Document> NativeShellDocuments::document(u64 view)
{
    VERIFY(m_owner.is_current_thread());
    auto entry = m_documents.find(view);
    if (entry == m_documents.end()) return nullptr;
    auto document = entry->value.document.ptr();
    return document && document->is_fully_active() && document->url() == entry->value.url ? document : nullptr;
}
ErrorOr<u32> NativeShellDocuments::invoke(u64 view, Function<u32(u64, JS::VM&)> const& callback)
{
    VERIFY(m_owner.is_current_thread());
    if (!callback) return Error::from_errno(EINVAL);
    auto retained = GC::make_root(document(view));
    if (!retained) return Error::from_errno(ENOENT);
    auto& realm = *Web::derpbird_realm_for_window(*retained->window(), nullptr);
    // Keep the document rooted across the callback and upstream microtask
    // checkpoint, even if that callback revokes its own native association.
    Web::HTML::TemporaryExecutionContext context(retained->relevant_settings_object(), Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    return callback(view, realm.vm());
}
bool NativeShellDocuments::is_trusted_shell(Web::DOM::Document const& document) const
{
    VERIFY(m_owner.is_current_thread());
    for (auto const& grant : m_documents) {
        if (grant.value.document.ptr().ptr() == &document && grant.value.url == document.url()
            && (grant.value.url == URL::about_srcdoc() || NativeDocumentBindings::is_derpbird_chrome(grant.value.url)
                || NativeDocumentBindings::is_desktop_document(grant.value.url))
            && document.is_fully_active())
            return true;
    }
    return false;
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
