// SPDX-License-Identifier: MIT
#include "NativeBrowserViews.h"
#include <stdlib.h>
#include <LibWebView/CanonicalTraversable.h>
namespace AluminOS {
NativeBrowserViews::NativeBrowserViews(u64 reserved_view)
    : m_last_id(reserved_view), m_reserved_view(reserved_view)
{
    if (auto* root = getenv("ALUMINOS_PROFILE_ROOT")) m_profile_root = ByteString(root);
}
ErrorOr<ByteString> NativeBrowserViews::persistent_directory(StringView suffix) const
{
    if (!m_profile_root.has_value() || !m_profile_root->starts_with('/')) return Error::from_errno(EINVAL);
    return ByteString::formatted("{}/{}", *m_profile_root, suffix);
}
NativeBrowserViews::~NativeBrowserViews() { clear(); }
ErrorOr<NonnullRefPtr<NativeStorageProfile>> NativeBrowserViews::storage_profile(u64 identity)
{
    VERIFY(m_owner.is_current_thread() && identity);
    if (auto found = m_profiles.find(identity); found != m_profiles.end()) return found->value;
    auto profile = m_profile_root.has_value()
        ? TRY(NativeStorageProfile::create_persistent(TRY(persistent_directory(ByteString::formatted("applications/{}", identity)))))
        : NativeStorageProfile::create_transient();
    m_profiles.set(identity, profile);
    return profile;
}
ErrorOr<NativeBrowserView*> NativeBrowserViews::create(u64 id, Web::DevicePixelSize size, bool displayed, RefPtr<NativeStorageProfile> storage)
{
    VERIFY(m_owner.is_current_thread());
    if (!id || (id <= m_last_id && id != m_reserved_view) || size.is_empty()) return Error::from_errno(EINVAL);
    // Consume the identity before construction can start any component work.
    if (id == m_reserved_view) m_reserved_view = 0;
    else m_last_id = id;
    if (!storage && m_profile_root.has_value()) {
        // The ordinary browser and an application with identity 1 are distinct
        // persistent namespaces, just as their transient sessions were.
        if (!m_default_profile) m_default_profile = TRY(NativeStorageProfile::create_persistent(TRY(persistent_directory("browser"sv))));
        storage = m_default_profile;
    }
    auto view = make<NativeBrowserView>(id,size,displayed);
    if (storage) TRY(view->page().set_native_storage_profile(storage.release_nonnull()));
    auto& result = *view;
    m_views.set(id, move(view));
    return &result;
}
ErrorOr<NativeBrowserView*> NativeBrowserViews::open_url(u64 id, Web::DevicePixelSize size, URL::URL const& url, RefPtr<NativeFrameCapture> capture, bool displayed, RefPtr<NativeStorageProfile> storage)
{
    VERIFY(m_owner.is_current_thread());
    if (url.scheme() != "https"sv || url.serialized_host().is_empty()) return Error::from_errno(EINVAL);
    if (capture && !displayed) return Error::from_errno(EINVAL);
    if (capture && (capture->view != id || size != Web::DevicePixelSize(capture->width,capture->height)))
        return Error::from_errno(EINVAL);
    auto* view = TRY(create(id,size,displayed,move(storage)));
    if (capture) MUST(view->configure_frame(capture.release_nonnull()));
    // Start the real navigation directly. An intermediate srcdoc navigation
    // would race it and could incorrectly acquire trusted shell bindings.
    view->load_from_browser_ui(url);
    return view;
}
ErrorOr<NativeBrowserView*> NativeBrowserViews::open_document(u64 id, Web::DevicePixelSize size, URL::URL const& url, String const& html, RefPtr<NativeFrameCapture> capture, RefPtr<NativeStorageProfile> storage)
{
    VERIFY(m_owner.is_current_thread());
    if (url.scheme() != "https"sv || url.serialized_host().is_empty() || html.is_empty() || html.bytes_as_string_view().length() > 8*MiB)
        return Error::from_errno(EINVAL);
    if (capture && (capture->view != id || size != Web::DevicePixelSize(capture->width,capture->height)))
        return Error::from_errno(EINVAL);
    auto* view = TRY(create(id,size,true,move(storage)));
    if (capture) MUST(view->configure_frame(capture.release_nonnull()));
    // Upstream navigation owns the supplied document resource. This creates a
    // normal document at the granted URL, without an HTTP fetch or srcdoc hop.
    view->traversable().navigate(url,Utf16String::from_utf8(html));
    return view;
}
NativeBrowserView* NativeBrowserViews::find(u64 id)
{
    VERIFY(m_owner.is_current_thread());
    auto entry = m_views.find(id);
    return entry == m_views.end() ? nullptr : entry->value.ptr();
}
bool NativeBrowserViews::close(u64 id, RefPtr<NativeRetirement> retirement)
{
    VERIFY(m_owner.is_current_thread());
    if (retirement && retirement->view() != id) return false;
    // Remove before destroying: callbacks cannot rediscover a retiring view.
    auto removed = m_views.take(id);
    if (removed.has_value() && retirement) removed.value()->retire(retirement.release_nonnull());
    return removed.has_value();
}
void NativeBrowserViews::clear()
{
    VERIFY(m_owner.is_current_thread());
    auto removed = move(m_views);
    m_views = {};
}
}
