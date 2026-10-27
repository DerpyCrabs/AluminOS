#include "entry.h"
#include <AluminOSBrowser/Engine.h>
#include <aluminos/browser-v1.h>
#include <LibCore/Resource.h>
#include <LibCore/ResourceImplementation.h>
#include <LibCore/ResourceImplementationFile.h>
#include <LibGfx/Font/PathFontProvider.h>
#include <LibGfx/Font/Font.h>
#include <LibGfx/Palette.h>
#include <LibURL/Parser.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <stdlib.h>
#include <string.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/DOM/Element.h>
#include <LibWeb/HTML/BrowsingContext.h>
#include <LibWeb/HTML/Scripting/ClassicScript.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibJS/Runtime/PrimitiveString.h>

namespace {
GC::Root<AluminOSBrowser::NativeView> view;
bool attempted = false;
uint32_t last_status = ALUMINOS_BROWSER_ENTRY_STATE;
bool dimensions(uint32_t w, uint32_t h) { return w && h && w <= 8192 && h <= 8192; }
Optional<URL::URL> parse(uint8_t const* bytes, size_t length)
{
    if (!bytes || !length || length > 8192)
        return {};
    auto text = String::from_utf8({ reinterpret_cast<char const*>(bytes), length });
    if (text.is_error())
        return {};
    auto url = URL::Parser::basic_parse(text.value().bytes_as_string_view());
    if (!url.has_value() || url->scheme() != "https"sv || url->serialized_host().is_empty())
        return {};
    return url;
}
uint32_t enqueue(Web::InputEvent event)
{
    if (!view)
        return ALUMINOS_BROWSER_ENTRY_STATE;
    auto& queue = view->input_event_queue();
    if (queue.size() >= 256)
        return ALUMINOS_BROWSER_ENTRY_QUEUE_FULL;
    queue.enqueue(Web::QueuedInputEvent { view->id(), move(event), 0 });
    Web::HTML::main_thread_event_loop().schedule();
    return ALUMINOS_BROWSER_ENTRY_OK;
}
}
extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (attempted)
        return ALUMINOS_BROWSER_ENTRY_STATE;
    auto url = parse(bytes, length);
    if (!url.has_value() || !dimensions(width, height))
        return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    attempted = true;
    last_status = ALUMINOS_BROWSER_ENTRY_RESOURCE;
    Core::ResourceImplementation::install(make<Core::ResourceImplementationFile>("/res"_string));
    if (setenv("FONTCONFIG_FILE", "/res/fonts.conf", 1) != 0)
        return last_status;
    for (auto path : { "resource://ladybird/templates/error.html"sv, "resource://ladybird/about-pages/newtab.html"sv, "resource://themes/Default.ini"sv, "resource://fonts.conf"sv }) {
        auto resource = Core::Resource::load_from_uri(path);
        if (resource.is_error() || !resource.value()->is_file())
            return last_status;
    }
    auto provider = make<Gfx::PathFontProvider>();
    provider->load_all_fonts_from_uri("resource://fonts"sv);
    for (auto family : { "Liberation Sans"_fly_string, "Liberation Serif"_fly_string, "Liberation Mono"_fly_string }) {
        if (!provider->get_font(family, 12, 400, Gfx::FontWidth::Normal, 0))
            return last_status = ALUMINOS_BROWSER_ENTRY_FONT;
    }
    auto theme = Gfx::load_system_theme("/res/themes/Default.ini");
    if (theme.is_error())
        return last_status = ALUMINOS_BROWSER_ENTRY_PALETTE;
    auto& fonts = Gfx::FontDatabase::the().install_system_font_provider(move(provider));
    auto palette = Gfx::Palette(Gfx::PaletteImpl::create_with_anonymous_buffer(theme.release_value()));
    auto result = AluminOSBrowser::initialize_engine(fonts, move(palette), { 0, 0, static_cast<int>(width), static_cast<int>(height) }, id);
    if (result.is_exception())
        return last_status = ALUMINOS_BROWSER_ENTRY_ENGINE;
    view = result.release_value();
    view->on_error = [](Error const&) { last_status = ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR; };
    last_status = ALUMINOS_BROWSER_ENTRY_OK;
    view->page().load(url.value());
    return last_status;
}
extern "C" uint32_t aluminos_browser_entry_v1_navigate(uint8_t const* bytes, size_t length)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!view) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto url = parse(bytes, length);
    if (!url.has_value()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    view->page().load(url.value());
    return ALUMINOS_BROWSER_ENTRY_OK;
}
extern "C" uint32_t aluminos_browser_entry_v1_resize(uint32_t width, uint32_t height)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!view) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (!dimensions(width, height)) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    view->resize({ static_cast<int>(width), static_cast<int>(height) });
    return ALUMINOS_BROWSER_ENTRY_OK;
}
extern "C" uint32_t aluminos_browser_entry_v1_pump(uint32_t count)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!view) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (count > 64) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    for (uint32_t i = 0; i < count; ++i) {
        aluminos_browser_v1_dispatch_one();
        (void)view->interaction_sync();
        if (aluminos_browser_v1_quit_requested())
            return ALUMINOS_BROWSER_ENTRY_STATE;
    }
    return aluminos_browser_v1_quit_requested() ? ALUMINOS_BROWSER_ENTRY_STATE : last_status;
}
extern "C" uint32_t aluminos_browser_entry_v1_key(uint32_t down, uint32_t key, uint32_t modifiers, uint32_t scalar, uint32_t repeat)
{
    aluminos_browser_v1_assert_owner_thread();
    if (down > 1 || repeat > 1 || modifiers > 31 || scalar > 0x10ffff || (scalar >= 0xd800 && scalar <= 0xdfff)) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    switch (key) {
#define __ENUMERATE_KEY_CODE(name, string, value) case value: break;
        ENUMERATE_KEY_CODES
#undef __ENUMERATE_KEY_CODE
    default: return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    }
    bool moves_caret = key == Web::UIEvents::Key_Left || key == Web::UIEvents::Key_Right
        || key == Web::UIEvents::Key_Up || key == Web::UIEvents::Key_Down
        || key == Web::UIEvents::Key_Home || key == Web::UIEvents::Key_End
        || key == Web::UIEvents::Key_PageUp || key == Web::UIEvents::Key_PageDown
        || key == Web::UIEvents::Key_Tab || key == Web::UIEvents::Key_Return
        || key == Web::UIEvents::Key_Delete;
    if (view && down && moves_caret) {
        auto status = view->interaction_cancel();
        if (status && status != ALUMINOS_INTERACTION_NO_EDITOR) return status;
    }
    Web::KeyEvent event {};
    event.type = down ? Web::KeyEvent::Type::KeyDown : Web::KeyEvent::Type::KeyUp;
    event.key = static_cast<Web::UIEvents::KeyCode>(key);
    event.modifiers = static_cast<Web::UIEvents::KeyModifier>(modifiers);
    event.code_point = scalar;
    event.repeat = repeat;
    return enqueue(move(event));
}
extern "C" uint32_t aluminos_browser_entry_v1_pointer(uint32_t kind, int32_t x, int32_t y, uint32_t button, uint32_t buttons, uint32_t modifiers, int32_t dx, int32_t dy)
{
    aluminos_browser_v1_assert_owner_thread();
    if (kind > 5 || buttons > 31 || modifiers > 31 || (button != 0 && button != 1 && button != 2 && button != 4 && button != 8 && button != 16)) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    if ((kind == 0 || kind == 1 || kind == 5) && !button) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    if (view && (kind == 0 || kind == 5 || (kind == 2 && buttons))) {
        auto status = view->interaction_cancel();
        if (status && status != ALUMINOS_INTERACTION_NO_EDITOR) return status;
    }
    Web::MouseEvent event {};
    event.type = static_cast<Web::MouseEvent::Type>(kind);
    event.position = { x, y };
    event.screen_position = { x, y };
    event.button = static_cast<Web::UIEvents::MouseButton>(button);
    event.buttons = static_cast<Web::UIEvents::MouseButton>(buttons);
    event.modifiers = static_cast<Web::UIEvents::KeyModifier>(modifiers);
    event.wheel_delta_x = dx;
    event.wheel_delta_y = dy;
    return enqueue(move(event));
}
extern "C" uint32_t aluminos_browser_entry_v1_status(void)
{
    aluminos_browser_v1_assert_owner_thread();
    return last_status;
}
extern "C" uint32_t aluminos_browser_entry_v1_close(void)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!view) return ALUMINOS_BROWSER_ENTRY_STATE;
    view->close();
    view = {};
    last_status = ALUMINOS_BROWSER_ENTRY_STATE;
    return ALUMINOS_BROWSER_ENTRY_OK;
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_sync(void)
{
    aluminos_browser_v1_assert_owner_thread();
    return view ? view->interaction_sync() : ALUMINOS_INTERACTION_NO_EDITOR;
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_key(AluminosInteractionKeyEvent event)
{
    aluminos_browser_v1_assert_owner_thread();
    if (event.key < 1 || event.key > 7 || event.pressed > 1 || event.modifiers > 31)
        return ALUMINOS_INTERACTION_INVALID_RESULT;
    return view ? view->interaction_key(event) : ALUMINOS_INTERACTION_NO_EDITOR;
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_command(uint32_t command)
{
    aluminos_browser_v1_assert_owner_thread();
    return view ? view->interaction_command(command) : ALUMINOS_INTERACTION_NO_EDITOR;
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_commit(void)
{
    aluminos_browser_v1_assert_owner_thread();
    return view ? view->interaction_commit() : ALUMINOS_INTERACTION_NO_EDITOR;
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_cancel(void)
{
    aluminos_browser_v1_assert_owner_thread();
    return view ? view->interaction_cancel() : ALUMINOS_INTERACTION_NO_EDITOR;
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_undo(uint32_t redo)
{
    aluminos_browser_v1_assert_owner_thread();
    if (redo > 1) return ALUMINOS_INTERACTION_INVALID_RESULT;
    return view ? view->interaction_undo(redo != 0) : ALUMINOS_INTERACTION_NO_EDITOR;
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_snapshot(AluminosInteractionFrontendState* out)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!out) return ALUMINOS_INTERACTION_INVALID_RESULT;
    *out = {};
    return view ? view->interaction_snapshot(*out) : ALUMINOS_INTERACTION_NO_EDITOR;
}

extern "C" uint32_t aluminos_browser_entry_v1_interaction_focus(uint32_t active)
{
    aluminos_browser_v1_assert_owner_thread();
    if (active > 1) return ALUMINOS_INTERACTION_INVALID_RESULT;
    return view ? view->interaction_focus(active != 0) : ALUMINOS_INTERACTION_NO_EDITOR;
}

extern "C" uint32_t aluminos_browser_entry_v1_observe(uint32_t kind, uint8_t* output, size_t capacity, size_t* written)
{
    aluminos_browser_v1_assert_owner_thread();
    constexpr size_t limit = 1024 * 1024;
    if (!written || kind > 1 || capacity > limit || (capacity && !output))
        return 3;
    *written = 0;
    if (!view)
        return 2;
    auto* document = view->page().top_level_browsing_context().active_document();
    if (!document)
        return 1;
    if (kind == 1) {
        // Native DOM observations avoid running diagnostic JS during timing.
        // A bodyless/error load is never considered a completed benchmark.
        auto summary = document->get_element_by_id("summarized-results"_fly_string);
        if (!summary)
            return 1;
        if (!summary->class_names().contains([](auto const& name) { return name == "selected"_fly_string; }))
            return 1;
        auto result = document->get_element_by_id("result-number"_fly_string);
        if (!result || !result->text_content().has_value() || result->text_content()->is_empty())
            return 1;
    }
    // Fixed read-only observations only: never replace benchmark callbacks,
    // clocks, metrics or score. The URL records upstream query configuration.
    StringView source = kind == 0
        ? R"JS(JSON.stringify({title:document.title,url:location.href,readyState:document.readyState}))JS"sv
        : R"JS((() => {
            const summary = document.getElementById('summarized-results');
            const result = document.getElementById('result-number')?.textContent;
            const client = globalThis.benchmarkClient;
            const measured = client?._measuredValuesList;
            if (!summary?.classList.contains('selected') || !result ||
                !/^(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(result) || !Number.isFinite(Number(result)) ||
                !Array.isArray(measured) || measured.length !== 10 ||
                client.iterationCount !== 10 || client.suitesCount !== 16 ||
                client.stepCount !== 480 || client._finishedTestCount !== 480 ||
                client.displayUnit !== 'runs/min' ||
                !measured.every(value => Number.isFinite(value.score) && value.score > 0 &&
                    Number.isFinite(value.total) && value.total > 0 && value.tests))
                return undefined;
            return JSON.stringify({version:'2.0',title:document.title,url:location.href,
                readyState:document.readyState,summaryClass:summary.className,
                resultNumber:result,measuredValues:measured,
                confidence:document.getElementById('confidence-number')?.textContent,
                resultsWithStatistics:document.getElementById('results-with-statistics')?.textContent,
                observations:{query:location.search,viewportWidth:innerWidth,
                    viewportHeight:innerHeight,devicePixelRatio:devicePixelRatio,
                    iterationCount:client.iterationCount,stepCount:client.stepCount,
                    finishedTestCount:client._finishedTestCount,suitesCount:client.suitesCount,
                    displayUnit:client.displayUnit}});
        })())JS"sv;
    auto& settings = document->relevant_settings_object();
    auto script = Web::HTML::ClassicScript::create("(AluminOS fixed observation)", source,
        settings.realm(), settings.api_base_url());
    auto completion = script->run(Web::HTML::ClassicScript::RethrowErrors::Yes);
    if (completion.is_error() || !completion.value().is_string())
        return 2;
    auto json = completion.value().as_string().utf8_string();
    *written = json.byte_count();
    if (json.byte_count() > limit || json.byte_count() > capacity)
        return 4;
    if (json.byte_count())
        memcpy(output, json.bytes().data(), json.byte_count());
    return 0;
}
