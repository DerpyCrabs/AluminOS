// SPDX-License-Identifier: MIT
#include "../services/NativeBrowser.h"
#include "../services/BrowserServices.h"
#include "../services/NativeHttpBackend.h"
#include "FontProvider.h"
#include <AK/Atomic.h>
#include <LibCore/Timer.h>
#include <LibGfx/Bitmap.h>
#include <stdio.h>

namespace {
struct Observed { AK::Atomic<bool> frame { false }, resized { false }; };
class Presentation final : public AluminOS::NativePresentation {
public:
    explicit Presentation(Observed& observed) : m_observed(observed) { }
    void allocate(Web::CompositorContextId, Vector<i32> ids, Vector<NonnullRefPtr<Gfx::PaintingSurface>>&& surfaces) override
    {
        VERIFY(ids.size() == surfaces.size());
        for (size_t i = 0; i < ids.size(); ++i) m_surfaces.set(ids[i], move(surfaces[i]));
    }
    void retire(Web::CompositorContextId, Vector<i32> ids) override { for (auto id : ids) m_surfaces.remove(id); }
    void present(Web::CompositorContextId context, Gfx::IntRect, Gfx::IntRect, i32 id, double) override
    {
        auto surface = m_surfaces.get(id).value();
        auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, surface->size()));
        surface->read_into_bitmap(*bitmap);
        if ((bitmap->size() == Gfx::IntSize(128, 80) || bitmap->size() == Gfx::IntSize(64, 48))
            && bitmap->get_pixel(2, 2) == Gfx::Color::Blue && bitmap->get_pixel(50, 32) == Gfx::Color::Red) {
            if (bitmap->width() == 128) m_observed.frame.store(true);
            else m_observed.resized.store(true);
        }
        release_buffer(context, id);
    }
    void shutdown() override { m_surfaces.clear(); }
private:
    Observed& m_observed;
    HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>> m_surfaces;
};
class Backend final : public AluminOS::NativeHttpBackend {
public:
    bool supports_protocol(StringView protocol) const override { return protocol == "https"sv; }
    ErrorOr<NonnullOwnPtr<AluminOS::NativeHttpOperation>> start(AluminOS::NativeHttpRequest const&, AluminOS::NativeHttpCallbacks) override
    { return Error::from_errno(ENOTSUP); }
};
}
uint32_t current_browser_probe()
{
    Observed observed;
    Backend backend;
    WebView::Process::set_native_factory(AluminOS::browser_service_factory(fixture_font_provider(), Core::EventLoop::current_weak(),
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; },
        [&](u64) -> NonnullOwnPtr<AluminOS::NativePresentation> { return make<Presentation>(observed); }, &backend));
    ScopeGuard reset = [] { WebView::Process::set_native_factory({}); };
    auto frontend = MUST(AluminOS::NativeComponent::start([&]() -> AluminOS::NativeComponent::InitResult {
        char name[] = "Ladybird", profile[] = "--profile-path=/native-profile/frontend", no_blocker[] = "--disable-content-blocker";
        char* argv[] = { name, profile, no_blocker };
        StringView args[] = { { name, sizeof(name) - 1 }, { profile, sizeof(profile) - 1 }, { no_blocker, sizeof(no_blocker) - 1 } };
        // The Cxx fixture has no browser runtime configuration/executable. The
        // production entry can use the personality's configured executable path.
        OwnPtr<AluminOS::NativeBrowser> app = MUST(AluminOS::NativeBrowser::create({ 3, argv, { args, 3 } }, Core::EventLoop::current(), ByteString("/bin/Ladybird")));
        {
            AluminOS::NativeBrowserView view({ 128, 80 });
            bool title = false, timeout = false;
            view.on_title_change = [&](Utf16String const& value) { title = value == "native-frontend"sv; };
            view.load_html("<!doctype html><title>native-frontend</title><style>html{background:blue}body{margin:0}div{position:absolute;left:40px;top:20px;width:40px;height:40px;background:red}</style><div></div>"sv);
            auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(5), [&] { timeout = true; });
            auto poll = Core::Timer::create_repeating(AK::Duration::from_milliseconds(5), [] { });
            deadline->start(); poll->start();
            while ((!title || !observed.frame.load()) && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            view.resize({ 64, 48 });
            while (!observed.resized.load() && !timeout) Core::EventLoop::current().pump();
            VERIFY(!timeout);
            poll->stop(); deadline->stop();
        }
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
    fprintf(stderr, "current-browser: upstream-application=initialized view=native title=verified compositor-pixels=verified resized-pixels=verified shutdown=joined\n");
    return 0;
}
