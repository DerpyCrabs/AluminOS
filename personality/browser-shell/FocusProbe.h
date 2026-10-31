#pragma once
// Finite owner-API assertions, compiled ONLY for the explicit /shell-input
// diagnostic. Run after the real chord selects its primary address field.
// No timer, checkpoint, JS evaluation or retained DOM/GC roots.
#include <AK/ScopeGuard.h>
#include <LibWeb/HTML/Focus.h>

static void probe_connected_focus(AluminOSShell::ShellView& view)
{
    static bool checked = false;
    if (checked) return;
    auto document = GC::make_root(view.page().focused_navigable().active_document());
    if (!document || !document->is_fully_active()) return;
    auto candidate = document->query_selector(".browser-address input[data-window-id='1']"sv);
    if (candidate.is_exception()) return;
    auto editor = GC::make_root(candidate.release_value());
    if (!editor || !editor->is_connected() || document->focused_area() != editor.ptr()) return;
    AluminosInteractionFrontendState before {}, after {};
    ScopeGuard release = [&] {
        if (before.preedit.release) before.preedit.release(before.preedit.owner);
        if (after.preedit.release) after.preedit.release(after.preedit.owner);
    };
    if (aluminos_shell_v1_interaction_snapshot(2, &before)) return;
    if (!before.focused || !before.editor_id || before.composing || before.selection_start != 0 || before.selection_end != 33) return;
    checked = true;
    VERIFY(!aluminos_shell_v1_interaction_focus(2, 0));
    VERIFY(!aluminos_shell_v1_interaction_focus(2, 1));
    VERIFY(document->focused_area() == editor.ptr());
    VERIFY(!aluminos_shell_v1_interaction_snapshot(2, &after));
    VERIFY(after.focused && after.editor_id == before.editor_id);
    VERIFY(after.selection_start == before.selection_start && after.selection_end == before.selection_end);
    VERIFY(aluminos_browser_v1_interaction_is_current(after.session));
    dbgln("Shell connected-focus editor=preserved selection={}..{}", after.selection_start, after.selection_end);
    auto button_result = document->query_selector(".reload"sv);
    VERIFY(!button_result.is_exception());
    auto button = GC::make_root(button_result.release_value());
    VERIFY(button && button->is_connected() && button->is_focusable());
    Web::HTML::run_focusing_steps(button.ptr());
    VERIFY(document->focused_area() == button.ptr());
    VERIFY(!aluminos_shell_v1_interaction_focus(2, 0));
    VERIFY(!aluminos_shell_v1_interaction_focus(2, 1));
    VERIFY(document->focused_area() == button.ptr());
    dbgln("Shell connected-focus button=preserved");
    Web::HTML::run_focusing_steps(editor.ptr());
    VERIFY(document->focused_area() == editor.ptr());
}
