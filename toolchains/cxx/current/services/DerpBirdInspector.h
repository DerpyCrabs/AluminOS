// SPDX-License-Identifier: MIT
#pragma once
#include "NativeBrowser.h"
#include <AK/JsonArray.h>
#include <AK/Vector.h>
#include <AK/Base64.h>
#include <LibHTTP/Header.h>
#include <LibRequests/RequestTimingInfo.h>
#include <AK/StringBuilder.h>
#include <LibCore/Timer.h>
#include <LibWebCommon/WebView/Debugger.h>
#include <LibWebCommon/WebView/ConsoleOutput.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/WebContentPage.h>
#include <LibWebView/WebUI.h>
#include <LibWebCommon/WebView/Mutation.h>
#include <LibWebCommon/WebView/DOMNodeProperties.h>

namespace AluminOS {
class DerpBirdInspector : public Weakable<DerpBirdInspector> {
    AK_ALLOC_WITH_KMALLOC;
public:
    DerpBirdInspector(NativeBrowserView& ui, NativeBrowserView& target, NativeBrowserView& chrome, u64 tab, u64 tools)
        : m_ui(ui), m_target(target.make_weak_ptr()), m_chrome(chrome.make_weak_ptr<NativeBrowserView>()), m_tab(tab), m_tools(tools), m_profile(target.browser_tab_profile),
          m_evaluation_timeout(Core::Timer::create_single_shot(AK::Duration::from_seconds(10), [this] { finish_evaluation(Error::from_errno(ETIMEDOUT)); }))
    {
    }
    ~DerpBirdInspector()
    {
        finish_evaluation(Error::from_errno(ECANCELED));
        cancel_source_reads();
        if (!m_target || !m_attached) return;
        stop_picker(false);
        m_target->on_received_js_console_result = nullptr;
        m_target->on_console_message = nullptr;
        m_target->on_network_request_started = nullptr;
        m_target->on_network_response_headers_received = nullptr;
        m_target->on_network_response_body_received = nullptr;
        m_target->on_network_request_finished = nullptr;
        m_target->on_devtools_source_available = nullptr;
        m_target->on_received_dom_tree = nullptr;
        m_target->on_received_dom_node_properties = nullptr;
        m_target->on_dom_mutation_received = nullptr;
        m_target->set_listen_for_dom_mutations(false);
        m_target->remove_navigation_listener(m_navigation);
        m_target->did_disconnect_devtools_client();
    }

