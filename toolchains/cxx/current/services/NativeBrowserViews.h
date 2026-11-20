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
    ErrorOr<NativeBrowserView*> create(u64, Web::DevicePixelSize, bool displayed = true, RefPtr<NativeStorageProfile> = {});
    ErrorOr<NativeBrowserView*> open_url(u64, Web::DevicePixelSize, URL::URL const&, RefPtr<NativeFrameCapture> = {}, bool displayed = true, RefPtr<NativeStorageProfile> = {});
    ErrorOr<NativeBrowserView*> open_document(u64, Web::DevicePixelSize, URL::URL const&, String const&, RefPtr<NativeFrameCapture> = {}, RefPtr<NativeStorageProfile> = {});
    NativeBrowserView* find(u64);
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
