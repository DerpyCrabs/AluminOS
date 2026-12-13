// SPDX-License-Identifier: MIT
#pragma once
#include "NativeBrowser.h"
#include <AluminOSNativeRuntime/NativeStorageProfile.h>
#include <AK/HashMap.h>
#include <AK/ThreadID.h>

namespace AluminOS {
// Frontend-owner registry. IDs come from the OS's monotonically allocated view
// identities, not from upstream page IDs. Retiring a UI entry only stops new UI
// commands; renderer/GPU retirement must still complete before native removal.
class NativeBrowserViews {
public:
    explicit NativeBrowserViews(u64 reserved_view = 0);
    ~NativeBrowserViews();
    ErrorOr<NonnullRefPtr<NativeStorageProfile>> storage_profile(u64 identity);
    ErrorOr<NativeBrowserView*> create(u64, Web::DevicePixelSize, bool displayed = true, RefPtr<NativeStorageProfile> = {}, WebView::IsPrivate = WebView::IsPrivate::No);
    ErrorOr<NativeBrowserView*> open_url(u64, Web::DevicePixelSize, URL::URL const&, RefPtr<NativeFrameCapture> = {}, bool displayed = true, RefPtr<NativeStorageProfile> = {});
    ErrorOr<NativeBrowserView*> open_document(u64, Web::DevicePixelSize, URL::URL const&, String const&, RefPtr<NativeFrameCapture> = {}, RefPtr<NativeStorageProfile> = {});
    RefPtr<NativeStorageProfile> browser_profile() const { return m_default_profile; }
    Function<void()> bookmarks_changed;
    Function<JsonArray(NativeBrowserView&)> menu_commands;
    Function<ErrorOr<void>(NativeBrowserView&, String const&, JsonObject const&)> invoke_menu;
    void refresh_browser_snapshot(Optional<u64> excluding = {})
    {
        Vector<u64> windows;
        for (auto const& entry : m_views)
            if (entry.key != excluding && entry.value->refresh_browser_snapshot) windows.append(entry.key);
        for (auto id : windows)
            if (auto* view = find(id); view && view->refresh_browser_snapshot) view->refresh_browser_snapshot();
    }
    // A shell window and its embedded pages share a monitor and cadence.
    template<typename Callback>
    void for_each_display_view(u64 window, Callback callback)
    {
        VERIFY(m_owner.is_current_thread());
        for (auto const& entry : m_views) {
            if (entry.key == window || entry.value->browser_window_id == window)
                callback(entry.key, *entry.value);
        }
    }
    NativeBrowserView* find(u64);
    NativeBrowserView* browser_tab(Web::PageId) const;
    NativeBrowserView* browser_tab(u64 window, u64 tab) const;
    bool close(u64, RefPtr<NativeRetirement> = {});
    void clear();
private:
    ErrorOr<ByteString> persistent_directory(StringView) const;
    Optional<ByteString> m_profile_root;
    RefPtr<NativeStorageProfile> m_default_profile;
    AK::ThreadID m_owner { AK::ThreadID::current() };
    u64 m_last_id { 0 };
    u64 m_reserved_view { 0 };
    HashMap<u64, NonnullOwnPtr<NativeBrowserView>> m_views;
    HashMap<u64, NonnullRefPtr<NativeStorageProfile>> m_profiles;
};
}
