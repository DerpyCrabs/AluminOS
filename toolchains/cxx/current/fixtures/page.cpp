// SPDX-License-Identifier: MIT
#include <AK/ScopeGuard.h>
#include <LibGC/Root.h>
#include <LibGC/CellAllocator.h>
#include <LibCore/AnonymousBuffer.h>
#include <LibCompositing/DisplayList/DisplayList.h>
#include <LibCompositing/DisplayList/DisplayListResourceStorage.h>
#include <LibGfx/Font/Font.h>
#include <LibWeb/Platform/FontPlugin.h>
#include <LibJS/Script.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/HTML/LocalTraversableNavigable.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/PaintConfig.h>
#include <LibWeb/InvalidateDisplayList.h>
#include <LibWeb/Layout/RenderDocument.h>
#include <LibWeb/Painting/DocumentPaintState.h>
#include <LibWeb/Page/Page.h>
#include <LibWeb/Platform/EventLoopPlugin.h>
#include <stdio.h>
#include <page-font.h>

class NativeSkiaBackend;
#ifdef ALUMINOS_CURRENT_RENDER
uint32_t current_render_probe(Compositing::DisplayList const&, Compositing::AccumulatedVisualContextTree const&,
    Compositing::DisplayListResourceStorage const&, Compositing::ScrollStateSnapshot const&, NativeSkiaBackend*);
#endif

namespace {
class FontProvider final : public Gfx::SystemFontProvider {
public:
    AK_ALLOC_WITH_KMALLOC;
    FontProvider() : m_face(MUST(Gfx::Typeface::try_load_from_temporary_memory({page_font_data, sizeof(page_font_data)}))) { }
    RefPtr<Gfx::Font> get_font(FlyString const& family, float size, unsigned, unsigned, unsigned,
        Optional<Gfx::FontVariationSettings> const& variations, Optional<Gfx::ShapeFeatures> const& features) override
    {
        if (family != m_face->family()) return nullptr;
        return m_face->font(size, variations.value_or({}), features.value_or({}));
    }
    void for_each_typeface_with_family_name(FlyString const& family, Function<void(Gfx::Typeface const&)> callback) override
    {
        if (family == m_face->family()) callback(*m_face);
    }
private:
    NonnullRefPtr<Gfx::Typeface> m_face;
};

class PageClient final : public Web::PageClient {
    GC_CELL(PageClient, Web::PageClient);
    GC_DECLARE_ALLOCATOR(PageClient);
public:
    PageClient() : m_palette(Gfx::PaletteImpl::create_with_anonymous_buffer(
        MUST(Core::AnonymousBuffer::create_with_size(sizeof(Gfx::SystemTheme)))))
    {
        m_palette.set_color(Gfx::ColorRole::Window, Gfx::Color::White);
        m_palette.set_color(Gfx::ColorRole::WindowText, Gfx::Color::Black);
        m_palette.set_color(Gfx::ColorRole::Base, Gfx::Color::White);
        m_palette.set_color(Gfx::ColorRole::BaseText, Gfx::Color::Black);
    }
    Web::PageId id() const override { return Web::PageId { 1 }; }
    Web::Page& page() override { return *m_page; }
    Web::Page const& page() const override { return *m_page; }
    bool is_connection_open() const override { return true; }
    Gfx::Palette palette() const override { return m_palette; }
    Web::DevicePixelRect screen_rect() const override { return {0, 0, 128, 64}; }
    double zoom_level() const override { return 1; }
    double device_pixel_ratio() const override { return 1; }
    double device_pixels_per_css_pixel() const override { return 1; }
    Web::CSS::PreferredColorScheme preferred_color_scheme() const override { return Web::CSS::PreferredColorScheme::Auto; }
    Web::CSS::PreferredContrast preferred_contrast() const override { return Web::CSS::PreferredContrast::Auto; }
    Web::CSS::PreferredMotion preferred_motion() const override { return Web::CSS::PreferredMotion::NoPreference; }
    size_t screen_count() const override { return 1; }
    Queue<Web::QueuedInputEvent>& input_event_queue() override { return m_input; }
    void report_finished_handling_input_event(Web::PageId, u64, Web::EventResult) override { }
    Web::HTML::CrossProcessId allocate_cross_process_id() override { return { 1, m_next_id++ }; }
    void request_frame() override { ++frames_requested; }
    void request_file(Web::FileRequest) override { VERIFY_NOT_REACHED(); }
    bool is_headless() const override { return true; }
    void visit_edges(Visitor& visitor) override { Base::visit_edges(visitor); visitor.visit(m_page); }
    GC::Ptr<Web::Page> m_page;
    unsigned frames_requested { 0 };
private:
    Gfx::Palette m_palette;
    Queue<Web::QueuedInputEvent> m_input;
    u64 m_next_id { 1 };
};
GC_DEFINE_ALLOCATOR(PageClient);
}

