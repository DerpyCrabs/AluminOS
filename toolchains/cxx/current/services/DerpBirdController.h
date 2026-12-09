// SPDX-License-Identifier: MIT
#pragma once
#include "NativeBrowserViews.h"
#include "NativeDiagnostic.h"
#include "DerpBirdDialogFiles.h"
#include <LibWebCommon/HTML/FileFilter.h>
#include "DerpBirdStyles.h"
#include "DerpBirdCredentialFields.h"
#include "DerpBirdScriptInstall.h"
#include <LibWeb/Page/DerpBirdScriptRegistry.h>
#include <AluminOSNativeRuntime/NativeStorageProfile.h>
#include <AK/JsonObject.h>
#include <AK/Base64.h>
#include <AK/StringBuilder.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <LibCore/Promise.h>
#include <memory>
#include <LibWebView/FileDownloader.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/Autocomplete.h>
#include <LibWebView/WebContentPage.h>
#include <LibWebView/WebUI.h>
#include <LibWebView/URL.h>
#include <LibWebView/Settings.h>
#include <LibURL/Parser.h>

extern "C" void* aluminos_derpbird_window_create(u64, bool, u8 const*, size_t);
extern "C" bool aluminos_derpbird_window_closes_with(void const*, u64, bool);
extern "C" void aluminos_derpbird_window_destroy(void*);
extern "C" bool aluminos_derpbird_change_bookmarks(u8 const*, size_t, void*, bool (*)(void*, u8 const*, size_t));
extern "C" bool aluminos_derpbird_download_action(u8 const*, size_t, u8, bool, void*, void (*)(void*, u8));
extern "C" bool aluminos_derpbird_open_download_exe(u8 const*, size_t);
extern "C" bool aluminos_derpbird_window_request(void*, u8 const*, size_t, u32, u32, u32, void*, bool (*)(void*, u8 const*, size_t), void*, void (*)(void*, u8 const*, size_t));

#ifdef ALUMINOS_CURRENT_DESKTOP
extern "C" uint32_t aluminos_derpbird_qualification_requested();
#endif

namespace AluminOS {
class DerpBirdController final : public WebView::FileDownloaderObserver, public Weakable<DerpBirdController> {
    AK_ALLOC_WITH_KMALLOC;
public:
    DerpBirdController(NativeBrowserViews& views, NativeBrowserView& view, u64 id, StringView initial_url)
        : m_views(views), m_view(view), m_id(id),
          m_capture_timer(Core::Timer::create_single_shot(AK::Duration::from_seconds(120), [this] { clear_capture(); })),
          m_log_timer(Core::Timer::create_single_shot(AK::Duration::from_milliseconds(100), [this] { publish_log(); })),
          m_window(aluminos_derpbird_window_create(id, view.is_private() == WebView::IsPrivate::Yes, initial_url.bytes().data(), initial_url.length()))
    {
    }
    DerpBirdController(DerpBirdController const&) = delete;
    ~DerpBirdController() { clear_filter_picker(); end_find(); clear_capture(); stop_logging(); if (m_window) aluminos_derpbird_window_destroy(m_window); }

    static bool change_bookmark(NativeStorageProfile& profile, String const& name, JsonValue data)
    {
        JsonObject request;
        request.set("tree"sv, profile.bookmarks());
        request.set("message"sv, name);
        request.set("data"sv, move(data));
        auto bytes = request.serialized();
        auto save = [](void* context, u8 const* data, size_t size) {
            auto tree = JsonValue::from_string(StringView(data, size));
            return !tree.is_error() && tree.value().is_object()
                && !static_cast<NativeStorageProfile*>(context)->save_bookmarks(tree.value().as_object()).is_error();
        };
        return aluminos_derpbird_change_bookmarks(bytes.bytes().data(), bytes.bytes().size(), &profile, save);
    }

    static bool content_url(URL::URL const& url)
    {
        if (url.scheme() == "http"sv || url.scheme() == "https"sv)
            return !url.serialized_host().is_empty();
        return url.serialize(URL::ExcludeFragment::Yes).is_one_of("about:newtab"sv, "about:blank"sv, "about:bookmarks"sv,
            "about:history"sv, "about:downloads"sv, "about:settings"sv, "about:version"sv);
    }

    static ErrorOr<JsonValue> normalized_request(JsonValue payload, NativeStorageProfile* profile, NativeStorageProfile* bookmarks)
    {
        if (!payload.is_object()) return Error::from_errno(EINVAL);
        auto command = payload.as_object().get_object("command"sv);
        if (!command.has_value()) return payload;
        auto type = command->get_string("type"sv);
        if (type == "browser.suggest"sv) {
            auto input = command->get_string("input"sv);
            if (!input.has_value() || input->bytes().size() > 4096) return Error::from_errno(EINVAL);
            command->remove("bookmarks"sv);
            command->remove("history"sv);
            if (bookmarks && !input->is_empty())
                command->set("bookmarks"sv, *bookmarks->bookmarks().get_array("items"sv));
            if (profile && !input->is_empty()) {
                JsonArray history;
                for (auto const& entry : profile->history().autocomplete_entries(*input, 8)) {
                    JsonObject item;
                    item.set("text"sv, entry.url);
                    item.set("title"sv, entry.title.value_or(entry.url));
                    item.set("source"sv, "history"sv);
                    history.must_append(move(item));
                }
                command->set("history"sv, move(history));
            }
            command->remove("verbatim"sv);
            if (!input->is_empty()) {
                auto classified = WebView::classify_user_input_ignoring_local_files(*input);
                auto suggestion = WebView::make_verbatim_autocomplete_suggestion(*input, classified, WebView::Application::settings().search_engine_settings().engine);
                if (suggestion.has_value()) {
                    JsonObject item;
                    item.set("text"sv, suggestion->text);
                    item.set("title"sv, suggestion->title.value_or(suggestion->text));
                    using Source = WebView::AutocompleteSuggestionSource;
                    item.set("source"sv, suggestion->source == Source::Search ? "search"sv
                        : suggestion->source == Source::ChooseSearchEngine ? "settings"sv : "page"sv);
                    command->set("verbatim"sv, move(item));
                }
            }
            return payload;
        }
        if (!type.has_value() || !type->is_one_of("tab.create-input"sv,"tab.navigate-input"sv,"tab.create"sv,"tab.navigate"sv))
            return payload;
        auto address = command->get_string("url"sv);
        if (!address.has_value() && *type == "tab.create"sv && !command->has("url"sv)) return payload;
        if (!address.has_value() || address->is_empty()) return Error::from_errno(EINVAL);
        if (address->bytes().size() > 8192) return Error::from_errno(E2BIG);
        bool from_input = type->is_one_of("tab.create-input"sv,"tab.navigate-input"sv);
        auto parsed = from_input
            ? WebView::sanitize_url(*address, WebView::Application::settings().search_engine_settings().engine)
            : URL::Parser::basic_parse(*address);
        if (!parsed.has_value() || !content_url(*parsed)) return Error::from_errno(EINVAL);
        bool create = type->is_one_of("tab.create-input"sv,"tab.create"sv);
        auto serialized = parsed->serialize();
        if (serialized.bytes().size() > 8192) return Error::from_errno(E2BIG);
        command->set("url"sv, move(serialized));
        command->set("type"sv,create ? "tab.create"sv : "tab.navigate"sv);
        return payload;
    }

