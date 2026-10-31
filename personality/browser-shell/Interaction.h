#pragma once
// UI-only frontend adapted from the pinned NativeView InteractionState.
// All text, clipboard and composition use the existing ONE system service.
#include <LibWeb/Page/Page.h>
#include <LibWeb/HTML/TraversableNavigable.h>
#include <aluminos/browser-v1.h>
#include <aluminos/interaction-v1.h>
#include <AK/ScopeGuard.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/DOM/Position.h>
#include <LibWeb/HTML/FormAssociatedElement.h>
#include <LibWeb/HTML/HTMLInputElement.h>
#include <LibWeb/Painting/PaintableWithLines.h>
#include <LibWeb/Painting/ScrollFrame.h>
#include <LibWeb/Layout/Node.h>
#include <LibWeb/UIEvents/InputEvent.h>
#include <LibWeb/UIEvents/InputTypes.h>
#include <LibWeb/UIEvents/EventNames.h>


namespace AluminOSShell {
class InteractionState {
public:
    explicit InteractionState(Web::PageClient& view) : m_view(view) { }
    void visit_edges(JS::Cell::Visitor& visitor)
    {
        visitor.visit(m_editor);
        for (auto& item : m_undo) visitor.visit(item.editor);
        for (auto& item : m_redo) visitor.visit(item.editor);
    }
    void focus_will_change(Web::DOM::Document& document)
    {
        if (!m_editor || &m_editor->document() != &document) return;
        VERIFY(++m_revision);
        auto old = m_session;
        if (!aluminos_browser_v1_interaction_is_current(old)) {
            m_preedit = {}; m_editor = nullptr; m_session = {}; return;
        }
        auto result = aluminos_browser_v1_interaction_focus(0, 0);
        ScopeGuard cleanup = [&] { release(result.cancelled); };
        VERIFY(result.status == 0 && !result.has_session && valid(result.cancelled));
        for (auto const& edit : ReadonlySpan<AluminosInteractionEdit> { result.cancelled.edits, result.cancelled.count })
            VERIFY(edit.action == ALUMINOS_INTERACTION_CANCEL && same(edit.session, old));
        m_preedit = {}; m_editor = nullptr; m_session = {};
    }
    void selection_or_value_will_change(Web::HTML::FormAssociatedTextControlElement& target)
    {
        if (&target != control()) return;
        VERIFY(++m_revision);
        if (m_preedit.is_empty()) return;
        if (!aluminos_browser_v1_interaction_is_current(m_session)) { m_preedit = {}; return; }
        auto result = aluminos_browser_v1_interaction_cancel(m_session);
        ScopeGuard cleanup = [&] { release(result.edits); };
        VERIFY(result.status == 0 && valid(result.edits));
        for (auto const& edit : ReadonlySpan<AluminosInteractionEdit> { result.edits.edits, result.edits.count })
            VERIFY(edit.action == ALUMINOS_INTERACTION_CANCEL && same(edit.session, m_session));
        m_preedit = {};
    }
    uint32_t set_window_focus(bool active)
    {
        aluminos_browser_v1_assert_owner_thread();
        if (m_busy || !m_view.input_event_queue().is_empty()) return ALUMINOS_INTERACTION_BUSY;
        m_enabled = active;
        return run(active ? Activate : Sync);
    }
    enum Operation { Sync, Activate, Key, Command, Commit, Cancel, Undo, Redo, Snapshot, Blur };
    uint32_t run(Operation op, AluminosInteractionKeyEvent key = {}, uint32_t command = 0, AluminosInteractionFrontendState* output = nullptr)
    {
        aluminos_browser_v1_assert_owner_thread();
        if (m_busy || !m_view.input_event_queue().is_empty()) return ALUMINOS_INTERACTION_BUSY;
        m_busy = true;
        ScopeGuard done = [&] { m_busy = false; };
        auto status = synchronize(op == Blur, op == Activate);
        if (status) return status;
        if (op == Blur) {
            m_undo.clear(); m_redo.clear(); m_anchor_value = {}; m_enabled = false;
            return 0;
        }
        if (op == Sync || op == Activate) return 0;
        if (op == Snapshot) return snapshot(*output);
        if (op == Cancel && !control()) return 0;
        if (!control()) {
            if (!m_enabled) return ALUMINOS_INTERACTION_NO_EDITOR;
            auto document = m_view.page().focused_navigable().active_document();
            return document && document->active_input_events_target() ? ALUMINOS_INTERACTION_UNSUPPORTED_EDITOR : ALUMINOS_INTERACTION_NO_EDITOR;
        }
        if (op == Cancel) return apply(aluminos_browser_v1_interaction_cancel(m_session));
        if (!control()->is_mutable() && op != Command && !(op == Key && key.key == ALUMINOS_INTERACTION_KEY_US && key.us_label == 'c' && (key.modifiers & ALUMINOS_INTERACTION_CONTROL))) return ALUMINOS_INTERACTION_PASSTHROUGH;
        if (op == Command) return clipboard(command);
        if (op == Commit) return apply(aluminos_browser_v1_interaction_commit(m_session));
        if (op == Undo || op == Redo) {
            auto result = apply(aluminos_browser_v1_interaction_cancel(m_session));
            if (result) return result;
            return history(op == Redo);
        }
        auto batch = aluminos_browser_v1_interaction_key(m_session, key);
        bool had_edits = batch.edits.count != 0;
        auto result = apply(batch);
        if (result) return result;
        if (!had_edits && key.pressed && key.key == ALUMINOS_INTERACTION_KEY_US && (key.modifiers & ALUMINOS_INTERACTION_CONTROL) && !(key.modifiers & (ALUMINOS_INTERACTION_ALT | ALUMINOS_INTERACTION_META))) {
            if (key.us_label == 'a' || key.us_label == 'z' || key.us_label == 'y') {
                if (auto cancelled = apply(aluminos_browser_v1_interaction_cancel(m_session)); cancelled) return cancelled;
                if (key.us_label == 'a') { control()->select_all(); return 0; }
                return history(key.us_label == 'y' || (key.modifiers & ALUMINOS_INTERACTION_SHIFT));
            }
        }
        if (!had_edits && (key.modifiers & (ALUMINOS_INTERACTION_CONTROL | ALUMINOS_INTERACTION_ALT | ALUMINOS_INTERACTION_META))) return ALUMINOS_INTERACTION_PASSTHROUGH;
        if (key.key == ALUMINOS_INTERACTION_KEY_ENTER || key.key == ALUMINOS_INTERACTION_KEY_TAB || key.key == ALUMINOS_INTERACTION_KEY_OTHER)
            return ALUMINOS_INTERACTION_PASSTHROUGH;
        return 0;
    }
private:
    struct Transaction {
        GC::Ptr<Web::DOM::Node> editor;
        Utf16String before, after;
        u32 start, end, after_start, after_end;
    };
    Web::HTML::FormAssociatedTextControlElement* control() const
    {
        return m_editor ? as_if<Web::HTML::FormAssociatedTextControlElement>(m_editor.ptr()) : nullptr;
    }
    GC::Ptr<Web::DOM::Node> focused_control() const
    {
        if (!m_view.is_connection_open()) return nullptr;
        auto document = m_view.page().focused_navigable().active_document();
        if (!document || !document->is_fully_active() || &document->page().client() != &m_view) return nullptr;
        auto node = document->focused_area();
        if (!node || !node->is_connected() || &node->document() != document.ptr()) return nullptr;
        if (auto* input = as_if<Web::HTML::HTMLInputElement>(node.ptr()); input && !input->can_have_text_editing_cursor()) return nullptr;
        auto* target = as_if<Web::HTML::FormAssociatedTextControlElement>(node.ptr());
        if (!target || !target->form_associated_element_to_text_node()) return nullptr;
        return node;
    }
    static bool same(AluminosInteractionSession a, AluminosInteractionSession b) { return a.client == b.client && a.generation == b.generation; }
    static void release(AluminosInteractionEdits edits) { if (edits.release) edits.release(edits.owner); }
    static bool valid(AluminosInteractionEdits const& edits) { return edits.count <= 8 && (!edits.count || (edits.edits && edits.release)); }
    uint32_t synchronize(bool blur, bool activate = false)
    {
        auto node = blur || !m_enabled ? GC::Ptr<Web::DOM::Node> {} : focused_control();
        // Only genuine native activation can reacquire an unchanged editor
        // after another system client revoked its token. Edits stay strict.
        if (node != m_editor.ptr() || (activate && node && !aluminos_browser_v1_interaction_is_current(m_session))) {
            // Another system client may already own focus. Never blur it while
            // retiring our stale editor during close/window deactivation.
            if (!node && m_editor && !aluminos_browser_v1_interaction_is_current(m_session)) {
                m_preedit = {}; m_editor = nullptr; m_session = {}; return 0;
            }
            auto old_session = m_session;
            auto client = node ? static_cast<u64>(static_cast<i64>(node->unique_id())) : 0;
            auto result = aluminos_browser_v1_interaction_focus(node ? 1 : 0, client);
            ScopeGuard cleanup = [&] { release(result.cancelled); };
            if (result.status) return result.status;
            if (!valid(result.cancelled) || result.cancelled.count > 1 || result.has_session != (node ? 1u : 0u)) return ALUMINOS_INTERACTION_INVALID_RESULT;
            for (auto const& edit : ReadonlySpan<AluminosInteractionEdit> { result.cancelled.edits, result.cancelled.count }) {
                // Authentic activation may cancel another system client's
                // preedit. Release it without applying it to this editor.
                // Ordinary synchronization still requires our exact old token.
                if (edit.action != ALUMINOS_INTERACTION_CANCEL || (!activate && !same(edit.session, old_session))) return ALUMINOS_INTERACTION_INVALID_RESULT;
                m_preedit = {};
            }
            m_preedit = {};
            m_editor = node;
            m_session = result.session;
            if (node && m_session.client != client) return ALUMINOS_INTERACTION_INVALID_RESULT;
            return 0;
        }
        if (node && !aluminos_browser_v1_interaction_is_current(m_session)) {
            m_preedit = {}; return ALUMINOS_INTERACTION_STALE_SESSION;
        }
        if (!m_preedit.is_empty() && (!control()->is_mutable() || control()->relevant_value() != m_anchor_value || control()->selection_start() != m_anchor_start || control()->selection_end() != m_anchor_end))
            return apply(aluminos_browser_v1_interaction_cancel(m_session));
        return 0;
    }
    static ErrorOr<AluminosInteractionOwnedText> own(Utf16String const& value)
    {
        auto text = TRY(value.utf16_view().to_utf8(AllowLonelySurrogates::No));
        auto* owner = new String(move(text));
        return AluminosInteractionOwnedText { owner->bytes().data(), owner->byte_count(), owner, [](void* p) { delete static_cast<String*>(p); } };
    }
    uint32_t clipboard(uint32_t command)
    {
        auto* target = control();
        if (!target) return ALUMINOS_INTERACTION_NO_EDITOR;
        if (command < ALUMINOS_INTERACTION_COPY || command > ALUMINOS_INTERACTION_PASTE) return ALUMINOS_INTERACTION_INVALID_RESULT;
        if (command != ALUMINOS_INTERACTION_COPY && !target->is_mutable()) return ALUMINOS_INTERACTION_EDIT_REJECTED;
        AluminosInteractionOwnedText selection {};
        if (command != ALUMINOS_INTERACTION_PASTE) {
            auto text = own(target->selected_text_for_stringifier().value_or(Utf16String {}));
            if (text.is_error()) return ALUMINOS_INTERACTION_EDIT_REJECTED;
            selection = text.release_value();
        }
        // This call ALWAYS consumes selection, even on service failure.
        return apply(aluminos_browser_v1_interaction_command(m_session, command, selection), false, command == ALUMINOS_INTERACTION_PASTE);
    }
    uint32_t apply(AluminosInteractionResult result, bool requests = true, bool paste = false)
    {
        ScopeGuard cleanup = [&] { release(result.edits); };
        if (result.status) return result.status;
        if (!valid(result.edits)) return ALUMINOS_INTERACTION_INVALID_RESULT;
        for (auto const& edit : ReadonlySpan<AluminosInteractionEdit> { result.edits.edits, result.edits.count }) {
            if (!same(edit.session, m_session) || !aluminos_browser_v1_interaction_is_current(edit.session) || focused_control() != m_editor.ptr()) return ALUMINOS_INTERACTION_STALE_SESSION;
            if (edit.text_size && !edit.text) return ALUMINOS_INTERACTION_INVALID_RESULT;
            auto text = Utf16String::try_from_utf8({ reinterpret_cast<char const*>(edit.text), edit.text_size });
            if (text.is_error()) return ALUMINOS_INTERACTION_INVALID_RESULT;
            switch (edit.action) {
            case ALUMINOS_INTERACTION_PREEDIT:
                if (!control()->is_mutable()) return ALUMINOS_INTERACTION_EDIT_REJECTED;
                if (m_preedit.is_empty()) {
                    m_anchor_value = control()->relevant_value();
                    m_anchor_start = control()->selection_start(); m_anchor_end = control()->selection_end();
                }
                m_preedit = text.release_value();
                break;
            case ALUMINOS_INTERACTION_CANCEL: m_preedit = {}; break;
            case ALUMINOS_INTERACTION_COMMIT:
                if (!m_preedit.is_empty() && (control()->relevant_value() != m_anchor_value || control()->selection_start() != m_anchor_start || control()->selection_end() != m_anchor_end)) {
                    m_preedit = {}; return ALUMINOS_INTERACTION_EDIT_REJECTED;
                }
                m_preedit = {};
                [[fallthrough]];
            case ALUMINOS_INTERACTION_INSERT_TEXT:
            case ALUMINOS_INTERACTION_BACKSPACE:
            case ALUMINOS_INTERACTION_DELETE_SELECTION: {
                auto status = edit_document(edit.action, text.value(), paste);
                if (status) return status;
                break;
            }
            case ALUMINOS_INTERACTION_CLIPBOARD_REQUEST:
                if (!requests) return ALUMINOS_INTERACTION_INVALID_RESULT;
                if (auto status = clipboard(edit.clipboard_command); status) return status;
                break;
            default: return ALUMINOS_INTERACTION_INVALID_RESULT;
            }
        }
        return 0;
    }
    bool beforeinput(FlyString type, Optional<Utf16String> text, Utf16String const& value, u32 start, u32 end)
    {
        Web::UIEvents::InputEventInit init;
        init.input_type = move(type); init.data = move(text);
        auto revision = m_revision;
        auto event = Web::UIEvents::InputEvent::create_from_platform_event(m_editor->realm(), Web::UIEvents::EventNames::beforeinput, init);
        if (!m_editor->dispatch_event(event)) return false;
        // JS can synchronously move focus/selection or rewrite the control.
        auto* target = control();
        return revision == m_revision && focused_control() == m_editor.ptr() && target && target->is_mutable()
            && target->relevant_value() == value && target->selection_start() == start && target->selection_end() == end
            && aluminos_browser_v1_interaction_is_current(m_session);
    }
    uint32_t edit_document(u32 action, Utf16String const& text, bool paste)
    {
        auto* target = control();
        if (!target || !target->is_mutable()) return ALUMINOS_INTERACTION_EDIT_REJECTED;
        auto before = target->relevant_value();
        auto start = target->selection_start(), end = target->selection_end();
        if (action == ALUMINOS_INTERACTION_DELETE_SELECTION && start == end) return 0;
        bool deletion = action == ALUMINOS_INTERACTION_BACKSPACE || action == ALUMINOS_INTERACTION_DELETE_SELECTION;
        auto type = deletion ? (action == ALUMINOS_INTERACTION_BACKSPACE ? Web::UIEvents::InputTypes::deleteContentBackward : "deleteByCut"_fly_string)
            : (paste ? Web::UIEvents::InputTypes::insertFromPaste : Web::UIEvents::InputTypes::insertText);
        if (!beforeinput(type, deletion ? Optional<Utf16String> {} : text, before, start, end)) return ALUMINOS_INTERACTION_EDIT_REJECTED;
        if (deletion) target->handle_delete(type);
        else target->handle_insert(type, text);
        auto after = target->relevant_value();
        if (before != after) {
            if (m_undo.size() == 64) m_undo.remove(0);
            m_undo.append(Transaction { m_editor, move(before), move(after), start, end, target->selection_start(), target->selection_end() });
            m_redo.clear();
        }
        return 0;
    }
    uint32_t history(bool redo)
    {
        auto& source = redo ? m_redo : m_undo;
        auto& destination = redo ? m_undo : m_redo;
        size_t index = source.size();
        while (index && source[index - 1].editor.ptr() != m_editor.ptr()) --index;
        if (!index) return ALUMINOS_INTERACTION_EDIT_REJECTED;
        auto transaction = source[index - 1];
        auto expected = redo ? transaction.before : transaction.after;
        auto replacement = redo ? transaction.after : transaction.before;
        auto* target = control();
        auto start = target->selection_start(), end = target->selection_end();
        auto type = redo ? "historyRedo"_fly_string : "historyUndo"_fly_string;
        if (target->relevant_value() != expected || !beforeinput(type, {}, expected, start, end)) return ALUMINOS_INTERACTION_EDIT_REJECTED;
        auto changed = target->set_range_text(replacement, 0, expected.length_in_code_units(), Web::Bindings::SelectionMode::End);
        if (changed.is_exception()) return ALUMINOS_INTERACTION_EDIT_REJECTED;
        target->set_the_selection_range(redo ? transaction.after_start : transaction.start, redo ? transaction.after_end : transaction.end);
        if (auto text_node = target->form_associated_element_to_text_node())
            text_node->invalidate_style(Web::DOM::StyleInvalidationReason::EditingInsertion);
        target->did_edit_text_node(type, {});
        source.remove(index - 1);
        if (destination.size() == 64) destination.remove(0);
        destination.append(move(transaction));
        return 0;
    }
    uint32_t snapshot(AluminosInteractionFrontendState& out)
    {
        out = {}; out.view_id = m_view.id();
        auto* target = control();
        if (!target) return 0;
        out.focused = 1; out.editable = target->is_mutable();
        out.editor_id = m_session.client; out.session = m_session;
        out.selection_start = target->selection_start(); out.selection_end = target->selection_end();
        out.composing = !m_preedit.is_empty();
        auto text = own(m_preedit);
        if (text.is_error()) return ALUMINOS_INTERACTION_EDIT_REJECTED;
        out.preedit = text.release_value();
        // Use the same fragment range calculation as paint_cursor_if_needed.
        // Do not invent geometry for missing layout, frames or CSS transforms.
        auto& document = m_editor->document();
        if (document.navigable() != m_view.page().top_level_traversable()) return 0;
        document.update_layout(Web::DOM::UpdateLayoutReason::RangeGetClientRects);
        auto cursor = document.cursor_position();
        if (!cursor || !cursor->node()->paintable()) return 0;
        auto* paintable = cursor->node()->paintable();
        auto* lines = as_if<Web::Painting::PaintableWithLines>(paintable->containing_block());
        if (!lines) return 0;
        for (auto const* box = static_cast<Web::Painting::PaintableBox const*>(lines); box; box = box->containing_block())
            if (box->has_css_transform()) return 0;
        for (auto const& fragment : lines->fragments()) {
            if (fragment.layout_node().dom_node() != cursor->node().ptr()) continue;
            if (cursor->offset() < static_cast<unsigned>(fragment.start_offset()) || cursor->offset() > static_cast<unsigned>(fragment.start_offset() + fragment.length_in_code_units())) continue;
            auto rect = fragment.range_rect(paintable->selection_state(), cursor->offset(), cursor->offset());
            if (auto scroll = lines->nearest_scroll_frame()) rect.translate_by(scroll->cumulative_offset());
            auto device = m_view.page().css_to_device_rect(rect);
            out.caret_x = device.x().value(); out.caret_y = device.y().value();
            out.caret_width = device.width().value(); out.caret_height = device.height().value();
            out.caret_valid = out.caret_height > 0;
            break;
        }
        return 0;
    }
    Web::PageClient& m_view;
    GC::Ptr<Web::DOM::Node> m_editor;
    AluminosInteractionSession m_session {};
    Utf16String m_preedit, m_anchor_value;
    u32 m_anchor_start { 0 }, m_anchor_end { 0 };
    Vector<Transaction> m_undo, m_redo;
    bool m_busy { false }, m_enabled { false };
    u64 m_revision { 1 };
};

}