uint32_t current_page_probe([[maybe_unused]] NativeSkiaBackend* backend)
{
    Web::Platform::EventLoopPlugin plugin;
    Web::Platform::EventLoopPlugin::install(plugin);
    auto& fonts = Gfx::FontDatabase::the().install_system_font_provider(make<FontProvider>());
    Web::Platform::FontPlugin font_plugin(true, &fonts);
    Web::Platform::FontPlugin::install(font_plugin);
    fprintf(stderr, "current-page: initialize VM\n");
    Web::Bindings::initialize_main_thread_vm(Web::HTML::AgentType::SimilarOriginWindow);
    ScopeGuard shutdown = [] { fprintf(stderr, "current-page: shutdown VM\n"); Web::Bindings::shutdown_main_thread_vm(); };
    auto& vm = Web::Bindings::main_thread_vm();
    GC::Root principal { Web::Bindings::create_a_principal_javascript_realm() };
    fprintf(stderr, "current-page: principal realm ready\n");
    ScopeGuard pop = [&] { vm.pop_execution_context(); };
    auto client = GC::make_root(vm.heap().allocate<PageClient>());
    auto page = GC::make_root(Web::Page::create(*client));
    client->m_page = page.ptr();
    page->set_window_size({128, 64});
    auto traversable = GC::make_root(Web::HTML::LocalTraversableNavigable::create_a_new_top_level_traversable(*page, nullptr, {}));
    page->set_top_level_traversable(*traversable);
    traversable->set_viewport_size({128, 64}, Web::InvalidateDisplayList::PaintCommandsAndHitTestList);
    ScopeGuard close = [&] { traversable->destroy_top_level_traversable(); };
    GC::Root realm { traversable->active_document()->window()->principal_realm() };
    fprintf(stderr, "current-page: document ready\n");
    Utf16View stages[] = {
        u"globalThis.parser = new DOMParser(); 42"sv,
        uR"JS(globalThis.doc = parser.parseFromString('<!doctype html><html><head><title>Native page</title></head><body><main id="root"><p class="item">first</p><p class="item">second</p></main></body></html>', 'text/html'); 42)JS"sv,
        u"doc.title === 'Native page' && doc.querySelectorAll('#root > .item').length === 2 ? 42 : 1"sv,
        u"globalThis.node = doc.createElement('span'); node.textContent = 'third'; doc.getElementById('root').appendChild(node); 42"sv,
        u"node.style.setProperty('color', 'rgb(12, 34, 56)'); node.style.color === 'rgb(12, 34, 56)' && doc.querySelector('main > span').textContent === 'third' ? 42 : 2"sv,
        u"globalThis.received = 0; node.addEventListener('native-check', () => ++received); node.dispatchEvent(new Event('native-check')); received === 1 ? 42 : 3"sv,
        uR"JS(document.body.innerHTML = '<div id="box" style="position:absolute;left:10px;top:12px;width:80px;height:24px;background:rgb(12,34,56);font:12px SerenitySans">Native text</div>'; let r = document.getElementById('box').getBoundingClientRect(); r.x === 10 && r.y === 12 && r.width === 80 && r.height === 24 ? 42 : 4)JS"sv,
    };
    unsigned stage = 0;
    for (auto source : stages) {
        fprintf(stderr, "current-page: DOM stage %u\n", ++stage);
        auto parsed = JS::Script::parse(source, *realm, "native-current-page"sv);
        if (parsed.is_error()) return 50;
        GC::Root script { parsed.release_value() };
        fprintf(stderr, "current-page: execute stage %u\n", stage);
        auto result = vm.run(*script);
        if (result.is_error()) return 51;
        auto value = result.release_value();
        if (!value.is_number() || value.as_double() != 42) return 52;
    }
    fprintf(stderr, "current-page: DOM checks passed\n");
    auto& document = *traversable->active_document();
    document.update_layout(Web::DOM::UpdateLayoutReason::Debugging);
    Compositing::DisplayListResourceStorage resources;
    {
        Web::Layout::ForcedReadScope read { document };
        Web::HTML::PaintConfig config {
            .paint_overlay = false,
            .canvas_fill_rect = Gfx::IntRect {0, 0, 128, 64},
        };
        auto list = document.record_display_list(read, config, resources, Web::Painting::PaintCommandCacheMode::ReadWrite);
        if (!list || !list->tape_size()) return 53;
        fprintf(stderr, "current-page: display list recorded bytes=%zu\n", list->tape_size());
#ifdef ALUMINOS_CURRENT_RENDER
        auto tree = document.paint_state().visual_context_tree_without_update(read, document);
        if (auto error = current_render_probe(*list, tree, resources, document.scroll_state_snapshot(), backend)) return error;
#endif
    }
    return 0;
}
