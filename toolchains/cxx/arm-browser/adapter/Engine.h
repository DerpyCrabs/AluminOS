#pragma once
#include <AluminOSBrowser/NativeView.h>
#include <LibGfx/Font/FontDatabase.h>
namespace AluminOSBrowser {
// Call exactly once after native libc/TLS/constructors, owner-loop integration,
// fonts/resources and the real system palette are ready. Provider outlives VM.
// This port currently owns one view. Do not call from a callback or other thread.
Web::WebIDL::ExceptionOr<GC::Root<NativeView>> initialize_engine(
    Gfx::SystemFontProvider&, Gfx::Palette, Web::DevicePixelRect, u64 view_id);
}
