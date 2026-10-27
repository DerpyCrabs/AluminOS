// Target-only probe, ready for a native owner-thread harness; not an executed
// test unless explicitly called after native libc/TLS/constructors startup.
#include <LibCore/AnonymousBuffer.h>
#include <LibGfx/Palette.h>
#include <LibGfx/SystemTheme.h>
#include <stdint.h>

extern "C" unsigned aluminos_native_memory_ownership_probe();
extern "C" unsigned aluminos_native_memory_ownership_probe()
{
    auto zero = Core::AnonymousBuffer::create_with_size(0);
    if (!zero.is_error() || zero.error().code() != EINVAL) return 1;
    auto overflow = Core::AnonymousBuffer::create_with_size(SIZE_MAX);
    if (!overflow.is_error() || overflow.error().code() != EOVERFLOW) return 2;
    auto fd = Core::AnonymousBuffer::create_from_anon_fd(7, 4096);
    if (!fd.is_error() || fd.error().code() != ENOTSUP) return 3;
    Core::AnonymousBuffer survivor;
    {
        auto result = Core::AnonymousBuffer::create_with_size(4097);
        if (result.is_error()) return 4;
        auto owner = result.release_value();
        if (!owner.is_valid() || owner.size() != 4097 || owner.fd() != -1) return 5;
        if (reinterpret_cast<uintptr_t>(owner.data<void>()) % PAGE_SIZE) return 6;
        for (size_t i = 0; i < owner.size(); ++i)
            if (owner.data<unsigned char>()[i]) return 7;
        survivor = owner;
        survivor.data<unsigned char>()[4096] = 0x5a;
        if (owner.data<unsigned char>()[4096] != 0x5a) return 8;
    }
    if (survivor.data<unsigned char>()[4096] != 0x5a) return 9;
    survivor = {};
    // Exercise the exact impl overload formerly unavailable on this platform.
    auto direct = Core::AnonymousBufferImpl::create(17);
    if (direct.is_error()) return 10;
    if (direct.value()->ref_count() != 1) return 11;
    {
        auto second = direct.value();
        if (second->ref_count() != 2) return 12;
    }
    if (direct.value()->ref_count() != 1) return 13;
    return 0;
}
extern "C" unsigned aluminos_native_memory_palette_probe();
extern "C" unsigned aluminos_native_memory_palette_probe()
{
    // Requires the genuine pinned resource bundle through native filesystem.
    auto result = Gfx::load_system_theme("/res/themes/Default.ini");
    if (result.is_error()) return 20;
    auto palette = Gfx::Palette(Gfx::PaletteImpl::create_with_anonymous_buffer(result.release_value()));
    if (palette.window().value() != 0xffd4d0c8 || palette.window_text().value() != 0xff000000) return 21;
    auto copy = palette;
    copy.set_color(Gfx::ColorRole::Window, Gfx::Color::Red);
    if (palette.window().value() != 0xffd4d0c8 || copy.window() != Gfx::Color::Red) return 22;
    return 0;
}
