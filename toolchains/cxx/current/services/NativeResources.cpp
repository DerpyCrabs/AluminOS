// SPDX-License-Identifier: MIT
#include "NativeResources.h"
#include <LibCore/ResourceImplementationFile.h>
#include <LibWebView/FontService.h>
#include <stdlib.h>

namespace AluminOS {
ErrorOr<NonnullOwnPtr<Gfx::SharedFontProvider>> initialize_native_resources()
{
    // Native applications inherit the desktop user's writable profile.
    if (setenv("HOME", "/home/browser", 0) != 0)
        return Error::from_errno(errno);
    // Configure fontconfig before its process-global lazy initialization.
    if (setenv("FONTCONFIG_FILE", "/res/fonts.conf", 1) != 0)
        return Error::from_errno(errno);
    Core::ResourceImplementation::install(make<Core::ResourceImplementationFile>("/res"_string));
    auto fonts = TRY(Core::Resource::load_from_uri("resource://fonts"sv));
    if (!fonts->is_directory()) return Error::from_errno(ENOTDIR);
    auto service = WebView::FontService::create({ "/res/fonts"_string });
    return service->create_native_provider();
}
}