    static void attach(NativeBrowserView& ui, NativeBrowserView& target, NativeBrowserView& chrome, u64 tab, u64 tools)
    {
        auto session = make<DerpBirdInspector>(ui, target, chrome, tab, tools);
        ui.close_detached_inspector = [weak = session->make_weak_ptr()] {
            if (weak && weak->m_dock == "window"sv && weak->m_chrome && weak->m_chrome->configure_inspector)
                weak->m_chrome->configure_inspector(weak->m_tab, weak->m_tools, "dismiss"_string);
        };
        ui.on_derpbird_request = [session = move(session)](JsonValue const& payload, auto complete) {
            if (!session->trusted()) { complete(Error::from_errno(EPERM)); return; }
            if (!payload.is_object() || !session->m_target) { complete(Error::from_errno(EINVAL)); return; }
            if (payload.as_object().get_string("type"sv) == "devtools.evaluate"sv) {
                session->evaluate(payload.as_object(), move(complete));
                return;
            }
            if (payload.as_object().get_string("type"sv) == "devtools.source"sv) {
                session->read_source(payload.as_object(), move(complete));
                return;
            }
            complete(session->request(payload.as_object()));
        };
    }

private:
    bool trusted() const
    {
        return NativeDocumentBindings::is_derpbird_chrome(m_ui.url()) && !m_ui.traversable().has_uncommitted_navigation();
    }
    void publish(JsonObject packet)
    {
        if (!trusted()) return;
        if (auto ui = m_ui.page().web_ui()) ui->async_send_message("derpbird.devtools"_string, move(packet));
    }
    void publish_picker()
    {
        JsonObject update;
        update.set("picking"sv, m_picking);
        publish(move(update));
    }
    void stop_picker(bool notify)
    {
        if (!m_picking) return;
        m_picking = false;
        if (m_target) {
            m_target->stop_node_picker();
            m_target->clear_highlighted_dom_node();
        }
        if (notify) publish_picker();
    }
    ErrorOr<JsonValue> toggle_picker()
    {
        if (m_picking) {
            stop_picker(true);
            return JsonValue {};
        }
        if (m_target->is_node_picker_active()) return Error::from_errno(EBUSY);
        m_picking = true;
        m_target->start_node_picker([weak = make_weak_ptr()](auto event) {
            if (!weak || !weak->m_target || !weak->m_picking) return;
            using Type = DevTools::DevToolsDelegate::NodePickerEvent::Type;
            if (event.type == Type::Hovered && event.node_id.has_value())
                weak->m_target->highlight_dom_node(*event.node_id, {});
            if (event.type != Type::Picked && event.type != Type::Canceled) return;
            Core::deferred_invoke([weak, event, generation = weak->m_generation] {
                if (!weak || !weak->m_target || !weak->m_picking || weak->m_generation != generation) return;
                weak->stop_picker(true);
                if (event.type == Type::Picked && event.node_id.has_value()) {
                    weak->refresh();
                    weak->inspect_node(*event.node_id);
                }
            });
        });
        publish_picker();
        return JsonValue {};
    }
    void inspect_node(Web::UniqueNodeID node)
    {
        if (!m_requested_node.is_empty()) {
            m_next_node = node;
            return;
        }
        m_requested_node = String::number(node.value());
        m_target->highlight_dom_node(node, {});
        m_target->inspect_dom_node(node, WebView::DOMNodeProperties::Type::ComputedStyle, {});
    }
    void refresh()
    {
        if (m_elements && m_target && !m_tree_pending) {
            m_tree_pending = true;
            m_target->inspect_dom_tree();
        }
    }
    using SourceId = Web::HTML::ScriptRegistryIdentifier;
    using Completion = WebView::ViewImplementation::DerpBirdCompletion;
    void message(StringView level, String text)
    {
        JsonObject row;
        row.set("level"sv, level);
        row.set("text"sv, move(text));
        if (m_messages.size() >= 2000) m_messages.remove(0);
        m_messages.append(row);
        JsonArray delta;
        delta.must_append(move(row));
        JsonObject packet;
        packet.set("messages"sv, move(delta));
        publish(move(packet));
    }
    void evaluate(JsonObject const& data, Completion done)
    {
        if (!m_attached || m_evaluating) { done(Error::from_errno(EBUSY)); return; }
        auto expression = data.get_string("expression"sv);
        if (!expression.has_value() || expression->bytes().size() > 65536) { done(Error::from_errno(EINVAL)); return; }
        m_evaluation = move(done);
        m_evaluating = true;
        m_evaluation_timeout->start();
        m_target->js_console_input(*expression);
    }
    void finish_evaluation(ErrorOr<JsonValue> value)
    {
        m_evaluation_timeout->stop();
        auto done = move(m_evaluation);
        if (done) done(move(value));
    }
    void observe_console()
    {
        m_target->on_console_message = [this](WebView::ConsoleOutput output) {
            output.output.visit([this](WebView::ConsoleLog const& log) {
                StringBuilder text;
                for (auto const& argument : log.arguments) {
                    if (!text.is_empty()) text.append(' ');
                    text.append(argument.is_string() ? argument.as_string() : argument.serialized());
                }
                message(log.level == WebView::ConsoleLogLevel::Error ? "error"sv :
                    log.level == WebView::ConsoleLogLevel::Warn ? "warning"sv : "info"sv, MUST(text.to_string()));
            }, [this](WebView::ConsoleError const& error) {
                message("error"sv, MUST(String::formatted("{}: {}", error.name, error.message)));
            }, [this](WebView::ConsoleTrace const& trace) {
                message("info"sv, trace.label);
            }, [](WebView::ConsoleGroupEnd const&) {});
        };
        m_target->on_received_js_console_result = [this](WebView::DebuggerValue value) {
            m_evaluating = false;
            if (!m_evaluation) return;
            using Type = WebView::DebuggerValueType;
            String text;
            switch (value.type) {
            case Type::Undefined: text = "undefined"_string; break;
            case Type::Null: text = "null"_string; break;
            case Type::Boolean: text = value.boolean_value ? "true"_string : "false"_string; break;
            case Type::Number: text = String::number(value.number_value); break;
            case Type::Object: text = MUST(String::formatted("{} {}", value.object_class, value.grip_fields.serialized())); break;
            default: text = value.text.to_utf8(); break;
            }
            finish_evaluation(JsonValue(move(text)));
        };
    }
    static JsonObject headers(Vector<HTTP::Header> const& list)
    {
        JsonObject result;
        for (auto const& header : list) {
            auto name = String::from_utf8_with_replacement_character(header.name, String::WithBOMHandling::No).to_ascii_lowercase();
            StringBuilder value;
            if (auto previous = result.get_string(name); previous.has_value()) {
                value.append(*previous);
                value.append('\n');
            }
            for (u8 byte : header.value.bytes()) value.append_code_point(byte);
            result.set(move(name), MUST(value.to_string()));
        }
        return result;
    }
    void publish_request(JsonObject const& row)
    {
        JsonArray delta;
        delta.must_append(row);
        JsonObject update;
        update.set("requests"sv, move(delta));
        publish(move(update));
    }
    void observe_network()
    {
        m_target->on_network_request_started = [this](u64 id, URL::URL const& url, ByteString const& method,
            auto const& request_headers, ByteBuffer body, Optional<String> initiator, String, bool navigation, auto) {
            if (m_requests.size() >= 10000) {
                if (!m_capture_full) message("warning"sv, "Network capture reached 10,000 requests. Clear the log to continue."_string);
                m_capture_full = true;
                return;
            }
            auto kind = initiator.value_or(String {});
            JsonObject row;
            row.set("id"sv, String::number(id));
            row.set("url"sv, url.serialize());
            row.set("method"sv, String::from_utf8_with_replacement_character(method, String::WithBOMHandling::No));
            row.set("type"sv, navigation ? "Doc"sv : kind.is_one_of("fetch"sv, "xmlhttprequest"sv) ? "Fetch/XHR"sv : "Other"sv);
            row.set("initiator"sv, move(kind));
            row.set("status"sv, 0);
            row.set("bytes"sv, 0);
            row.set("duration"sv, 0);
            row.set("start"sv, (MonotonicTime::now() - m_started).to_milliseconds());
            row.set("headers"sv, JsonObject {});
            row.set("requestHeaders"sv, headers(request_headers));
            row.set("payload"sv, body.size() <= MiB ? String::from_utf8_with_replacement_character(StringView(body.bytes()), String::WithBOMHandling::No)
                : "Request payload exceeds 1 MiB capture limit"_string);
            row.set("complete"sv, false);
            m_requests.set(id, move(row));
            publish_request(m_requests.find(id)->value);
        };
        m_target->on_network_response_headers_received = [this](u64 id, u32 status, auto const&, auto const& list, auto) {
            auto entry = m_requests.find(id);
            if (entry == m_requests.end()) return;
            auto& row = entry->value;
            auto values = headers(list);
            auto mime = values.get_string("content-type"sv).value_or(String {}).to_ascii_lowercase();
            if (row.get_string("type"sv) == "Other"sv) {
                if (mime.contains("javascript"sv)) row.set("type"sv, "JS"sv);
                else if (mime.contains("css"sv)) row.set("type"sv, "CSS"sv);
                else if (mime.bytes_as_string_view().starts_with("image/"sv)) row.set("type"sv, "Img"sv);
                else if (mime.contains("font"sv)) row.set("type"sv, "Font"sv);
            }
            row.set("headers"sv, move(values));
            row.set("status"sv, status);
            publish_request(row);
        };
        m_target->on_network_response_body_received = [this](u64 id, ByteBuffer bytes) {
            if (!m_requests.contains(id)) return;
            if (m_text_id == id) { m_text_id.clear(); m_response_text = {}; }
            if (auto previous = m_bodies.take(id); previous.has_value()) m_body_bytes -= previous->size();
            if (bytes.size() > 8 * MiB || bytes.size() > 64 * MiB - m_body_bytes) {
                m_unavailable.set(id);
                return;
            }
            m_body_bytes += bytes.size();
            m_bodies.set(id, move(bytes));
        };
        m_target->on_network_request_finished = [this](u64 id, u64 size, Requests::RequestTimingInfo const& timing, auto const& error) {
            auto entry = m_requests.find(id);
            if (entry == m_requests.end()) return;
            auto& row = entry->value;
            row.set("complete"sv, true);
            row.set("bytes"sv, size);
            auto elapsed = (MonotonicTime::now() - m_started).to_milliseconds() - row.get_integer<i64>("start"sv).value_or(0);
            row.set("duration"sv, timing.response_end_microseconds > timing.request_start_microseconds
                ? (timing.response_end_microseconds - timing.request_start_microseconds) / 1000.0 : static_cast<double>(elapsed));
            if (error.has_value()) { row.set("failed"sv, true); m_unavailable.set(id); }
            publish_request(row);
        };
    }
    ErrorOr<JsonValue> response_body(JsonObject const& data)
    {
        auto id = data.get_string("id"sv).value_or(String {}).to_number<u64>();
        if (!id.has_value()) return Error::from_errno(EINVAL);
        auto entry = m_requests.find(*id);
        if (entry == m_requests.end() || entry->value.get_bool("complete"sv) != true) return Error::from_errno(EAGAIN);
        if (m_unavailable.contains(*id)) return Error::from_errno(ENODATA);
        auto body = m_bodies.find(*id);

        auto content_type = entry->value.get_object("headers"sv)->get_string("content-type"sv).value_or(String {});
        auto mime = content_type.bytes_as_string_view().split_view(';');
        if (body != m_bodies.end() && !mime.is_empty() && mime[0].starts_with("image/"sv)) {
            JsonObject image;
            image.set("encoding"sv, "base64"sv);
            image.set("mimeType"sv, mime[0].trim_whitespace());
            image.set("bytes"sv, body->value.size());
            image.set("data"sv, TRY(encode_base64(body->value.bytes())));
            return JsonValue(move(image));
        }
        if (m_text_id != id) {
            String text;
            if (body != m_bodies.end())
                text = String::from_utf8_with_replacement_character(StringView { body->value.bytes() });
            m_response_text = Utf16String::from_utf8(text);
            m_text_id = id;
        }
        auto text = m_response_text.utf16_view();
        if (!data.has("offset"sv)) return JsonValue(TRY(text.to_utf8()));
        auto offset = data.get_integer<size_t>("offset"sv);
        auto length = text.length_in_code_units();
        if (!offset.has_value() || *offset > length) return Error::from_errno(EINVAL);
        auto is_trailing_surrogate = [&](size_t index) {
            auto unit = text.code_unit_at(index);
            return unit >= 0xdc00 && unit <= 0xdfff;
        };
        if (*offset < length && is_trailing_surrogate(*offset)) return Error::from_errno(EINVAL);
        auto end = *offset + min(length - *offset, static_cast<size_t>(MiB));
        if (end < length && is_trailing_surrogate(end)) --end;
        JsonObject chunk;
        chunk.set("text"sv, TRY(text.substring_view(*offset, end - *offset).to_utf8()));
        chunk.set("complete"sv, end == length);
        return JsonValue(move(chunk));
    }
    bool add_source(Web::HTML::ScriptRegistryDescription const& source)
    {
        auto key = MUST(String::formatted("{}:{}", source.id.document_id.value(), source.id.script_id));
        if (m_source_ids.size() >= 5000 || m_source_ids.contains(key)) return false;
        m_source_ids.set(key, source.id);
        auto name = source.url.has_value() ? source.url->serialize() : source.display_url.to_utf8();
        JsonObject item;
        item.set("id"sv, move(key));
        item.set("name"sv, name.is_empty() ? "(inline script)"_string : move(name));
        item.set("text"sv, ""sv);
        m_sources.must_append(move(item));
        return true;
    }
    void publish_sources()
    {
        JsonObject update;
        update.set("sources"sv, m_sources);
        publish(move(update));
    }
    void refresh_sources()
    {
        if (m_listing_sources) return;
        m_listing_sources = true;
        m_target->retrieve_devtools_sources([weak = make_weak_ptr(), generation = m_generation](auto result) {
            if (!weak || weak->m_generation != generation) return;
            weak->m_listing_sources = false;
            if (result.is_error()) return;
            bool changed = false;
            for (auto const& source : result.value()) changed |= weak->add_source(source);
            if (changed) weak->publish_sources();
        });
    }
    void read_source(JsonObject const& data, Completion done)
    {
        auto key = data.get_string("id"sv);
        if (!key.has_value()) { done(Error::from_errno(EINVAL)); return; }
        auto id = m_source_ids.get(*key);
        if (!m_attached || !id.has_value()) { done(Error::from_errno(ENOENT)); return; }
        if (m_target->on_received_devtools_source.contains(*id)) { done(Error::from_errno(EBUSY)); return; }
        m_source_reads.set(*id, move(done));
        m_target->on_received_devtools_source.set(*id, [weak = make_weak_ptr(), id = *id](auto source) {
            if (!weak) return;
            auto done = weak->m_source_reads.take(id);
            if (!done.has_value()) return;
            if (!weak->trusted() || !source.has_value()) (*done)(Error::from_errno(ENOENT));
            else (*done)(JsonValue(source->text.to_utf8()));
        });
        m_target->request_devtools_source(*id);
    }
    void cancel_source_reads()
    {
        auto pending = move(m_source_reads);
        for (auto& entry : pending) {
            if (m_target) m_target->on_received_devtools_source.remove(entry.key);
            entry.value(Error::from_errno(ECANCELED));
        }
    }
    ErrorOr<void> start()
    {
        if (m_attached) return {};
        if (m_profile && m_profile->inspector_dock() != m_dock) {
            if (!m_chrome || !m_chrome->configure_inspector
                || !m_chrome->configure_inspector(m_tab, m_tools, m_profile->inspector_dock()))
                return Error::from_errno(EAGAIN);
            m_dock = m_profile->inspector_dock();
        }
        if (m_target->on_received_dom_tree || m_target->on_received_dom_node_properties || m_target->on_dom_mutation_received || m_target->on_devtools_source_available
            || m_target->on_console_message || m_target->on_received_js_console_result
            || m_target->on_network_request_started || m_target->on_network_response_headers_received
            || m_target->on_network_response_body_received || m_target->on_network_request_finished)
            return Error::from_errno(EBUSY);
        m_target->on_received_dom_tree = [this](JsonObject dom) {
            m_tree_pending = false;
            m_dom = move(dom);
            JsonObject update;
            update.set("dom"sv, m_dom);
            publish(move(update));
        };
        m_target->on_dom_mutation_received = [this](auto) { refresh(); };
        m_target->on_received_dom_node_properties = [this](WebView::DOMNodeProperties properties) {
            if (properties.type != WebView::DOMNodeProperties::Type::ComputedStyle) return;
            JsonObject update;
            update.set("styles"sv, properties.properties);
            update.set("nodeId"sv, m_requested_node);
            publish(move(update));
            m_requested_node = {};
            if (m_next_node.has_value()) inspect_node(m_next_node.release_value());
        };
        observe_console();
        observe_network();
        m_target->on_devtools_source_available = [this](auto source) {
            if (add_source(source)) publish_sources();
        };
        WebView::ViewImplementation::NavigationListener navigation;
        navigation.on_load_start = [this](auto const&) {
            ++m_generation;
            stop_picker(true);
            m_next_node.clear();
            finish_evaluation(Error::from_errno(ECANCELED));
            m_evaluating = false;
            cancel_source_reads();
            m_source_ids.clear();
            m_sources = {};
            m_listing_sources = false;
            m_tree_pending = false;
            m_dom = {};
            m_requested_node = {};
            JsonObject update;
            update.set("dom"sv, m_dom);
            update.set("styles"sv, JsonObject {});
            update.set("sources"sv, m_sources);
            update.set("nodeId"sv, ""sv);
            publish(move(update));
        };
        navigation.on_load_finish = [this](auto const&) { refresh(); refresh_sources(); };
        m_navigation = m_target->add_navigation_listener(move(navigation));
        m_attached = true;
        m_target->did_connect_devtools_client();
        m_target->start_sending_console_output(true, true);
        m_target->set_listen_for_dom_mutations(m_elements);
        return {};
    }
    ErrorOr<JsonValue> request(JsonObject const& data)
    {
        auto type = data.get_string("type"sv);
        if (type == "devtools.bootstrap"sv || type == "devtools.snapshot"sv) {
            TRY(start());
            refresh();
            refresh_sources();
            JsonObject state;
            state.set("dom"sv, m_dom);
            state.set("sources"sv, m_sources);
            JsonArray messages;
            for (auto const& row : m_messages) messages.must_append(row);
            state.set("messages"sv, move(messages));
            JsonArray requests;
            for (auto const& entry : m_requests) requests.must_append(entry.value);
            state.set("requests"sv, move(requests));
            state.set("dock"sv, m_dock);
            state.set("picking"sv, m_picking);
            return JsonValue(move(state));
        }
        if (!m_attached) return Error::from_errno(EINVAL);
        if (type == "devtools.pick"sv) return toggle_picker();
        if (type == "devtools.clearHighlight"sv) {
            m_target->clear_highlighted_dom_node();
            return JsonValue {};
        }
        if (type == "devtools.response"sv) return response_body(data);
        if (type == "devtools.clear"sv) {
            m_requests.clear();
            m_bodies.clear();
            m_text_id.clear();
            m_response_text = {};
            m_unavailable.clear();
            m_body_bytes = 0;
            m_capture_full = false;
            return JsonValue {};
        }
        if (type == "devtools.panel"sv) {
            auto panel = data.get_string("panel"sv);
            if (!panel.has_value() || !panel->is_one_of("Elements"sv, "Console"sv, "Network"sv, "Sources"sv)) return Error::from_errno(EINVAL);
            m_elements = *panel == "Elements"sv;
            m_target->set_listen_for_dom_mutations(m_elements);
            refresh();
        } else if (type == "devtools.refresh"sv) {
            refresh();
            refresh_sources();
        } else if (type == "devtools.select"sv) {
            auto node = data.get_string("id"sv);
            auto number = node.has_value() ? node->to_number<i64>() : Optional<i64> {};
            if (!number.has_value() || *number <= 0) return Error::from_errno(EINVAL);
            inspect_node(Web::UniqueNodeID { *number });
        } else if (type == "devtools.dock"sv || type == "devtools.dismiss"sv) {
            auto dock = type == "devtools.dismiss"sv ? "dismiss"_string : data.get_string("position"sv).value_or(String {});
            if (!m_chrome || !m_chrome->configure_inspector || !m_chrome->configure_inspector(m_tab, m_tools, dock))
                return Error::from_errno(EINVAL);
            if (dock != "dismiss"sv) {
                if (m_profile) {
                    auto saved = m_profile->save_inspector_dock(dock);
                    if (saved.is_error()) {
                        m_chrome->configure_inspector(m_tab, m_tools, m_dock);
                        return saved.release_error();
                    }
                }
                m_dock = move(dock);
                JsonObject update;
                update.set("dock"sv, m_dock);
                publish(move(update));
            }
        } else return Error::from_errno(ENOTSUP);
        return JsonValue {};
    }
    NativeBrowserView& m_ui;
    WeakPtr<WebView::ViewImplementation> m_target;
    WeakPtr<NativeBrowserView> m_chrome;
    u64 m_tab;
    u64 m_tools;
    RefPtr<NativeStorageProfile> m_profile;
    u64 m_navigation {};
    NonnullRefPtr<Core::Timer> m_evaluation_timeout;
    Completion m_evaluation;
    bool m_evaluating { false };
    Vector<JsonObject> m_messages;
    MonotonicTime m_started { MonotonicTime::now() };
    HashMap<u64, JsonObject> m_requests;
    HashMap<u64, ByteBuffer> m_bodies;
    HashTable<u64> m_unavailable;
    Optional<u64> m_text_id;
    Utf16String m_response_text;
    size_t m_body_bytes {};
    bool m_capture_full { false };
    u64 m_generation {};
    bool m_listing_sources { false };
    HashMap<String, SourceId> m_source_ids;
    HashMap<SourceId, Completion> m_source_reads;
    JsonArray m_sources;
    JsonObject m_dom;
    bool m_picking { false };
    Optional<Web::UniqueNodeID> m_next_node;
    String m_requested_node;
    String m_dock { "right"_string };
    bool m_elements { true };
    bool m_attached { false };
    bool m_tree_pending { false };
};
}