    static void attach(NativeBrowserViews& views, NativeBrowserView& view, u64 id, RefPtr<NativeStorageProfile> profile, StringView initial_url)
    {
        view.set_transparent_background(true);
        auto controller = make<DerpBirdController>(views, view, id, initial_url);
        WebView::ViewImplementation::NavigationListener navigation;
        navigation.on_load_start = [weak = controller->make_weak_ptr()](auto const&) {
            if (weak && (weak->m_picker || weak->m_revealing_file)) weak->finish_files({});
            if (weak) weak->clear_capture();
            if (weak && weak->m_fields) weak->m_fields->cancel();
            if (weak && weak->m_install) weak->m_install->cancel();
            if (weak && weak->m_download) weak->m_download->cancel();
        };
        view.add_navigation_listener(move(navigation));
        view.configure_inspector = [weak = controller->make_weak_ptr()](u64 tab, u64 tools, String const& dock) {
            if (!weak) return false;
            JsonObject update;
            update.set("tab"sv, tab);
            update.set("tools"sv, tools);
            update.set("dock"sv, dock);
            JsonObject envelope;
            envelope.set("inspector"sv, move(update));
            return weak->publish_update(move(envelope));
        };
        view.open_bookmarks = [weak = controller->make_weak_ptr()](JsonArray urls, bool foreground) {
            if (!weak) return;
            JsonObject selection;
            selection.set("urls"sv, move(urls));
            selection.set("foreground"sv, foreground);
            JsonObject update;
            update.set("openBookmarks"sv, move(selection));
            weak->publish_update(move(update));
        };
        view.refresh_browser_snapshot = [weak = controller->make_weak_ptr()] {
            if (!weak) return;
            JsonObject update;
            update.set("refreshSnapshot"sv, true);
            weak->publish_update(move(update));
        };
        view.bind_tab_dialogs = [weak = controller->make_weak_ptr()](NativeBrowserView& tab) {
            if (weak) weak->bind_dialogs(tab);
        };
        view.show_file_picker = [weak = controller->make_weak_ptr()](NativeBrowserView& target, auto const& filter, auto multiple) {
            if (weak) weak->show_files(target, filter, multiple);
            else target.file_picker_closed({});
        };
        view.dismiss_file_picker = [weak = controller->make_weak_ptr()](NativeBrowserView& tab) {
            if (weak && weak->m_picker.ptr() == &tab) weak->finish_files({});
        };
        view.on_tab_metadata = [weak = controller->make_weak_ptr()](u64 tab, u64 navigation, auto const& metadata) {
            if (!weak) return;
            JsonObject update;
            update.set("tab"sv, tab);
            update.set("navigation"sv, navigation);
            update.set("title"sv, metadata.title);
            update.set("url"sv, metadata.url);
            update.set("back"sv, metadata.back);
            update.set("forward"sv, metadata.forward);
            update.set("loading"sv, !metadata.complete);
            update.set("audible"sv, metadata.audible);
            update.set("muted"sv, metadata.muted);
            JsonObject envelope;
            envelope.set("tabMetadata"sv, move(update));
            weak->publish_update(move(envelope));
        };
        view.on_derpbird_request = [&views, &view, id, profile = move(profile), controller = move(controller)](JsonValue const& payload, auto complete) {
            if (!NativeDocumentBindings::is_derpbird_chrome(view.url()) || view.traversable().has_uncommitted_navigation()) {
                complete(Error::from_errno(EPERM));
                return;
            }
#ifdef ALUMINOS_CURRENT_DESKTOP
            if (aluminos_derpbird_qualification_requested() && payload.is_object()) {
                auto type = payload.as_object().get_string("type"sv);
                if (type == "devtools.bootstrap"sv && !controller->m_bootstrap_observed) {
                    controller->m_bootstrap_observed = true;
                    native_diagnostic("AluminOS: DerpBird chrome bootstrap received\n");
                }
                if (type == "snapshot"sv && !controller->m_snapshot_observed) {
                    controller->m_snapshot_observed = true;
                    native_diagnostic("AluminOS: DerpBird chrome initial snapshot requested\n");
                }
            }
#endif
            if (payload.is_object() && payload.as_object().get_string("type"sv) == "devtools.bootstrap"sv) {
                complete(JsonValue {});
                return;
            }
            if (payload.is_object() && payload.as_object().get_string("type"sv) == "command"sv) {
                auto command = payload.as_object().get_object("command"sv);
                if (command.has_value()) {
                    auto type = command->get_string("type"sv);
                    if (type == "tab.close"sv || type == "tab.close-group"sv) {
                        auto tab = command->get_string("tabId"sv).value_or(String {}).to_number<u64>();
                        if (tab.has_value() && aluminos_derpbird_window_closes_with(controller->m_window, *tab, type == "tab.close-group"sv)) {
                            if (view.on_browser_window_close && view.on_browser_window_close()) complete(JsonValue {});
                            else complete(Error::from_errno(EBUSY));
                            return;
                        }
                    }
                    if (type.has_value() && type->is_one_of("blocking.pick"sv, "blocking.zap"sv, "blocking.picker-save"sv, "blocking.picker-cancel"sv)) {
                        auto tab = command->get_string("tabId"sv).value_or(String {}).to_number<u64>();
                        auto* content = tab.has_value() ? views.browser_tab(id, *tab) : nullptr;
                        if (!content || *tab != controller->m_active_tab) { complete(Error::from_errno(ENOENT)); return; }
                        complete(controller->filter_command(*content, *type, *command));
                        return;
                    }
                    if (type == "script.command"sv) {
                        auto tab = command->get_string("tabId"sv).value_or(String {}).to_number<u64>();
                        auto command_id = command->get_string("id"sv);
                        auto event = command->get_object("event"sv);
                        auto* content = tab.has_value() ? views.browser_tab(id, *tab) : nullptr;
                        if (!content || *tab != controller->m_active_tab || !command_id.has_value() || !event.has_value() || !views.invoke_menu) {
                            complete(Error::from_errno(ENOENT)); return;
                        }
                        auto result = views.invoke_menu(*content, *command_id, *event);
                        if (result.is_error()) complete(result.release_error());
                        else complete(JsonValue {});
                        return;
                    }
                    if (type == "tab.site-settings"sv) {
                        auto tab = command->get_string("tabId"sv).value_or(String {}).to_number<u64>();
                        auto* content = tab.has_value() ? views.browser_tab(id, *tab) : nullptr;
                        auto ui = view.page().web_ui();
                        if (!content || !ui) { complete(Error::from_errno(ENOENT)); return; }
                        JsonObject panel;
                        panel.set("tab"sv, String::number(*tab));
                        panel.set("origin"sv, content->permission_origin().serialize());
                        panel.set("private"sv, content->is_private() == WebView::IsPrivate::Yes);
                        auto& settings = WebView::Application::settings();
                        auto host = content->current_host_for_settings();
                        auto origin = content->permission_origin().serialize();
                        auto const& autoplay = settings.autoplay_settings();
                        auto policy = autoplay.site_filters.get(origin);
                        panel.set("autoplay"sv, policy.has_value() ? MUST(Web::HTML::autoplay_policy_to_string(*policy).to_utf8()) : "default"_string);
                        panel.set("defaultAutoplay"sv, MUST(Web::HTML::autoplay_policy_to_string(autoplay.policy).to_utf8()));
                        panel.set("forceDark"sv, settings.force_dark_for_host(host));
                        panel.set("canSetDark"sv, !host.is_empty() && content->is_private() == WebView::IsPrivate::No);
                        JsonArray permissions;
                        for (auto const& row : content->site_permission_rows()) {
                            if (!row.requested_by_page && !row.decision.has_value()) continue;
                            JsonObject item;
                            item.set("name"sv, Web::Permissions::to_string(row.name));
                            auto choice = "ask"sv;
                            if (row.decision == WebView::PermissionDecision::Allow) choice = "allow"sv;
                            if (row.decision == WebView::PermissionDecision::AllowOnce) choice = "once"sv;
                            if (row.decision == WebView::PermissionDecision::Block) choice = "block"sv;
                            item.set("choice"sv, choice);
                            item.set("allowOnce"sv, row.one_time_grant_is_live);
                            permissions.must_append(move(item));
                        }
                        panel.set("permissions"sv, move(permissions));
                        auto blocking = content->content_blocking_snapshot();
                        panel.set("blockingEnabled"sv, blocking.enabled());
                        panel.set("canToggleBlocking"sv, blocking.can_toggle());
                        JsonArray resources;
                        for (auto const& resource : blocking.blocked_resources) {
                            JsonObject entry;
                            entry.set("host"sv, resource.host);
                            entry.set("kind"sv, resource.kind);
                            resources.must_append(move(entry));
                        }
                        panel.set("blockedResources"sv, move(resources));
                        ui->async_send_message("derpbird.site-settings"_string, move(panel));
                        complete(JsonValue {});
                        return;
                    }
                    if (type == "tab.bookmark"sv) {
                        auto tab = command->get_string("tabId"sv).value_or(String {}).to_number<u64>();
                        auto* content = tab.has_value() ? views.browser_tab(id, *tab) : nullptr;
                        auto bookmarks = views.browser_profile();
                        if (!content || !bookmarks) { complete(Error::from_errno(ENOENT)); return; }
                        complete(controller->edit_bookmark(*bookmarks, *content));
                        return;
                    }
                    if (controller->m_dialog.has_value() && controller->m_dialog_content && type.has_value()
                        && type->is_one_of("dialog.answer"sv,"dialog.edit"sv)) {
                        if (command->get_string("id"sv) != controller->m_dialog->get_string("id"sv)) {
                            complete(Error::from_errno(ENOENT)); return;
                        }
                        auto text = command->get_string("value"sv);
                        if (!text.has_value()) { complete(Error::from_errno(EINVAL)); return; }
                        controller->m_dialog->set("value"sv, *text);
                        if (type == "dialog.answer"sv) {
                            auto accept = command->get_bool("accepted"sv);
                            if (!accept.has_value()) { complete(Error::from_errno(EINVAL)); return; }
                            controller->finish_page_dialog(*accept, command->get_bool("block"sv).value_or(false));
                        }
                        complete(JsonValue {}); return;
                    }
                    if (type == "dialog.answer"sv && controller->m_dialog.has_value()) {
                        auto bookmarks = views.browser_profile();
                        if (!bookmarks) { complete(Error::from_errno(ENOENT)); return; }
                        complete(controller->answer_bookmark(*bookmarks, *command));
                        return;
                    }
                    if (type == "tab.find"sv) {
                        auto tab = command->get_string("tabId"sv).value_or(String {}).to_number<u64>();
                        auto* content = tab.has_value() ? views.browser_tab(id, *tab) : nullptr;
                        auto ui = view.page().web_ui();
                        if (!content || !ui) { complete(Error::from_errno(ENOENT)); return; }
                        controller->end_find();
                        controller->m_find = content->make_weak_ptr<NativeBrowserView>();
                        content->on_find_in_page = [weak = controller->make_weak_ptr(), tab = *tab](size_t index, Optional<size_t> const& total) {
                            if (!weak) return;
                            JsonObject result;
                            result.set("tab"sv, String::number(tab));
                            result.set("index"sv, index);
                            if (total.has_value()) result.set("total"sv, *total);
                            if (auto ui = weak->m_view.page().web_ui()) ui->async_send_message("derpbird.find-result"_string, move(result));
                        };
                        JsonObject message;
                        message.set("tab"sv, String::number(*tab));
                        ui->async_send_message("derpbird.find"_string, move(message));
                        complete(JsonValue {});
                        return;
                    }
                    if (type == "window.close"sv) {
                        if (!view.on_browser_window_close || !view.on_browser_window_close()) {
                            complete(Error::from_errno(EBUSY)); return;
                        }
                        complete(JsonValue {});
                        return;
                    }
                    if (type == "window.new"sv) {
                        auto privacy = command->get_bool("private"sv);
                        auto address = command->get_string("url"sv);
                        if (!privacy.has_value() || (command->has("url"sv) && !address.has_value())) {
                            complete(Error::from_errno(EINVAL)); return;
                        }
                        auto target = URL::Parser::basic_parse(address.value_or("about:newtab"_string));
                        if (!target.has_value() || !content_url(*target)) { complete(Error::from_errno(EINVAL)); return; }
                        if (!view.on_browser_window_request) { complete(Error::from_errno(ENOTSUP)); return; }
                        auto url = target->serialize();
                        if (url.bytes().size() > 8192 || !view.on_browser_window_request(url, *privacy)) {
                            complete(Error::from_errno(EAGAIN)); return;
                        }
                        complete(JsonValue {});
                        return;
                    }
                    if (type == "blocking.refresh"sv || type == "blocking.clear"sv) {
                        auto tab = command->get_string("tabId"sv).value_or(String {}).to_number<u64>();
                        if (!tab.has_value() || !*tab || *tab != controller->m_active_tab) {
                            complete(Error::from_errno(EINVAL)); return;
                        }
                        auto* content = views.browser_tab(id, *tab);
                        if (!content) { complete(Error::from_errno(ENOENT)); return; }
                        if (type == "blocking.clear"sv) content->clear_blocking_log();
                        controller->publish_log();
                        complete(JsonValue {});
                        return;
                    }
                    if (type.has_value() && type->is_one_of("tab.back"sv, "tab.forward"sv, "tab.reload"sv, "tab.stop"sv,
                        "tab.zoom-in"sv, "tab.zoom-out"sv, "tab.zoom-reset"sv, "tab.mute"sv)) {
                        auto tab = command->get_string("tabId"sv).value_or(String {}).to_number<u64>();
                        auto* content = tab.has_value() && *tab ? views.browser_tab(id, *tab) : nullptr;
                        if (!content) { complete(Error::from_errno(ENOENT)); return; }
                        if (*type == "tab.back"sv) content->traverse_the_history_by_delta(-1);
                        else if (*type == "tab.forward"sv) content->traverse_the_history_by_delta(1);
                        else if (*type == "tab.reload"sv) content->reload();
                        else if (*type == "tab.stop"sv) content->stop_loading();
                        else if (*type == "tab.zoom-in"sv) content->zoom_in();
                        else if (*type == "tab.zoom-out"sv) content->zoom_out();
                        else if (*type == "tab.zoom-reset"sv) content->reset_zoom();
                        else {
                            auto muted = command->get_bool("value"sv);
                            if (!muted.has_value()) { complete(Error::from_errno(EINVAL)); return; }
                            if (*muted != (content->page_mute_state() == Web::HTML::MuteState::Muted))
                                content->toggle_page_mute_state();
                        }
                        complete(JsonValue {});
                        return;
                    }
                }
                if (command.has_value() && command->get_string("type"sv) == "download.action"sv) {
                    complete(controller->download_action(*command));
                    return;
                }
                if (command.has_value() && command->get_string("type"sv) == "browser.open-page"sv
                    && command->get_string("page"sv) == "downloads"sv) {
                    view.run_javascript("window.dispatchEvent(new Event('derpbird-open-downloads'))"_string);
                    complete(JsonValue {});
                    return;
                }
            }
            Optional<HTTP::ProxyConfiguration> proxy_configuration;
            if (payload.is_object()) {
                auto type = payload.as_object().get_string("type"sv);
                if (type.has_value() && type->is_one_of("site.permission"sv, "site.blocking"sv, "site.autoplay"sv, "site.force-dark"sv, "site.reset"sv)) {
                    auto const& data = payload.as_object();
                    auto tab = data.get_string("tab"sv).value_or(String {}).to_number<u64>();
                    auto* content = tab.has_value() ? views.browser_tab(id, *tab) : nullptr;
                    if (!content || content->permission_origin().serialize() != data.get_string("origin"sv)) {
                        complete(Error::from_errno(ENOENT)); return;
                    }
                    auto origin = content->permission_origin();
                    if (origin.is_opaque()) { complete(Error::from_errno(EPERM)); return; }
                    auto& settings = WebView::Application::settings();
                    auto host = content->current_host_for_settings();
                    if (type == "site.reset"sv) {
                        settings.remove_autoplay_site_filter(origin.serialize());
                        if (content->is_private() == WebView::IsPrivate::No && !host.is_empty())
                            settings.reset_host_setting(WebView::HostSetting::ForceDark, host);
                        content->reset_site_permissions(origin);
                        complete(JsonValue {});
                        return;
                    }
                    if (type == "site.force-dark"sv) {
                        auto enabled = data.get_bool("enabled"sv);
                        if (!enabled.has_value() || host.is_empty() || content->is_private() == WebView::IsPrivate::Yes) {
                            complete(Error::from_errno(EINVAL)); return;
                        }
                        settings.set_force_dark_for_host(host, *enabled);
                        complete(JsonValue {});
                        return;
                    }
                    if (type == "site.autoplay"sv) {
                        auto choice = data.get_string("choice"sv);
                        if (!choice.has_value() || !choice->is_ascii()) { complete(Error::from_errno(EINVAL)); return; }
                        if (*choice == "default"sv) settings.remove_autoplay_site_filter(origin.serialize());
                        else if (auto parsed = Web::HTML::autoplay_policy_from_string(Utf16View::from_ascii(*choice)); parsed.has_value())
                            settings.add_autoplay_site_filter(origin.serialize(), *parsed);
                        else { complete(Error::from_errno(EINVAL)); return; }
                        complete(JsonValue {});
                        return;
                    }
                    if (type == "site.blocking"sv) {
                        auto enabled = data.get_bool("enabled"sv);
                        auto blocking = content->content_blocking_snapshot();
                        if (!enabled.has_value() || !blocking.can_toggle()) { complete(Error::from_errno(EINVAL)); return; }
                        auto result = WebView::Application::settings().set_content_blocker_enabled_for_site(*blocking.site, *enabled);
                        if (result.is_error()) { complete(result.release_error()); return; }
                        content->reload();
                        complete(JsonValue {});
                        return;
                    }
                    auto choice = data.get_string("choice"sv);
                    Optional<WebView::PermissionDecision> decision;
                    if (choice == "allow"sv) decision = WebView::PermissionDecision::Allow;
                    else if (choice == "once"sv) decision = WebView::PermissionDecision::AllowOnce;
                    else if (choice == "block"sv) decision = WebView::PermissionDecision::Block;
                    else if (choice != "ask"sv) { complete(Error::from_errno(EINVAL)); return; }
                    for (auto const& row : content->site_permission_rows()) {
                        if (data.get_string("name"sv) != Web::Permissions::to_string(row.name)) continue;
                        if (decision == WebView::PermissionDecision::AllowOnce && !row.one_time_grant_is_live) {
                            complete(Error::from_errno(EPERM)); return;
                        }
                        content->set_site_permission(content->permission_origin(), row.name, decision);
                        complete(JsonValue {});
                        return;
                    }
                    complete(Error::from_errno(ENOENT));
                    return;
                }
                if (type == "find.action"sv) {
                    auto& target = controller->m_find;
                    auto const& data = payload.as_object();
                    if (!target || data.get_string("tab"sv) != String::number(target->browser_tab_id)) {
                        complete(Error::from_errno(ENOENT)); return;
                    }
                    auto operation = data.get_string("operation"sv);
                    if (operation == "query"sv) {
                        auto query = data.get_string("query"sv);
                        if (!query.has_value() || query->bytes().size() > 8192) { complete(Error::from_errno(EINVAL)); return; }
                        if (query->is_empty()) target->find_in_page_end();
                        else target->find_in_page(Utf16String::from_utf8(*query), CaseSensitivity::CaseInsensitive);
                    } else if (operation == "next"sv) target->find_in_page_next_match();
                    else if (operation == "previous"sv) target->find_in_page_previous_match();
                    else if (operation == "end"sv) controller->end_find();
                    else { complete(Error::from_errno(EINVAL)); return; }
                    complete(JsonValue {});
                    return;
                }
                if (type == "dialog.action"sv) {
                    complete(controller->file_action(payload.as_object()));
                    return;
                }
                if (type == "credentials.copy"sv) {
                    if (!profile || view.is_private() == WebView::IsPrivate::Yes || !view.on_secret_copy) {
                        complete(Error::from_errno(EPERM)); return;
                    }
                    auto request = payload.as_object();
                    request.set("type"sv, "credentials.reveal"sv);
                    view.on_secret_copy([weak = controller->make_weak_ptr(), profile, document = view.metadata().document,
                        request = move(request)]() -> ErrorOr<String> {
                        if (!weak || weak->m_view.metadata().document != document || weak->m_view.traversable().has_uncommitted_navigation()
                            || !NativeDocumentBindings::is_derpbird_chrome(weak->m_view.url()))
                            return Error::from_errno(ECANCELED);
                        auto result = TRY(manage_credentials(*profile, request));
                        return result.as_object().get_string("password"sv).value();
                    }, move(complete));
                    return;
                }
                if (type == "credentials.capture-save"sv || type == "credentials.capture-cancel"sv || type == "credentials.capture-never"sv) {
                    if (!profile || view.is_private() == WebView::IsPrivate::Yes) { complete(Error::from_errno(EPERM)); return; }
                    complete(controller->consume_capture(*profile, payload.as_object()));
                    return;
                }
                if (type == "credentials.fill"sv || type == "credentials.capture"sv) {
                    bool capture = type == "credentials.capture"sv;
                    if (capture) controller->clear_capture();
                    auto* target = controller->m_active_tab ? views.browser_tab(id, controller->m_active_tab) : nullptr;
                    if (!profile || !target || controller->m_fields || view.is_private() == WebView::IsPrivate::Yes
                        || target->is_private() == WebView::IsPrivate::Yes || target->traversable().has_uncommitted_navigation()) {
                        complete(Error::from_errno(EACCES)); return;
                    }
                    auto document = DerpBirdCredentialFields::focused_document(*target);
                    if (!document || !DerpBirdCredentialFields::current_document(*document)) { complete(Error::from_errno(EAGAIN)); return; }
                    auto weak = controller->make_weak_ptr();
                    auto current = [weak, tab = controller->m_active_tab, page = target->make_weak_ptr(),
                        shell_document = view.metadata().document, top_document = target->metadata().document] {
                        if (!weak || !page || tab != weak->m_active_tab || weak->m_view.metadata().document != shell_document
                            || weak->m_view.traversable().has_uncommitted_navigation()) return false;
                        auto* active = weak->m_views.browser_tab(weak->m_id, tab);
                        return active && active == page.ptr() && active->metadata().document == top_document
                            && !active->traversable().has_uncommitted_navigation();
                    };
                    auto capture_authority = [current, document] { return current() && DerpBirdCredentialFields::current_document(*document); };
                    auto fields = adopt_ref(*new DerpBirdCredentialFields(*document, *profile, payload.as_object(), move(current),
                        [weak, capture, capture_authority = move(capture_authority), complete = move(complete)](ErrorOr<JsonValue> result) mutable {
                            if (weak) weak->m_fields = nullptr;
                            if (capture && !result.is_error()) {
                                if (!weak || !capture_authority()) { complete(Error::from_errno(EAGAIN)); return; }
                                complete(weak->propose_capture(result.value().as_object(), move(capture_authority)));
                                return;
                            }
                            complete(move(result));
                        }));
                    controller->m_fields = fields;
                    fields->start();
                    return;
                }
                if (type.has_value() && type->is_one_of("credentials.list"sv, "credentials.exceptions"sv,
                    "credentials.allow-origin"sv, "credentials.reveal"sv, "credentials.save"sv, "credentials.remove"sv)) {
                    if (!profile || view.is_private() == WebView::IsPrivate::Yes) { complete(Error::from_errno(EPERM)); return; }
                    complete(manage_credentials(*profile, payload.as_object()));
                    return;
                }
                if (type == "sources.cancel"sv) {
                    if (controller->m_download && payload.as_object().get_string("downloadToken"sv) == controller->m_download_token)
                        controller->m_download->cancel();
                    complete(JsonValue {});
                    return;
                }
                if (type == "scripts.fetch"sv || type == "styles.fetch"sv) {
                    auto token = payload.as_object().get_string("downloadToken"sv);
                    auto address = payload.as_object().get_string("url"sv);
                    if (!profile || view.is_private() == WebView::IsPrivate::Yes || controller->m_download
                        || !token.has_value() || token->is_empty() || token->bytes().size() > 32
                        || !address.has_value() || address->bytes().size() > 8192) {
                        complete(Error::from_errno(EINVAL)); return;
                    }
                    auto url = URL::Parser::basic_parse(*address);
                    if (!url.has_value() || !DerpBirdSourceDownload::valid(*url)) {
                        complete(Error::from_errno(EINVAL)); return;
                    }
                    controller->m_download_token = *token;
                    auto download = adopt_ref(*new DerpBirdSourceDownload(url.release_value(),
                        [weak = controller->make_weak_ptr(), document = view.metadata().document, complete = move(complete)](ErrorOr<JsonValue> result) mutable {
                            if (!weak) { complete(Error::from_errno(ECANCELED)); return; }
                            weak->m_download = nullptr;
                            if (weak->m_view.metadata().document != document || weak->m_view.traversable().has_uncommitted_navigation()
                                || !NativeDocumentBindings::is_derpbird_chrome(weak->m_view.url())) {
                                complete(Error::from_errno(ECANCELED)); return;
                            }
                            complete(move(result));
                        }));
                    controller->m_download = download;
                    download->start();
                    return;
                }
                if (type == "sources.page"sv || type == "sources.toggle"sv) {
                    if (!profile) { complete(Error::from_errno(ENOENT)); return; }
                    complete(controller->page_sources(payload.as_object(), *profile));
                    return;
                }
                if (type == "scripts.list"sv || type == "scripts.replace"sv || type == "scripts.file-access"sv) {
                    if (!profile) { complete(Error::from_errno(ENOENT)); return; }
                    if (type == "scripts.list"sv) complete(JsonValue(profile->scripts()));
                    else if (type == "scripts.replace"sv) controller->install_scripts(payload, *profile, move(complete));
                    else complete(controller->update_scripts(payload, *profile));
                    return;
                }
                if (type == "styles.status"sv) {
                    if (!profile) { complete(Error::from_errno(ENOENT)); return; }
                    controller->style_status(*profile, move(complete));
                    return;
                }
                if (type == "styles.list"sv || type == "styles.replace"sv) {
                    if (!profile) { complete(Error::from_errno(ENOENT)); return; }
                    if (type == "styles.list"sv) complete(JsonValue(profile->styles()));
                    else complete(controller->replace_styles(payload, *profile));
                    return;
                }
                if (type.has_value() && type->bytes_as_string_view().starts_with("proxy."sv) && !profile) {
                    complete(Error::from_errno(EPERM));
                    return;
                }
                if (type == "proxy.site"sv) {
                    auto* content = controller->m_active_tab ? views.browser_tab(id, controller->m_active_tab) : nullptr;
                    if (!content) { complete(Error::from_errno(ENOENT)); return; }
                    complete(proxy_site(*content, payload.as_object()));
                    return;
                }
                if (type == "proxy.replace"sv) {
                    if (payload.as_object().has("currentURL"sv)) {
                        auto requested = payload.as_object().get_string("currentURL"sv);
                        auto* content = views.browser_tab(id, controller->m_active_tab);
                        if (!content || !requested.has_value() || content->traversable().has_uncommitted_navigation()
                            || content->url().serialize() != *requested) { complete(Error::from_errno(EAGAIN)); return; }
                    }
                    auto configuration = NativeStorageProfile::decode_proxy(payload.as_object());
                    if (configuration.is_error()) {
                        complete(configuration.release_error());
                        return;
                    }
                    proxy_configuration = configuration.release_value();
                }
            }
            auto normalized = normalized_request(payload, profile.ptr(), views.browser_profile().ptr());
            if (normalized.is_error()) {
                complete(normalized.release_error());
                return;
            }
            JsonObject envelope;
            envelope.set("request"sv, normalized.release_value());
            // Only the primary desktop window has a stable identity across boots.
            if (id == 1 && view.is_private() == WebView::IsPrivate::No)
                envelope.set("sessionWindow"sv, "primary"sv);
            if (profile && !profile->preferences().is_empty()) {
                auto stored = JsonValue::from_string(profile->preferences());
                if (stored.is_error()) { complete(stored.release_error()); return; }
                envelope.set("preferences"sv,stored.release_value());
            }
            if (payload.as_object().get_string("type"sv) == "snapshot"sv) {
                envelope.set("downloads"sv, controller->download_snapshot());
                StringBuilder rules;
                for (auto line : WebView::Application::settings().custom_content_blocker_filters().bytes_as_string_view().split_view('\n')) {
                    if (line.starts_with(dynamic_prefix)) {
                        rules.append(line.substring_view(dynamic_prefix.length()));
                        rules.append('\n');
                    }
                }
                envelope.set("dynamicRules"sv, MUST(rules.to_string()));
            }
            auto proxy_changed = proxy_configuration.has_value();
            auto packet = controller->dispatch(envelope, profile.ptr(), move(proxy_configuration));
            if (packet.is_error()) { complete(packet.release_error()); return; }
            auto& response = packet.value().as_object();
            if (auto state = response.get("snapshot"sv); state.has_value()) {
                auto command = payload.as_object().get_object("command"sv);
                if (command.has_value() && command->get_string("type"sv) == "blocking.dynamic-save"sv) {
                    auto rules = state->as_object().get_string("dynamicRules"sv).value();
                    apply_dynamic_rules(rules);
                }
                if (auto ui = view.page().web_ui())
                    ui->async_send_message("derpbird.snapshot"_string, state.release_value());
            }
            if (proxy_changed) views.refresh_browser_snapshot(id);
            complete(response.get("value"sv).release_value());
        };
    }

private:
    void clear_capture()
    {
        m_capture_timer->stop();
        if (!m_capture_password.is_empty()) OPENSSL_cleanse(m_capture_password.data(), m_capture_password.size());
        m_capture_password.clear();
        m_capture = {};
        m_capture_authority = {};
    }

