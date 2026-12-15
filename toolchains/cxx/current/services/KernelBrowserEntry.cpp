#include "NativeDiagnostic.h"
#include <LibGC/BlockAllocator.h>
// SPDX-License-Identifier: MIT
// Current upstream frontend hosted by BrowserOwner. Desktop presentation uses
// the dedicated GPU owner; CPU integration exercises the same service boundary.
#include "NativeBrowser.h"
#include "NativeBrowserViews.h"
#include <LibWebView/WebUI/ApplicationWebUI.h>
#include "DerpBirdController.h"
#include "DerpBirdInspector.h"
#include "DerpBirdValues.h"
#include <LibWebView/HistoryVisitTransition.h>
#ifdef ALUMINOS_CURRENT_DESKTOP
#include "../fixtures/derpbird.h"
extern "C" uint32_t aluminos_derpbird_qualification_requested();
extern "C" bool aluminos_shell_close_derpbird_window(u64);
extern "C" bool aluminos_shell_launch_derpbird_window(u8 const*, size_t, bool);
#endif
#include "NativeShellDocuments.h"
#include "NativeInputEvents.h"
#include "BrowserServices.h"
#include "KernelHttpBackend.h"
#include "OwnerHttpBackend.h"
#include "NativePlaybackStream.h"
extern "C" uint32_t aluminos_speedometer_requested();
extern "C" int aluminos_thread_v1_current_home(size_t*);
extern "C" size_t aluminos_browser_v1_web_content_home();
extern "C" int aluminos_thread_v1_creation_home(size_t,size_t*);
#ifdef ALUMINOS_CURRENT_DESKTOP
extern "C" bool aluminos_gpu_v1_available();
#include "KernelGpuRenderer.h"
#include <pthread.h>
#include <aluminos/compositor-loop-v1.h>
#endif
#include "NativeDisplayLayout.h"
#include <aluminos/display-v1.h>
#include <aluminos/shell-state-v1.h>
// Layout captures belong to every presentation backend, including virtio scanout.
extern "C" u64 aluminos_shell_frame_v1_capture(u64,u32,u32);
extern "C" void aluminos_shell_frame_v1_release(u64);
extern "C" u32 aluminos_shell_fullscreen_state_v1(u64);
extern "C" u32 aluminos_shell_fullscreen_v1(u64,u32);
extern "C" u64 aluminos_ux_trace_v1_revision();
extern "C" u64 aluminos_shell_frame_v1_enter(u64);
#include "NativeResources.h"
#include "../runtime/BrowserEventLoop.h"
#include <aluminos/browser-entry-v1.h>
#include <AK/Atomic.h>
#include <AK/ConditionVariable.h>
#include <AK/ThreadID.h>
#include <AK/HashTable.h>
#include <AK/Base64.h>
#include <AK/Time.h>
#include <AK/Mutex.h>
#include "../../../../personality/browser-shell/Embedding.h"
#include <AK/AtomicRefCounted.h>
#include <AK/ScopeGuard.h>
#include <LibCore/EventLoop.h>
#include <LibCore/EventLoopImplementation.h>
#include <LibCore/Timer.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/Font/FontDatabase.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibWeb/DOM/Event.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/Page/DerpBirdScriptBindings.h>
#include <LibJS/Runtime/HostObject.h>
#include <LibJS/Runtime/VM.h>
#include <LibURL/Parser.h>
#include <LibWebView/CanonicalTraversable.h>
#include <stdio.h>
#include <limits.h>

namespace {
using namespace AluminOS;
struct Shared final : AtomicRefCounted<Shared> {
    Atomic<bool> ready { false }, stopping { false };
    Atomic<unsigned> queued { 0 }, document_events { 0 };
    // Published before ready; unchanged until after the component joins.
    u64 next_media_query { 0 };
    HashMap<u64, RefPtr<DerpBirdSourceDownload>> media_queries; // Frontend owner only.
    RefPtr<Core::WeakEventLoopReference> ui_loop;
    RefPtr<Core::WeakEventLoopReference> os_loop;
    NativeBrowserViews* views { nullptr }; // UI-owner-only, including shutdown.
    u64 view_id { 0 }; // Set before starting the frontend; immutable thereafter.
    // Secret clipboard lifetime is owned by the OS loop, including teardown.
    RefPtr<Core::Timer> secret_clipboard_timer;
    u64 secret_clipboard_generation {};
    Mutex metadata_mutex;
    HashMap<u64, AluminosInteractionFrontendState> editors; // Scalar snapshots from the UI owner.
    struct RequestProfile { u64 view; AluminOSShell::ViewProfile descriptor; };
    HashMap<u64, RequestProfile> request_profiles; // Protected by metadata_mutex.
    HashMap<u64, AluminOSShell::ViewMetadata> metadata;
    HashMap<u64, bool> fullscreen_requests; // UI producer, compositor-owner consumer; same mutex.
};
class CpuPresentation final : public NativePresentation {
public:
    CpuPresentation(u64 view, NonnullRefPtr<Core::WeakEventLoopReference> owner) : m_view(view), m_owner(move(owner)) { }
    void allocate(Web::CompositorContextId context, Vector<i32> ids, Vector<NonnullRefPtr<Gfx::PaintingSurface>>&& surfaces) override
    {
        VERIFY(ids.size() == surfaces.size());
        auto& catalog = m_surfaces.ensure(context, [] { return HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>> {}; });
        for (size_t i = 0; i < ids.size(); ++i) catalog.set(ids[i], move(surfaces[i]));
    }
    void retire(Web::CompositorContextId context, Vector<i32> ids) override
    {
        auto catalog = m_surfaces.find(context);
        if (catalog == m_surfaces.end()) return;
        for (auto id : ids) catalog->value.remove(id);
        if (catalog->value.is_empty()) m_surfaces.remove(context);
    }
    void unbind(Web::CompositorContextId context) override { m_surfaces.remove(context); }
    void shutdown() override { m_surfaces.clear(); }
    void present(Web::CompositorContextId context, Gfx::IntRect content, Gfx::IntRect damage, i32 id, double scale) override
    {
        present_with_capture(context,content,damage,id,scale,{});
    }
    void present_with_capture(Web::CompositorContextId context, Gfx::IntRect content,
        Gfx::IntRect, i32 id, double, RefPtr<NativeFrameCapture> capture) override
    {
        auto surface = m_surfaces.find(context)->value.get(id).value();
        // The compositor supplies a document-space viewport, but rasterizes
        // that viewport at the surface origin. Scrolling changes the former,
        // not the offset from which the software presenter reads its pixels.
        content = Gfx::IntRect({}, content.size());
        // A configure can reach the compositor before its larger backing stores.
        // Keep the last complete frame until a buffer covers the new viewport.
        if (content.is_empty() || !Gfx::IntRect({}, surface->size()).contains(content)) {
            release_buffer(context, id);
            return;
        }
        auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, surface->size()));
        surface->read_into_bitmap(*bitmap);
        // Copy on the compositor owner, then hand immutable pixels and the
        // retained layout capture to the OS owner for scanout publication.
        if (auto loop = m_owner->take()) loop->deferred_invoke([view=m_view,content,bitmap=move(bitmap),capture=move(capture)]() mutable {
            aluminos_browser_v1_assert_owner_thread();
            auto previous = aluminos_shell_frame_v1_enter(capture ? capture->id : 0);
            ScopeGuard restore = [&] { aluminos_shell_frame_v1_enter(previous); };
            auto* retained = new NonnullRefPtr<Gfx::Bitmap>(move(bitmap));
            aluminos_browser_v1_present({ capture ? capture->view : view,
                reinterpret_cast<uint8_t const*>((*retained)->scanline(content.y())) + content.x() * 4,
                static_cast<u32>(content.width()), static_cast<u32>(content.height()), (*retained)->pitch(),
                ALUMINOS_BROWSER_BGRA8888, ALUMINOS_BROWSER_PREMULTIPLIED, retained,
                [](void* value) { delete static_cast<NonnullRefPtr<Gfx::Bitmap>*>(value); } });
        });
        release_buffer(context,id);
    }
