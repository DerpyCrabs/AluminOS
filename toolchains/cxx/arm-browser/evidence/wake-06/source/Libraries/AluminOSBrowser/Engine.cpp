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
namespace AluminOSBrowser {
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
    Web::Bindings::initialize_main_thread_vm(Web::Bindings::AgentType::SimilarOriginWindow);
    auto& vm = Web::Bindings::main_thread_vm();
    Web::ResourceLoader::initialize(vm.heap(), Requests::RequestClient::create());
    auto view = GC::make_root(vm.heap().allocate<NativeView>(view_id, move(palette), screen));
    TRY(view->initialize_page(vm));
    return view;
}
}
