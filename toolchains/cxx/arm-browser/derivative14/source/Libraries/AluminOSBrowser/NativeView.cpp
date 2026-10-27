#ifdef ALUMINOS_NATIVE_SURFACES
#    include <aluminos/surface-v1.h>
#endif
#include <AluminOSBrowser/NativeView.h>
#include <aluminos/browser-v1.h>
#include <LibGfx/Bitmap.h>
#include <LibURL/URL.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/TraversableNavigable.h>
#include <errno.h>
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


namespace AluminOSBrowser {
static NativeView* s_interaction_view;
class InteractionState {
public:
    explicit InteractionState(NativeView& view) : m_view(view) { }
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
        return run(Sync);
    }
    enum Operation { Sync, Key, Command, Commit, Cancel, Undo, Redo, Snapshot, Blur };
    uint32_t run(Operation op, AluminosInteractionKeyEvent key = {}, uint32_t command = 0, AluminosInteractionFrontendState* output = nullptr)
    {
        aluminos_browser_v1_assert_owner_thread();
        if (m_busy || !m_view.input_event_queue().is_empty()) return ALUMINOS_INTERACTION_BUSY;
        m_busy = true;
        ScopeGuard done = [&] { m_busy = false; };
        auto status = synchronize(op == Blur);
        if (status) return status;
        if (op == Blur) {
            m_undo.clear(); m_redo.clear(); m_anchor_value = {}; m_enabled = false;
            return 0;
        }
        if (op == Sync) return 0;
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
        if (!document || !document->is_fully_active()) return nullptr;
        auto node = document->focused_area();
        if (!node || !node->is_connected()) return nullptr;
        if (auto* input = as_if<Web::HTML::HTMLInputElement>(node.ptr()); input && !input->can_have_text_editing_cursor()) return nullptr;
        auto* target = as_if<Web::HTML::FormAssociatedTextControlElement>(node.ptr());
        if (!target || !target->form_associated_element_to_text_node()) return nullptr;
        return node;
    }
    static bool same(AluminosInteractionSession a, AluminosInteractionSession b) { return a.client == b.client && a.generation == b.generation; }
    static void release(AluminosInteractionEdits edits) { if (edits.release) edits.release(edits.owner); }
    static bool valid(AluminosInteractionEdits const& edits) { return edits.count <= 8 && (!edits.count || (edits.edits && edits.release)); }
    uint32_t synchronize(bool blur)
    {
        auto node = blur || !m_enabled ? GC::Ptr<Web::DOM::Node> {} : focused_control();
        if (node != m_editor.ptr()) {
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
                // Focus cancellation deliberately names the now-stale OLD session.
                if (edit.action != ALUMINOS_INTERACTION_CANCEL || !same(edit.session, old_session)) return ALUMINOS_INTERACTION_INVALID_RESULT;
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
    NativeView& m_view;
    GC::Ptr<Web::DOM::Node> m_editor;
    AluminosInteractionSession m_session {};
    Utf16String m_preedit, m_anchor_value;
    u32 m_anchor_start { 0 }, m_anchor_end { 0 };
    Vector<Transaction> m_undo, m_redo;
    bool m_busy { false }, m_enabled { true };
    u64 m_revision { 1 };
};

GC_DEFINE_ALLOCATOR(NativeView);
NativeView::NativeView(u64 id, Gfx::Palette palette, Web::DevicePixelRect screen)
    : m_id(id), m_palette(move(palette)), m_screen(screen)
    , m_cookies(WebView::CookieJar::create()), m_storage(WebView::StorageJar::create())
{
    aluminos_browser_v1_assert_owner_thread();
    VERIFY(!s_interaction_view);
    s_interaction_view = this;
    m_interaction = make<InteractionState>(*this);
}
NativeView::~NativeView() { if (s_interaction_view == this) s_interaction_view = nullptr; }
void notify_native_focus_change(Web::DOM::Document& document)
{
    if (s_interaction_view && s_interaction_view->is_connection_open()) s_interaction_view->interaction_focus_will_change(document);
}
void notify_native_control_change(Web::HTML::FormAssociatedTextControlElement& control)
{
    if (s_interaction_view && s_interaction_view->is_connection_open()) s_interaction_view->interaction_control_will_change(control);
}
void NativeView::interaction_focus_will_change(Web::DOM::Document& document) { m_interaction->focus_will_change(document); }
void NativeView::interaction_control_will_change(Web::HTML::FormAssociatedTextControlElement& control) { m_interaction->selection_or_value_will_change(control); }
uint32_t NativeView::interaction_focus(bool active) { return m_interaction->set_window_focus(active); }
uint32_t NativeView::interaction_sync() { return m_interaction->run(InteractionState::Sync); }
uint32_t NativeView::interaction_key(AluminosInteractionKeyEvent e) { return m_interaction->run(InteractionState::Key, e); }
uint32_t NativeView::interaction_command(uint32_t c) { return m_interaction->run(InteractionState::Command, {}, c); }
uint32_t NativeView::interaction_commit() { return m_interaction->run(InteractionState::Commit); }
uint32_t NativeView::interaction_cancel() { return m_interaction->run(InteractionState::Cancel); }
uint32_t NativeView::interaction_undo(bool redo) { return m_interaction->run(redo ? InteractionState::Redo : InteractionState::Undo); }
uint32_t NativeView::interaction_snapshot(AluminosInteractionFrontendState& out) { return m_interaction->run(InteractionState::Snapshot, {}, 0, &out); }
Web::WebIDL::ExceptionOr<void> NativeView::initialize_page(JS::VM& vm)
{
    VERIFY(!m_page);
    m_page = Web::Page::create(vm, *this);
    TRY(Web::HTML::TraversableNavigable::create_a_fresh_top_level_traversable(*m_page, URL::about_blank()));
    // This frontend owns a displayed window. Traversables start hidden, and
    // LibWeb excludes hidden documents from its rendering update.
    m_page->top_level_traversable()->set_system_visibility_state(Web::HTML::VisibilityState::Visible);
    resize(m_screen.size());
    // Match WebContent::PageClient's rendering opportunities. Navigation and
    // DOM edits do not themselves drive this host refresh cadence.
    m_paint_refresh_timer = Core::Timer::create_repeating(16, [] {
        Web::HTML::main_thread_event_loop().queue_task_to_update_the_rendering();
    });
    m_paint_refresh_timer->start();
    return {};
}
void NativeView::visit_edges(JS::Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_page);
    if (m_interaction) m_interaction->visit_edges(visitor);
}
void NativeView::resize(Web::DevicePixelSize size)
{
    aluminos_browser_v1_assert_owner_thread();
    m_screen.set_size(size);
    page().set_window_size(size);
    page().top_level_traversable()->set_viewport_size(page().device_to_css_size(size));
    Web::HTML::main_thread_event_loop().queue_task_to_update_the_rendering();
}
void NativeView::close()
{
    aluminos_browser_v1_assert_owner_thread();
    if (!m_open) return;
    m_inputs.clear();
    (void)m_interaction->run(InteractionState::Blur);
    m_open = false;
    if (m_paint_refresh_timer) m_paint_refresh_timer->stop();
    m_paint_refresh_timer = nullptr;
    if (m_page && m_page->top_level_traversable_is_initialized())
        m_page->top_level_traversable()->destroy_top_level_traversable();
    m_inputs.clear();
    m_front = nullptr;
    m_back = nullptr;
    on_error = nullptr; on_input_finished = nullptr; on_title = nullptr; on_url = nullptr;
}
void NativeView::report_finished_handling_input_event(u64 page_id, Web::EventResult result)
{
    VERIFY(page_id == m_id);
    (void)interaction_sync();
    if (on_input_finished) on_input_finished(result);
}
void NativeView::request_file(Web::FileRequest request)
{
    // File browsing is unavailable until an owned resource adapter is wired.
    // No descriptor is transferred through a service or UI interface.
    request.on_file_request_finish(Error::from_errno(ENOSYS));
}
void NativeView::page_did_allocate_backing_stores(i32 front_id, Gfx::ShareableBitmap front, i32 back_id, Gfx::ShareableBitmap back)
{
    m_front_id = front_id; m_back_id = back_id;
    m_front = front.bitmap(); m_back = back.bitmap();
}
void NativeView::page_did_paint(Gfx::IntRect const&, i32 bitmap_id)
{
    aluminos_browser_v1_assert_owner_thread();
    auto bitmap = bitmap_id == m_front_id ? m_front : bitmap_id == m_back_id ? m_back : nullptr;
    if (m_open && bitmap) {
#ifdef ALUMINOS_NATIVE_SURFACES
        // Registered native storage is transferred by identity. No foreign pixel
        // snapshot, wire representation or format-conversion allocation.
        aluminos_surface_v1_present(m_id, reinterpret_cast<uintptr_t>(bitmap->scanline_u8(0)));
#else
        auto copied = bitmap->clone();
        if (copied.is_error()) {
            if (on_error) on_error(copied.error());
        } else {
            auto* owner = new NonnullRefPtr<Gfx::Bitmap>(copied.release_value());
            auto& frame = **owner;
            VERIFY(frame.format() == Gfx::BitmapFormat::BGRA8888);
            VERIFY(frame.alpha_type() == Gfx::AlphaType::Premultiplied);
            aluminos_browser_v1_present({ m_id, frame.scanline_u8(0), static_cast<uint32_t>(frame.width()),
                static_cast<uint32_t>(frame.height()), frame.pitch(), ALUMINOS_BROWSER_BGRA8888,
                ALUMINOS_BROWSER_PREMULTIPLIED, owner,
                [](void* p) { delete static_cast<NonnullRefPtr<Gfx::Bitmap>*>(p); } });
        }
#endif
    }
    // Native publication releases the previous retained reader before reuse.
    // The legacy snapshot path retains its original isolation contract.
    page().top_level_traversable()->ready_to_paint();
}
void NativeView::page_did_request_alert(String const&)
{
    if (on_error) on_error(Error::from_string_literal("Native alert UI unavailable"));
    page().alert_closed();
}
void NativeView::page_did_request_confirm(String const&)
{
    if (on_error) on_error(Error::from_string_literal("Native confirm UI unavailable"));
    page().confirm_closed(false);
}
void NativeView::page_did_request_prompt(String const&, String const&)
{
    if (on_error) on_error(Error::from_string_literal("Native prompt UI unavailable"));
    page().prompt_closed({});
}
}
