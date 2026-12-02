// SPDX-License-Identifier: MIT
#pragma once
#include "NativeBrowserViews.h"
#include <AK/Random.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <LibWeb/Page/DerpBirdScriptRegistry.h>
#include <LibWeb/Page/DerpBirdValueProtocol.h>
#include <LibWebView/CanonicalDocument.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/WebContentClient.h>
#include <LibWebView/WebContentPage.h>

namespace AluminOS {
class DerpBirdValues : public Weakable<DerpBirdValues> {
    using Protocol = Web::DerpBirdValueProtocol;
    using Store = WebView::DerpBirdValueStore;
    using Method = Protocol::Method;
    using Completion = Function<void(ErrorOr<ByteBuffer>)>;
    struct MenuCommand {
        String public_id;
        String group;
        JsonObject description;
        bool clicked_frame;
    };
    struct Grant {
        WeakPtr<WebView::CanonicalDocument> document;
        WeakPtr<WebView::WebContentClient> client;
        u64 connection;
        Web::PageId page;
        u64 profile;
        String script;
        String configuration;
        HashMap<String, MenuCommand> commands;
        Vector<JsonObject> events;
        Completion pending;
        RefPtr<Core::Timer> timer;
    };
public:
    Function<void()> menu_changed;
    ErrorOr<void> replace(JsonValue const& snapshot)
    {
        Web::DerpBirdScriptRegistry validated;
        TRY(validated.replace(snapshot));
        TRY(m_registry.replace(Web::derpbird_scripts_for_context(snapshot, false)));
        revoke([&](auto const&, Grant const& grant) {
            auto* script = definition(grant.script);
            return !grant.document || !script || !script->enabled || script->grant_none || script->configuration != grant.configuration;
        });
        return {};
    }

