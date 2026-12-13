// SPDX-License-Identifier: MIT
#pragma once
#include <LibGfx/Font/Font.h>
#include <LibGfx/Font/FontDatabase.h>
#include <page-font.h>

class FixtureFontProvider final : public Gfx::SystemFontProvider {
public:
    AK_ALLOC_WITH_KMALLOC;
    FixtureFontProvider() : m_face(MUST(Gfx::Typeface::try_load_from_temporary_memory({page_font_data, sizeof(page_font_data)}))) { }
    // The finite pixel fixtures ship one face. Resolve generic families through
    // this provider even in ordinary (non-layout-test) WebContent mode.
    Optional<Utf16FlyString> resolve_family(StringView, u16, u8) override { return m_face->family(); }
    RefPtr<Gfx::Font> get_font(Utf16FlyString const& family, float size, unsigned, unsigned, unsigned,
        Optional<Gfx::FontVariationSettings> const& variations, Optional<Gfx::ShapeFeatures> const& features) override
    {
        if (family != m_face->family()) return nullptr;
        return m_face->font(size, variations.value_or({}), features.value_or({}));
    }
    void for_each_typeface_with_family_name(Utf16FlyString const& family, Function<void(Gfx::Typeface const&)> callback) override
    {
        if (family == m_face->family()) callback(*m_face);
    }
private:
    NonnullRefPtr<Gfx::Typeface> m_face;
};


inline Gfx::SystemFontProvider*& installed_resource_fonts()
{
    static Gfx::SystemFontProvider* provider = nullptr;
    return provider;
}

inline Gfx::SystemFontProvider& fixture_font_provider()
{
    if (auto* provider = installed_resource_fonts()) return *provider;
    static auto& fonts = Gfx::FontDatabase::the().install_system_font_provider(make<FixtureFontProvider>());
    return fonts;
}
