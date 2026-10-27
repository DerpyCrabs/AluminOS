#include <AluminOSBrowser/Engine.h>
#include <AluminOSBrowser/CoreLoop.h>
#include <AluminOSBrowser/EventLoop.h>
#include <AluminOSBrowser/ImageCodec.h>
#include <aluminos/browser-v1.h>
#include <LibGC/Heap.h>
#include <LibJS/Runtime/VM.h>
#include <LibRequests/RequestClient.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/Loader/ResourceLoader.h>
#include <LibWebView/Plugins/FontPlugin.h>
#include <AK/Debug.h>
#include <LibGfx/Font/Font.h>
#include <LibGfx/Font/GlobalFontConfig.h>
namespace AluminOSBrowser {
// One startup observation after the genuine plugin selects its mappings. No
// provider, Fontconfig configuration, fallback or rendering behavior is changed.
static void diagnose_fonts(Gfx::SystemFontProvider& fonts)
{
    auto direct = fonts.get_font("Liberation Sans"_fly_string, 16, 400, Gfx::FontWidth::Normal, 0);
    if (direct)
        dbgln("AluminOS-font direct family={} i={} W={}", direct->family(), direct->glyph_width('i'), direct->glyph_width('W'));
    else
        dbgln("AluminOS-font direct Liberation Sans unavailable");
    auto& plugin = Web::Platform::FontPlugin::the();
    dbgln("AluminOS-font selected sans={} serif={} mono={}",
        plugin.generic_font_name(Web::Platform::GenericFont::SansSerif),
        plugin.generic_font_name(Web::Platform::GenericFont::Serif),
        plugin.generic_font_name(Web::Platform::GenericFont::Monospace));
    auto normal = plugin.default_font(16);
    auto& fixed = plugin.default_fixed_width_font();
    if (normal)
        dbgln("AluminOS-font default family={} i={} W={} fixed={}", normal->family(), normal->glyph_width('i'), normal->glyph_width('W'), fixed.family());
    else
        dbgln("AluminOS-font default unavailable fixed={}", fixed.family());
    auto* config = Gfx::GlobalFontConfig::the().get();
    for (auto const* name : { "sans-serif", "serif", "monospace" }) {
        auto* pattern = FcPatternCreate();
        auto literal = pattern && FcPatternAddString(pattern, FC_FAMILY, reinterpret_cast<FcChar8 const*>(name));
        if (!config || !pattern || !literal) {
            dbgln("AluminOS-font fontconfig query={} unavailable", name);
            if (pattern) FcPatternDestroy(pattern);
            continue;
        }
        auto substituted = FcConfigSubstitute(config, pattern, FcMatchPattern);
        FcDefaultSubstitute(pattern);
        auto scalable = FcPatternAddBool(pattern, FC_SCALABLE, FcTrue);
        auto variable = FcPatternAddBool(pattern, FC_VARIABLE, FcFalse);
        FcResult result {};
        auto* matched = FcFontMatch(config, pattern, &result);
        FcChar8* family = nullptr;
        FcChar8* file = nullptr;
        auto family_result = matched ? FcPatternGetString(matched, FC_FAMILY, 0, &family) : FcResultNoMatch;
        auto file_result = matched ? FcPatternGetString(matched, FC_FILE, 0, &file) : FcResultNoMatch;
        dbgln("AluminOS-font fontconfig query={} substitute={} scalable={} variable={} match={} family-status={} family={} file-status={} file={}",
            name, substituted, scalable, variable, static_cast<int>(result), static_cast<int>(family_result),
            family ? reinterpret_cast<char const*>(family) : "<none>", static_cast<int>(file_result), file ? reinterpret_cast<char const*>(file) : "<none>");
        if (matched) FcPatternDestroy(matched);
        FcPatternDestroy(pattern);
    }
}

Web::WebIDL::ExceptionOr<GC::Root<NativeView>> initialize_engine(
    Gfx::SystemFontProvider& fonts, Gfx::Palette palette, Web::DevicePixelRect screen, u64 view_id)
{
    aluminos_browser_v1_assert_owner_thread();
    static bool initialized = false;
    VERIFY(!initialized);
    initialized = true;
    install_core_loop();
    // These plugins and the upstream main-thread VM have component lifetime.
    static EventLoop loop;
    static ImageCodec image_codec;
    Web::Platform::EventLoopPlugin::install(loop);
    Web::Platform::ImageCodecPlugin::install(image_codec);
    Web::Platform::FontPlugin::install(*new WebView::FontPlugin(false, &fonts));
    diagnose_fonts(fonts);
    Web::Bindings::initialize_main_thread_vm(Web::Bindings::AgentType::SimilarOriginWindow);
    auto& vm = Web::Bindings::main_thread_vm();
    Web::ResourceLoader::initialize(vm.heap(), Requests::RequestClient::create());
    auto view = GC::make_root(vm.heap().allocate<NativeView>(view_id, move(palette), screen));
    TRY(view->initialize_page(vm));
    return view;
}
}