    ErrorOr<ByteBuffer> request(NativeBrowserViews& views, WebView::WebContentPage& page,
        WebView::CanonicalDocument& document, ReadonlyBytes payload, Completion& complete)
    {
        auto* tab = views.browser_tab(page.view().page().id());
        if (!tab || &tab->traversable() != &page.traversable() || page.client().session().is_private() == WebView::IsPrivate::Yes)
            return Error::from_errno(EPERM);
        auto profile = tab->browser_tab_profile;
        if (!profile || !profile->values()) return Error::from_errno(ENOENT);
        Optional<bool> top;
        page.traversable().for_each_in_inclusive_subtree([&](WebView::CanonicalNavigable const& nav) {
            if (&nav.active_document() != &document) return IterationDecision::Continue;
            top = nav.is_top_level_traversable();
            return IterationDecision::Break;
        });
        if (!top.has_value()) return Error::from_errno(EPERM);
        auto input = TRY(Protocol::decode_request(payload));
        auto connection = page.client().child_id();
        if (input.method == Method::Open) {
            auto* script = definition(input.identity);
            Web::DerpBirdScriptMatchBudget budget;
            if (!script || !script->enabled || script->grant_none || !script->runs_in(false)
                || script->url_policy.evaluate(document.creation_url(), *top, script->file_access_granted, budget) != Web::DerpBirdScriptEligibility::Allowed)
                return Error::from_errno(EPERM);
            revoke([](auto const&, Grant const& grant) { return !grant.document; });
            if (m_grants.size() >= 4096) return Error::from_errno(ENOSPC);
            auto document_id = document.id();
            document.on_derpbird_values_revoke = [weak = make_weak_ptr(), connection, page_id = page.id(), document_id, client = page.client().make_weak_ptr<WebView::WebContentClient>()] {
                if (client) client->cancel_derpbird_value_events(page_id, document_id);
                if (weak) weak->revoke([&](auto const&, Grant const& grant) {
                    return !grant.document || (grant.connection == connection && grant.page == page_id && grant.document->id() == document_id);
                });
            };
            page.client().on_derpbird_values_close = [weak = make_weak_ptr(), connection] {
                if (weak) weak->revoke([&](auto const&, Grant const& grant) { return grant.connection == connection; });
            };
            auto token = generate_random_uuid();
            m_grants.set(token, Grant { document.make_weak_ptr(), page.client().make_weak_ptr<WebView::WebContentClient>(), connection, page.id(), profile->id(), script->id, script->configuration });
            return Protocol::encode({ Protocol::Kind::Token, move(token), {}, {}, 0 });
        }
        auto it = m_grants.find(input.identity);
        if (it == m_grants.end()) return Error::from_errno(EPERM);
        auto const& grant = it->value;
        if (grant.document.ptr() != &document || grant.connection != connection || grant.page != page.id() || grant.profile != profile->id())
            return Error::from_errno(EPERM);
        auto* script = definition(grant.script);
        auto required = permission(input.method, input.asynchronous);
        if (input.method == Method::MenuWait && script && script->grants.contains_slow("GM.registerMenuCommand"sv))
            required = "GM.registerMenuCommand"sv;
        if (!script || !script->enabled || script->configuration != grant.configuration || required.is_empty()
            || !script->grants.contains_slow(required)) return Error::from_errno(EPERM);
        if (input.method == Method::MenuWait) {
            if (grant.pending) return Error::from_errno(EBUSY);
            if (grant.commands.is_empty() || !grant.events.is_empty()) return menu_events(it->value);
            auto token = input.identity;
            it->value.timer = Core::Timer::create_single_shot(AK::Duration::from_seconds(20), [weak = make_weak_ptr(), token] {
                if (weak) weak->flush_menu(token);
            });
            it->value.pending = move(complete);
            it->value.timer->start();
            return ByteBuffer {};
        }
        if (input.method == Method::MenuRegister || input.method == Method::MenuRegisterLegacy
            || input.method == Method::MenuRemove || input.method == Method::MenuRemoveLegacy)
            return change_menu(it->value, *script, input);
        if (input.method == Method::Subscribe || input.method == Method::Unsubscribe)
            return listen(input);
        return execute(*profile->values(), grant, move(input));
    }
    JsonArray menu_commands(WebView::WebContentPage const& page) const
    {
        JsonArray result;
        HashTable<String> groups;
        for (auto const& entry : m_grants) {
            for (auto const& item : entry.value.commands) {
                if (!visible(page, entry.value, item.value) || groups.contains(item.value.group)) continue;
                groups.set(item.value.group);
                result.must_append(item.value.description);
            }
        }
        return result;
    }
    ErrorOr<void> invoke_menu(WebView::WebContentPage const& page, String const& id, JsonObject const& input)
    {
        JsonObject event;
        for (auto flag : { "keyboard"sv, "ctrlKey"sv, "altKey"sv, "shiftKey"sv, "metaKey"sv }) {
            auto value = input.get_bool(flag);
            if (!value.has_value()) return Error::from_errno(EINVAL);
            event.set(flag, *value);
        }
        auto key = input.get_string("key"sv);
        if (!key.has_value() || key->bytes().size() > 64) return Error::from_errno(EINVAL);
        event.set("key"sv, *key);
        Optional<String> group;
        for (auto const& entry : m_grants)
            for (auto const& item : entry.value.commands)
                if (item.value.public_id == id && visible(page, entry.value, item.value)) group = item.value.group;
        if (!group.has_value()) return Error::from_errno(ENOENT);
        Vector<String> ready;
        for (auto& entry : m_grants) {
            size_t count = 0;
            for (auto const& item : entry.value.commands)
                if (item.value.group == *group && visible(page, entry.value, item.value)) ++count;
            if (!count) continue;
            if (entry.value.events.size() + count > 16) return Error::from_errno(ENOSPC);
            TRY(entry.value.events.try_ensure_capacity(entry.value.events.size() + count));
            TRY(ready.try_append(entry.key));
        }
        for (auto const& token : ready) {
            auto& owner = m_grants.find(token)->value;
            for (auto const& item : owner.commands) {
                if (item.value.group != *group || !visible(page, owner, item.value)) continue;
                auto notification = event;
                notification.set("id"sv, item.key);
                owner.events.append(move(notification));
            }
        }
        for (auto const& token : ready) flush_menu(token);
        return {};
    }
private:
    bool m_menu_update_pending { false };
    void schedule_menu_update()
    {
        if (m_menu_update_pending) return;
        m_menu_update_pending = true;
        Core::deferred_invoke([weak = make_weak_ptr()] {
            if (!weak) return;
            weak->m_menu_update_pending = false;
            if (weak->menu_changed) weak->menu_changed();
        });
    }
    template<typename Predicate>
    void revoke(Predicate predicate)
    {
        auto removed = m_grants.take_all_matching(predicate);
        if (removed.is_empty()) return;
        m_listeners.remove_all_matching([&](auto, Listener const& listener) { return !m_grants.contains(listener.token); });
        for (auto& entry : removed) {
            if (!entry.value.commands.is_empty()) schedule_menu_update();
            if (entry.value.timer) entry.value.timer->stop();
        }
        for (auto& entry : removed) {
            if (entry.value.pending) entry.value.pending(Error::from_errno(ECANCELED));
        }
    }
    static bool visible(WebView::WebContentPage const& page, Grant const& grant, MenuCommand const& command)
    {
        auto* source = grant.client ? grant.client->page(grant.page) : nullptr;
        if (!source || !source->is_open() || !grant.document || &source->traversable() != &page.traversable()) return false;
        if (command.clicked_frame) return &page.traversable().active_document() == grant.document.ptr();
        bool active = false;
        source->traversable().for_each_in_inclusive_subtree([&](WebView::CanonicalNavigable const& nav) {
            active = &nav.active_document() == grant.document.ptr();
            return active ? IterationDecision::Break : IterationDecision::Continue;
        });
        return active;
    }
    Web::DerpBirdScriptDefinition const* definition(String const& id) const
    {
        for (auto const& script : m_registry.definitions()) {
            if (script.id == id) return &script;
        }
        return nullptr;
    }
    static StringView permission(Method method, bool async)
    {
        switch (method) {
        case Method::MenuRegister: return "GM.registerMenuCommand"sv;
        case Method::MenuWait:
        case Method::MenuRegisterLegacy: return "GM_registerMenuCommand"sv;
        case Method::MenuRemove: return "GM.unregisterMenuCommand"sv;
        case Method::MenuRemoveLegacy: return "GM_unregisterMenuCommand"sv;
        case Method::Subscribe: return async ? "GM.addValueChangeListener"sv : "GM_addValueChangeListener"sv;
        case Method::Unsubscribe: return async ? "GM.removeValueChangeListener"sv : "GM_removeValueChangeListener"sv;
        case Method::Get: return async ? "GM.getValue"sv : "GM_getValue"sv;
        case Method::List: return async ? "GM.listValues"sv : "GM_listValues"sv;
        case Method::GetMany: return async ? "GM.getValues"sv : "GM_getValues"sv;
        case Method::Set: return async ? "GM.setValue"sv : "GM_setValue"sv;
        case Method::SetMany: return async ? "GM.setValues"sv : "GM_setValues"sv;
        case Method::Delete: return async ? "GM.deleteValue"sv : "GM_deleteValue"sv;
        case Method::DeleteMany: return async ? "GM.deleteValues"sv : "GM_deleteValues"sv;
        default: return {};
        }
    }
    static ErrorOr<ByteBuffer> menu_events(Grant& grant)
    {
        JsonArray events;
        for (auto const& event : grant.events) TRY(events.append(event));
        auto json = events.serialized();
        auto reply = TRY(Protocol::encode({ Protocol::Kind::Network, {}, TRY(ByteBuffer::copy(json.bytes())), {}, 0 }));
        grant.events.clear();
        return reply;
    }
    void flush_menu(String const& token)
    {
        auto it = m_grants.find(token);
        if (it == m_grants.end() || !it->value.pending) return;
        auto& grant = it->value;
        auto timer = move(grant.timer);
        timer->stop();
        auto complete = move(grant.pending);
        complete(menu_events(grant));
    }
    ErrorOr<ByteBuffer> change_menu(Grant& grant, Web::DerpBirdScriptDefinition const& script, Protocol::Request const& input)
    {
        if (input.method == Method::MenuRemove || input.method == Method::MenuRemoveLegacy) {
            grant.commands.remove(input.key);
            if (grant.commands.is_empty()) flush_menu(input.identity);
        } else {
            auto parsed = TRY(JsonValue::from_string(input.updates[0].value->bytes()));
            if (!parsed.is_object()) return Error::from_errno(EINVAL);
            auto const& options = parsed.as_object();
            auto label = options.get_string("name"sv);
            auto title = options.get_string("title"sv);
            auto key = options.get_string("accessKey"sv);
            auto close = options.get_bool("autoClose"sv);
            auto frame = options.get_bool("clickedFrame"sv);
            if (!label.has_value() || label->is_empty() || label->bytes().size() > 512 || !title.has_value() || title->bytes().size() > 1024
                || !key.has_value() || key->bytes().size() > 16 || !close.has_value() || (options.has("clickedFrame"sv) && !frame.has_value()))
                return Error::from_errno(EINVAL);
            auto old = grant.commands.find(input.key);
            if (old == grant.commands.end()) {
                size_t total = 0;
                for (auto const& item : m_grants) total += item.value.commands.size();
                if (grant.commands.size() >= 64 || total >= 256) return Error::from_errno(ENOSPC);
            }
            auto id = old == grant.commands.end() ? generate_random_uuid() : old->value.public_id;
            JsonObject description;
            description.set("id"sv, id);
            description.set("script"sv, script.name);
            description.set("label"sv, *label);
            description.set("title"sv, *title);
            description.set("accessKey"sv, *key);
            description.set("autoClose"sv, *close);
            JsonArray group;
            for (auto const& part : { script.id, *label, *title, *key }) group.must_append(part);
            group.must_append(frame.value_or(false));
            group.must_append(*close);
            grant.commands.set(input.key, { move(id), group.serialized(), move(description), frame.value_or(false) });
        }
        schedule_menu_update();
        return Protocol::encode({ Protocol::Kind::Revision, {}, {}, {}, 0 });
    }
    struct Listener { String token; String key; };
    ErrorOr<ByteBuffer> listen(Protocol::Request const& input)
    {
        m_listeners.remove_all_matching([&](auto, Listener const& l) { return !m_grants.contains(l.token); });
        Protocol::Response reply { Protocol::Kind::Revision, {}, {}, {}, 0 };
        if (input.method == Method::Unsubscribe) {
            auto id = Protocol::subscription_id(input.key);
            if (!id.has_value()) return Error::from_errno(EINVAL);
            auto it = m_listeners.find(*id);
            if (it != m_listeners.end()) {
                if (it->value.token != input.identity) return Error::from_errno(EPERM);
                m_listeners.remove(*id);
            }
            return Protocol::encode(reply);
        }
        size_t count = 0;
        for (auto const& listener : m_listeners) count += listener.value.token == input.identity;
        if (m_listeners.size() >= 4096 || count >= 128 || input.key.bytes().size() > 1024
            || m_next_listener == NumericLimits<u64>::max()) return Error::from_errno(ENOSPC);
        reply.kind = Protocol::Kind::Subscription;
        reply.token = String::number(m_next_listener);
        auto bytes = TRY(Protocol::encode(reply));
        m_listeners.set(m_next_listener++, { input.identity, input.key });
        return bytes;
    }
    ErrorOr<i64> write(Store& store, Grant const& writer, String const& origin, ReadonlySpan<Store::Update> updates)
    {
        struct Delivery {
            u64 id;
            String token;
            String key;
            NonnullRefPtr<WebView::DerpBirdValueEvents::Reservation> reservation;
        };
        Vector<Delivery> deliveries;
        for (auto const& listener : m_listeners) {
            auto found = m_grants.find(listener.value.token);
            if (found == m_grants.end()) continue;
            auto const& recipient = found->value;
            if (!recipient.client || !recipient.document || recipient.script != writer.script || recipient.profile != writer.profile) continue;
            for (auto const& update : updates) {
                if (update.key != listener.value.key) continue;
                auto bytes = Store::max_value_bytes + 4096 + (update.value.has_value() ? update.value->size() : 0);
                auto reservation = TRY(recipient.client->reserve_derpbird_value_event(recipient.page, recipient.document->id(), bytes));
                TRY(deliveries.try_append({listener.key, listener.value.token, update.key, move(reservation)}));
            }
        }
        if (deliveries.is_empty()) return store.apply(writer.script, updates);
        auto commit = TRY(store.apply_with_changes(writer.script, updates));
        for (auto& delivery : deliveries) {
            for (auto const& change : commit.changes) {
                if (change.key != delivery.key) continue;
                auto packet = MUST(Protocol::encode_event(delivery.token, delivery.id, commit.revision, change.key,
                    origin != delivery.token, change.old_value.has_value() ? Optional<ReadonlyBytes>{change.old_value->bytes()} : Optional<ReadonlyBytes>{},
                    change.new_value.has_value() ? Optional<ReadonlyBytes>{change.new_value->bytes()} : Optional<ReadonlyBytes>{}));
                auto sent = delivery.reservation->enqueue(move(packet), [weak = make_weak_ptr(), id = delivery.id](auto result) {
                    if (weak && result.is_error()) weak->m_listeners.remove(id);
                });
                if (sent.is_error()) m_listeners.remove(delivery.id);
            }
        }
        return commit.revision;
    }
    ErrorOr<ByteBuffer> execute(Store& store, Grant const& grant, Protocol::Request input)
    {
        auto const& script = grant.script;
        Protocol::Response response { Protocol::Kind::Revision, {}, {}, {}, 0 };
        if (input.method == Method::Get) {
            if (!input.updates.is_empty()) return Error::from_errno(EINVAL);
            response.kind = Protocol::Kind::Value;
            response.value = TRY(store.get(script, input.key));
        } else if (input.method == Method::List) {
            if (!input.updates.is_empty() || !input.key.is_empty()) return Error::from_errno(EINVAL);
            response.kind = Protocol::Kind::Keys;
            auto keys = TRY(store.keys(script));
            for (auto& key : keys) TRY(response.entries.try_append({ move(key), {} }));
        } else {
            if (!input.key.is_empty()) return Error::from_errno(EINVAL);
            Vector<Store::Update> updates;
            for (auto& update : input.updates) TRY(updates.try_append({ move(update.key), move(update.value) }));
            if (input.method == Method::GetMany) {
                auto selected = updates.is_empty() ? TRY(store.snapshot(script)) : TRY(store.selected(script, updates));
                response.kind = Protocol::Kind::Snapshot;
                response.revision = selected.revision;
                for (auto& value : selected.values) TRY(response.entries.try_append({ move(value.key), move(value.value) }));
            } else {
                bool single = input.method == Method::Set || input.method == Method::Delete;
                bool deleting = input.method == Method::Delete || input.method == Method::DeleteMany;
                if ((single && updates.size() != 1) || updates.size() > 256) return Error::from_errno(EINVAL);
                for (auto const& update : updates) {
                    if (update.value.has_value() == deleting) return Error::from_errno(EINVAL);
                }
                response.revision = TRY(write(store, grant, input.identity, updates));
            }
        }
        return Protocol::encode(response);
    }
    Web::DerpBirdScriptRegistry m_registry;
    HashMap<String, Grant> m_grants;
    HashMap<u64, Listener> m_listeners;
    u64 m_next_listener { 1 };
};
}