    ErrorOr<JsonValue> propose_capture(JsonObject const& fields, Function<bool()> current)
    {
        clear_capture();
        auto password = fields.get_string("password"sv);
        if (!password.has_value() || password->is_empty()) return Error::from_errno(EINVAL);
        auto identifier = TRY(new_credential_id());
        auto hex = identifier.bytes_as_string_view();
        auto token = TRY(String::formatted("{}-{}-{}-{}-{}", hex.substring_view(0,8), hex.substring_view(8,4),
            hex.substring_view(12,4), hex.substring_view(16,4), hex.substring_view(20)));
        m_capture_password = TRY(ByteBuffer::copy(password->bytes()));
        m_capture.set("token"sv, move(token));
        m_capture.set("origin"sv, fields.get_string("origin"sv).value());
        m_capture.set("username"sv, fields.get_string("username"sv).value());
        m_capture_authority = move(current);
        m_capture_timer->start();
        return JsonValue(m_capture);
    }

    ErrorOr<JsonValue> consume_capture(NativeStorageProfile& profile, JsonObject const& request)
    {
        if (!m_capture_authority || request.get_string("token"sv) != m_capture.get_string("token"sv))
            return Error::from_errno(ENOENT);
        ScopeGuard clear = [&] { clear_capture(); };
        if (!m_capture_authority()) return Error::from_errno(EAGAIN);
        auto type = request.get_string("type"sv);
        if (type == "credentials.capture-cancel"sv) return JsonValue {};
        auto origin = m_capture.get_string("origin"sv).value();
        if (type == "credentials.capture-never"sv) {
            auto* catalog = profile.credentials();
            auto url = URL::Parser::basic_parse(origin);
            if (!catalog || !url.has_value()) return Error::from_errno(EINVAL);
            TRY(catalog->set_save_exception(*url, true));
            JsonObject list;
            list.set("type"sv, "credentials.exceptions"sv);
            return manage_credentials(profile, list);
        }
        auto save = request;
        save.set("type"sv, "credentials.save"sv);
        save.set("origin"sv, move(origin));
        save.set("username"sv, m_capture.get_string("username"sv).value());
        save.set("password"sv, TRY(String::from_utf8(StringView { m_capture_password.bytes() })));
        return manage_credentials(profile, save);
    }

