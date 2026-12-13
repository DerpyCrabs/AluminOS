// SPDX-License-Identifier: MIT
#include "../services/NativeResources.h"
#include "FontProvider.h"
#include <LibWebView/SiteCompatibility.h>
#include <AK/JsonArray.h>
#include <sys/stat.h>
#include <errno.h>
#include <stdio.h>

uint32_t current_resources_probe()
{
    struct stat status {};
    if (stat("/res/fonts.conf", &status) != 0)
        return errno == ENOENT ? 0 : 171; // Resource-free finite probes remain supported.
    // GPU qualification may precede the generic entry. Both use the same
    // process-wide catalog, installed before any page or font lookup.
    if (!installed_resource_fonts()) {
        auto provider = AluminOS::initialize_native_resources();
        if (provider.is_error()) return 172;
        installed_resource_fonts() = &Gfx::FontDatabase::the().install_system_font_provider(provider.release_value());
    }
    auto& fonts = *installed_resource_fonts();
    auto sans = fonts.get_font("Liberation Sans"_utf16_fly_string, 14, 400, 5, 0);
    auto serif = fonts.get_font("Liberation Serif"_utf16_fly_string, 14, 400, 5, 0);
    auto mono = fonts.get_font("Liberation Mono"_utf16_fly_string, 14, 400, 5, 0);
    if (!sans || !serif || !mono || sans == serif || sans == mono) return 173;
    auto generic = fonts.resolve_family("sans-serif"sv, 400, 0);
    if (!generic.has_value() || generic.value() != "Liberation Sans"_utf16_fly_string) return 174;
    auto rules = WebView::load_site_compatibility_data();
    if (rules.is_error() || !rules.value().is_array() || rules.value().as_array().size() != 2) return 175;
    fprintf(stderr, "current-resources: uri=loaded site-compatibility=parsed fonts=three-families generic-sans=resolved provider=shared-catalog\n");
    return 0;
}