private:
    u64 m_view;
    NonnullRefPtr<Core::WeakEventLoopReference> m_owner;
    HashMap<Web::CompositorContextId, HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>>> m_surfaces;
};
void observe_metadata(NonnullRefPtr<Shared> shared, NativeBrowserView& view, u64 id)
{
#ifdef ALUMINOS_CURRENT_DESKTOP
    view.on_browser_window_close = [id] {
        bool accepted = false;
        return AluminOSShell::run_on_desktop([&] { accepted = aluminos_shell_close_derpbird_window(id); }) && accepted;
    };
    view.on_browser_window_request = [](String const& url, bool private_window) {
        bool accepted = false;
        return AluminOSShell::run_on_desktop([&] {
            accepted = aluminos_shell_launch_derpbird_window(url.bytes().data(), url.bytes().size(), private_window);
        }) && accepted;
    };
#endif
    view.on_clipboard_write = [shared](ByteString text) {
        if (auto owner = shared->os_loop->take()) {
            owner->deferred_invoke([shared, text = move(text)]() mutable {
                if (shared->stopping.load()) return;
                aluminos_browser_v1_clipboard_write(text.length(), &text, [](void* context, u8* out, size_t size) {
                    if (size) memcpy(out, static_cast<ByteString*>(context)->characters(), size);
                });
            });
        }
    };
    view.on_secret_copy = [shared](NativeBrowserView::SecretProvider provide, WebView::ViewImplementation::DerpBirdCompletion complete) {
        auto owner = shared->os_loop->take();
        if (!owner) { complete(Error::from_errno(ECANCELED)); return; }
        owner->deferred_invoke([shared, provide = move(provide), complete = move(complete)]() mutable {
            auto ui = shared->ui_loop->take();
            if (!ui) return;
            auto generation = aluminos_browser_v1_clipboard_generation();
            ui->deferred_invoke([shared, generation, provide = move(provide), complete = move(complete)]() mutable {
                if (shared->stopping.load()) { complete(Error::from_errno(ECANCELED)); return; }
                auto password = provide();
                if (password.is_error()) { complete(password.release_error()); return; }
                auto owner = shared->os_loop->take();
                if (!owner) { complete(Error::from_errno(ECANCELED)); return; }
                owner->deferred_invoke([shared, generation, password = password.release_value(), complete = move(complete)]() mutable {
                    u64 stamp = 0;
                    if (!shared->stopping.load()) {
                        stamp = aluminos_browser_v1_clipboard_write_secret(generation, password.bytes().size(), &password,
                            [](void* context, u8* out, size_t size) {
                                if (size) memcpy(out, static_cast<String*>(context)->bytes().data(), size);
                            });
                    }
                    if (stamp) {
                        shared->secret_clipboard_generation = stamp;
                        shared->secret_clipboard_timer = Core::Timer::create_single_shot(AK::Duration::from_seconds(30), [stamp] {
                            aluminos_browser_v1_clipboard_clear_secret(stamp);
                        });
                        shared->secret_clipboard_timer->start();
                    }
                    if (auto ui = shared->ui_loop->take())
                        ui->deferred_invoke([stamp, complete = move(complete)]() mutable {
                            if (stamp) complete(JsonValue {});
                            else complete(Error::from_errno(EAGAIN));
                        });
                });
            });
        });
    };
    view.on_clipboard_read = [shared, id](u64 request) {
        if (auto owner = shared->os_loop->take()) {
            owner->deferred_invoke([shared, id, request] {
                if (shared->stopping.load()) return;
                Optional<ByteString> text;
                aluminos_browser_v1_clipboard_read(&text, [](void* context, u8 const* data, size_t length) {
                    *static_cast<Optional<ByteString>*>(context) = ByteString(reinterpret_cast<char const*>(data), length);
                });
                if (auto ui = shared->ui_loop->take()) {
                    ui->deferred_invoke([shared, id, request, text = move(text)]() mutable {
                        if (!shared->views) return;
                        if (auto* view = shared->views->find(id))
                            view->finish_clipboard_read(request, move(text));
                    });
                }
            });
        }
    };
    auto publish = [shared, &view, id] {
        if (shared->stopping.load()) return;
        auto snapshot = view.metadata();
        if (view.report_to_browser_window) view.report_to_browser_window(snapshot);
        MutexLocker lock(shared->metadata_mutex);
        shared->metadata.set(id,move(snapshot));
    };
    view.on_input_method_state_change = [shared, &view, id] {
        auto const& state = view.input_method_state();
        AluminosInteractionFrontendState snapshot {};
        snapshot.view_id = id;
        snapshot.editor_id = state.editor_id;
        snapshot.focused = state.editor_id != 0;
        snapshot.editable = state.is_enabled;
        snapshot.selection_start = min(state.cursor_position, state.anchor_position);
        snapshot.selection_end = max(state.cursor_position, state.anchor_position);
        if (state.caret_rect.has_value()) {
            auto rect = *state.caret_rect;
            snapshot.caret_valid = true;
            snapshot.caret_x = rect.x().value();
            snapshot.caret_y = rect.y().value();
            snapshot.caret_width = rect.width().value();
            snapshot.caret_height = rect.height().value();
        }
        MutexLocker lock(shared->metadata_mutex);
        shared->editors.set(id, snapshot);
    };
    view.on_title_change = [publish](auto const& title) {
        publish();
        auto text=title.to_utf8();AluminOS::native_diagnostic("AluminOS: current-browser title=%.*s\n",static_cast<int>(text.bytes().size()),text.bytes().data());
    };
    view.on_url_change = [publish](auto const&) { publish(); };
    view.on_loading_state_change = [publish, id, &view, started = Optional<MonotonicTime> {}](bool loading) mutable {
        auto now = MonotonicTime::now();
        if (loading && !started.has_value()) {
            started = now;
            AluminOS::native_diagnostic("AluminOS: browser view=%llu loading-started monotonic_ms=%lld\n",
                static_cast<unsigned long long>(id), static_cast<long long>(now.milliseconds()));
        } else if (!loading && started.has_value()) {
            auto elapsed_ms = (now - *started).to_milliseconds();
            started.clear();
            if (aluminos_speedometer_requested()) {
                view.run_javascript(MUST(String::from_utf8(R"JS(
                    if (location.href === 'https://aluminos.test/speedometer/' && !document.getElementById('aluminos-result-observer')) {
                        const observer = document.createElement('script');
                        observer.id = 'aluminos-result-observer';
                        observer.src = '/qualification-observer.js';
                        document.head.appendChild(observer);
                    }
                )JS"sv)));
            }
            AluminOS::native_diagnostic("AluminOS: browser view=%llu loading-finished elapsed_ms=%lld\n",
                static_cast<unsigned long long>(id), static_cast<long long>(elapsed_ms));
        }
        publish();
    };
    view.on_top_level_navigation_commit = [publish, id] {
        AluminOS::native_diagnostic("AluminOS: browser view=%llu navigation-committed monotonic_ms=%lld\n",
            static_cast<unsigned long long>(id), static_cast<long long>(MonotonicTime::now().milliseconds()));
        publish();
    };
    view.on_browser_history_traversal_complete = [publish] { publish(); };
    auto fullscreen = [shared,id](bool enabled) {
        if (shared->stopping.load()) return;
        MutexLocker lock(shared->metadata_mutex);
        shared->fullscreen_requests.set(id,enabled);
    };
    view.on_fullscreen_window = [fullscreen] { fullscreen(true); };
    view.on_exit_fullscreen_window = [fullscreen] { fullscreen(false); };
    auto& history_changed = view.traversable().on_session_history_changed;
    history_changed = [publish, upstream = move(history_changed)] {
        if (upstream) upstream();
        publish();
    };
}
extern "C" bool aluminos_derpbird_change_bookmarks(u8 const*, size_t, void*, bool (*)(void*, u8 const*, size_t));

class Frontend final : public ComponentService {
public:
    Frontend(NonnullRefPtr<Shared> shared, NonnullOwnPtr<NativeBrowser> app)
        : m_shared(move(shared)), m_app(move(app)), m_views(m_shared->view_id)
    {
        WebView::WebUI::add_application_page("bookmarks"_string, "Bookmarks"_string);
        WebView::WebUI::add_application_page("history"_string, "History"_string);
        WebView::ApplicationWebUI::set_callbacks({
            .on_open = [this](u64 id, String const& host, WebView::IsPrivate) {
                if (host.is_one_of("bookmarks"sv, "history"sv))
                    m_library_pages.set(id);
            },
            .on_message = [this](u64 id, String name, JsonValue data) {
                auto* page = library_page(id);
                if (!page) return;
                if (page->host() == "history"sv)
                    handle_history_message(*page, name, data);
                else
                    handle_bookmark_message(*page, name, move(data));
            },
            .on_close = [this](u64 id) { m_library_pages.remove(id); }
        });
        m_views.bookmarks_changed = [this] { refresh_bookmarks(); };
        m_views.menu_commands = [this](NativeBrowserView& tab) { return m_script_values.menu_commands(tab.page()); };
        m_views.invoke_menu = [this](NativeBrowserView& tab, String const& id, JsonObject const& event) {
            return m_script_values.invoke_menu(tab.page(), id, event);
        };
        m_script_values.menu_changed = [this] { m_views.refresh_browser_snapshot(); };
        m_app->on_derpbird_scripts_changed = [this](JsonValue const& scripts) {
            auto result = m_script_values.replace(scripts);
            if (result.is_error()) dbgln("DerpBird script registry update failed: {}", result.error());
        };
        m_app->on_derpbird_value_request = [this](auto& page, auto& document, ByteBuffer payload, auto complete) {
            auto reply = m_script_values.request(m_views, page, document, payload.bytes(), complete);
            if (complete) complete(move(reply));
        };
        m_app->on_derpbird_audio_changed = [this](WebView::ViewImplementation& view) {
            auto* tab = m_views.browser_tab(view.page().id());
            if (tab && tab->report_to_browser_window)
                tab->report_to_browser_window(tab->metadata());
        };
        m_shared->views = &m_views;
        m_shared->ui_loop = Core::EventLoop::current_weak();
        m_shared->ready.store(true, AK::MemoryOrder::memory_order_release);
    }
    void shutdown() override
    {
        m_shared->stopping.store(true);
        while (!m_shared->media_queries.is_empty())
            m_shared->media_queries.begin()->value->cancel();
        m_app->on_derpbird_value_request = nullptr;
        m_app->on_derpbird_scripts_changed = nullptr;
        m_app->on_derpbird_audio_changed = nullptr;
        WebView::ApplicationWebUI::set_callbacks({});
        m_shared->views = nullptr;
        native_diagnostic("AluminOS: shutdown releasing browser views\n");
        m_views.clear();
        native_diagnostic("AluminOS: shutdown releasing browser application\n");
        m_app.clear();
        native_diagnostic("AluminOS: shutdown released browser application\n");
    }
private:
    WebView::ApplicationWebUI* library_page(u64 id) const
    {
        if (!m_library_pages.contains(id)) return nullptr;
        auto* ui = WebView::ApplicationWebUI::find(id);
        if (!ui) return nullptr;
        auto* tab = m_views.browser_tab(ui->page_id());
        if (!tab || tab->page().web_ui() != ui || tab->traversable().has_uncommitted_navigation())
            return nullptr;
        return ui;
    }
    void publish_bookmarks(WebView::ApplicationWebUI& destination)
    {
        auto profile = m_views.browser_profile();
        if (!profile) return;
        auto* tab = m_views.browser_tab(destination.page_id());
        if (!tab) return;
        auto& settings = WebView::Application::settings();
        auto mode = settings.appearance().show_bookmarks_bar;
        JsonObject options;
        options.set("mode"sv, mode == WebView::ShowBookmarksBar::Always ? "Always"sv
            : mode == WebView::ShowBookmarksBar::OnHover ? "On hover"sv : "Never"sv);
        auto const& tabs = settings.tab_settings();
        options.set("available"sv, !tabs.vertical_tabs_enabled || !tabs.everything_in_sidebar);
        options.set("private"sv, tab->is_private() == WebView::IsPrivate::Yes);
        destination.send_to_page("bookmarkBar"_string, move(options));
        destination.send_to_page("loadBookmarks"_string, *profile->bookmarks().get_array("items"sv));
    }
    void refresh_bookmarks()
    {
        for (auto id : m_library_pages) {
            if (auto* ui = library_page(id); ui && ui->host() == "bookmarks"sv) publish_bookmarks(*ui);
        }
    }
    static JsonObject const* find_bookmark(JsonArray const& items, String const& id)
    {
        for (auto const& item : items.values()) {
            if (!item.is_object()) continue;
            auto const& row = item.as_object();
            if (row.get_string("id"sv) == id) return &row;
            if (auto children = row.get_array("children"sv); children.has_value()) {
                if (auto* found = find_bookmark(*children, id)) return found;
            }
        }
        return nullptr;
    }
    void bookmark_action(WebView::ApplicationWebUI& page, NativeStorageProfile& profile, JsonObject const& data)
    {
        auto id = data.get_string("id"sv);
        auto action = data.get_string("action"sv);
        auto* tab = m_views.browser_tab(page.page_id());
        if (!id.has_value() || !action.has_value() || !tab || !page.consume_user_activation()) return;
        auto* chrome = m_views.find(tab->browser_window_id);
        auto* row = find_bookmark(*profile.bookmarks().get_array("items"sv), *id);
        if (!chrome || !row) return;
        auto address_of = [](JsonObject const& item) -> Optional<URL::URL> {
            auto address = item.get_string("url"sv);
            if (!address.has_value() || item.get_string("type"sv) != "bookmark"sv) return {};
            auto url = URL::Parser::basic_parse(*address);
            if (!url.has_value() || !DerpBirdController::content_url(*url)) return {};
            return url;
        };
        JsonArray urls;
        if (*action == "Open all in tabs"sv) {
            auto children = row->get_array("children"sv);
            if (!children.has_value()) return;
            for (auto const& entry : children->values()) {
                if (!entry.is_object()) continue;
                if (auto url = address_of(entry.as_object()); url.has_value()) urls.must_append(url->serialize());
            }
            if (chrome->open_bookmarks) chrome->open_bookmarks(move(urls), false);
            return;
        }
        auto url = address_of(*row);
        if (!url.has_value()) return;
        if (*action == "Open in new tab"sv) {
            urls.must_append(url->serialize());
            if (chrome->open_bookmarks) chrome->open_bookmarks(move(urls), true);
        } else if (*action == "Copy link"sv) {
            if (chrome->on_clipboard_write) chrome->on_clipboard_write(WebView::url_text_to_copy(*url));
        } else if (*action == "Open in private window"sv || (*action == "Open in new window"sv && tab->is_private() == WebView::IsPrivate::No)) {
            if (chrome->on_browser_window_request) chrome->on_browser_window_request(url->serialize(), *action == "Open in private window"sv);
        }
    }
    void handle_bookmark_message(WebView::ApplicationWebUI& page, String const& name, JsonValue data)
    {
        auto profile = m_views.browser_profile();
        if (!profile) return;
        if (name == "bookmarkAction"sv && data.is_object()) {
            bookmark_action(page, *profile, data.as_object());
            return;
        }
        if (name == "loadBookmarks"sv) {
            publish_bookmarks(page);
            return;
        }
        if (name == "setBookmarkBar"sv && data.is_object()) {
            auto mode = data.as_object().get_string("mode"sv);
            if (!mode.has_value() || !mode->is_one_of("Always"sv, "On hover"sv, "Never"sv)) return;
            auto& settings = WebView::Application::settings();
            auto appearance = settings.appearance();
            appearance.show_bookmarks_bar = *mode == "Always"sv ? WebView::ShowBookmarksBar::Always
                : *mode == "On hover"sv ? WebView::ShowBookmarksBar::OnHover : WebView::ShowBookmarksBar::Never;
            settings.set_appearance(appearance);
            refresh_bookmarks();
            return;
        }
        if (!name.is_one_of("saveBookmark"sv, "moveItem"sv, "removeBookmark"sv) || !data.is_object()) return;
        if (name == "saveBookmark"sv && data.as_object().get_string("type"sv) == "bookmark"sv) {
            auto address = data.as_object().get_string("url"sv);
            if (!address.has_value()) return;
            auto parsed = URL::Parser::basic_parse(*address);
            if (!parsed.has_value() || !DerpBirdController::content_url(*parsed)) return;
            data.as_object().set("url"sv, parsed->serialize());
        }
        if (!DerpBirdController::change_bookmark(*profile, name, move(data))) return;
        refresh_bookmarks();
    }
    void handle_history_message(WebView::ApplicationWebUI& page, String const& name, JsonValue const& data)
    {
        auto* tab = m_views.browser_tab(page.page_id());
        if (!tab || !tab->browser_tab_profile || !data.is_object()) return;
        auto const& request = data.as_object();
        auto& store = tab->browser_tab_profile->history();
        if (name == "loadHistoryEntries"sv) {
            auto offset = request.get_integer<size_t>("offset"sv).value_or(0);
            auto limit = min(request.get_integer<size_t>("limit"sv).value_or(50), 100uz);
            auto query = request.get_string("query"sv).value_or(String {});
            Vector<WebView::HistoryEntry> entries;
            if (tab->is_private() == WebView::IsPrivate::No)
                entries = store.list_entries(query, offset, limit + 1);
            JsonArray rows;
            for (size_t i = 0; i < min(entries.size(), limit); ++i) {
                auto const& entry = entries[i];
                auto url = URL::Parser::basic_parse(entry.url);
                JsonObject row;
                row.set("url"sv, entry.url);
                row.set("title"sv, entry.title.value_or(String {}));
                row.set("visitCount"sv, entry.visit_count);
                row.set("lastVisitedTime"sv, entry.last_visited_time.milliseconds_since_epoch());
                String site;
                if (url.has_value() && url->host().has_value())
                    site = url->host()->registrable_domain().value_or(MUST(String::from_utf8(url->serialized_host())));
                row.set("siteKey"sv, move(site));
                String icon;
                if (entry.favicon_png.has_value()) {
                    auto encoded = encode_base64(entry.favicon_png->bytes());
                    if (!encoded.is_error()) icon = encoded.release_value();
                }
                row.set("faviconBase64Png"sv, move(icon));
                rows.must_append(move(row));
            }
            JsonObject result;
            result.set("entries"sv, move(rows));
            result.set("requestId"sv, request.get_integer<i64>("requestId"sv).value_or(0));
            result.set("offset"sv, offset);
            result.set("query"sv, query);
            result.set("hasMore"sv, entries.size() > limit);
            page.send_to_page(name, move(result));
        } else if (tab->is_private() == WebView::IsPrivate::No && name.is_one_of("removeHistoryEntry"sv, "forgetHistorySite"sv)) {
            auto address = request.get_string("url"sv);
            if (!address.has_value()) return;
            auto parsed = URL::Parser::basic_parse(*address);
            if (!parsed.has_value()) return;
            if (name == "forgetHistorySite"sv) store.remove_entries_for_same_site(*parsed);
            else store.remove_entry_for_url(*parsed);
        }
    }
    DerpBirdValues m_script_values;
    HashTable<u64> m_library_pages;
    NonnullRefPtr<Shared> m_shared;
    OwnPtr<NativeBrowser> m_app;
    NativeBrowserViews m_views;
};
struct DocumentCall final : AtomicRefCounted<DocumentCall> {
    using Callback = u32 (*)(u64, JS::VM&);
    explicit DocumentCall(Callback callback) : callback(callback) { }
    Callback callback;
    Atomic<u32> result { UINT32_MAX };
};
struct Root {
    NonnullOwnPtr<Core::EventLoopManager> manager;
    OwnPtr<Core::EventLoop> loop;
    KernelHttpBackend http { create_kernel_http_backend() };
    NonnullRefPtr<Shared> shared { adopt_ref(*new Shared) };
    OwnPtr<NativeComponent> frontend;
    OwnPtr<NativeComponent> web_host;
    RefPtr<Core::WeakEventLoopReference> web_loop;
    Atomic<bool> web_ready { false };
    OwnPtr<NativeComponent> cpu_services;
    Atomic<bool> cpu_ready { false };
    RefPtr<Core::WeakEventLoopReference> cpu_loop;
    NativeHttpBackend* cpu_http { nullptr };
    HashMap<u64, NonnullRefPtr<DocumentCall>> document_calls; // Desktop owner only.
    AK::ThreadID desktop_owner { AK::ThreadID::current() };
    Mutex grants_mutex;
    HashTable<u64> pending_shell_notifications;
    struct DocumentGrant { AluminOSShell::InstallBindings installer; URL::URL url; };
    HashMap<u64, DocumentGrant> shell_installers;
    u64 last_view { 0 };
    u64 focused_view { 0 };
    AluminosInteractionSession editor_session {};
    String preedit;
    u32 anchor_start { 0 }, anchor_end { 0 };
    HashMap<u64, Web::DevicePixelSize> sizes;
    HashTable<u64> pending_configures;
    HashTable<u64> hidden_views;
    HashMap<u64, NonnullRefPtr<NativeRetirement>> retirements;
#ifdef ALUMINOS_CURRENT_DESKTOP
    pthread_t gpu_thread {};
    bool gpu_started { false };
    Atomic<bool> gpu_finished { false }, network_ready { false };
    OwnPtr<NativeComponent> network;
    RefPtr<Core::WeakEventLoopReference> network_loop;
    NativeHttpBackend* network_http { nullptr };
#endif
    Optional<u64> display_revision;
    Vector<AluminosDisplayOutput> display_outputs;
    HashMap<u64, Gfx::IntRect> display_windows;
    bool closed { false };
};
Root* root;
bool attempted;
void release_editor()
{
    auto session = exchange(root->editor_session, AluminosInteractionSession {});
    root->preedit = {};
    if (session.generation && aluminos_browser_v1_interaction_is_current(session)) {
        auto result = aluminos_browser_v1_interaction_focus(0, 0);
        if (result.cancelled.release)
            result.cancelled.release(result.cancelled.owner);
    }
}

NonnullRefPtr<NativeFrameCapture> capture_frame(u64 view, u32 width, u32 height)
{
    aluminos_browser_v1_assert_owner_thread();
    return NativeFrameCapture::adopt(aluminos_shell_frame_v1_capture(view,width,height),
        view,aluminos_ux_trace_v1_revision(),width,height,aluminos_shell_frame_v1_release);
}
bool wait_for(Function<bool()> predicate, AK::Duration bound)
{
    bool expired = false;
    auto deadline = Core::Timer::create_single_shot(bound,[&] { expired = true; });
    auto poll = Core::Timer::create_repeating(AK::Duration::from_milliseconds(1),[] { });
    deadline->start(); poll->start();
    while (!predicate() && !expired) root->loop->pump();
    deadline->stop(); poll->stop();
    return predicate();
}
// End the dedicated loop on its owner while the frontend is still joining
// WebContent. A renderer restart keeps the loop available for the next VM.
void web_content_retired()
{
    if (root->shared->stopping.load())
        Core::EventLoop::current().quit(0);
}
#ifdef ALUMINOS_CURRENT_DESKTOP
void* compositor_main(void*)
{
    aluminos_compositor_v1_enter();
    while (aluminos_compositor_v1_tick() != 2) { }
    root->gpu_finished.store(true, AK::MemoryOrder::memory_order_release);
    return nullptr;
}
class Network final : public ComponentService {
public:
    explicit Network(NonnullOwnPtr<OwnerHttpBackend> value) : backend(move(value)) { }
    void shutdown() override { backend.clear(); }
    OwnPtr<OwnerHttpBackend> backend;
};
// Frontend services must be joined before this function: their presentation
// objects own GPU callbacks, and the HTTP proxy can still serve WebContent.
ErrorOr<void> stop_gpu_services()
{
    bool failed = false;
    if (root->network) {
        native_diagnostic("AluminOS: shutdown stopping network\n");
        root->network->request_stop();
        if (!wait_for([] { return root->network->finished(); },AK::Duration::from_seconds(5)))
            return Error::from_errno(ETIMEDOUT);
        auto result = root->network->join(AK::Duration::from_seconds(2));
        if (result.is_error()) return result.release_error();
        failed = result.value() != 0;
        root->network.clear();
        root->network_http = nullptr;
        root->network_loop.clear();
    }
    if (root->gpu_started) {
        aluminos_compositor_v1_request_stop();
        if (!wait_for([] { return root->gpu_finished.load(AK::MemoryOrder::memory_order_acquire); },AK::Duration::from_seconds(10)))
            return Error::from_errno(ETIMEDOUT);
        auto result = pthread_join(root->gpu_thread,nullptr);
        if (result) return Error::from_errno(result);
        root->gpu_started = false;
    }
    if (failed) return Error::from_errno(EIO);
    return {};
}
ErrorOr<void> start_gpu_services(Gfx::SystemFontProvider& fonts)
{
    auto os_loop = Core::EventLoop::current_weak();
    pthread_attr_t attributes;
    auto status = pthread_attr_init(&attributes);
    if (status) return Error::from_errno(status);
    ScopeGuard destroy_attributes = [&] { VERIFY(pthread_attr_destroy(&attributes) == 0); };
    status = pthread_attr_setstacksize(&attributes,8*MiB);
    if (status) return Error::from_errno(status);
    {
        // Device service inherits its admitted owner's home; general browser
        // workers retain the default distribution across independent CPUs.
        size_t home, previous;
        status = aluminos_thread_v1_current_home(&home);
        if (status) return Error::from_errno(status);
        status = aluminos_thread_v1_creation_home(home,&previous);
        if (status) return Error::from_errno(status);
        ScopeGuard restore_creation = [&] {
            size_t discarded;
            VERIFY(aluminos_thread_v1_creation_home(previous,&discarded) == 0);
        };
        status = pthread_create(&root->gpu_thread,&attributes,compositor_main,nullptr);
        if (status) return Error::from_errno(status);
    }
    root->gpu_started = true;
    if (!wait_for([] { return kernel_gpu_renderer_owner() || root->gpu_finished.load(); }, AK::Duration::from_seconds(30)))
        return Error::from_errno(ETIMEDOUT);
    auto gpu = kernel_gpu_renderer_owner();
    if (!gpu) return Error::from_errno(EIO);
    root->network = TRY(NativeComponent::start([os_loop]() -> NativeComponent::InitResult {
        auto service = make<Network>(TRY(OwnerHttpBackend::create(os_loop,root->http)));
        root->network_http = service->backend.ptr();
        root->network_loop = Core::EventLoop::current_weak();
        root->network_ready.store(true, AK::MemoryOrder::memory_order_release);
        return service;
    },2*MiB));
    if (!wait_for([] { return root->network_ready.load(AK::MemoryOrder::memory_order_acquire) || root->network->finished(); }, AK::Duration::from_seconds(5)))
        return Error::from_errno(ETIMEDOUT);
    if (!root->network_ready.load()) return Error::from_errno(EIO);
    WebView::Process::set_native_factory(browser_service_factory(fonts,*gpu,
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return kernel_gpu_renderer_backend(); },
        kernel_gpu_renderer_presentation, root->network_http, root->network_loop, root->web_loop, web_content_retired));
    return {};
}
#endif
class CpuServices final : public ComponentService {
public:
    explicit CpuServices(NonnullOwnPtr<OwnerHttpBackend> value) : backend(move(value)) { }
    void shutdown() override { backend.clear(); }
    OwnPtr<OwnerHttpBackend> backend;
};
class WebHost final : public ComponentService {
public:
    void shutdown() override { native_diagnostic("AluminOS: WebContent event loop stopped\n"); }
};

ErrorOr<void> start_web_host()
{
    auto home = aluminos_browser_v1_web_content_home();
    size_t previous;
    auto status = aluminos_thread_v1_creation_home(home, &previous);
    if (status)
        return Error::from_errno(status);
    {
        ScopeGuard restore = [&] {
            size_t discarded;
            VERIFY(aluminos_thread_v1_creation_home(previous, &discarded) == 0);
        };
        root->web_host = TRY(NativeComponent::start([home]() -> NativeComponent::InitResult {
            size_t actual_home;
            auto status = aluminos_thread_v1_current_home(&actual_home);
            if (status)
                return Error::from_errno(status);
            if (actual_home != home)
                return Error::from_errno(EINVAL);
            native_diagnostic("AluminOS: WebContent event loop cpu=%zu\n", actual_home);
            root->web_loop = Core::EventLoop::current_weak();
            root->web_ready.store(true, AK::MemoryOrder::memory_order_release);
            return make<WebHost>();
        }, 8 * MiB));
    }
    if (!wait_for([] { return root->web_ready.load(AK::MemoryOrder::memory_order_acquire) || root->web_host->finished(); }, AK::Duration::from_seconds(5)))
        return Error::from_errno(ETIMEDOUT);
    if (!root->web_ready.load(AK::MemoryOrder::memory_order_acquire))
        return Error::from_errno(EIO);
    return {};
}
ErrorOr<void> stop_desktop_services()
{
    if (root->web_host) {
        native_diagnostic("AluminOS: shutdown stopping web_host\n");
        root->web_host->request_stop();
        if (!wait_for([] { return root->web_host->finished(); }, AK::Duration::from_seconds(5)))
            return Error::from_errno(ETIMEDOUT);
        auto result = TRY(root->web_host->join(AK::Duration::from_seconds(2)));
        root->web_host.clear();
        root->web_loop.clear();
        if (result)
            return Error::from_errno(EIO);
    }
#ifdef ALUMINOS_CURRENT_DESKTOP
    if (aluminos_gpu_v1_available()) return stop_gpu_services();
#endif
    if (!root->cpu_services) return {};
    native_diagnostic("AluminOS: shutdown stopping cpu_services\n");
    root->cpu_services->request_stop();
    if (!wait_for([] { return root->cpu_services->finished(); },AK::Duration::from_seconds(5)))
        return Error::from_errno(ETIMEDOUT);
    auto result = TRY(root->cpu_services->join(AK::Duration::from_seconds(2)));
    root->cpu_services.clear(); root->cpu_loop.clear(); root->cpu_http = nullptr;
    if (result) return Error::from_errno(EIO);
    return {};
}
ErrorOr<void> start_desktop_services(Gfx::SystemFontProvider& fonts)
{
    TRY(start_web_host());
#ifdef ALUMINOS_CURRENT_DESKTOP
    if (aluminos_gpu_v1_available()) return start_gpu_services(fonts);
#endif
    auto os_loop = Core::EventLoop::current_weak();
    root->cpu_services = TRY(NativeComponent::start([os_loop]() -> NativeComponent::InitResult {
        auto service = make<CpuServices>(TRY(OwnerHttpBackend::create(os_loop,root->http)));
        root->cpu_http = service->backend.ptr();
        root->cpu_loop = Core::EventLoop::current_weak();
        root->cpu_ready.store(true,AK::MemoryOrder::memory_order_release);
        return service;
    },8*MiB));
    if (!wait_for([] { return root->cpu_ready.load(AK::MemoryOrder::memory_order_acquire) || root->cpu_services->finished(); },AK::Duration::from_seconds(5))
        || !root->cpu_ready.load()) return Error::from_errno(EIO);
    WebView::Process::set_native_factory(browser_service_factory(fonts,*root->cpu_loop,
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; },
        [os_loop](u64 view) -> NonnullOwnPtr<NativePresentation> { return make<CpuPresentation>(view,os_loop); },
        root->cpu_http,root->cpu_loop,root->web_loop,web_content_retired));
    return {};
}
bool dimensions(u32 width, u32 height) { return width && height && width <= INT_MAX && height <= INT_MAX; }
ErrorOr<URL::URL> parse_url(uint8_t const* bytes, size_t size, bool allow_chrome = false)
{
    if (!bytes || !size || size > 8192) return Error::from_errno(EINVAL);
    auto parsed = URL::Parser::basic_parse(StringView(bytes,size));
    if (!parsed.has_value() || (!parsed->scheme().is_one_of("https"sv, "http"sv) && !(allow_chrome && NativeDocumentBindings::is_derpbird_chrome(*parsed)))) return Error::from_errno(EINVAL);
    return parsed.release_value();
}
u32 post_views(Function<void(NativeBrowserViews&)> command)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto shared = root->shared;
    if (!shared->ready.load(AK::MemoryOrder::memory_order_acquire)) return ALUMINOS_BROWSER_ENTRY_QUEUE_FULL;
    if (shared->queued.load() >= 256) return ALUMINOS_BROWSER_ENTRY_QUEUE_FULL;
    auto loop = shared->ui_loop->take();
    if (!loop) return ALUMINOS_BROWSER_ENTRY_STATE;
    struct Credit {
        AK_ALLOC_WITH_KMALLOC;
        explicit Credit(NonnullRefPtr<Shared> value) : shared(move(value)) { }
        NonnullRefPtr<Shared> shared;
        ~Credit() { shared->queued.fetch_sub(1); }
    };
    shared->queued.fetch_add(1);
    auto credit = make<Credit>(shared);
    loop->deferred_invoke([shared, credit = move(credit), command = move(command)] {
        if (!shared->stopping.load() && shared->views) command(*shared->views);
    });
    return 0;
}
void synchronize_displays()
{
    auto snapshot = aluminos_shell_snapshot_v1();
    if (root->display_revision == snapshot.revision) return;
    Vector<AluminosDisplayOutput> outputs;
    WebView::ViewImplementation::ScreenRects screens;
    for (u32 i = 0; i < snapshot.output_count; ++i) {
        auto output = aluminos_shell_display_v1(i);
        if (!output.width || !output.height || output.width > INT_MAX || output.height > INT_MAX) return;
        outputs.append(output);
        screens.rects.append({ output.x, output.y, static_cast<int>(output.width), static_cast<int>(output.height) });
        // The current ABI exposes output bounds, not reserved work areas.
        screens.available_rects.append(screens.rects.last());
    }
    if (outputs.is_empty()) return;
    bool topology_changed = outputs.size() != root->display_outputs.size();
    if (!topology_changed) for (size_t i = 0; i < outputs.size(); ++i) {
        auto const& a = outputs[i]; auto const& b = root->display_outputs[i];
        if (a.id != b.id || a.x != b.x || a.y != b.y || a.width != b.width || a.height != b.height || a.refresh_millihz != b.refresh_millihz) topology_changed = true;
    }
    HashMap<u64, Gfx::IntRect> windows;
    Vector<ShellWindow> changed;
    for (u32 i = 0; i < snapshot.count; ++i) {
        auto window = aluminos_shell_window_v1(i);
        if (!window.view || window.closing || !root->sizes.contains(window.view)) continue;
        Gfx::IntRect bounds { window.x, window.y, static_cast<int>(window.width), static_cast<int>(window.height) };
        windows.set(window.view, bounds);
        auto previous = root->display_windows.get(window.view);
        if (topology_changed || !previous.has_value() || previous.value() != bounds) changed.append(window);
    }
    if (!changed.is_empty()) {
        auto status = post_views([changed = move(changed), outputs, screens = move(screens), topology_changed](auto& views) mutable {
            Vector<Gfx::IntRect> rectangles;
            for (auto const& output : outputs) rectangles.append({output.x, output.y, static_cast<int>(output.width), static_cast<int>(output.height)});
            for (auto const& window : changed) {
                views.for_each_display_view(window.view, [&](u64 id, auto& view) {
                    if (!view.displayed()) return;
                    Gfx::IntRect bounds { window.x, window.y, static_cast<int>(window.width), static_cast<int>(window.height) };
                    Optional<size_t> current;
                    for (size_t i = 0; i < outputs.size(); ++i) if (view.display_id() == outputs[i].id) current = i;
                    auto selected = display_for_window(rectangles.span(), bounds, current);
                    auto const& output = outputs[selected];
                    view.set_window_position(bounds.location());
                    view.set_window_size(bounds.size());
                    // Unknown firmware rates retain the engine's scheduling policy;
                    // never label a guessed rate as a measured display mode.
                    double rate = output.refresh_millihz ? output.refresh_millihz / 1000.0 : view.maximum_frames_per_second();
                    if (topology_changed || view.display_id() != output.id || view.maximum_frames_per_second() != rate) {
                        screens.main_screen_index = selected;
                        MUST(view.configure_display(screens, output.id, rate));
                        AluminOS::native_diagnostic( "AluminOS: current-browser display view=%llu output=%llu refresh-millihz=%u\n",
                            static_cast<unsigned long long>(id), static_cast<unsigned long long>(output.id), output.refresh_millihz);
                    }
                });
            }
        });
        if (status) return; // Retry the latest snapshot after queue backpressure.
    }
    root->display_revision = snapshot.revision;
    root->display_outputs = move(outputs);
    root->display_windows = move(windows);
}
u32 post_view(u64 id, Function<void(NativeBrowserView&)> command)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || !root->sizes.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    return post_views([id, command = move(command)](auto& views) {
        if (auto* view = views.find(id)) command(*view);
    });
}
u32 post(Function<void(NativeBrowserView&)> command)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    return post_view(root->shared->view_id,move(command));
}
void revoke_shell_grant(u64 id)
{
    root->document_calls.remove(id);
    {
        MutexLocker lock(root->grants_mutex);
        if (!root->shell_installers.remove(id))
            return;
    }
    if (auto loop = root->web_loop->take())
        loop->deferred_invoke([id] { NativeShellDocuments::current().revoke(id); });
}