    ErrorOr<JsonObject> prepare_scripts(JsonValue const& request, NativeStorageProfile& profile)
    {
        if (m_view.is_private() == WebView::IsPrivate::Yes) return Error::from_errno(EPERM);
        JsonObject envelope;
        envelope.set("scriptStore"sv, profile.scripts());
        envelope.set("request"sv, request);
        auto packet = TRY(dispatch(envelope, &profile));
        auto state = packet.as_object().get_object("value"sv);
        if (!state.has_value()) return Error::from_errno(EINVAL);
        auto items = state->get_array("items"sv);
        if (!items.has_value()) return Error::from_errno(EINVAL);
        Web::DerpBirdScriptRegistry validated;
        TRY(validated.replace(*items));
        return *state;
    }

    ErrorOr<JsonValue> save_scripts(JsonObject state, NativeStorageProfile& profile)
    {
        auto items = state.get_array("items"sv).value();
        Web::DerpBirdScriptRegistry registry;
        TRY(registry.replace(items));
        TRY(profile.save_scripts(state));
        TRY(WebView::Application::the().set_derpbird_user_scripts(JsonValue(items)));
        return JsonValue(move(state));
    }

    ErrorOr<JsonValue> update_scripts(JsonValue const& request, NativeStorageProfile& profile)
    {
        if (m_install) return Error::from_errno(EBUSY);
        return save_scripts(TRY(prepare_scripts(request, profile)), profile);
    }

