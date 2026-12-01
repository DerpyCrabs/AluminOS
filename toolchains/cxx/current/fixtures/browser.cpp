// SPDX-License-Identifier: MIT
#include "derpbird.h"
#include "../services/NativeBrowser.h"
#include "../../../../personality/derp-desktop/ScriptValues.h"
#include "../../../../personality/derp-desktop/SurfaceDocument.h"
#include <LibJS/Runtime/Promise.h>
#include "../services/NativeBrowserViews.h"
#include "../services/NativeShellDocuments.h"
#include "../services/NativeInputEvents.h"
#include "../../../../personality/browser-shell/Bindings.h"
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/FunctionObject.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibGC/Root.h>
#include "../services/NativeWebUI.h"
#include "../services/NativeActions.h"
#include <AK/JsonObject.h>
#include <AK/JsonArray.h>
#include "../services/BrowserServices.h"
#include "../services/NativeHttpBackend.h"
#include "../services/OwnerHttpBackend.h"
#include "FontProvider.h"
#include <AK/Atomic.h>
#include <AK/ThreadID.h>
#include <LibCore/Timer.h>
#include <LibGfx/Bitmap.h>
#include <LibURL/Parser.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/WebContentClient.h>
#include <stdio.h>

namespace {
Optional<AK::ThreadID> binding_owner;
AluminOS::NativeShellDocuments* shell_documents;
unsigned native_document_calls;
Optional<GC::Root<JS::Object>> retained_binding;
void install_probe_bindings(JS::Realm& realm, JS::Object& global, u64 view)
{
    VERIFY(binding_owner->is_current_thread() && view == 43 && !retained_binding.has_value());
    MUST(shell_documents->bind(view,global));
    VERIFY(shell_documents->bind(view,global).error().code() == EALREADY);
    VERIFY(shell_documents->bind(0,global).error().code() == EINVAL);
    VERIFY(shell_documents->document(view) && !shell_documents->document(999));
    VERIFY(shell_documents->invoke(view,nullptr).error().code() == EINVAL);
    {
        Web::HTML::TemporaryExecutionContext context(realm);
        auto& vm = realm.vm();
        auto bound = shell_documents->document(view);
        VERIFY(AluminOSDerp::source_document(vm,bound) == bound->id());
        VERIFY(!AluminOSDerp::source_document(vm,{}).has_value());
        auto unicode = AluminOSDerp::js_string(vm,"папка/😀.txt"sv);
        VERIFY(MUST(JS::Value(unicode).to_utf16_string(vm)).to_utf8() == "папка/😀.txt"sv);
        auto accepted = MUST(AluminOSDerp::promise(vm,true,unicode));
        auto& resolved = as<JS::Promise>(accepted.as_object());
        VERIFY(resolved.state() == JS::Promise::State::Fulfilled);
        VERIFY(MUST(resolved.result().to_utf16_string(vm)).to_utf8() == "папка/😀.txt"sv);
        auto denied = MUST(AluminOSDerp::promise(vm,false));
        auto& rejected = as<JS::Promise>(denied.as_object());
        VERIFY(rejected.state() == JS::Promise::State::Rejected && rejected.result().is_object());
        rejected.set_is_handled();
    }
    VERIFY(MUST(shell_documents->invoke(view,[](u64 id, JS::VM& vm) -> u32 {
        VERIFY(id == 43 && vm.current_realm());
        shell_documents->revoke(id);
        VERIFY(!shell_documents->document(id));
        ++native_document_calls; return 17;
    })) == 17);
    MUST(shell_documents->bind(view,global));
    static AluminOSShell::Method const methods[] {
        { "answer"sv, 0, [](u64 id, JS::VM&) -> JS::ThrowCompletionOr<JS::Value> {
            VERIFY(binding_owner->is_current_thread() && id == 43); return JS::Value(42);
        } },
    };
    AluminOSShell::install_bindings(realm, global, view, "shellProbe"sv, methods);
    auto object = MUST(global.get(Utf16FlyString::from_utf8("shellProbe"sv)));
    auto function = MUST(object.as_object().get(Utf16FlyString::from_utf8("answer"sv)));
    retained_binding = GC::make_root(function.as_object());
}
AK::Atomic<unsigned> network_binding_calls { 0 };
void install_network_bindings(JS::Realm& realm, JS::Object& global, u64 view)
{
    VERIFY(binding_owner->is_current_thread() && view == 42);
    auto url = URL::Parser::basic_parse("https://example.invalid/second-native"sv).value();
    VERIFY(shell_documents->bind(view,global).error().code() == EACCES);
    MUST(shell_documents->bind(view,global,url));
    static AluminOSShell::Method const methods[] {
        { "answer"sv, 0, [](u64 id, JS::VM&) -> JS::ThrowCompletionOr<JS::Value> {
            VERIFY(id == 42 && binding_owner->is_current_thread());
            network_binding_calls.fetch_add(1); return JS::Value(73);
        } },
    };
    AluminOSShell::install_bindings(realm,global,view,"appProbe"sv,methods);
    network_binding_calls.fetch_add(1);
}
AK::Atomic<unsigned> surface_attached { 0 };
void install_surface_bindings(JS::Realm& realm, JS::Object& global, u64 view)
{
    VERIFY(binding_owner->is_current_thread() && view == 45);
    auto url = URL::Parser::basic_parse("https://example.invalid/desktop-surface.html"sv).value();
    MUST(shell_documents->bind(view,global,url));
    static AluminOSShell::Method const methods[] {
        { "attach"sv, 0, [](u64 id, JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> {
            VERIFY(id == 45 && binding_owner->is_current_thread());
            auto document = shell_documents->document(id);
            VERIFY(document && AluminOSDerp::source_document(vm,document) == document->id());
            VERIFY(document->url().serialize() == "https://example.invalid/desktop-surface.html"sv);
            VERIFY(document->origin().serialize() == "https://example.invalid"sv);
            surface_attached.fetch_add(1); return JS::js_undefined();
        } },
    };
    AluminOSShell::install_bindings(realm,global,view,"derpSurface"sv,methods);
}
constexpr auto page_html = "<!doctype html><title>native-frontend</title><style>html{background:blue}body{margin:0}div{position:absolute;left:40px;top:20px;width:40px;height:40px;background:red}</style><div></div>"sv;
AK::Atomic<unsigned> frame_capture_releases { 0 }, rejected_capture_releases { 0 };
void release_frame_capture(u64 id) { VERIFY(id == 1 || id == 2 || id == 3); frame_capture_releases.fetch_add(1); }
struct Observed { AK::Atomic<bool> frame { false }, resized { false }, captured { false }, resized_capture { false }, recaptured { false }, second { false }, survivor_resized { false }; AK::Atomic<unsigned> requests { 0 }, retired { 0 }; };
class Presentation final : public AluminOS::NativePresentation {
public:
    explicit Presentation(Observed& observed) : m_observed(observed) { }
    void allocate(Web::CompositorContextId context, Vector<i32> ids, Vector<NonnullRefPtr<Gfx::PaintingSurface>>&& surfaces) override
    {
        VERIFY(ids.size() == surfaces.size());
        if (!m_surfaces.contains(context)) m_surfaces.set(context, {});
        auto& buffers = m_surfaces.find(context)->value;
        for (size_t i = 0; i < ids.size(); ++i) buffers.set(ids[i], move(surfaces[i]));
    }
    void retire(Web::CompositorContextId context, Vector<i32> ids) override
    {
        auto it = m_surfaces.find(context);
        if (it != m_surfaces.end()) {
            for (auto id : ids) it->value.remove(id);
            if (it->value.is_empty()) m_surfaces.remove(it);
        }
    }
    void present_with_capture(Web::CompositorContextId context, Gfx::IntRect content, Gfx::IntRect damage, i32 id, double scale, RefPtr<AluminOS::NativeFrameCapture> capture) override
    {
        m_capture = move(capture);
        present(context, content, damage, id, scale);
        m_capture = nullptr;
    }
    void present(Web::CompositorContextId context, Gfx::IntRect content, Gfx::IntRect, i32 id, double) override
    {
        VERIFY(content.size() != Gfx::IntSize(1,1)); // Hidden runtime has no presentation.
        auto surface = m_surfaces.find(context)->value.get(id).value();
        auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, surface->size()));
        surface->read_into_bitmap(*bitmap);
        if ((bitmap->size() == Gfx::IntSize(128, 80) || bitmap->size() == Gfx::IntSize(64, 48))
            && bitmap->get_pixel(2, 2) == Gfx::Color::Blue && bitmap->get_pixel(50, 32) == Gfx::Color::Red) {
            if (m_capture && content.size() == Gfx::IntSize(128,80)) {
                VERIFY(m_capture->id == 1 && m_capture->view == 41 && m_capture->width == 128 && m_capture->height == 80);
                m_observed.captured.store(true);
            }
            if (m_capture && content.size() == Gfx::IntSize(64,48)) {
                VERIFY((m_capture->id == 2 || m_capture->id == 3) && m_capture->view == 41 && m_capture->width == 64 && m_capture->height == 48);
                if (m_capture->id == 3) { VERIFY(m_capture->revision == 13); m_observed.recaptured.store(true); }
                m_observed.resized_capture.store(true);
            }
            if (bitmap->width() == 128) m_observed.frame.store(true);
            else m_observed.resized.store(true);
        }
        if (bitmap->size() == Gfx::IntSize(96, 64) && bitmap->get_pixel(2, 2) == Gfx::Color(0, 255, 0))
            m_observed.second.store(true);
        // A retained backing may be larger than the viewport while resizing.
        if (content.size() == Gfx::IntSize(80, 56) && bitmap->size().contains(content.size())
            && bitmap->get_pixel(2, 2) == Gfx::Color(0, 255, 0) && bitmap->get_pixel(79, 55) == Gfx::Color::Red)
            m_observed.survivor_resized.store(true);
        release_buffer(context, id);
    }
    void shutdown() override { m_observed.retired.fetch_add(m_surfaces.size()); m_surfaces.clear(); }
    void unbind(Web::CompositorContextId context) override
    {
        if (m_surfaces.remove(context)) m_observed.retired.fetch_add(1);
    }
private:
    Observed& m_observed;
    RefPtr<AluminOS::NativeFrameCapture> m_capture;
    HashMap<Web::CompositorContextId, HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>>> m_surfaces;
};
class Operation final : public AluminOS::NativeHttpOperation {
public:
    Operation(AluminOS::NativeHttpCallbacks callbacks, StringView html, Vector<HTTP::Header> headers = {}, bool padded = true) : m_callbacks(move(callbacks)), m_headers(move(headers))
    {
        // Exceed the retained lease window before the meaningful HTML. Normal
        // navigation must release its sniffing lease and keep streaming.
        if (!padded) m_body = MUST(ByteBuffer::copy(html.bytes()));
        else {
        m_body = MUST(ByteBuffer::create_uninitialized(512 * KiB + html.length() + 7));
        memcpy(m_body.data(), "<!--", 4);
        memset(m_body.data() + 4, ' ', 512 * KiB);
        memcpy(m_body.data() + 4 + 512 * KiB, "-->", 3);
        memcpy(m_body.data() + 7 + 512 * KiB, html.characters_without_null_termination(), html.length());
        }
        m_headers.append({ "Content-Type", "text/html; charset=utf-8" });
        m_timer = Core::Timer::create_repeating(AK::Duration::from_milliseconds(1), [this] {
            if (m_done) return;
            if (!m_sent) m_callbacks.headers(200, move(m_headers));
            auto count = min(size_t(16 * KiB), m_body.size() - m_sent);
            auto bytes = m_body.bytes().slice(m_sent, count);
            m_sent += count;
            m_callbacks.body(bytes);
            if (m_sent == m_body.size()) {
                m_done = true;
                m_timer->stop();
                m_callbacks.finish({});
            }
        });
    }
    ~Operation() override { cancel(); }
    void pause(bool paused) override
    {
        if (paused) m_timer->stop();
        else if (!m_done) m_timer->start();
    }
    void cancel() override { m_done = true; m_timer->stop(); }
private:
    AluminOS::NativeHttpCallbacks m_callbacks;
    Vector<HTTP::Header> m_headers;
    RefPtr<Core::Timer> m_timer;
    ByteBuffer m_body;
    size_t m_sent { 0 };
    bool m_done { false };
};
class Backend final : public AluminOS::NativeHttpBackend {
public:
    explicit Backend(Observed& observed) : m_observed(observed) { }
    ~Backend() override { VERIFY(m_owner.is_current_thread()); }
    bool supports_protocol(StringView protocol) const override { VERIFY(m_owner.is_current_thread()); return protocol == "https"sv; }
    ErrorOr<NonnullOwnPtr<AluminOS::NativeHttpOperation>> start(AluminOS::NativeHttpRequest const& request, AluminOS::NativeHttpCallbacks callbacks) override
    {
        VERIFY(m_owner.is_current_thread());
        if (request.method != "GET") return Error::from_errno(ENOENT);
        auto url = request.url.serialize();
        if (request.url.serialize_path().starts_with("/profile-http/"sv)) {
            ByteString cookies;
            for (auto const& header : request.headers)
                if (header.name.equals_ignoring_ascii_case("Cookie"sv)) cookies = header.value;
            auto path = request.url.serialize_path();
            bool accepted = false;
            Vector<HTTP::Header> headers;
            if (path == "/profile-http/one"sv) {
                accepted = cookies.contains("profile=one"sv) && !cookies.contains("profile=two"sv);
                headers.append({ "Set-Cookie", "network=one; Path=/; Secure; SameSite=Lax" });
            } else if (path == "/profile-http/two"sv) {
                accepted = cookies.contains("profile=two"sv) && !cookies.contains("network=one"sv) && !cookies.contains("profile=one"sv);
                headers.append({ "Set-Cookie", "network=two; Path=/; Secure; SameSite=Lax" });
            } else if (path == "/profile-http/check-one"sv)
                accepted = cookies.contains("network=one"sv) && !cookies.contains("network=two"sv);
            else if (path == "/profile-http/ordinary"sv)
                accepted = !cookies.contains("network="sv) && !cookies.contains("profile="sv);
            if (path == "/profile-http/nav-one"sv) {
                accepted = cookies.contains("profile=one"sv) && cookies.contains("network=one"sv) && !cookies.contains("network=two"sv);
                fprintf(stderr,"profile-navigation: cookies=%s accepted=%d\n",cookies.characters(),accepted);
                m_observed.requests.fetch_add(1);
                return make<Operation>(move(callbacks),accepted ? "<!doctype html><title>http-navigation-ok</title>"sv : "<!doctype html><title>http-navigation-bad</title>"sv,Vector<HTTP::Header>{},false);
            }
            m_observed.requests.fetch_add(1);
            return make<Operation>(move(callbacks),accepted ? "ok"sv : "wrong-cookie"sv,move(headers),false);
        }
        StringView html;
        if (url == "https://example.invalid/native-frontend"sv) html = page_html;
        else if (url == "https://example.invalid/second-native"sv)
            html = "<!doctype html><title>second-native-tab</title><style>html{background:lime}</style>"sv;
        else if (url == "https://example.invalid/hidden-runtime"sv)
            html = "<!doctype html><script>setTimeout(() => document.title = document.hidden && document.visibilityState === 'hidden' ? 'hidden-runtime-live' : 'runtime-visible', 0)</script>"sv;
        else return Error::from_errno(ENOENT);
        m_observed.requests.fetch_add(1);
        return make<Operation>(move(callbacks),html);
    }
private:
    Observed& m_observed;
    AK::ThreadID m_owner { AK::ThreadID::current() };
};
class Network final : public AluminOS::ComponentService {
public:
    explicit Network(NonnullOwnPtr<AluminOS::OwnerHttpBackend> value) : backend(move(value)) { }
    void shutdown() override { backend = nullptr; }
    OwnPtr<AluminOS::OwnerHttpBackend> backend;
};
}
uint32_t current_browser_probe()
{
    VERIFY(AluminOS::native_key_event(2,0x41,0,'a',0).is_error());
    VERIFY(AluminOS::native_key_event(1,0x41,0,0xd800,0).is_error());
    VERIFY(AluminOS::native_key_event(1,0xffffffff,0,'a',0).is_error());
    VERIFY(AluminOS::native_pointer_event(7,0,0,0,0,0,0,0).is_error());
    auto scroll = MUST(AluminOS::native_pointer_event(6,0,0,0,0,0,0,7));
    VERIFY(scroll.wheel_delta_precision == Web::WheelDeltaPrecision::Precise);
    VERIFY(scroll.wheel_delta_y == 7 && scroll.wheel_tick_120ths_y == 21);
    VERIFY(AluminOS::native_pointer_event(0,0,0,3,0,0,0,0).is_error());
    VERIFY(AluminOS::native_pointer_event(2,0,0,0,32,0,0,0).is_error());
    Observed observed;
    AluminOS::NativeShellDocuments documents;
    shell_documents = &documents;
    native_document_calls = 0;
    ScopeGuard clear_documents = [&] { shell_documents = nullptr; };
    auto os_loop = Core::EventLoop::current_weak();
    auto os_owner = AK::ThreadID::current();
    binding_owner = os_owner;
    auto bindings = AluminOS::NativeDocumentBindings::create(43, install_probe_bindings);
    auto wrong_bindings = AluminOS::NativeDocumentBindings::create(42, install_probe_bindings);
    surface_attached.store(0);
    auto surface_url = URL::Parser::basic_parse("https://example.invalid/desktop-surface.html"sv).value();
    auto surface_bindings = MUST(AluminOS::NativeDocumentBindings::create_for_url(45,install_surface_bindings,surface_url));
    network_binding_calls.store(0);
    auto application_url = URL::Parser::basic_parse("https://example.invalid/second-native"sv).value();
    VERIFY(AluminOS::NativeDocumentBindings::create_for_url(42,install_network_bindings,URL::about_srcdoc()).is_error());
    auto chrome = URL::Parser::basic_parse("about:derpbird"sv).value();
    auto chrome_bindings = MUST(AluminOS::NativeDocumentBindings::create_for_url(42,install_network_bindings,chrome));
    VERIFY(chrome_bindings->allows(chrome));
    for (auto spelling : { "about:derpbird?app"sv, "about:derpbird#app"sv, "about:derpbird-other"sv }) {
        auto other = URL::Parser::basic_parse(spelling).value();
        VERIFY(!chrome_bindings->allows(other));
        VERIFY(AluminOS::NativeDocumentBindings::create_for_url(42,install_network_bindings,other).is_error());
    }
    auto app_bindings = MUST(AluminOS::NativeDocumentBindings::create_for_url(42,install_network_bindings,application_url));
    auto other_path = MUST(AluminOS::NativeDocumentBindings::create_for_url(42,install_network_bindings,
        URL::Parser::basic_parse("https://example.invalid/different"sv).value()));
    VERIFY(!app_bindings->allows(URL::Parser::basic_parse("https://other.invalid/second-native"sv).value()));
    AK::Atomic<unsigned> os_calls { 0 };
    RefPtr<Core::WeakEventLoopReference> network_loop;
    Backend source_backend(observed);
    AluminOS::NativeHttpBackend* backend = nullptr;
    AK::Atomic<bool> network_ready { false };
    auto network = MUST(AluminOS::NativeComponent::start([&]() -> AluminOS::NativeComponent::InitResult {
        auto service = make<Network>(TRY(AluminOS::OwnerHttpBackend::create(os_loop, source_backend)));
        backend = service->backend.ptr();
        network_loop = Core::EventLoop::current_weak();
        network_ready.store(true, AK::MemoryOrder::memory_order_release);
        return service;
    }, 2 * MiB));
    bool network_expired = false;
    auto network_deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { network_expired = true; });
    auto network_poll = Core::Timer::create_repeating(AK::Duration::from_milliseconds(1), [] { });
    network_deadline->start(); network_poll->start();
    while (!network_ready.load(AK::MemoryOrder::memory_order_acquire) && !network_expired) Core::EventLoop::current().pump();
    VERIFY(!network_expired);
    network_deadline->stop(); network_poll->stop();
    RefPtr<Core::WeakEventLoopReference> compositor_loop;
    AK::Atomic<bool> compositor_ready { false };
    auto compositor = MUST(AluminOS::NativeComponent::start([&]() -> AluminOS::NativeComponent::InitResult {
        class Host final : public AluminOS::ComponentService { public: void shutdown() override { } };
        compositor_loop = Core::EventLoop::current_weak();
        compositor_ready.store(true, AK::MemoryOrder::memory_order_release);
        return make<Host>();
    }, 8 * MiB));
    network_expired = false;
    network_deadline->start(); network_poll->start();
    while (!compositor_ready.load(AK::MemoryOrder::memory_order_acquire) && !network_expired) Core::EventLoop::current().pump();
    VERIFY(!network_expired);
    network_deadline->stop(); network_poll->stop();
    // Synchronous compositor/request IPC cannot target the WebContent owner.
    for (auto const& conflicting : { compositor_loop, network_loop }) {
        auto invalid = AluminOS::browser_service_factory(fixture_font_provider(), *compositor_loop,
            []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; }, {}, backend, network_loop, conflicting);
        VERIFY(invalid(WebView::ProcessType::WebContent, {}, {}).error().code() == EDEADLK);
    }
    unsigned web_content_starts = 0;
    auto factory = AluminOS::browser_service_factory(fixture_font_provider(), *compositor_loop,
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; },
        [&](u64) -> NonnullOwnPtr<AluminOS::NativePresentation> { return make<Presentation>(observed); }, backend, network_loop, os_loop);
    WebView::Process::set_native_factory([&](WebView::ProcessType type, Core::ProcessSpawnOptions const& options,
        IPC::TransportHandle handle) -> ErrorOr<WebView::Process::OwnedHandle> {
        auto component = TRY(factory(type, options, move(handle)));
        if (type == WebView::ProcessType::WebContent) {
            ++web_content_starts;
        }
        return component;
    });
    ScopeGuard reset = [] { WebView::Process::set_native_factory({}); };
    auto frontend = MUST(AluminOS::NativeComponent::start([&]() -> AluminOS::NativeComponent::InitResult {
        auto ui_owner = AK::ThreadID::current();
        auto actions = MUST(AluminOS::NativeActions::create(os_loop, [&](u64 capability, StringView name, JsonValue data) -> ErrorOr<JsonValue> {
            VERIFY(os_owner.is_current_thread());
            os_calls.fetch_add(1);
            if (capability != 7) return Error::from_errno(EACCES);
            if (name == "stale-binding"sv) {
                VERIFY(retained_binding.has_value());
                VERIFY(!documents.document(43));
                VERIFY(documents.invoke(43,[](u64, JS::VM&) -> u32 { VERIFY_NOT_REACHED(); }).error().code() == ENOENT);
                documents.revoke(43);
                VERIFY(!documents.document(43));
                VERIFY(native_document_calls == 1);
                Web::HTML::TemporaryExecutionContext context(*static_cast<JS::FunctionObject&>(*retained_binding.value()).realm());
                auto& vm = Web::Bindings::main_thread_vm();
                auto* stale_window = Web::HTML::window_from_global_object(vm.global_object());
                VERIFY(stale_window && !AluminOSDerp::source_document(vm,&stale_window->associated_document()).has_value());
                auto result = JS::call(Web::Bindings::main_thread_vm(), JS::Value(&*retained_binding.value()), JS::js_undefined());
                VERIFY(result.is_error());
                retained_binding.clear();
                return JsonValue(true);
            }
            if (name == "queue"sv) return data;
            if (name != "probe"sv) return Error::from_errno(ENOTSUP);
            VERIFY(data.is_object() && data.as_object().get_i32("value"sv) == 7);
            JsonObject reply; reply.set("value"sv, 8);
            return JsonValue(move(reply));
        }));
        {
            unsigned completed = 0;
            for (unsigned i = 0; i < 32; ++i) {
                MUST(actions->invoke(7, "queue"_string, i, [&, i](int status, JsonValue value) {
                    VERIFY(ui_owner.is_current_thread() && !status && value.as_integer<u32>() == i);
                    VERIFY(completed++ == i);
                }));
            }
            VERIFY(actions->invoke(7, "queue"_string, {}, [](auto, auto) { VERIFY_NOT_REACHED(); }).error().code() == EBUSY);
            bool timeout = false;
            auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { timeout = true; });
            deadline->start();
            while (completed != 32 && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            bool denied = false;
            MUST(actions->invoke(99, "probe"_string, {}, [&](int status, auto) { VERIFY(status == EACCES); denied = true; }));
            while (!denied && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            VERIFY(actions->invoke(0, "queue"_string, {}, [](auto, auto) { VERIFY_NOT_REACHED(); }).is_error());
            JsonValue deep;
            for (unsigned i = 0; i < 20; ++i) { JsonArray array; array.append(move(deep)); deep = move(array); }
            VERIFY(actions->invoke(7, "queue"_string, move(deep), [](auto, auto) { VERIFY_NOT_REACHED(); }).is_error());
            deadline->stop();
        }
        char name[] = "Ladybird", profile[] = "--profile-path=/native-profile/frontend", no_blocker[] = "--disable-content-blocker";
        char* argv[] = { name, profile, no_blocker };
        StringView args[] = { { name, sizeof(name) - 1 }, { profile, sizeof(profile) - 1 }, { no_blocker, sizeof(no_blocker) - 1 } };
        // The Cxx fixture has no browser runtime configuration/executable. The
        // production entry can use the personality's configured executable path.
        OwnPtr<AluminOS::NativeBrowser> app = MUST(AluminOS::NativeBrowser::create({ 3, argv, { args, 3 } }, Core::EventLoop::current(), ByteString("/bin/Ladybird")));
        if (installed_resource_fonts()) {
            VERIFY(!app->reload_site_compatibility_data().is_error());
            VERIFY(app->site_compatibility_data().as_array().size() == 2);
        }
        {
            AluminOS::NativeBrowserViews views(40);
            VERIFY(views.create(0,{128,80}).is_error());
            VERIFY(views.create(41,{0,80}).is_error());
            auto& view = *MUST(views.create(41,{128,80}));
            VERIFY(views.find(41) == &view && !views.find(42));
            VERIFY(!views.create(40,{128,80}).is_error());
            VERIFY(views.close(40));
            VERIFY(views.create(40,{128,80}).is_error());
            VERIFY(views.create(41,{128,80}).is_error());
            frame_capture_releases.store(0);
            rejected_capture_releases.store(0);
            VERIFY(view.configure_frame(AluminOS::NativeFrameCapture::adopt(999,42,11,20,20,[](u64 id) {
                VERIFY(id == 999); rejected_capture_releases.fetch_add(1);
            })).is_error());
            VERIFY(rejected_capture_releases.load() == 1 && view.viewport_size() == Web::DevicePixelSize(128,80));
            MUST(view.configure_frame(AluminOS::NativeFrameCapture::adopt(1,41,11,128,80,release_frame_capture)));
            bool title = false, timeout = false, screen120 = false, screen60 = false;
            view.on_title_change = [&](Utf16String const& value) {
                title = value == "native-frontend"sv;
                screen120 = value == "native-screen-120"sv;
                screen60 = value == "native-screen-60"sv;
            };
            view.traversable().navigate(URL::Parser::basic_parse("https://example.invalid/native-frontend"sv).value());
            auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(5), [&] { timeout = true; });
            auto poll = Core::Timer::create_repeating(AK::Duration::from_milliseconds(5), [] { });
            deadline->start(); poll->start();
            while ((!title || !observed.frame.load() || !observed.captured.load()) && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            VERIFY(observed.requests.load() == 1);
            while (!view.metadata().complete && !timeout) Core::EventLoop::current().pump();
            auto original = view.metadata();
            VERIFY(!timeout && original.title == "native-frontend"sv && !original.back && !original.forward);
            VERIFY(original.url == "https://example.invalid/native-frontend"sv);
            AluminOSShell::ViewMetadata history_observed;
            auto& history_changed = view.traversable().on_session_history_changed;
            auto upstream_history_changed = move(history_changed);
            history_changed = [&view, &history_observed, &upstream_history_changed] {
                if (upstream_history_changed) upstream_history_changed();
                history_observed = view.metadata();
            };
            // A same-URL history entry changes buttons without changing URL/title.
            view.run_javascript("history.pushState({}, '', location.href)"_string);
            while (!view.metadata().back && !timeout) Core::EventLoop::current().pump();
            auto pushed = view.metadata();
            VERIFY(!timeout && pushed.document == original.document && !pushed.forward);
            VERIFY(pushed.url == original.url && history_observed.back);
            view.traverse_the_history_by_delta(-1);
            while ((!view.metadata().forward || view.metadata().url != original.url) && !timeout) Core::EventLoop::current().pump();
            auto returned = view.metadata();
            VERIFY(!timeout && !returned.back && returned.document == original.document);
            VERIFY(original.url == "https://example.invalid/native-frontend"sv); // Owned snapshot.
            // Remove the fixture's borrowed callback before its stack state dies.
            view.traversable().on_session_history_changed = move(upstream_history_changed);

            WebView::ViewImplementation::ScreenRects screens {
                .rects = { { 0, 0, 1920, 1080 }, { 1920, 0, 1280, 720 } },
                .available_rects = { { 0, 40, 1920, 1040 }, { 1920, 40, 1280, 680 } },
                .main_screen_index = 1,
            };
            view.set_window_position({ 1920, 0 });
            view.set_window_size({ 128, 80 });
            MUST(view.configure_display(screens, 29, 120.0));
            VERIFY(view.display_id() == 29 && view.maximum_frames_per_second() == 120.0);
            auto malformed = screens;
            malformed.available_rects.take_last();
            VERIFY(view.configure_display(move(malformed), 99, 60).is_error());
            VERIFY(view.configure_display(screens, 99, 0).is_error());
            VERIFY(view.display_id() == 29 && view.maximum_frames_per_second() == 120.0);
            view.run_javascript("document.title = screen.width === 1280 && screen.height === 720 && screen.availHeight === 680 ? 'native-screen-120' : 'screen-wrong'"_string);
            while (!screen120 && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            screens.main_screen_index = 0;
            view.set_window_position({ 0, 0 });
            MUST(view.configure_display(move(screens), 11, 60.0));
            view.run_javascript("document.title = screen.width === 1920 && screen.height === 1080 && screen.availHeight === 1040 ? 'native-screen-60' : 'screen-wrong'"_string);
            while (!screen60 && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout && view.display_id() == 11 && view.maximum_frames_per_second() == 60.0);
            VERIFY(view.attach_native_bindings(bindings).is_error());
            VERIFY(AluminOS::NativeWebUI::attach(view, [](auto&, auto, auto) { VERIFY_NOT_REACHED(); }).is_error());
            {
                VERIFY(views.open_url(42,{96,64},URL::Parser::basic_parse("http://example.invalid/second-native"sv).value()).is_error());
                VERIFY(!views.find(42));
                auto& second = *MUST(views.open_url(42,{96,64},URL::Parser::basic_parse("https://example.invalid/second-native"sv).value()));
                VERIFY(second.page().id() != view.page().id());
                VERIFY(&second.page().client() == &view.page().client());
                bool second_title = false;
                second.on_title_change = [&](Utf16String const& value) { second_title = value == "second-native-tab"sv; };
                while ((!second_title || !observed.second.load()) && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && observed.requests.load() == 2);
                VERIFY(second.url().serialize() == "https://example.invalid/second-native"sv);
                VERIFY(second.attach_native_bindings(wrong_bindings).is_error());
                VERIFY(second.attach_native_bindings(other_path).is_error());
                // Bypass frontend validation: WebContent must independently
                // reject a capability naming another URL on the same origin.
                second.page().client().async_install_native_document_bindings(second.page().id(),second.traversable().active_document().id(),other_path);
                MUST(second.attach_native_bindings(app_bindings));
                while (!network_binding_calls.load() && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && network_binding_calls.load() == 1);
                VERIFY(second.attach_native_bindings(app_bindings).error().code() == EALREADY);
                second.run_javascript("if (appProbe.answer() !== 73) throw new Error('native grant')"_string);
                while (network_binding_calls.load() != 2 && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout);
                second.page().client().async_install_native_document_bindings(second.page().id(),second.traversable().active_document().id(),app_bindings);
                auto retired_page_id = second.page().id();
                auto retired_before = observed.retired.load();
                auto retirement = AluminOS::NativeRetirement::create(42);
                VERIFY(!retirement->outcome().has_value());
                VERIFY(!views.close(42,AluminOS::NativeRetirement::create(43)) && views.find(42));
                VERIFY(views.close(42,retirement));
                while (!retirement->outcome().has_value() && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && retirement->outcome().value() == 0 && observed.retired.load() > retired_before);
                VERIFY(network_binding_calls.load() == 2); // Replayed grant did not install twice.
                auto missing = AluminOS::NativeRetirement::create(42);
                view.page().client().async_discard_native_page(retired_page_id,missing);
                while (!missing->outcome().has_value() && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && missing->outcome().value() == ENOENT);
                VERIFY(!views.find(42) && views.create(42,{96,64}).is_error());
            }
            // Closing one tab must leave the shared WebContent and first page live.
            MUST(view.configure_frame(AluminOS::NativeFrameCapture::adopt(2,41,12,64,48,release_frame_capture)));
            while ((!observed.resized.load() || !observed.resized_capture.load()) && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            MUST(view.configure_frame(AluminOS::NativeFrameCapture::adopt(3,41,13,64,48,release_frame_capture)));
            while (!observed.recaptured.load() && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            VERIFY(app->open_page_for_new_tab(WebView::IsPrivate::Yes).is_error());
            observed.second.store(false);
            bool survivor_title = false, survivor_loaded = false, bridge_title = false, bridge_absent = false, bindings_ready = false;
            unsigned bridge_calls = 0;
            bool input_ready = false, input_verified = false;
            auto& survivor = *MUST(views.create(43,{96,64}));
            survivor.on_load_finish = [&](auto const&) { survivor_loaded = true; };
            survivor.on_title_change = [&](Utf16String const& value) { survivor_title = value == "survivor-tab"sv; bridge_title = value == "native-bridge-ready"sv; bridge_absent = value == "bridge-absent"sv; bindings_ready = value == "native-bindings-ready"sv; input_ready = value == "native-input-ready"sv; input_verified = value == "native-input-verified"sv; };
            survivor.load_html(R"HTML(<!doctype html><title>survivor-tab</title><style>html{background:lime}div{position:fixed;right:0;bottom:0;width:8px;height:8px;background:red}</style><div></div><script>
                document.addEventListener('aluminos-native-ready', () => { if (shellProbe.answer() === 42) document.title = 'native-bindings-ready'; });
                document.addEventListener('WebUILoaded', () => ladybird.sendMessage('probe', {value:7}));
                document.addEventListener('WebUIMessage', e => {
                    if(e.detail.name === 'reply' && e.detail.data.value === 8) document.title = 'native-bridge-ready';
                });
                </script>)HTML"sv);
            while ((!survivor_title || !survivor_loaded || !observed.second.load()) && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            VERIFY(survivor.attach_native_bindings(wrong_bindings).is_error());
            MUST(survivor.attach_native_bindings(bindings));
            VERIFY(survivor.attach_native_bindings(bindings).error().code() == EALREADY);
            while (!bindings_ready && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            survivor.set_has_system_focus(true);
            survivor.run_javascript(R"JS(
                { let down = false, up = false, wheel = false;
                  const done = () => { if (down && up && wheel) document.title = 'native-input-verified'; };
                  document.addEventListener('keydown', e => { down = e.isTrusted && e.key === 'a'; done(); }, {once:true});
                  document.addEventListener('keyup', e => { up = e.isTrusted && e.key === 'a'; done(); }, {once:true});
                  document.addEventListener('wheel', e => { wheel = e.isTrusted && e.deltaY === 120; done(); }, {once:true});
                  document.title = 'native-input-ready'; }
            )JS"_string);
            while (!input_ready && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            auto* input_view = views.find(43);
            VERIFY(input_view && input_view != views.find(41));
            input_view->enqueue_input_event(MUST(AluminOS::native_key_event(1,0x41,0,'a',0)));
            input_view->enqueue_input_event(MUST(AluminOS::native_key_event(0,0x41,0,'a',0)));
            input_view->enqueue_input_event(MUST(AluminOS::native_pointer_event(4,8,9,0,0,0,0,120)));
            while (!input_verified && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);

            auto ui = MUST(AluminOS::NativeWebUI::attach(survivor, [&](auto& channel, auto name, auto data) {
                VERIFY(name == "probe"sv && data.is_object() && data.as_object().get_i32("value"sv) == 7);
                VERIFY(++bridge_calls == 1);
                auto weak = channel.template make_weak_ptr<AluminOS::NativeWebUI>();
                MUST(actions->invoke(7, move(name), move(data), [weak, ui_owner](int status, JsonValue reply) {
                    VERIFY(ui_owner.is_current_thread() && !status);
                    if (auto channel = weak.strong_ref()) VERIFY(channel->send("reply"_string, move(reply)));
                }));
            }));
            VERIFY(AluminOS::NativeWebUI::attach(survivor, [](auto&, auto, auto) { VERIFY_NOT_REACHED(); }).is_error());
            while (!bridge_title && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            RefPtr<WebView::WebContentPage> primary_page = view.page();
            VERIFY(views.close(41));
            VERIFY(!views.find(41) && !views.close(41));
            VERIFY(views.create(41,{128,80}).is_error());
            VERIFY(!primary_page->is_open() && survivor.page().is_open());
            survivor.resize({ 80, 56 });
            while ((!observed.survivor_resized.load() || observed.retired.load() < 2) && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            survivor.load_html("<!doctype html><script>document.title = typeof ladybird === 'undefined' && typeof shellProbe === 'undefined' ? 'bridge-absent' : 'bridge-leaked'</script>"sv);
            VERIFY(!ui->is_current() && !ui->send("late"_string, {}));
            while (!bridge_absent && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout && bridge_calls == 1 && !ui->is_current());
            bool stale_denied = false;
            MUST(actions->invoke(7, "stale-binding"_string, {}, [&](int status, JsonValue result) {
                VERIFY(!status && result.as_bool()); stale_denied = true;
            }));
            while (!stale_denied && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            ui->shutdown();
            {
                auto hidden_url = URL::Parser::basic_parse("https://example.invalid/hidden-runtime"sv).value();
                auto& runtime = *MUST(views.open_url(44,{1,1},hidden_url,{},false));
                VERIFY(!runtime.displayed());
                VERIFY(runtime.traversable().system_visibility_state() == Web::HTML::VisibilityState::Hidden);
                VERIFY(runtime.configure_frame(AluminOS::NativeFrameCapture::adopt(777,44,1,1,1,[](u64 id) { VERIFY(id == 777); })).error().code() == EACCES);
                bool runtime_live = false;
                runtime.on_title_change = [&](Utf16String const& value) { runtime_live = value == "hidden-runtime-live"sv; };
                while (!runtime_live && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && observed.requests.load() == 3);
                auto retired = AluminOS::NativeRetirement::create(44);
                VERIFY(views.close(44,retired));
                while (!retired->outcome().has_value() && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && retired->outcome().value() == 0 && survivor.page().is_open());
            }
            {
                auto html = MUST(String::from_utf8(AluminOSDerp::surface_document));
                VERIFY(views.open_document(45,{96,64},URL::about_srcdoc(),html).is_error());
                VERIFY(!views.find(45));
                auto& surface = *MUST(views.open_document(45,{96,64},surface_url,html));
                bool loaded = false;
                surface.on_load_finish = [&](auto const&) { loaded = true; };
                while (!loaded && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && surface.url() == surface_url && surface_attached.load() == 0);
                MUST(surface.attach_native_bindings(surface_bindings));
                while (!surface_attached.load() && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && surface_attached.load() == 1 && observed.requests.load() == 3);
                auto retired = AluminOS::NativeRetirement::create(45);
                VERIFY(views.close(45,retired));
                while (!retired->outcome().has_value() && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && retired->outcome().value() == 0);
            }
            {
                auto first_profile = views.storage_profile(1);
                auto second_profile = views.storage_profile(2);
                VERIFY(first_profile.ptr() == views.storage_profile(1).ptr());
                VERIFY(first_profile.ptr() != second_profile.ptr());
                auto check_storage = [&](u64 id, RefPtr<AluminOS::NativeStorageProfile> profile, StringView script, bool retain = false) {
                    timeout = false; deadline->restart(); // Fresh bound for each independent storage operation.
                    auto html = MUST(String::formatted("<!doctype html><script>try {{ {} }} catch(e) {{ document.title='storage-error:'+e.message; }}</script>",script));
                    auto& page = *MUST(views.open_document(id,{96,64},surface_url,html,{},move(profile)));
                    // Synchronous storage IPC can pump the frontend during
                    // navigation. Inspect retained title state as well as later
                    // events, so an already delivered result cannot be lost.
                    auto completed = [&] { auto title = page.title().to_utf8(); return title.bytes_as_string_view().starts_with("storage-"sv); };
                    while (!completed() && !timeout)
                        Core::EventLoop::current().pump();
                    auto value = page.title().to_utf8();
                    fprintf(stderr,"native-storage: view=%llu result=%.*s\n",static_cast<unsigned long long>(id),static_cast<int>(value.bytes_as_string_view().length()),value.bytes_as_string_view().characters_without_null_termination());
                    VERIFY(!timeout && value == "storage-ok"sv);
                    // Once navigation has begun, storage authority cannot switch.
                    VERIFY(page.page().set_native_storage_profile(first_profile).is_error());
                    if (retain) return;
                    auto retired = AluminOS::NativeRetirement::create(id);
                    VERIFY(views.close(id,retired));
                    while (!retired->outcome().has_value() && !timeout) Core::EventLoop::current().pump();
                    VERIFY(!timeout && retired->outcome().value() == 0);
                };
                check_storage(46,first_profile,"addEventListener('storage', e => { if(e.newValue==='two') document.title='storage-leak'; }); cookieStore.addEventListener('change', e => { if(e.changed.some(c=>c.value==='two')) document.title='storage-cookie-leak'; }); localStorage.setItem('profile','one'); document.cookie='profile=one; Path=/'; sessionStorage.setItem('tab','one'); document.title=localStorage.getItem('profile')==='one' && document.cookie.includes('profile=one') ? 'storage-ok' : 'storage-bad:'+JSON.stringify([localStorage.getItem('profile'),document.cookie,sessionStorage.getItem('tab')])"sv,true);
                check_storage(47,second_profile,"let isolated=localStorage.getItem('profile')===null && !document.cookie.includes('profile=one') && sessionStorage.getItem('tab')===null; localStorage.setItem('profile','two'); document.cookie='profile=two; Path=/'; document.title=isolated ? 'storage-ok' : 'storage-bad:'+JSON.stringify([localStorage.getItem('profile'),document.cookie,sessionStorage.getItem('tab')])"sv);
                check_storage(48,first_profile,"document.title=localStorage.getItem('profile')==='one' && document.cookie.includes('profile=one') && !document.cookie.includes('profile=two') && sessionStorage.getItem('tab')===null ? 'storage-ok' : 'storage-bad:'+JSON.stringify([localStorage.getItem('profile'),document.cookie,sessionStorage.getItem('tab')])"sv);
                check_storage(49,{},"document.title=localStorage.getItem('profile')===null && !document.cookie.includes('profile=one') && !document.cookie.includes('profile=two') ? 'storage-ok' : 'storage-bad:'+JSON.stringify([localStorage.getItem('profile'),document.cookie,sessionStorage.getItem('tab')])"sv);
                check_storage(50,first_profile,"fetch('/profile-http/one').then(r=>r.text()).then(t=>document.title=t==='ok' && document.cookie.includes('network=one') ? 'storage-ok' : 'storage-http-bad').catch(()=>document.title='storage-fetch-error')"sv);
                check_storage(51,second_profile,"fetch('/profile-http/two').then(r=>r.text()).then(t=>document.title=t==='ok' && document.cookie.includes('network=two') && !document.cookie.includes('network=one') ? 'storage-ok' : 'storage-http-bad').catch(()=>document.title='storage-fetch-error')"sv);
                check_storage(52,first_profile,"fetch('/profile-http/check-one').then(r=>r.text()).then(t=>document.title=t==='ok' ? 'storage-ok' : 'storage-http-bad').catch(()=>document.title='storage-fetch-error')"sv);
                check_storage(53,{},"fetch('/profile-http/ordinary').then(r=>r.text()).then(t=>document.title=t==='ok' && !document.cookie.includes('network=') ? 'storage-ok' : 'storage-http-bad').catch(()=>document.title='storage-fetch-error')"sv);
                VERIFY(observed.requests.load() == 7);
                {
                    timeout = false; deadline->restart();
                    auto url = URL::Parser::basic_parse("https://example.invalid/profile-http/nav-one"sv).value();
                    auto& page = *MUST(views.open_url(54,{96,64},url,{},true,first_profile));
                    while (page.title().to_utf8() != "http-navigation-ok"sv && !timeout) Core::EventLoop::current().pump();
                    auto title=page.title().to_utf8();
                    fprintf(stderr,"profile-navigation: title=%.*s requests=%u timeout=%d\n",static_cast<int>(title.bytes().size()),title.bytes().data(),observed.requests.load(),timeout);
                    VERIFY(!timeout && observed.requests.load() == 8);
                    auto retired = AluminOS::NativeRetirement::create(54);
                    VERIFY(views.close(54,retired));
                    while (!retired->outcome().has_value() && !timeout) Core::EventLoop::current().pump();
                    VERIFY(!timeout && retired->outcome().value() == 0);
                }
                {
                    timeout = false; deadline->restart();
                    auto& page = *MUST(views.create(55,{96,64}));
                    // A missing profile connection must fail closed, even if
                    // an ordinary connection is live and has valid cookies.
                    page.page().async_set_native_storage_profile(UINT64_MAX);
                    page.traversable().navigate(surface_url,Utf16String::from_utf8("<!doctype html><script>fetch('/profile-http/ordinary').then(()=>document.title='route-leaked',()=>document.title='route-denied')</script>"sv));
                    while (page.title().to_utf8() != "route-denied"sv && !timeout) Core::EventLoop::current().pump();
                    VERIFY(!timeout && observed.requests.load() == 8);
                    auto retired = AluminOS::NativeRetirement::create(55);
                    VERIFY(views.close(55,retired));
                    while (!retired->outcome().has_value() && !timeout) Core::EventLoop::current().pump();
                    VERIFY(!timeout && retired->outcome().value() == 0);
                }
                // The first profile remains alive while the other writes, and
                // the second window of that profile must share its mirror.
                auto retained_title = views.find(46)->title().to_utf8();
                fprintf(stderr,"native-storage: retained=%.*s\n",static_cast<int>(retained_title.bytes_as_string_view().length()),retained_title.bytes_as_string_view().characters_without_null_termination());
                VERIFY(retained_title == "storage-ok"sv);
                auto retired = AluminOS::NativeRetirement::create(46);
                VERIFY(views.close(46,retired));
                while (!retired->outcome().has_value() && !timeout) Core::EventLoop::current().pump();
                VERIFY(!timeout && retired->outcome().value() == 0);
            }
            auto starts = web_content_starts;
            qualify_derpbird_engine(views);
            VERIFY(web_content_starts == starts + 1);
            RefPtr<WebView::WebContentPage> survivor_page = survivor.page();
            views.clear();
            VERIFY(!survivor_page->is_open());
            VERIFY(!views.find(43) && views.create(43,{96,64}).is_error());
            poll->stop(); deadline->stop();
        }
        VERIFY(os_calls.load() == 35);
        MUST(actions->invoke(7, "queue"_string, {}, [](auto, auto) { VERIFY_NOT_REACHED(); }));
        actions->shutdown(); // Queued local callbacks are cancelled, never called by teardown.
        VERIFY(actions->invoke(7, "queue"_string, {}, [](auto, auto) { VERIFY_NOT_REACHED(); }).error().code() == EPIPE);
        app.clear();
        class Frontend final : public AluminOS::ComponentService { public: void shutdown() override { } };
        Core::deferred_invoke([] { AluminOS::NativeComponent::request_exit(0); });
        return make<Frontend>();
    }, 8 * MiB));
    bool expired = false;
    auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(12), [&] { expired = true; });
    deadline->start();
    while (!frontend->finished() && !expired) Core::EventLoop::current().pump();
    VERIFY(!expired && MUST(frontend->join(AK::Duration::from_seconds(2))) == 0);
    deadline->stop();
    VERIFY(frame_capture_releases.load() == 3);
    compositor->request_stop();
    VERIFY(MUST(compositor->join(AK::Duration::from_seconds(2))) == 0);
    network->request_stop();
    expired = false; deadline->start(); network_poll->start();
    while (!network->finished() && !expired) Core::EventLoop::current().pump();
    VERIFY(!expired); deadline->stop(); network_poll->stop();
    VERIFY(MUST(network->join(AK::Duration::from_seconds(2))) == 0);
    fprintf(stderr, "current-browser: upstream-application=initialized view=native navigation=https source=scripted streaming=beyond-lease-window network-owner=separate http-backend-owner=os web-owner=os compositor-owner=separate independent-tabs=3 native-view-identities=monotonic retired-view-reuse=rejected context-retirement=verified close-secondary=survived close-initial=survived private-mix=rejected web-ui=round-trip native-bindings=document-scoped stale-binding=denied frontend-history=verified os-actions=separate-owner action-window=bounded action-order=verified action-shutdown=joined document-revocation=verified title=verified compositor-pixels=verified resized-pixels=verified frame-capture=sealed-with-viewport capture-release=balanced shutdown=joined\n");
    return 0;
}