void install_shell_document(JS::Realm& realm, JS::Object& global, u64 view)
{
    Optional<Root::DocumentGrant> installer;
    {
        MutexLocker lock(root->grants_mutex);
        auto entry = root->shell_installers.find(view);
        if (entry == root->shell_installers.end()) return;
        installer.emplace(entry->value);
    }
    if (root->shared->stopping.load()) return;
    MUST(NativeShellDocuments::current().bind(view,global,installer.value().url));
    Web::HTML::TemporaryExecutionContext context(Web::derpbird_settings_for_realm(realm), Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    installer.value().installer(realm,global,view);
}
}

extern "C" uint32_t aluminos_desktop_runtime_v1_start(u32 width, u32 height, u64 view)
{
    aluminos_browser_v1_assert_owner_thread();
    if (attempted) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (!view || !dimensions(width,height)) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    attempted = true;
    static AluminOS::NativeAudioBackend const audio_backend {
        aluminos_hda_v1_home, aluminos_thread_v1_creation_home,
        aluminos_hda_v1_open, aluminos_hda_v1_begin, aluminos_hda_v1_clock,
        aluminos_hda_v1_submit, aluminos_hda_v1_set_level, aluminos_hda_v1_end, aluminos_hda_v1_close, true, 0
    };
    static AluminOS::NativeAudioBackend const usb_audio_backend {
        aluminos_usb_audio_v1_home, aluminos_thread_v1_creation_home,
        aluminos_usb_audio_v1_open, aluminos_usb_audio_v1_begin, aluminos_usb_audio_v1_clock,
        // Supported QEMU usb-audio profile: 32 packets of stereo S16 at 48kHz.
        // The runner pins buffer=6144; this is not a USB-wide latency guarantee.
        aluminos_usb_audio_v1_submit, aluminos_usb_audio_v1_set_level, aluminos_usb_audio_v1_end, aluminos_usb_audio_v1_close, true, 1536
    };
    static AluminOS::NativeAudioBackend const virtio_audio_backend {
        aluminos_virtio_audio_v1_home, aluminos_thread_v1_creation_home,
        aluminos_virtio_audio_v1_open, aluminos_virtio_audio_v1_begin, aluminos_virtio_audio_v1_clock,
        aluminos_virtio_audio_v1_submit, aluminos_virtio_audio_v1_set_level, aluminos_virtio_audio_v1_end, aluminos_virtio_audio_v1_close, true, 0
    };
    AluminOS::install_native_audio_backend(&audio_backend, &usb_audio_backend, &virtio_audio_backend, aluminos_audio_controls_requested() != 0);
    auto manager = AluminOS::create_kernel_browser_loop_manager();
    if (manager.is_error()) return ALUMINOS_BROWSER_ENTRY_ENGINE;
    Core::EventLoopManager::install(*manager.value());
    root = new Root { manager.release_value(), make<Core::EventLoop>() };
    root->shared->os_loop = Core::EventLoop::current_weak();
    root->shared->view_id = view;
    root->focused_view = view;
    root->http.set_observer([shared = root->shared](u64 page, u64 request, URL::URL const& url) -> KernelHttpBackend::Observation {
        Optional<Shared::RequestProfile> route;
        {
            MutexLocker lock(shared->metadata_mutex);
            route = shared->request_profiles.get(page);
        }
        if (!route.has_value()) return {};
        auto const& profile = route->descriptor;
        if (profile.request_started) profile.request_started(route->view, request, url);
        return { route->view, profile.request_finished };
    });
    root->last_view = view;
    root->sizes.set(view,{width,height});
    auto fonts = AluminOS::initialize_native_resources();
    if (fonts.is_error()) { root->closed = true; return ALUMINOS_BROWSER_ENTRY_RESOURCE; }
    auto& catalog = Gfx::FontDatabase::the().install_system_font_provider(fonts.release_value());
    if (auto status = start_desktop_services(catalog); status.is_error()) {
        root->closed = true;
        auto cleanup = stop_desktop_services();
        return cleanup.is_error() ? ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR : ALUMINOS_BROWSER_ENTRY_ENGINE;
    }
    auto frontend = NativeComponent::start([shared = root->shared]() mutable -> NativeComponent::InitResult {
        char name[] = "Ladybird";
        auto* profile_root = getenv("ALUMINOS_PROFILE_ROOT");
        auto profile = ByteString::formatted("--profile-path={}/browser", profile_root ? profile_root : "/native-profile");
        char* argv[] = { name, const_cast<char*>(profile.characters()) };
        StringView args[] = { {name,sizeof(name)-1}, profile.view() };
        auto app = TRY(NativeBrowser::create({2,argv,{args,2}},Core::EventLoop::current()));
#ifdef ALUMINOS_CURRENT_DESKTOP
        if (aluminos_derpbird_qualification_requested()) {
            NativeBrowserViews diagnostic_views;
            qualify_derpbird_engine(diagnostic_views);
            native_diagnostic("AluminOS: DerpBird content-blocker userscript userstyle IME PASS\n");
        }
#endif
        return make<Frontend>(move(shared),move(app));
    },8*MiB);
    if (frontend.is_error()) {
        root->closed = true;
        WebView::Process::set_native_factory({});
        if (stop_desktop_services().is_error()) return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;
        return ALUMINOS_BROWSER_ENTRY_ENGINE;
    }
    root->frontend = frontend.release_value();
    root->frontend->on_exit([](int status) { root->shared->stopping.store(true);AluminOS::native_diagnostic("AluminOS: current-browser frontend-exit=%d\n",status); });
    // The OS starts its shell immediately after this entry returns. Publish a
    // usable UI command target first; the wait keeps hosted WebContent alive.
    auto startup_timeout = AK::Duration::from_seconds(5);
#ifdef ALUMINOS_CURRENT_DESKTOP
    if (aluminos_derpbird_qualification_requested())
        startup_timeout += AK::Duration::from_seconds(20);
#endif
    if (!wait_for([] { return root->shared->ready.load(AK::MemoryOrder::memory_order_acquire) || root->frontend->finished(); }, startup_timeout)
        || !root->shared->ready.load(AK::MemoryOrder::memory_order_acquire)) {
        auto stopped = aluminos_browser_entry_v1_close();
        return stopped ? ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR : ALUMINOS_BROWSER_ENTRY_ENGINE;
    }
#ifdef ALUMINOS_CURRENT_DESKTOP
    if (aluminos_gpu_v1_available())
        AluminOS::native_diagnostic("AluminOS: current-browser engine=" ALUMINOS_ENGINE_REVISION " network=kernel presentation=gpu web-owner=dedicated\n");
    else
#endif
    AluminOS::native_diagnostic("AluminOS: current-browser engine=" ALUMINOS_ENGINE_REVISION " network=kernel presentation=cpu web-owner=dedicated\n");
    return 0;
}
extern "C" uint32_t aluminos_primary_browser_v1_open(uint8_t const* bytes, size_t length)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto url = parse_url(bytes, length);
    if (url.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto id = root->shared->view_id;
    auto size = root->sizes.get(id);
    if (!size.has_value()) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto capture = capture_frame(id, size->width().value(), size->height().value());
    // The shell can publish the primary bounds before the UI view exists.
    root->display_windows.remove(id);
    root->display_revision.clear();
    return post_views([shared = root->shared, id, size = *size, url = url.release_value(), capture = move(capture)](auto& views) mutable {
        auto created = views.create(id, size);
        if (created.is_error()) {
            AluminOS::native_diagnostic("AluminOS: primary browser window creation failed\n");
            return;
        }
        auto* view = created.release_value();
        observe_metadata(shared, *view, id);
        if (view->configure_frame(move(capture)).is_error()) return;
        view->set_has_system_focus(true);
        DerpBirdController::attach(views,*view,id,views.browser_profile(), url.serialize());
        view->traversable().navigate(URL::Parser::basic_parse("about:derpbird"sv).value());
    });
}

extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, u32 width, u32 height, u64 view)
{
    if (parse_url(bytes, length).is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto result = aluminos_desktop_runtime_v1_start(width, height, view);
    return result ? result : aluminos_primary_browser_v1_open(bytes, length);
}
extern "C" uint32_t aluminos_browser_entry_v1_pump(u32 count)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || count > 64) return ALUMINOS_BROWSER_ENTRY_STATE;
    for (u32 i=0;i<count;++i) {
        if (aluminos_browser_v1_quit_requested() || root->shared->stopping.load()) return ALUMINOS_BROWSER_ENTRY_STATE;
        synchronize_displays();
        HashMap<u64,bool> fullscreen;
        { MutexLocker lock(root->shared->metadata_mutex);fullscreen = move(root->shared->fullscreen_requests); }
        for (auto const& request : fullscreen) {
            if (!root->sizes.contains(request.key) || root->hidden_views.contains(request.key)) continue;
            if (!aluminos_shell_fullscreen_v1(request.key,request.value)) {
                MutexLocker lock(root->shared->metadata_mutex);
                // Keep an unadmitted request, but never overwrite a newer UI request.
                if (!root->shared->fullscreen_requests.contains(request.key)) root->shared->fullscreen_requests.set(request.key,request.value);
            }
        }
        // Configure notifications have no rejection return. Retain one per
        // window until admitted, and capture the latest accepted OS layout.
        Vector<u64> admitted;
        for (auto id : root->pending_configures) {
            auto size = root->sizes.get(id);
            if (!size.has_value() || !aluminos_shell_v1_resize(id,static_cast<int>(size->width()),static_cast<int>(size->height()))) admitted.append(id);
        }
        for (auto id : admitted) root->pending_configures.remove(id);
        root->loop->pump();
    }
    return 0;
}
extern "C" uint32_t aluminos_browser_entry_v1_status() { aluminos_browser_v1_assert_owner_thread();return root && !root->closed && !root->shared->stopping.load() ? 0 : ALUMINOS_BROWSER_ENTRY_STATE; }
extern "C" uint32_t aluminos_browser_entry_v1_navigate(uint8_t const* bytes,size_t length)
{
    auto url=parse_url(bytes,length);if(url.is_error())return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return post([url=url.release_value()](auto& view) {view.traversable().navigate(url);});
}
extern "C" u32 aluminos_shell_v1_resize(u64 id,u32 width,u32 height)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || !root->sizes.contains(id) || root->hidden_views.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    if(!dimensions(width,height))return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto mode = aluminos_shell_fullscreen_state_v1(id) ? Web::ViewportIsFullscreen::Yes : Web::ViewportIsFullscreen::No;
    auto status = post_view(id,[capture = capture_frame(id,width,height),mode](auto& view) {
        MUST(view.configure_frame(capture,mode));
    });

    if (!status) root->sizes.set(id,{width,height});
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_browser_entry_v1_resize(u32 width,u32 height)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto status = aluminos_shell_v1_resize(root->shared->view_id,width,height);
    return status == ALUMINOS_INTERACTION_BUSY ? ALUMINOS_BROWSER_ENTRY_QUEUE_FULL : status;
}
extern "C" void aluminos_shell_v1_configure_ready(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (root && !root->closed && root->sizes.contains(id) && !root->hidden_views.contains(id)) root->pending_configures.set(id);
}
extern "C" uint32_t aluminos_browser_entry_v1_close()
{
    aluminos_browser_v1_assert_owner_thread();
    if(!root || root->closed)return ALUMINOS_BROWSER_ENTRY_STATE;
    AluminOS::stop_diagnostic_tone();
    release_editor();
    root->closed = true;
    if (root->shared->secret_clipboard_timer) {
        root->shared->secret_clipboard_timer->stop();
        root->shared->secret_clipboard_timer = nullptr;
        aluminos_browser_v1_clipboard_clear_secret(root->shared->secret_clipboard_generation);
    }
    root->document_calls.clear();
    {
        MutexLocker lock(root->grants_mutex);
        root->shell_installers.clear();
    }
    native_diagnostic("AluminOS: shutdown requesting frontend stop\n");
    root->shared->stopping.store(true);root->frontend->request_stop();
    // WebContent runs on this loop. Keep dispatching while the frontend joins
    // its children and commits its persistent profile. NativeComponent posts
    // completion to this loop, including when it finishes before pump().
    while (!root->frontend->finished())
        root->loop->pump();
    auto result=root->frontend->join(AK::Duration::from_seconds(2));
    WebView::Process::set_native_factory({});
    if (result.is_error()) {AluminOS::native_diagnostic("native-close failed stage=frontend-join\n");return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;}
    native_diagnostic("AluminOS: shutdown frontend joined\n");
    auto services_result=stop_desktop_services();
    if (services_result.is_error()) {AluminOS::native_diagnostic("native-close failed stage=services-stop error=%d\n", services_result.error().code());return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;}
    if (result.value()!=0) {AluminOS::native_diagnostic("native-close failed stage=frontend-status result=%d\n",result.value());return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;}
    // All WebContent heaps and their producers are retired. The shared GC
    // decommit worker belongs to this browser lifetime, not to any one page.
    GC::BlockAllocator::shutdown_background_worker();
    return 0;
}
extern "C" u32 aluminos_derpbird_close_inspector(u64 id)
{
    return post_view(id,[](auto& view) {
        if (view.close_detached_inspector) view.close_detached_inspector();
    });
}
static u32 post_focus(u64 id, bool active, Function<void(NativeBrowserView&)> after = {})
{
    if (!root || !root->sizes.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto previous = root->focused_view;
    auto status = post_views([id, previous, active, after = move(after)](auto& views) {
        auto* next = views.find(id);
        if (!next) return;
        if (active && previous && previous != id) {
            if (auto* old = views.find(previous)) old->set_has_system_focus(false);
        }
        next->set_has_system_focus(active);
        if (after) after(*next);
    });
    if (!status && ((active && previous != id) || (!active && previous == id))) {
        release_editor();
        root->focused_view = active ? id : 0;
    }
    return status;
}
extern "C" u32 aluminos_derpbird_focus_address(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    bool qualify = false;
#ifdef ALUMINOS_CURRENT_DESKTOP
    qualify = aluminos_derpbird_qualification_requested() && id == root->shared->view_id;
#endif
    auto status = post_focus(id,true,[qualify](auto& view) {
        if (!NativeDocumentBindings::is_derpbird_chrome(view.url()) || !view.on_derpbird_request
            || view.traversable().has_uncommitted_navigation()) return;
        auto ui = view.page().web_ui();
        if (!ui) return;
        if (qualify) ui->async_send_message("derpbird.qualify-split"_string, JsonObject {});
        JsonObject request;
        request.set("type"sv,"snapshot"sv);
        view.on_derpbird_request(request,[ui](ErrorOr<JsonValue> result) {
            if (result.is_error() || !result.value().is_object()) return;
            result.value().as_object().set("focusAddress"sv,true);
            ui->async_send_message("derpbird.snapshot"_string,result.release_value());
        });
    });
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_shell_v1_key(u64 id,u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat)
{
    aluminos_browser_v1_assert_owner_thread();
    if (root && root->hidden_views.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto event = native_key_event(down,key,modifiers,scalar,repeat);
    if (event.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto status = post_view(id,[event = event.release_value(),down,key](auto& view) mutable {
        if (view.is_node_picker_active()) {
            if (down && key == 0x1b) view.node_picker_cancel();
            return;
        }
        if (down && key==0x1b && view.is_fullscreen()==Web::ViewportIsFullscreen::Yes) {view.exit_fullscreen();return;}
        view.enqueue_input_event(move(event));
    });
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_shell_v1_pointer(u64 id,u32 kind,i32 x,i32 y,u32 button,u32 buttons,u32 modifiers,i32 dx,i32 dy)
{
    aluminos_browser_v1_assert_owner_thread();
    if (root && root->hidden_views.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto event = native_pointer_event(kind,x,y,button,buttons,modifiers,dx,dy);
    if (event.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto status = post_view(id,[event = event.release_value()](auto& view) mutable {
        using Mouse = Web::MouseEvent;
        if (event.type == Mouse::Type::MouseDown && view.on_pane_pressed)
            view.on_pane_pressed();
        if (event.type == Mouse::Type::MouseUp && view.swallow_picker_release && event.button == Web::UIEvents::MouseButton::Primary) {
            view.swallow_picker_release = false;
            return;
        }
        if (view.is_node_picker_active()) {
            if (event.type == Mouse::Type::MouseMove) view.node_picker_hover(event.position);
            if (event.type == Mouse::Type::MouseDown && event.button == Web::UIEvents::MouseButton::Primary) {
                view.swallow_picker_release = true;
                if (event.modifiers & Web::UIEvents::Mod_Ctrl) view.node_picker_preview(event.position);
                else view.node_picker_pick(event.position);
            }
            return;
        }
        if (event.type == Mouse::Type::MouseDown) view.swallow_picker_release = false;
        view.enqueue_input_event(move(event));
    });
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_browser_entry_v1_key(u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto status = aluminos_shell_v1_key(root->shared->view_id,down,key,modifiers,scalar,repeat);
    return status == ALUMINOS_INTERACTION_BUSY ? ALUMINOS_BROWSER_ENTRY_QUEUE_FULL : status;
}
extern "C" u32 aluminos_browser_entry_v1_pointer(u32 kind,i32 x,i32 y,u32 button,u32 buttons,u32 modifiers,i32 dx,i32 dy)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto status = aluminos_shell_v1_pointer(root->shared->view_id,kind,x,y,button,buttons,modifiers,dx,dy);
    return status == ALUMINOS_INTERACTION_BUSY ? ALUMINOS_BROWSER_ENTRY_QUEUE_FULL : status;
}
extern "C" u32 aluminos_shell_v1_interaction_focus(u64 id,u32 active)
{
    aluminos_browser_v1_assert_owner_thread();
    if (root && root->hidden_views.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    if(active>1)return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto status = post_focus(id, bool(active));
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_browser_entry_v1_interaction_focus(u32 active)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto status = aluminos_shell_v1_interaction_focus(root->shared->view_id,active);
    return status == ALUMINOS_INTERACTION_BUSY ? ALUMINOS_BROWSER_ENTRY_QUEUE_FULL : status;
}
static u32 editor_snapshot(u64 id, AluminosInteractionFrontendState& snapshot)
{
    if (!root || root->closed || !root->sizes.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (root->focused_view != id) return ALUMINOS_INTERACTION_NO_EDITOR;
    {
        MutexLocker lock(root->shared->metadata_mutex);
        snapshot = root->shared->editors.get(id).value_or(AluminosInteractionFrontendState {});
    }
    if (!snapshot.editable || !snapshot.editor_id) {
        release_editor();
        return ALUMINOS_INTERACTION_NO_EDITOR;
    }
    if (root->editor_session.client != snapshot.editor_id) {
        release_editor();
        auto focus = aluminos_browser_v1_interaction_focus(1, snapshot.editor_id);
        if (focus.cancelled.release) focus.cancelled.release(focus.cancelled.owner);
        if (focus.status) return focus.status;
        root->editor_session = focus.session;
    }
    snapshot.session = root->editor_session;
    if (!aluminos_browser_v1_interaction_is_current(snapshot.session))
        return ALUMINOS_INTERACTION_NO_EDITOR;
    if (!root->preedit.is_empty() && (root->anchor_start != snapshot.selection_start || root->anchor_end != snapshot.selection_end)) {
        auto cancelled = aluminos_browser_v1_interaction_cancel(snapshot.session);
        if (cancelled.edits.release) cancelled.edits.release(cancelled.edits.owner);
        root->preedit = {};
    }
    return 0;
}
extern "C" u32 aluminos_shell_v1_interaction_snapshot(u64 id, AluminosInteractionFrontendState* snapshot)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!snapshot) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    *snapshot = {};
    auto status = editor_snapshot(id, *snapshot);
    if (!status && !root->preedit.is_empty()) {
        auto* text = new String(root->preedit);
        snapshot->composing = 1;
        snapshot->preedit = { text->bytes().data(), text->byte_count(), text, [](void* owner) { delete static_cast<String*>(owner); } };
    }
    return status;
}
static u32 interaction_key(u64 id, AluminosInteractionKeyEvent event)
{
    AluminosInteractionFrontendState snapshot {};
    auto status = editor_snapshot(id, snapshot);
    if (status) return status;
    // The OS owner is the only producer. Reserve room for a commit and the
    // normal key (Enter/Tab) before advancing the composition engine.
    if (root->shared->queued.load() > 254) return ALUMINOS_INTERACTION_BUSY;
    auto result = aluminos_browser_v1_interaction_key(snapshot.session, event);
    ScopeGuard release = [&] { if (result.edits.release) result.edits.release(result.edits.owner); };
    if (result.status) return result.status;
    auto const* batch = &result.edits;
    bool handled = false;
    for (size_t i = 0; i < batch->count; ++i) {
        auto const& edit = batch->edits[i];
        if (edit.session.client != snapshot.session.client || edit.session.generation != snapshot.session.generation)
            return ALUMINOS_INTERACTION_STALE_SESSION;
        switch (edit.action) {
        case ALUMINOS_INTERACTION_PREEDIT:
            root->preedit = MUST(String::from_utf8({ reinterpret_cast<char const*>(edit.text), edit.text_size }));
            root->anchor_start = snapshot.selection_start;
            root->anchor_end = snapshot.selection_end;
            handled = true;
            break;
        case ALUMINOS_INTERACTION_CANCEL:
            root->preedit = {};
            handled = true;
            break;
        case ALUMINOS_INTERACTION_CLIPBOARD_REQUEST:
            // LibWeb dispatches the cancellable DOM event and supplies the
            // resulting clipboard data through NativeBrowserView.
            if (edit.clipboard_command != ALUMINOS_INTERACTION_COPY) {
                auto cancelled = aluminos_browser_v1_interaction_cancel(snapshot.session);
                if (cancelled.edits.release) cancelled.edits.release(cancelled.edits.owner);
                root->preedit = {};
            }
            return ALUMINOS_INTERACTION_PASSTHROUGH;
        case ALUMINOS_INTERACTION_INSERT_TEXT:
            handled = false;
            break;
        case ALUMINOS_INTERACTION_COMMIT: {
            auto text = Utf16String::from_utf8({ reinterpret_cast<char const*>(edit.text), edit.text_size });
            status = post_view(id, [editor = snapshot.editor_id, start = snapshot.selection_start,
                                      end = snapshot.selection_end, text = move(text)](auto& view) {
                auto const& current = view.input_method_state();
                if (!current.is_enabled || current.editor_id != editor
                    || min(current.cursor_position, current.anchor_position) != static_cast<i32>(start)
                    || max(current.cursor_position, current.anchor_position) != static_cast<i32>(end))
                    return;
                view.commit_text_from_input_method(text, 0, 0, editor);
            });
            if (status) return status;
            root->preedit = {};
            handled = true;
            break;
        }
        }
    }
    if (event.key == ALUMINOS_INTERACTION_KEY_ENTER || event.key == ALUMINOS_INTERACTION_KEY_TAB)
        return ALUMINOS_INTERACTION_PASSTHROUGH;
    return handled ? 0 : ALUMINOS_INTERACTION_PASSTHROUGH;
}
extern "C" u32 aluminos_shell_v1_dispatch_key(u64 id,u32 key,u32 modifiers,u32 scalar,u32 repeat,AluminosInteractionKeyEvent event)
{
    aluminos_browser_v1_assert_owner_thread();
    auto system = event.modifiers;
    auto encoded = ((system>>3)&1)|((system>>1)&2)|((system&1)<<2)|((system>>1)&8);
    if (event.key<1 || event.key>7 || event.pressed>1 || system>31 || modifiers!=encoded)
        return ALUMINOS_INTERACTION_INVALID_RESULT;
    auto status = interaction_key(id, event);
    if (status != ALUMINOS_INTERACTION_PASSTHROUGH && status != ALUMINOS_INTERACTION_NO_EDITOR)
        return status;
    return aluminos_shell_v1_key(id,event.pressed,key,modifiers,scalar,repeat);
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_snapshot(AluminosInteractionFrontendState* snapshot)
{
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    return aluminos_shell_v1_interaction_snapshot(root->shared->view_id,snapshot);
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_key(AluminosInteractionKeyEvent event)
{
    aluminos_browser_v1_assert_owner_thread();
    return root ? interaction_key(root->shared->view_id, event) : ALUMINOS_BROWSER_ENTRY_STATE;
}

namespace AluminOSShell {
ViewMetadata view_metadata(u64 view)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()
        || !root->sizes.contains(view)) return {};
    MutexLocker lock(root->shared->metadata_mutex);
    return root->shared->metadata.get(view).value_or(AluminOSShell::ViewMetadata {});
}
u32 navigate_history(u64 view, int delta)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || !root->sizes.contains(view)) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (delta < -1 || delta > 1) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return post_view(view,[delta](auto& frontend) {
        if (delta) frontend.traverse_the_history_by_delta(delta);
        else frontend.reload();
    });
}
}

extern "C" u32 aluminos_shell_v1_invoke(u64 id, u32 (*callback)(u64, JS::VM&))
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (root->shared->stopping.load()) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (!callback) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    if (auto existing = root->document_calls.get(id); existing.has_value()) {
        auto& call = **existing;
        if (call.callback != callback) return ALUMINOS_INTERACTION_BUSY;
        auto result = call.result.load(AK::MemoryOrder::memory_order_acquire);
        if (result == UINT32_MAX) return ALUMINOS_INTERACTION_BUSY;
        root->document_calls.remove(id);
        return result;
    }
    auto call = adopt_ref(*new DocumentCall(callback));
    auto status = AluminOSShell::post_document_event(id, callback, [call](u32 result) {
        call->result.store(result, AK::MemoryOrder::memory_order_release);
    });
    if (status) return status;
    root->document_calls.set(id, move(call));
    return ALUMINOS_INTERACTION_BUSY;
}
extern "C" u32 aluminos_shell_v1_request_close(u64 id, u32 (*callback)(u64, JS::VM&))
{
    return AluminOSShell::post_document_event(id, callback);
}
namespace AluminOSShell {
u32 query_media(URL::URL url, Function<void(ErrorOr<String>)> complete)
{
    auto shared = root->shared;
    return post_views([shared, url = move(url), complete = move(complete)](NativeBrowserViews&) mutable {
        auto done = [shared, complete = move(complete)](ErrorOr<String> result) mutable {
            if (shared->stopping.load()) return;
            if (auto owner = shared->os_loop->take())
                owner->deferred_invoke([shared, complete = move(complete), result = move(result)]() mutable {
                    if (!shared->stopping.load()) complete(move(result));
                });
        };
        if (shared->media_queries.size() >= 32) { done(Error::from_errno(EBUSY)); return; }
        auto id = ++shared->next_media_query;
        auto download = adopt_ref(*new DerpBirdSourceDownload(move(url),
            [shared, id, done = move(done)](ErrorOr<JsonValue> result) mutable {
                shared->media_queries.remove(id);
                if (result.is_error()) { done(result.release_error()); return; }
                auto source = result.value().as_object().get_string("source"sv);
                if (!source.has_value()) { done(Error::from_errno(EINVAL)); return; }
                done(String(*source));
            }, 2 * MiB, false, false));
        shared->media_queries.set(id, download);
        download->start();
    });
}

bool run_on_desktop(Function<void()> action)
{
    if (!root || root->shared->stopping.load()) return false;
    if (root->desktop_owner.is_current_thread()) {
        action();
        return true;
    }
    auto loop = root->shared->os_loop->take();
    if (!loop) return false;

    // Only the calling worker waits. Keep its native arguments alive until
    // the owner has returned, including cancellation during loop teardown.
    struct Reply {
        Mutex mutex;
        ConditionVariable wake { mutex };
        bool done { false };
        bool ran { false };
    } reply;
    struct Completion {
        AK_ALLOC_WITH_KMALLOC;
        explicit Completion(Reply& reply) : pending(&reply) { }
        ~Completion() { finish(false); }
        void finish(bool ran)
        {
            auto* reply = exchange(pending, nullptr);
            if (!reply) return;
            MutexLocker lock(reply->mutex);
            reply->ran = ran;
            reply->done = true;
            reply->wake.broadcast();
        }
        Reply* pending;
    };
    loop->deferred_invoke([shared = root->shared, action = move(action), completion = make<Completion>(reply)] {
        bool run = !shared->stopping.load();
        if (run) action();
        completion->finish(run);
    });
    MutexLocker lock(reply.mutex);
    while (!reply.done) reply.wake.wait();
    return reply.ran;
}

u32 post_document_event(u64 id, Function<u32(u64, JS::VM&)> callback, Function<void(u32)> completed)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto shared = root->shared;
    auto loop = root->web_loop->take();
    if (!loop) return ALUMINOS_BROWSER_ENTRY_STATE;
    {
        MutexLocker lock(root->grants_mutex);
        if (!root->shell_installers.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    }
    // Only the desktop owner admits messages. WebContent returns one credit
    // after dispatch, including when a navigation has revoked the grant.
    if (shared->document_events.load() >= 256) return ALUMINOS_INTERACTION_BUSY;
    struct Delivery {
        AK_ALLOC_WITH_KMALLOC;
        Delivery(NonnullRefPtr<Shared> shared, Function<void(u32)> completed)
            : shared(move(shared)), completed(move(completed)) { this->shared->document_events.fetch_add(1); }
        ~Delivery()
        {
            shared->document_events.fetch_sub(1);
            if (completed) completed(status);
        }
        NonnullRefPtr<Shared> shared;
        Function<void(u32)> completed;
        u32 status { ALUMINOS_BROWSER_ENTRY_STATE };
    };
    auto delivery = make<Delivery>(shared, move(completed));
    loop->deferred_invoke([shared, id, callback = move(callback), delivery = move(delivery)] {
        if (shared->stopping.load()) return;
        {
            MutexLocker lock(root->grants_mutex);
            if (!root->shell_installers.contains(id)) return;
        }
        auto result = NativeShellDocuments::current().invoke(id, callback);
        if (!result.is_error()) delivery->status = result.value();
    });
    return 0;
}
GC::Ptr<Web::DOM::Document> active_document(u64 id)
{
    if (!root || root->shared->stopping.load()) return nullptr;
    MutexLocker lock(root->grants_mutex);
    return root->shell_installers.contains(id) ? NativeShellDocuments::current().document(id) : nullptr;
}
}
extern "C" u32 aluminos_shell_v1_close(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || (!root->sizes.contains(id) || id == root->shared->view_id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto retirement = NativeRetirement::create(id);
    auto status = post_views([shared = root->shared,id,retirement](auto& views) {
        if (!views.close(id,retirement)) retirement->complete(ENOENT);
        MutexLocker lock(shared->metadata_mutex);
        shared->metadata.remove(id);
        shared->editors.remove(id);
        for (auto const& entry : shared->request_profiles) {
            if (entry.value.view != id) continue;
            shared->request_profiles.remove(entry.key);
            break;
        }
    });
    if (!status) {
        if (root->focused_view == id) { release_editor(); root->focused_view = 0; }
        root->retirements.set(id,move(retirement));
        // Revoke synchronous OS-to-JS calls immediately, including an installer
        // already in flight. UI/page/GPU retirement completes independently.
        revoke_shell_grant(id);
        root->sizes.remove(id);
        root->pending_configures.remove(id);
        root->hidden_views.remove(id);
    }
    return status;
}

extern "C" void aluminos_shell_v1_notify(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()) return;
    auto loop = root->web_loop->take();
    if (!loop) return;
    {
        MutexLocker lock(root->grants_mutex);
        if (!root->shell_installers.contains(id) || root->pending_shell_notifications.contains(id)) return;
        root->pending_shell_notifications.set(id);
    }
    loop->deferred_invoke([id] {
        {
            MutexLocker lock(root->grants_mutex);
            root->pending_shell_notifications.remove(id);
            if (!root->shell_installers.contains(id) || root->shared->stopping.load()) return;
        }
        auto result = NativeShellDocuments::current().invoke(id, [](u64, JS::VM& vm) -> u32 {
            auto& global = vm.current_realm()->global_object();
            if (global.is_platform_object() && JS::HostObject::is_engine_class_of(global)) {
                auto wrappable = static_cast<JS::HostObject const&>(global).wrappable();
                if (wrappable && GC::cell_was_allocated_from(*wrappable, Web::HTML::Window::cell_allocator)) {
                    auto* window = static_cast<Web::HTML::Window*>(wrappable.ptr());
                    window->dispatch_event(*Web::DOM::Event::create(window->associated_document().relevant_settings_object(), "aluminos-shell-state"_utf16_fly_string));
                }
            }
            return 0;
        });
        if (result.is_error()) VERIFY(result.error().code() == ENOENT);
    });
}

static AluminosShellOpenResult open_application_document(u64 id,u32 width,u32 height,
    URL::URL url, Optional<String> html, AluminOSShell::InstallBindings installer,
    AluminOSShell::ViewProfile const* profile,bool displayed, Optional<String> first_tab = {}, bool content_tab = false, u64 duplicate_source = 0, u64 parent = 0, u64 tab = 0, u64 navigation = 0, u64 inspected_tab = 0, bool private_window = false, bool transparent = false)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()) return {ALUMINOS_BROWSER_ENTRY_STATE,0};
    if (!id || id <= root->last_view || !dimensions(width,height)) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    bool trusted_chrome = (first_tab.has_value() || installer) && !html.has_value() && NativeDocumentBindings::is_derpbird_chrome(url);
    if (content_tab && (installer || html.has_value() || !DerpBirdController::content_url(url))) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    if (inspected_tab && (!parent || !tab || content_tab || trusted_chrome || html.has_value() || !NativeDocumentBindings::is_derpbird_chrome(url))) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    bool trusted_desktop = installer && !html.has_value() && NativeDocumentBindings::is_desktop_document(url);
    if (!trusted_desktop && !inspected_tab && !content_tab && !trusted_chrome && (!url.scheme().is_one_of("https"sv, "http"sv) || url.serialized_host().is_empty())) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    if (profile && !profile->identity) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    if (html.has_value() && (html->is_empty() || html->bytes_as_string_view().length() > 8*MiB)) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    auto descriptor = profile ? Optional<AluminOSShell::ViewProfile>(*profile) : Optional<AluminOSShell::ViewProfile> {};
    RefPtr<NativeDocumentBindings> bindings;
    if (installer) bindings = MUST(NativeDocumentBindings::create_for_url(id,install_shell_document,url));
    if (installer) {
        MutexLocker lock(root->grants_mutex);
        root->shell_installers.set(id, { installer, url });
    }
    RefPtr<NativeFrameCapture> capture;
    if (displayed) capture = capture_frame(id,width,height);
    auto status = post_views([shared = root->shared,id,width,height,displayed,trusted_chrome,content_tab,duplicate_source,parent,tab,navigation,inspected_tab,private_window,transparent,first_tab = move(first_tab),url = move(url),html = move(html),capture = move(capture),bindings = move(bindings),descriptor](auto& views) mutable {
        RefPtr<NativeStorageProfile> storage;
        if (descriptor.has_value()) {
            auto selected = views.storage_profile(descriptor->identity);
            if (selected.is_error()) { shared->stopping.store(true); return; }
            storage = selected.release_value();
        }
        auto privacy = private_window ? WebView::IsPrivate::Yes : WebView::IsPrivate::No;
        if (parent) {
            auto* chrome = views.find(parent);
            if (!chrome) return;
            privacy = chrome->is_private();
            storage = chrome->browser_window_profile;
        }
        if (private_window) storage = NativeStorageProfile::create_transient(privacy);
        auto created = views.create(id,{width,height},displayed,storage,privacy);
        if (created.is_error()) { shared->stopping.store(true); return; }
        auto* view = created.value();
        if (content_tab) {
            view->on_request_file_picker = [&views, parent, view](auto const& filter, auto multiple) {
                auto* chrome = views.find(parent);
                if (chrome && chrome->show_file_picker) chrome->show_file_picker(*view, filter, multiple);
                else view->file_picker_closed({});
            };
            WebView::ViewImplementation::NavigationListener picker_navigation;
            picker_navigation.on_load_start = [&views, parent, view](auto const&) {
                auto* chrome = views.find(parent);
                if (chrome && chrome->dismiss_file_picker) chrome->dismiss_file_picker(*view);
            };
            view->add_navigation_listener(move(picker_navigation));
            view->browser_window_id = parent;
            AluminOS::native_diagnostic("AluminOS: current-browser display-child view=%llu parent=%llu\n",
                static_cast<unsigned long long>(id), static_cast<unsigned long long>(parent));
            view->browser_tab_id = tab;
            if (auto* chrome = views.find(parent); chrome && chrome->bind_tab_dialogs) chrome->bind_tab_dialogs(*view);
            view->browser_tab_profile = storage ? storage : views.browser_profile();
            view->browser_navigation = navigation;
            view->report_to_browser_window = [shared,parent,tab,view](auto const& metadata) {
                if (!shared->views || shared->views->browser_tab(parent, tab) != view) return;
                auto* chrome = shared->views->find(parent);
                if (chrome && chrome->on_tab_metadata)
                    chrome->on_tab_metadata(tab, view->browser_navigation, metadata);
            };
        }
        if (inspected_tab) {
            auto* inspected = views.browser_tab(parent, inspected_tab);
            auto* chrome = views.find(parent);
            if (inspected && chrome) DerpBirdInspector::attach(*view, *inspected, *chrome, inspected_tab, tab);
        }
        if (trusted_chrome) {
            view->browser_window_profile = storage ? storage : views.browser_profile();
            DerpBirdController::attach(views,*view,id,view->browser_window_profile,first_tab.has_value() ? first_tab->bytes_as_string_view() : "about:newtab"sv);
        } else if (transparent) {
            view->set_transparent_background(true);
        }
        if (capture && view->configure_frame(capture.release_nonnull()).is_error()) { shared->stopping.store(true); return; }
        if (descriptor.has_value()) {
            MutexLocker lock(shared->metadata_mutex);
            shared->request_profiles.set(view->page().id().value(), { id, *descriptor });
            view->on_page_replaced = [shared](u64 previous, u64 current) {
                MutexLocker lock(shared->metadata_mutex);
                if (auto route = shared->request_profiles.take(previous); route.has_value())
                    shared->request_profiles.set(current, route.release_value());
            };
        }
        observe_metadata(shared,*view,id);
        if (bindings) view->on_load_finish = [shared,view,bindings = move(bindings)](auto const&) mutable {
            if (!bindings) return;
            // The capability names the requested URL. Redirects do not inherit
            // native authority, even when their destination has the same origin.
            if (view->attach_native_bindings(bindings.release_nonnull()).is_error()) shared->stopping.store(true);
        };
        // Publish storage, request attribution and binding callbacks before any
        // navigation can start a fetch or complete through synchronous IPC.
        if (content_tab && duplicate_source) {
            auto* original = views.find(duplicate_source);
            if (original && original != view && original->browser_window_id == parent
                && original->browser_tab_id && original->browser_tab_id != tab
                && original->is_private() == view->is_private()
                && original->browser_tab_profile == view->browser_tab_profile
                && !view->restore_session_history_from_snapshot(original->session_history_snapshot()).is_error())
                return;
        }
        if (html.has_value()) view->traversable().navigate(url,Utf16String::from_utf8(*html));
        else view->traversable().navigate(url);
    });
    if (status) {
        revoke_shell_grant(id);
        return {status,0};
    }
    if (!displayed) root->hidden_views.set(id);
    root->last_view = id;
    root->sizes.set(id,{width,height});
    // Creation is queued ahead of the next display update. Opening a new
    // tab need not change shell geometry or its revision.
    if (displayed) {
        root->display_windows.remove(content_tab ? parent : id);
        root->display_revision.clear();
    }
    return {0,1};
}
static ErrorOr<URL::URL> parse_tab_url(u8 const* bytes,size_t length)
{
    if (!bytes || !length || length > 8192) return Error::from_errno(EINVAL);
    auto url = URL::Parser::basic_parse(StringView(bytes,length));
    if (!url.has_value() || !DerpBirdController::content_url(*url)) return Error::from_errno(EINVAL);
    return url.release_value();
}
extern "C" u32 aluminos_derpbird_open_content(u64 id,u64 duplicate_source,u64 parent,u64 tab,u64 navigation,u64 inspected_tab,u32 width,u32 height,u8 const* bytes,size_t length)
{
    if (inspected_tab)
        return open_application_document(id,width,height,URL::Parser::basic_parse("about:derpbird"sv).value(),{},nullptr,nullptr,true,{},false,0,parent,tab,navigation,inspected_tab).status;
    auto url = parse_tab_url(bytes,length);
    if (url.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return open_application_document(id,width,height,url.release_value(),{},nullptr,nullptr,true,{},true,duplicate_source,parent,tab,navigation).status;
}
extern "C" u32 aluminos_derpbird_navigate(u64 id,u64 navigation,u8 const* bytes,size_t length)
{
    auto url = parse_tab_url(bytes,length);
    if (url.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return post_view(id,[navigation,url=url.release_value()](auto& view) {
        view.browser_navigation = navigation;
        view.set_next_history_visit_transition(WebView::HistoryVisitTransition::Omnibox);
        view.load_from_browser_ui(url);
    });
}
extern "C" AluminosShellOpenResult aluminos_shell_v1_open_derpbird(u64 id,u32 width,u32 height,
    u8 const* bytes,size_t length,bool private_window)
{
    auto target = parse_tab_url(bytes,length);
    if (target.is_error()) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    auto chrome = URL::Parser::basic_parse("about:derpbird"sv).value();
    return open_application_document(id,width,height,move(chrome),{},nullptr,nullptr,true,target.value().serialize(),false,0,0,0,0,0,private_window);
}
extern "C" AluminosShellOpenResult aluminos_shell_v1_open_url_result(u64 id,u32 width,u32 height,
    uint8_t const* bytes,size_t length,AluminOSShell::InstallBindings installer,
    AluminOSShell::ViewProfile const* profile,bool displayed)
{
    aluminos_browser_v1_assert_owner_thread();
    auto url = parse_url(bytes,length,installer != nullptr);
    if (url.is_error()) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    return open_application_document(id,width,height,url.release_value(),{},installer,profile,displayed);
}
AluminosShellOpenResult AluminOSShell::open_document(u64 id,u32 width,u32 height,
    URL::URL const& url,StringView html,InstallBindings installer,ViewProfile const* profile)
{
    aluminos_browser_v1_assert_owner_thread();
    if (html.is_empty() || html.length() > 8*MiB || !installer) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    auto resource = String::from_utf8(html);
    if (resource.is_error()) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    return open_application_document(id,width,height,url,resource.release_value(),installer,profile,true);
}
u32 AluminOSShell::open_context_menu(u64 view, u32 width, u32 height, InstallBindings installer)
{
    auto url = URL::Parser::basic_parse("resource://ladybird/desktop/context-menu.html"sv).value();
    return open_application_document(view, width, height, move(url), {}, installer, nullptr, true).status;
}
u32 AluminOSShell::open_applet_surface(u64 view, u32 width, u32 height, u32 max_height, u32 output_height, u64 output,
    StringView menu, bool keyboard, u64 group, bool context, InstallBindings installer)
{
    if (!installer || !output || !menu.is_one_of("task"sv, "launcher"sv, "sound"sv, "resources"sv, "clock"sv, "calendar"sv, "battery"sv, "power"sv, "network"sv, "clipboard"sv, "keyboard"sv, "notifications"sv, "toast"sv, "audio-osd"sv, "blackout"sv))
        return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    StringView service;
    if (menu == "sound"sv) service = "&service=Sound"sv;
    if (menu == "resources"sv) service = "&service=Resources"sv;
    if (menu == "clock"sv) service = "&service=Clock"sv;
    if (menu == "keyboard"sv) service = "&service=Keyboard"sv;
    if (menu == "clipboard"sv) service = "&service=Clipboard"sv;
    if (menu == "network"sv) service = "&service=Network"sv;
    if (menu == "battery"sv) service = "&service=Battery"sv;
    if (menu == "power"sv) service = "&service=Power"sv;
    if (menu == "calendar"sv) service = "&service=Calendar"sv;
    double scale = AluminOS::default_device_pixel_ratio();
    if (scale <= 0.0) scale = 1.0;
    auto to_css = [scale](u32 px) { return static_cast<u32>(max(1L, lround(px / scale))); };
    auto css_width = to_css(width);
    auto css_max_height = to_css(max_height ? max_height : height);
    auto css_output_height = to_css(output_height ? output_height : height);
    auto entry = !service.is_empty() || menu.is_one_of("launcher"sv, "task"sv, "toast"sv) ? "group.html"sv : "index.html"sv;
    auto address = menu.is_one_of("audio-osd"sv, "blackout"sv)
        ? MUST(String::formatted("resource://ladybird/desktop/group.html#page={}&output={}&viewId={}", menu, output, view))
        : MUST(String::formatted(
        "resource://ladybird/desktop/{}#menu={}&output={}&viewId={}&keys={}&popupLeft=0&popupTop=0&popupWidth={}&maxWidth={}&popupMaxHeight={}&outputHeight={}{}",
        entry, menu, output, view, keyboard ? 1 : 0, css_width, css_width, css_max_height, css_output_height, service));
    if (menu == "task"sv) {
        if (!group) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
        address = MUST(String::formatted("{}&group={}&context={}", address, group, context ? 1 : 0));
    }
    auto url = URL::Parser::basic_parse(address);
    if (!url.has_value()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    bool transparent = menu.is_one_of("audio-osd"sv, "toast"sv);
    return open_application_document(view, width, height, url.release_value(), {}, installer, nullptr, true, {}, false, 0, 0, 0, 0, 0, false, transparent).status;
}
u32 AluminOSShell::open_desktop_surface(u64 view, u32 width, u32 height,
    u64 output, Optional<u64> group, InstallBindings installer)
{
    if (!installer || !output || (group.has_value() && !*group))
        return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto address = group.has_value()
        ? MUST(String::formatted("resource://ladybird/desktop/group.html#page=group&group={}&output={}", *group, output))
        : MUST(String::formatted("resource://ladybird/desktop/group.html#output={}", output));
    auto url = URL::Parser::basic_parse(address);
    if (!url.has_value()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return open_application_document(view, width, height, url.release_value(), {}, installer, nullptr, true).status;
}
extern "C" u32 aluminos_shell_v1_open_url(u64 id,u32 width,u32 height,
    uint8_t const* bytes,size_t length,AluminOSShell::InstallBindings installer,AluminOSShell::ViewProfile const* profile)
{
    return aluminos_shell_v1_open_url_result(id,width,height,bytes,length,installer,profile,true).status;
}
extern "C" u32 aluminos_shell_v1_load_url(u64 id,uint8_t const* bytes,size_t length)
{
    aluminos_browser_v1_assert_owner_thread();
    auto url = parse_url(bytes,length);
    if (url.is_error() || url.value().serialized_host().is_empty()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto status = post_view(id,[url = url.release_value()](auto& view) {
        view.on_load_finish = nullptr;
        view.traversable().navigate(url);
    });
    if (!status) {
        revoke_shell_grant(id);
    }
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}

extern "C" u32 aluminos_shell_v1_stopped(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return 0;
    auto found = root->retirements.find(id);
    if (found == root->retirements.end()) return 0;
    auto outcome = found->value->outcome();
    if (!outcome.has_value()) return 0;
    if (outcome.value()) { root->shared->stopping.store(true); return 0; }
    return 1;
}
extern "C" void aluminos_shell_v1_forget_stopped(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return;
    auto found = root->retirements.find(id);
    if (found == root->retirements.end()) return;
    VERIFY(found->value->outcome().has_value() && found->value->outcome().value() == 0);
    root->retirements.remove(id);
}