    void install_scripts(JsonValue const& request, NativeStorageProfile& profile, WebView::ViewImplementation::DerpBirdCompletion complete)
    {
        if (m_install) { complete(Error::from_errno(EBUSY)); return; }
        auto prepared = prepare_scripts(request, profile);
        if (prepared.is_error()) { complete(prepared.release_error()); return; }
        auto state = prepared.release_value();
        auto items = state.get_array("items"sv).value();
        state.remove("items"sv);
        auto install = adopt_ref(*new DerpBirdScriptInstall(move(items),
            [weak = make_weak_ptr(), storage = NonnullRefPtr<NativeStorageProfile>(profile),
                revision = profile.scripts().get_integer<u64>("revision"sv), document = m_view.metadata().document,
                state = move(state), complete = move(complete)](ErrorOr<JsonArray> result) mutable {
                if (!weak) { complete(Error::from_errno(ECANCELED)); return; }
                weak->m_install = nullptr;
                if (result.is_error()) { complete(result.release_error()); return; }
                if (weak->m_view.metadata().document != document || weak->m_view.traversable().has_uncommitted_navigation()
                    || storage->scripts().get_integer<u64>("revision"sv) != revision) {
                    complete(Error::from_errno(EAGAIN)); return;
                }
                state.set("items"sv, result.release_value());
                complete(weak->save_scripts(move(state), *storage));
            }));
        m_install = install;
        install->start();
    }

    ErrorOr<JsonValue> page_sources(JsonObject const& request, NativeStorageProfile& profile)
    {
        auto* tab = m_active_tab ? m_views.browser_tab(m_id, m_active_tab) : nullptr;
        if (!tab || tab->traversable().has_uncommitted_navigation()) return Error::from_errno(EAGAIN);
        auto id = String::number(m_active_tab);
        auto const& url = tab->url();
        bool is_private = tab->is_private() == WebView::IsPrivate::Yes;
        if (request.get_string("type"sv) == "sources.toggle"sv) {
            if (is_private || request.get_string("tabId"sv) != id || request.get_string("url"sv) != url.serialize())
                return Error::from_errno(EPERM);
            auto kind = request.get_string("kind"sv);
            auto source = request.get_string("id"sv);
            auto enabled = request.get_bool("enabled"sv);
            auto revision = request.get_integer<u64>("revision"sv);
            if (!kind.has_value() || !kind->is_one_of("styles"sv, "scripts"sv) || !source.has_value()
                || !enabled.has_value() || !revision.has_value()) return Error::from_errno(EINVAL);
            bool style = *kind == "styles"sv;
            auto const& state = style ? profile.styles() : profile.scripts();
            if (revision != state.get_integer<u64>("revision"sv)) return Error::from_errno(EAGAIN);
            auto items = *state.get_array("items"sv);
            bool found = false;
            for (auto& raw : items.values()) {
                if (raw.as_object().get_string("id"sv) == source) {
                    raw.as_object().set("enabled"sv, *enabled);
                    found = true;
                    break;
                }
            }
            if (!found) return Error::from_errno(ENOENT);
            JsonObject edit;
            edit.set("type"sv, style ? "styles.replace"sv : "scripts.replace"sv);
            edit.set("revision"sv, *revision);
            edit.set("items"sv, move(items));
            if (style) TRY(replace_styles(edit, profile));
            else TRY(update_scripts(edit, profile));
        }
        JsonArray styles;
        Web::DerpBirdStyleMatchBudget style_budget;
        for (auto const& raw : profile.styles().get_array("items"sv)->values()) {
            auto const& item = raw.as_object();
            auto sections = TRY(Web::DerpBirdStyleSection::decode(*item.get_array("sections"sv)));
            bool matches = false;
            for (auto const& section : sections) matches |= section.matches(url, style_budget);
            if (!matches) continue;
            JsonObject row;
            row.set("id"sv, *item.get_string("id"sv));
            row.set("name"sv, *item.get_string("name"sv));
            row.set("enabled"sv, *item.get_bool("enabled"sv));
            TRY(styles.append(move(row)));
        }
        JsonArray scripts;
        Web::DerpBirdScriptMatchBudget script_budget;
        for (auto const& raw : profile.scripts().get_array("items"sv)->values()) {
            auto definition = TRY(Web::DerpBirdScriptDefinition::decode(raw.as_object()));
            if (!definition.runs_in(is_private) || definition.url_policy.evaluate(url, true, definition.file_access_granted, script_budget)
                != Web::DerpBirdScriptEligibility::Allowed) continue;
            JsonObject row;
            row.set("id"sv, definition.id);
            row.set("name"sv, definition.name);
            row.set("enabled"sv, definition.enabled);
            row.set("manual"sv, definition.run_at == Web::DerpBirdScriptRunAt::ContextMenu);
            TRY(scripts.append(move(row)));
        }
        JsonObject result;
        result.set("url"sv, url.serialize());
        result.set("tabId"sv, move(id));
        result.set("styles"sv, move(styles));
        result.set("scripts"sv, move(scripts));
        result.set("styleRevision"sv, *profile.styles().get_integer<u64>("revision"sv));
        result.set("scriptRevision"sv, *profile.scripts().get_integer<u64>("revision"sv));
        return JsonValue(move(result));
    }

    void style_status(NativeStorageProfile& profile, WebView::ViewImplementation::DerpBirdCompletion done)
    {
        auto* tab = m_active_tab ? m_views.browser_tab(m_id, m_active_tab) : nullptr;
        if (!tab || tab->traversable().has_uncommitted_navigation()) { done(Error::from_errno(EAGAIN)); return; }
        auto revision = profile.styles().get_integer<u64>("revision"sv).value();
        auto reply = std::make_shared<WebView::ViewImplementation::DerpBirdCompletion>(move(done));
        tab->request_internal_page_info(WebView::PageInfoType::DerpBirdStyleStatus)
            ->when_resolved([weak = make_weak_ptr(), target = tab->make_weak_ptr(), id = m_active_tab, revision,
                storage = NonnullRefPtr<NativeStorageProfile>(profile), document = tab->metadata().document,
                shell_document = m_view.metadata().document, reply](String const& text) {
                if (!weak || !target || weak->m_active_tab != id || !NativeDocumentBindings::is_derpbird_chrome(weak->m_view.url())
                    || weak->m_view.metadata().document != shell_document || weak->m_view.traversable().has_uncommitted_navigation()
                    || storage->styles().get_integer<u64>("revision"sv) != revision) { (*reply)(Error::from_errno(EAGAIN)); return; }
                auto* current = weak->m_views.browser_tab(weak->m_id, id);
                if (!current || current != target.ptr() || current->metadata().document != document || current->traversable().has_uncommitted_navigation()) {
                    (*reply)(Error::from_errno(EAGAIN)); return;
                }
                auto status = JsonValue::from_string(text);
                if (status.is_error() || !status.value().is_object()) { (*reply)(Error::from_errno(EINVAL)); return; }
                status.value().as_object().set("revision"sv, revision);
                (*reply)(status.release_value());
            }).when_rejected([reply](auto const&) { (*reply)(Error::from_errno(EIO)); });
    }

    ErrorOr<JsonValue> replace_styles(JsonValue const& request, NativeStorageProfile& profile)
    {
        if (m_view.is_private() == WebView::IsPrivate::Yes) return Error::from_errno(EPERM);
        JsonObject current;
        current.set("revision"sv, profile.styles().get_integer<u64>("revision"sv).value());
        JsonObject envelope;
        envelope.set("styleStore"sv, move(current));
        envelope.set("request"sv, request);
        auto packet = TRY(dispatch(envelope, &profile));
        auto state = packet.as_object().get_object("value"sv);
        if (!state.has_value()) return Error::from_errno(EINVAL);
        auto sections = TRY(enabled_style_sections(*state));
        TRY(profile.save_styles(*state));
        TRY(WebView::Application::the().set_derpbird_user_style_sections(move(sections)));
        return JsonValue(*state);
    }

    static constexpr StringView dynamic_prefix = "!#derpbird-dynamic "sv;
    static void apply_dynamic_rules(String const& rules)
    {
        auto& settings = WebView::Application::settings();
        StringBuilder filters;
        for (auto line : rules.bytes_as_string_view().split_view('\n')) {
            filters.append(dynamic_prefix);
            filters.append(line);
            filters.append('\n');
        }
        for (auto line : settings.custom_content_blocker_filters().bytes_as_string_view().split_view('\n')) {
            if (line.starts_with(dynamic_prefix)) continue;
            filters.append(line);
            filters.append('\n');
        }
        settings.set_custom_content_blocker_filters(MUST(filters.to_string()));
    }
    ErrorOr<JsonValue> dispatch(JsonObject const& envelope, NativeStorageProfile* profile, Optional<HTTP::ProxyConfiguration> proxy_configuration = {})
    {
        auto input = envelope.serialized();
        auto save = [](void* context, u8 const* data, size_t size) -> bool {
            auto* storage = static_cast<NativeStorageProfile*>(context);
            if (!storage) return true;
            auto value = String::from_utf8(StringView(data,size));
            return !value.is_error() && !storage->save_preferences(value.release_value()).is_error();
        };
        Optional<JsonValue> packet;
        auto receive = [](void* context, u8 const* data, size_t size) {
            auto value = JsonValue::from_string(StringView(data, size));
            if (!value.is_error())
                *static_cast<Optional<JsonValue>*>(context) = value.release_value();
        };
        auto scale_millis = static_cast<u32>(clamp(m_view.device_pixel_ratio(), 1.0, 4.0) * 1000.0 + 0.5);
        if (!aluminos_derpbird_window_request(m_window, input.bytes().data(), input.bytes().size(),
            m_view.viewport_size().width().value(), m_view.viewport_size().height().value(), scale_millis, profile, save, &packet, receive)
            || !packet.has_value() || !packet->is_object())
            return Error::from_errno(EINVAL);
        if (proxy_configuration.has_value())
            WebView::Application::the().set_proxy_configuration(proxy_configuration.release_value());
        auto& response = packet->as_object();
        for (auto field : { "snapshot"sv, "value"sv }) {
            auto snapshot = response.get_object(field);
            if (!snapshot.has_value() || !snapshot->has("tabs"sv)) continue;
            auto active = snapshot->get_string("activeTabId"sv).value_or(String {}).to_number<u64>();
            auto* tab = active.has_value() ? m_views.browser_tab(m_id, *active) : nullptr;
            auto const& configuration = WebView::Application::request_server_options().proxy_configuration;
            snapshot->set("proxyProfile"sv, tab ? configuration.profile_for(tab->url()) : "direct"_string);
            snapshot->set("scriptCommands"sv, tab && m_views.menu_commands ? m_views.menu_commands(*tab) : JsonArray {});
        }
        auto state = response.get_object("snapshot"sv);
        if (!state.has_value() && envelope.get_object("request"sv)->get_string("type"sv) == "snapshot"sv)
            state = response.get_object("value"sv);
        if (state.has_value()) {
            m_active_tab = state->get_string("activeTabId"sv).value_or(String {}).to_number<u64>().value_or(0);
            if (m_dialog_content && m_dialog_content->browser_tab_id != m_active_tab) finish_page_dialog(false,false);
            if (m_picker && m_picker->browser_tab_id != m_active_tab) finish_files({});
            observe_log(state->get_object("blockingLog"sv).has_value() && m_active_tab ? m_views.browser_tab(m_id, m_active_tab) : nullptr);
        }
        return packet.release_value();
    }

    WeakPtr<NativeBrowserView> m_dialog_content;
    void publish_dialog()
    {
        JsonObject update;
        update.set("dialog"sv, m_dialog.has_value() ? JsonValue(*m_dialog) : JsonValue {});
        publish_update(move(update));
    }
    static void answer_page(NativeBrowserView& tab, StringView kind, bool accept, String const& value)
    {
        if (kind == "alert"sv) tab.alert_closed();
        else if (kind == "confirm"sv) tab.confirm_closed(accept);
        else tab.prompt_closed(accept ? Optional<Utf16String>(Utf16String::from_utf8(value)) : Optional<Utf16String> {});
    }
    void finish_page_dialog(bool accept, bool block)
    {
        auto tab = move(m_dialog_content);
        auto dialog = m_dialog.release_value();
        if (tab) {
            if (block && dialog.get_bool("offerBlock"sv).value_or(false)) tab->suppress_page_dialogs = true;
            answer_page(*tab, dialog.get_string("kind"sv)->bytes_as_string_view(), accept, *dialog.get_string("value"sv));
        }
        publish_dialog();
    }
    void bind_dialogs(NativeBrowserView& tab)
    {
        auto weak = make_weak_ptr();
        tab.on_pane_pressed = [weak, &tab] {
            if (!weak || weak->m_active_tab == tab.browser_tab_id
                || weak->m_views.browser_tab(weak->m_id, tab.browser_tab_id) != &tab) return;
            JsonObject update;
            update.set("pressedPane"sv, tab.browser_tab_id);
            weak->publish_update(move(update));
        };
        auto show = [weak,&tab](StringView kind, Utf16String const& message, String value) {
            if (!weak || weak->m_dialog.has_value() || tab.suppress_page_dialogs || weak->m_views.browser_tab(weak->m_id, weak->m_active_tab) != &tab) {
                answer_page(tab,kind,false,{}); return;
            }
            JsonObject dialog;
            dialog.set("id"sv,String::number(++weak->m_dialog_sequence));
            dialog.set("kind"sv,kind);
            dialog.set("message"sv,message.to_utf8());
            dialog.set("title"sv,MUST(String::formatted("{} says",tab.url().origin().serialize())));
            dialog.set("action"sv,"OK"sv);
            dialog.set("value"sv,move(value));
            dialog.set("offerBlock"sv,tab.page_dialog_shown);
            tab.page_dialog_shown = true;
            weak->m_dialog = move(dialog);
            weak->m_dialog_content = tab.make_weak_ptr<NativeBrowserView>();
            weak->publish_dialog();
        };
        tab.on_request_alert = [show](auto const& message) { show("alert"sv,message,{}); };
        tab.on_request_confirm = [show](auto const& message) { show("confirm"sv,message,{}); };
        tab.on_request_prompt = [show](auto const& message, auto const& value) { show("prompt"sv,message,value.to_utf8()); };
        tab.on_request_set_prompt_text = [weak,&tab](auto const& value) {
            if (weak && weak->m_dialog_content.ptr() == &tab && weak->m_dialog->get_string("kind"sv) == "prompt"sv) {
                weak->m_dialog->set("value"sv,value.to_utf8());
                weak->publish_dialog();
            }
        };
        tab.on_request_accept_dialog = [weak,&tab] { if (weak && weak->m_dialog_content.ptr() == &tab) weak->finish_page_dialog(true,false); };
        tab.on_request_dismiss_dialog = [weak,&tab] { if (weak && weak->m_dialog_content.ptr() == &tab) weak->finish_page_dialog(false,false); };
        WebView::ViewImplementation::NavigationListener navigation;
        navigation.on_load_start = [weak,&tab](auto const&) {
            if (weak && weak->m_filter_tab.ptr() == &tab) weak->finish_filter_picker();
            if (weak && weak->m_dialog_content.ptr() == &tab) weak->finish_page_dialog(false,false);
            tab.suppress_page_dialogs = tab.page_dialog_shown = false;
        };
        tab.add_navigation_listener(move(navigation));
    }
    Optional<JsonObject> m_dialog;
    String m_bookmark_id;
    u64 m_dialog_sequence {};
    ErrorOr<JsonValue> edit_bookmark(NativeStorageProfile& profile, NativeBrowserView& content)
    {
        if (m_dialog.has_value()) return Error::from_errno(EBUSY);
        auto url = content.url().serialize();
        auto title = content.title().to_utf8();
        if (title.is_empty()) title = url;
        JsonObject dialog;
        JsonArray folders;
        String parent;
        String id;
        auto visit = [&](auto& self, JsonArray const& items, String prefix, String folder) -> void {
            for (auto const& value : items.values()) {
                auto const& item = value.as_object();
                auto key = item.get_string("id"sv).value();
                auto name = item.get_string("title"sv).value();
                if (auto children = item.get_array("children"sv); children.has_value()) {
                    auto path = MUST(String::formatted("{}{}", prefix, name));
                    JsonObject option;
                    option.set("id"sv,key);
                    option.set("name"sv,path);
                    folders.must_append(move(option));
                    self(self,*children,MUST(String::formatted("{} / ",path)),key);
                } else if (id.is_empty() && item.get_string("url"sv) == url) {
                    id = key;
                    title = name;
                    parent = folder;
                }
            }
        };
        visit(visit,*profile.bookmarks().get_array("items"sv),{}, {});
        bool fresh = id.is_empty();
        if (fresh) {
            JsonObject data;
            data.set("type"sv,"bookmark"sv);
            data.set("url"sv,url);
            data.set("title"sv,title);
            if (!change_bookmark(profile,"saveBookmark"_string,move(data))) return Error::from_errno(EIO);
            if (m_views.bookmarks_changed) m_views.bookmarks_changed();
            auto const& items = *profile.bookmarks().get_array("items"sv);
            id = items.at(items.size()-1).as_object().get_string("id"sv).value();
        }
        m_bookmark_id = move(id);
        dialog.set("id"sv, String::number(++m_dialog_sequence));
        dialog.set("title"sv,fresh ? "Bookmark added"sv : "Edit bookmark"sv);
        dialog.set("kind"sv,"bookmark"sv);
        dialog.set("message"sv,""sv);
        dialog.set("value"sv,title);
        dialog.set("url"sv,url);
        dialog.set("folder"sv,parent);
        dialog.set("folders"sv,move(folders));
        dialog.set("action"sv,"Save"sv);
        dialog.set("removable"sv,true);
        m_dialog = move(dialog);
        publish_dialog();
        return JsonValue {};
    }
    ErrorOr<JsonValue> answer_bookmark(NativeStorageProfile& profile, JsonObject const& answer)
    {
        if (answer.get_string("id"sv) != m_dialog->get_string("id"sv)) return Error::from_errno(EINVAL);
        auto accepted = answer.get_bool("accepted"sv);
        if (!accepted.has_value()) return Error::from_errno(EINVAL);
        if (*accepted) {
            auto fields = TRY(JsonValue::from_string(answer.get_string("value"sv).value_or(String {})));
            if (!fields.is_object()) return Error::from_errno(EINVAL);
            auto& form = fields.as_object();
            JsonObject data;
            data.set("id"sv,m_bookmark_id);
            auto remove = form.get_bool("remove"sv).value_or(false);
            if (!remove) {
                auto url = WebView::sanitize_url(form.get_string("url"sv).value_or(String {}));
                if (!url.has_value() || !content_url(*url)) return Error::from_errno(EINVAL);
                auto name = form.get_string("name"sv).value_or(String {});
                data.set("url"sv,url->serialize());
                data.set("title"sv,name.is_empty() ? url->serialize() : name);
                data.set("type"sv,"bookmark"sv);
                if (form.get_bool("moved"sv).value_or(false)) {
                    data.set("move"sv,true);
                    auto folder = form.get_string("folder"sv).value_or(String {});
                    if (!folder.is_empty()) data.set("targetFolderId"sv,folder);
                }
            }
            if (!change_bookmark(profile,remove ? "removeBookmark"_string : "saveBookmark"_string,move(data))) return Error::from_errno(EIO);
            if (m_views.bookmarks_changed) m_views.bookmarks_changed();
        }
        m_dialog.clear();
        publish_dialog();
        return JsonValue {};
    }

    static ErrorOr<JsonValue> proxy_site(NativeBrowserView& view, JsonObject const& request)
    {
        auto const& url = view.url();
        auto requested = request.get_string("url"sv);
        if (!requested.has_value() || *requested != url.serialize() || view.traversable().has_uncommitted_navigation())
            return Error::from_errno(EAGAIN);
        if (!url.scheme().is_one_of("http"sv, "https"sv)) return Error::from_errno(EINVAL);
        auto const& configuration = WebView::Application::request_server_options().proxy_configuration;
        JsonObject result;
        result.set("url"sv, url.serialize());
        result.set("host"sv, url.serialized_host());
        result.set("profile"sv, configuration.profile_for(url));
        result.set("proxied"sv, configuration.proxy_for(url).has_value());
        JsonArray failures;
        for (auto const& [host, failure] : view.proxy_failures()) {
            auto failed_url = URL::Parser::basic_parse(failure.url);
            if (!failed_url.has_value()) continue;
            JsonObject item;
            item.set("host"sv, host);
            item.set("count"sv, failure.count);
            item.set("error"sv, failure.error);
            item.set("profile"sv, configuration.profile_for(*failed_url));
            item.set("proxied"sv, configuration.proxy_for(*failed_url).has_value());
            TRY(failures.append(move(item)));
        }
        result.set("failures"sv, move(failures));
        return JsonValue(move(result));
    }

    void show_files(NativeBrowserView& target, Web::HTML::FileFilter const& accepted, Web::HTML::AllowMultipleFiles multiple)
    {
        auto ui = m_view.page().web_ui();
        if (!ui || m_views.browser_tab(m_id, m_active_tab) != &target || target.traversable().has_uncommitted_navigation()) {
            target.file_picker_closed({});
            return;
        }
        if (m_picker || m_revealing_file) finish_files({});
        m_picker = target.make_weak_ptr<NativeBrowserView>();
        m_picker_document = target.metadata().document;
        m_picker_multiple = multiple == Web::HTML::AllowMultipleFiles::Yes;
        m_file_filters.clear();
        JsonArray filters;
        for (auto const& filter : accepted.filters) {
            if (m_file_filters.size() >= 128) break;
            auto pattern = filter.visit(
                [](Web::HTML::FileFilter::FileType type) {
                    using Kind = Web::HTML::FileFilter::FileType;
                    return type == Kind::Image ? "image/*"_string : type == Kind::Audio ? "audio/*"_string : "video/*"_string;
                },
                [](Web::HTML::FileFilter::MimeType const& mime) { return mime.value.to_utf8(); },
                [](Web::HTML::FileFilter::Extension const& extension) {
                    auto text = extension.value.to_utf8();
                    return MUST(String::formatted(".{}", text.bytes_as_string_view().trim("."sv)));
                });
            JsonArray row;
            row.must_append(pattern);
            row.must_append(JsonArray {});
            filters.must_append(move(row));
            m_file_filters.append(move(pattern));
        }
        JsonArray all;
        all.must_append("All files"sv);
        all.must_append(JsonArray {});
        filters.must_append(move(all));
        JsonObject spec;
        spec.set("mode"sv, m_picker_multiple ? "many"sv : "open"sv);
        spec.set("title"sv, m_picker_multiple ? "Select files"sv : "Select file"sv);
        spec.set("folder"sv, DerpBirdDialogFiles::root);
        spec.set("name"sv, ""sv);
        spec.set("accept"sv, "Open"sv);
        spec.set("multiple"sv, m_picker_multiple);
        spec.set("directory"sv, false);
        spec.set("filters"sv, move(filters));
        spec.set("filter"sv, 0);
        spec.set("choices"sv, JsonArray {});
        publish_file_dialog(move(spec));
    }
    void publish_file_dialog(JsonObject spec)
    {
        ++m_picker_ticket;
        auto ui = m_view.page().web_ui();
        VERIFY(ui);
        JsonObject message;
        message.set("ticket"sv, String::number(m_picker_ticket));
        message.set("spec"sv, move(spec));
        ui->async_send_message("derpbird.file-dialog"_string, move(message));
    }
    void finish_files(Vector<Web::HTML::SelectedFile> files)
    {
        auto target = move(m_picker);
        m_picker = nullptr;
        m_revealing_file = false;
        m_open_file.clear();
        m_file_filters.clear();
        if (target) target->file_picker_closed(move(files));
        if (auto ui = m_view.page().web_ui()) ui->async_send_message("derpbird.file-dialog"_string, JsonObject {});
    }
    ErrorOr<JsonValue> file_action(JsonObject const& payload)
    {
        if ((!m_picker && !m_revealing_file) || payload.get_string("ticket"sv) != String::number(m_picker_ticket))
            return Error::from_errno(ENOENT);
        if (m_picker && (m_picker->browser_tab_id != m_active_tab || m_picker->metadata().document != m_picker_document
            || m_picker->traversable().has_uncommitted_navigation())) {
            finish_files({});
            return Error::from_errno(ECANCELED);
        }
        auto args = payload.get_object("args"sv);
        if (!args.has_value()) return Error::from_errno(EINVAL);
        if (args->get_bool("read"sv).value_or(false)) {
            if (!m_open_file.has_value()) return Error::from_errno(EPERM);
            auto buffer = TRY(ByteBuffer::create_uninitialized(64 * KiB));
            ssize_t count;
            do {
                count = read(m_open_file->fd(), buffer.data(), buffer.size());
            } while (count < 0 && errno == EINTR);
            if (count < 0) return Error::from_syscall("read"sv, -errno);
            return JsonValue(TRY(encode_base64(buffer.bytes().slice(0, static_cast<size_t>(count)))));
        }
        if (auto list = args->get_object("fileList"sv); list.has_value()) {
            if (m_open_file.has_value()) return Error::from_errno(EPERM);
            auto index = list->get_integer<size_t>("filter"sv).value_or(m_file_filters.size());
            if (index > m_file_filters.size()) return Error::from_errno(EINVAL);
            return DerpBirdDialogFiles::list(*list, index == m_file_filters.size() ? StringView {} : m_file_filters[index].bytes_as_string_view());
        }
        if (args->get_string("permission"sv) != String::number(m_picker_ticket)) return Error::from_errno(EINVAL);
        auto choice = args->get("choice"sv);
        if (!choice.has_value()) return Error::from_errno(EINVAL);
        Vector<Web::HTML::SelectedFile> files;
        if (!choice->is_null()) {
            if (m_revealing_file) return Error::from_errno(EINVAL);
            if (!choice->is_object()) return Error::from_errno(EINVAL);
            auto paths = choice->as_object().get_array("files"sv);
            if (!paths.has_value() || paths->is_empty() || paths->size() > (m_picker_multiple ? 256uz : 1uz)) return Error::from_errno(EINVAL);
            for (auto const& path : paths->values()) {
                if (!path.is_string()) return Error::from_errno(EINVAL);
                TRY(files.try_append(TRY(DerpBirdDialogFiles::select(path.as_string().bytes_as_string_view()))));
            }
        }
        finish_files(move(files));
        return JsonValue {};
    }
    WeakPtr<NativeBrowserView> m_picker;
    Web::HTML::CrossProcessId m_picker_document {};
    Vector<String> m_file_filters;
    u64 m_picker_ticket {};
    bool m_picker_multiple {};
    bool m_revealing_file {};

#ifdef ALUMINOS_CURRENT_DESKTOP
    bool m_bootstrap_observed { false };
    bool m_snapshot_observed { false };
#endif
    Optional<IPC::File> m_open_file;

    ErrorOr<JsonValue> show_download(LexicalPath const& destination, bool open)
    {
        if (!m_view.page().web_ui()) return Error::from_errno(ENOENT);
        auto root = Core::StandardPaths::downloads_directory();
        auto path = destination.string().view();
        if (!path.starts_with(root.view()) || path.length() <= root.length() || path[root.length()] != '/')
            return Error::from_errno(EACCES);
        auto selected = TRY(String::formatted("{}{}", DerpBirdDialogFiles::root, path.substring_view(root.length())));
        // Check the completed destination still resolves to a regular file.
        auto file = TRY(DerpBirdDialogFiles::open_file(selected.bytes_as_string_view()));
        if (open) {
            auto base = destination.basename();
            if (base.length() > 4 && base.substring_view(base.length() - 4).equals_ignoring_ascii_case(".exe"sv)) {
                if (aluminos_derpbird_open_download_exe(
                        reinterpret_cast<u8 const*>(path.characters_without_null_termination()),
                        path.length()))
                    return JsonValue {};
            }
        }
        if (m_picker || m_revealing_file) finish_files({});
        JsonObject spec;
        if (open) {
            struct stat state {};
            if (fstat(file.fd(), &state) < 0) return Error::from_syscall("fstat"sv, -errno);
            spec.set("size"sv, static_cast<u64>(state.st_size));
            spec.set("mode"sv, "view"sv);
            spec.set("title"sv, TRY(String::from_utf8(destination.basename())));
            spec.set("mime"sv, Core::guess_mime_type_based_on_filename(destination.basename()));
            m_open_file = move(file);
        } else {
            spec.set("mode"sv, "reveal"sv);
            spec.set("title"sv, "Show in folder"sv);
        }
        spec.set("folder"sv, selected.bytes_as_string_view().substring_view(0, selected.bytes_as_string_view().find_last('/').value()));
        spec.set("selected"sv, move(selected));
        spec.set("name"sv, ""sv);
        spec.set("multiple"sv, false);
        spec.set("directory"sv, false);
        spec.set("filters"sv, JsonArray {});
        spec.set("filter"sv, 0);
        spec.set("choices"sv, JsonArray {});
        m_revealing_file = true;
        publish_file_dialog(move(spec));
        return JsonValue {};
    }
    JsonArray download_snapshot() const
    {
        JsonArray rows;
        using Status = WebView::FileDownloader::DownloadStatus;
        for (auto const& file : WebView::Application::the().file_downloader().downloads()) {
            if (file.is_private != m_view.is_private()) continue;
            JsonObject row;
            row.set("id"sv, String::number(file.id));
            row.set("path"sv, String::from_utf8_with_replacement_character(file.destination.string().view(), String::WithBOMHandling::No));
            row.set("name"sv, String::from_utf8_with_replacement_character(file.destination.basename(), String::WithBOMHandling::No));
            row.set("received"sv, file.downloaded_size);
            row.set("resumable"sv, file.can_resume);
            if (file.total_size.has_value()) row.set("total"sv, *file.total_size);
            if (file.created_time > UnixDateTime {}) row.set("startedAt"sv, file.created_time.milliseconds_since_epoch());
            if (file.finished_time > UnixDateTime {}) row.set("finishedAt"sv, file.finished_time.milliseconds_since_epoch());
            switch (file.status) {
            case Status::InProgress: row.set("status"sv, "Downloading"sv); break;
            case Status::Completed: row.set("status"sv, "Finished"sv); break;
            case Status::Paused: row.set("status"sv, "Paused"sv); break;
            case Status::Failed: row.set("status"sv, "Failed"sv); break;
            case Status::Canceled: row.set("status"sv, "Canceled"sv); break;
            }
            rows.must_append(move(row));
        }
        return rows;
    }
    ErrorOr<JsonValue> download_action(JsonObject const& command)
    {
        auto action = command.get_string("action"sv);
        auto& downloads = WebView::Application::the().file_downloader();
        if (action == "clear"sv) {
            downloads.prune_inactive_downloads(m_view.is_private());
            return JsonValue {};
        }
        auto id = command.get_string("id"sv).value_or(String {}).to_number<u64>();
        if (!id.has_value()) return Error::from_errno(EINVAL);
        auto file = downloads.download(*id);
        if (!file.has_value() || file->is_private != m_view.is_private()) return Error::from_errno(ENOENT);
        if (!action.has_value()) return Error::from_errno(EINVAL);
        using Status = WebView::FileDownloader::DownloadStatus;
        static_assert(static_cast<u8>(Status::InProgress) == 0 && static_cast<u8>(Status::Paused) == 1
            && static_cast<u8>(Status::Completed) == 2 && static_cast<u8>(Status::Canceled) == 3 && static_cast<u8>(Status::Failed) == 4);
        Optional<Error> error;
        auto execute = [&](u8 operation) {
            switch (operation) {
            case 1: downloads.pause_download(*id); break;
            case 2: downloads.resume_download(*id); break;
            case 3: downloads.cancel_download(*id); break;
            case 4:
            case 5: {
                auto result = show_download(file->destination, operation == 4);
                if (result.is_error()) error = result.release_error();
                break;
            }
            default: VERIFY_NOT_REACHED();
            }
        };
        bool accepted = aluminos_derpbird_download_action(action->bytes().data(), action->bytes().size(),
            static_cast<u8>(file->status), file->can_resume, &execute,
            [](void* context, u8 operation) { (*static_cast<decltype(execute)*>(context))(operation); });
        if (!accepted) return Error::from_errno(EINVAL);
        if (error.has_value()) return error.release_value();
        return JsonValue {};
    }
    WeakPtr<NativeBrowserView> m_filter_tab;
    u64 m_filter_generation {};
    JsonValue m_filter_proposal;
    void clear_filter_picker()
    {
        ++m_filter_generation;
        if (auto tab = move(m_filter_tab)) {
            tab->stop_node_picker();
            tab->clear_node_picker();
            tab->on_derpbird_filter_selector = nullptr;
        }
        m_filter_proposal = JsonValue {};
    }
    void publish_filter_proposal()
    {
        JsonObject envelope;
        envelope.set("filterProposal"sv, m_filter_proposal);
        publish_update(move(envelope));
    }
    void finish_filter_picker()
    {
        clear_filter_picker();
        publish_filter_proposal();
    }
    ErrorOr<JsonValue> filter_command(NativeBrowserView& tab, StringView type, JsonObject const& command)
    {
        if (type.is_one_of("blocking.picker-save"sv, "blocking.picker-cancel"sv)) {
            if (m_filter_tab.ptr() != &tab || !m_filter_proposal.is_object()
                || m_filter_proposal.as_object().get_string("url"sv) != tab.url().serialize()) return Error::from_errno(ESTALE);
            if (type == "blocking.picker-save"sv) {
                if (tab.is_private() == WebView::IsPrivate::Yes) return Error::from_errno(EPERM);
                auto rule = command.get_string("rule"sv);
                auto prefix = TRY(String::formatted("{}##", tab.url().serialized_host()));
                if (!rule.has_value() || !rule->bytes_as_string_view().starts_with(prefix) || rule->bytes().size() > 8192
                    || rule->contains('\r') || rule->contains('\n')) return Error::from_errno(EINVAL);
                auto& settings = WebView::Application::settings();
                settings.set_custom_content_blocker_filters(TRY(String::formatted("{}\n{}", settings.custom_content_blocker_filters(), *rule)));
                tab.reload();
            }
            finish_filter_picker();
            return JsonValue {};
        }
        if (!tab.url().scheme().is_one_of("http"sv, "https"sv)) return Error::from_errno(EINVAL);
        clear_filter_picker();
        m_filter_tab = tab.make_weak_ptr<NativeBrowserView>();
        auto generation = m_filter_generation;
        auto weak = make_weak_ptr();
        tab.on_derpbird_filter_selector = [weak, generation](String url, String selector) {
            if (!weak || weak->m_filter_generation != generation || !weak->m_filter_tab) return;
            auto& target = *weak->m_filter_tab;
            if (target.url().serialize() != url || selector.is_empty() || selector.bytes().size() > 4096) return;
            JsonObject proposal;
            proposal.set("tabId"sv, String::number(target.browser_tab_id));
            proposal.set("url"sv, move(url));
            proposal.set("rule"sv, MUST(String::formatted("{}##{}", target.url().serialized_host(), selector)));
            weak->m_filter_proposal = move(proposal);
            weak->publish_filter_proposal();
        };
        tab.start_node_picker([weak, generation, zap = type == "blocking.zap"sv](auto event) {
            if (!weak || weak->m_filter_generation != generation || !weak->m_filter_tab) return;
            using Type = DevTools::DevToolsDelegate::NodePickerEvent::Type;
            if (event.type == Type::Hovered && event.node_id.has_value()) {
                weak->m_filter_tab->highlight_dom_node(*event.node_id, {});
                return;
            }
            if (event.type != Type::Canceled && (event.type != Type::Picked || !event.node_id.has_value())) return;
            Core::deferred_invoke([weak, generation, zap, canceled = event.type == Type::Canceled, node = event.node_id] {
                if (!weak || weak->m_filter_generation != generation || !weak->m_filter_tab) return;
                auto& target = *weak->m_filter_tab;
                target.stop_node_picker();
                if (canceled) weak->finish_filter_picker();
                else if (zap) {
                    target.remove_dom_node(*node);
                    weak->finish_filter_picker();
                } else {
                    target.highlight_dom_node(*node, {});
                    target.page().async_derpbird_filter_selector(*node);
                }
            });
        });
        tab.set_has_system_focus(true);
        publish_filter_proposal();
        return JsonValue {};
    }
    WeakPtr<NativeBrowserView> m_find;
    void end_find()
    {
        if (!m_find) return;
        m_find->on_find_in_page = nullptr;
        m_find->find_in_page_end();
        m_find = nullptr;
    }
    void stop_logging()
    {
        m_log_timer->stop();
        if (m_log_view) {
            m_log_view->on_blocking_log_change = nullptr;
            m_log_view->set_request_logging(false);
            m_log_view = nullptr;
        }
    }
    void observe_log(NativeBrowserView* content)
    {
        if (m_log_view.ptr() == content) return;
        stop_logging();
        if (!content) return;
        m_log_view = content;
        content->on_blocking_log_change = [weak = make_weak_ptr()](bool) {
            if (weak && !weak->m_log_timer->is_active()) weak->m_log_timer->start();
        };
        content->set_request_logging(true);
        m_log_timer->start();
    }
    void publish_log()
    {
        if (!m_log_view || !m_active_tab) return;
        JsonArray rows;
        for (auto const& event : m_log_view->blocking_log()) {
            JsonObject row;
            row.set("id"sv, event.sequence);
            row.set("url"sv, event.url);
            row.set("kind"sv, event.kind);
            if (!event.rule.is_empty()) row.set("rule"sv, event.rule);
            rows.must_append(move(row));
        }
        JsonObject log;
        log.set("tabId"sv, String::number(m_active_tab));
        log.set("entries"sv, move(rows));
        JsonObject envelope;
        envelope.set("blockingLog"sv, move(log));
        publish_update(move(envelope));
    }
    void queue_downloads(WebView::IsPrivate privacy)
    {
        if (privacy != m_view.is_private() || m_downloads_pending) return;
        m_downloads_pending = true;
        Core::deferred_invoke([weak = make_weak_ptr()] {
            if (auto* controller = weak.ptr()) controller->publish_downloads();
        });
    }
    void publish_downloads()
    {
        m_downloads_pending = false;
        JsonObject envelope;
        envelope.set("downloads"sv, download_snapshot());
        publish_update(move(envelope));
    }
    bool publish_update(JsonObject envelope)
    {
        if (!NativeDocumentBindings::is_derpbird_chrome(m_view.url()) || m_view.traversable().has_uncommitted_navigation()) return false;
        auto ui = m_view.page().web_ui();
        if (!ui) return false;
        JsonObject request;
        request.set("type"sv, "snapshot"sv);
        envelope.set("request"sv, move(request));
        auto packet = dispatch(envelope, nullptr);
        if (!packet.is_error()) {
            if (auto snapshot = packet.value().as_object().get("snapshot"sv); snapshot.has_value())
                ui->async_send_message("derpbird.snapshot"_string, snapshot.release_value());
            return true;
        }
        return false;
    }
    void download_added(WebView::FileDownloader::Download const& file) override { queue_downloads(file.is_private); }
    void download_updated(WebView::FileDownloader::Download const& file) override { queue_downloads(file.is_private); }
    void download_removed(u64, WebView::IsPrivate privacy) override { queue_downloads(privacy); }
    NativeBrowserViews& m_views;
    NativeBrowserView& m_view;
    u64 const m_id;
    JsonObject m_capture;
    ByteBuffer m_capture_password;
    Function<bool()> m_capture_authority;
    NonnullRefPtr<Core::Timer> m_capture_timer;
    RefPtr<DerpBirdCredentialFields> m_fields;
    RefPtr<DerpBirdScriptInstall> m_install;
    RefPtr<DerpBirdSourceDownload> m_download;
    String m_download_token;
    NonnullRefPtr<Core::Timer> m_log_timer;
    WeakPtr<WebView::ViewImplementation> m_log_view;
    bool m_downloads_pending { false };
    u64 m_active_tab {};
    void* m_window;
};
}
