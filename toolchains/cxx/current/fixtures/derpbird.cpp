// SPDX-License-Identifier: MIT
#include "derpbird.h"
#include "../services/NativeDiagnostic.h"
#include "../services/DerpBirdStyles.h"
#include "../services/DerpBirdDialogFiles.h"
#include <stdlib.h>
#include "../services/NativeBrowserViews.h"
#include <AK/JsonArray.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <LibURL/Parser.h>
#include <LibFetch/Loader/ContentBlocker.h>
#include <LibWebView/Application.h>
#include <LibWebView/ProcessManager.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/WebContentClient.h>

void qualify_derpbird_engine(AluminOS::NativeBrowserViews& views)
{
    {
        using Files = AluminOS::DerpBirdDialogFiles;
        auto directory = Core::StandardPaths::downloads_directory();
        MUST(Core::Directory::create(directory, Core::Directory::CreateDirectories::Yes, 0700));
        auto pattern = ByteString::formatted("{}/picker-XXXXXX", directory);
        auto path = MUST(ByteBuffer::copy(pattern.characters(), pattern.length() + 1));
        auto* filename = reinterpret_cast<char*>(path.data());
        int fd = mkstemp(filename);
        VERIFY(fd >= 0);
        ScopeGuard cleanup = [&] { close(fd); unlink(filename); };
        VERIFY(write(fd, "fixture", 7) == 7);
        auto name = LexicalPath::basename(ByteString(filename));
        auto selected = MUST(String::formatted("{}/{}", Files::root, name));
        JsonObject query;
        query.set("folder"sv, Files::root);
        query.set("search"sv, name.view());
        auto listing = MUST(Files::list(query, {}));
        auto entries = listing.as_object().get_array("entries"sv);
        VERIFY(entries.has_value() && entries->size() == 1);
        VERIFY(entries->at(0).as_object().get_string("uri"sv) == selected);
        auto file = MUST(Files::open_file(selected.bytes_as_string_view()));
        char bytes[7];
        VERIFY(read(file.fd(), bytes, sizeof(bytes)) == 7 && StringView(bytes, 7) == "fixture"sv);
        VERIFY(Files::open_file("/Downloads/../profile/Storage.db"sv).is_error());
    }
    bool timeout = false;
    auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(10), [&] { timeout = true; });
    {
        auto source = URL::Parser::basic_parse("https://fixture.invalid/page"sv).value();
        auto tracker = URL::Parser::basic_parse("https://tracker.invalid/script.js"sv).value();
        auto& blocker = Web::ContentBlocker::the();
        MUST(blocker.set_rules_from_bytes("||tracker.invalid^$script"sv.bytes()));
        VERIFY(blocker.check(tracker, source, Web::ContentBlocker::ResourceType::Script).blocked);
        VERIFY(!blocker.check(tracker, source, Web::ContentBlocker::ResourceType::Image).blocked);
        MUST(blocker.set_rules_from_bytes({}));

        timeout = false;
        deadline->restart();
        auto scripts = MUST(JsonValue::from_string(R"json([
            {"id":"fixture","name":"Fixture","enabled":true,"fileAccessGranted":false,
             "source":"document.title = getComputedStyle(document.body).getPropertyValue('--fixture').trim() || 'script-ran-without-style'",
             "metadata":{"matches":["https://fixture.invalid/*"],"includes":[],"excludeMatches":[],
             "excludes":[],"grants":[],"requires":[],"connects":[],"resources":[],
             "runAt":"document-end","noFrames":true,"grantNone":true}}
        ])json"sv));
        auto styles = MUST(JsonValue::from_string(R"json([
            {"css":"body { --fixture: script-and-style-ok; }",
             "conditions":[{"type":"domain","value":"fixture.invalid"}]}
        ])json"sv));
        auto& tab = *MUST(views.create(58, { 96, 64 }));
        auto& app = WebView::Application::the();
        MUST(app.set_derpbird_user_scripts(move(scripts)));
        MUST(app.set_derpbird_user_style_sections(move(styles)));
        tab.traversable().navigate(source, Utf16String::from_utf8("<!doctype html><title>fixture-loaded</title><body>fixture</body>"sv));
        while (tab.title().to_utf8() != "script-and-style-ok"sv && !timeout)
            Core::EventLoop::current().pump();
        if (timeout) {
            auto title = tab.title().to_utf8();
            auto url = tab.url().serialize();
            AluminOS::native_diagnostic("AluminOS: DerpBird fixture timed out url=%.*s title=%.*s\n",
                static_cast<int>(url.bytes().size()), url.bytes().data(),
                static_cast<int>(title.bytes().size()), title.bytes().data());
        }
        VERIFY(!timeout);
        auto profile = views.browser_profile();
        JsonValue saved_scripts = JsonArray {};
        JsonValue saved_styles = JsonArray {};
        if (profile) {
            saved_scripts = *profile->scripts().get_array("items"sv);
            saved_styles = MUST(AluminOS::enabled_style_sections(profile->styles()));
        }
        MUST(app.set_derpbird_user_scripts(move(saved_scripts)));
        MUST(app.set_derpbird_user_style_sections(move(saved_styles)));
        VERIFY(views.close(58));
    }
    {
        timeout = false;
        deadline->restart();
        auto& editor = *MUST(views.create(59, { 96, 64 }));
        editor.set_has_system_focus(true);
        editor.load_html("<!doctype html><input id=first value=old><textarea id=second></textarea>"
            "<script>first.focus(); first.select(); document.title = document.activeElement.id + "
            "'/' + first.selectionStart + '/' + first.selectionEnd</script>"sv);
        while ((!editor.input_method_state().is_enabled || editor.input_method_state().editor_id == 0
            || editor.input_method_state().cursor_position == editor.input_method_state().anchor_position) && !timeout)
            Core::EventLoop::current().pump();
        if (timeout) {
            auto title = editor.title().to_utf8();
            auto url = editor.url().serialize();
            auto const& state = editor.input_method_state();
            AluminOS::native_diagnostic("AluminOS: IME focus timed out url=%.*s title=%.*s enabled=%d editor=%llu cursor=%d anchor=%d\n",
                static_cast<int>(url.bytes().size()), url.bytes().data(), static_cast<int>(title.bytes().size()),
                title.bytes().data(), state.is_enabled, static_cast<unsigned long long>(state.editor_id),
                state.cursor_position, state.anchor_position);
        }
        VERIFY(!timeout);
        auto first = editor.input_method_state().editor_id;
        // The selected word fills [0,3]. A queued commit for a collapsed
        // caret in this same editor must leave the word and selection intact.
        editor.page().async_commit_text_from_input_method(Utf16String::from_utf8("late"sv), 0, 0, first, 0, 0);
        editor.run_javascript("if (first.value === 'old' && first.selectionStart === 0 && first.selectionEnd === 3) document.title = 'selection-preserved'"_string);
        while (editor.title().to_utf8() != "selection-preserved"sv && !timeout)
            Core::EventLoop::current().pump();
        VERIFY(!timeout);
        editor.commit_text_from_input_method(Utf16String::from_utf8("é"sv), 0, 0, first);
        editor.run_javascript("if (first.value === 'é') second.focus()"_string);
        while ((!editor.input_method_state().is_enabled || !editor.input_method_state().editor_id
            || editor.input_method_state().editor_id == first) && !timeout)
            Core::EventLoop::current().pump();
        VERIFY(!timeout);
        auto second = editor.input_method_state().editor_id;
        editor.commit_text_from_input_method(Utf16String::from_utf8("stale"sv), 0, 0, first);
        editor.commit_text_from_input_method(Utf16String::from_utf8("你"sv), 0, 0, second);
        editor.run_javascript("document.title = first.value + '/' + second.value"_string);
        while (editor.title().to_utf8() != "é/你"sv && !timeout)
            Core::EventLoop::current().pump();
        VERIFY(!timeout);
        VERIFY(views.close(59));
    }
    timeout = false;
    deadline->restart();
    auto& survivor = *MUST(views.create(60, { 96, 64 }));
    survivor.load_html("<!doctype html><title>survivor</title>"sv);
    while (survivor.title().to_utf8() != "survivor"sv && !timeout)
        Core::EventLoop::current().pump();
    VERIFY(!timeout);
    {
        timeout = false;
        deadline->restart();
        auto& slow = *MUST(views.create(61, { 96, 64 }));
        bool loaded = false;
        bool closed = false;
        slow.on_load_finish = [&](auto const&) { loaded = true; };
        slow.on_close = [&] { closed = true; };
        slow.load_html("<!doctype html><title>watchdog</title>"sv);
        while (!loaded && !timeout) Core::EventLoop::current().pump();
        VERIFY(!timeout);
        slow.run_javascript("let until = performance.now() + 1000; while (performance.now() < until) {} document.title = 'budget-expired-without-interrupt';"_string);
        while (!closed && !timeout) Core::EventLoop::current().pump();
        VERIFY(!timeout && slow.title().to_utf8() != "budget-expired-without-interrupt"sv);
        VERIFY(views.close(61));
        survivor.run_javascript("document.title = 'alive-after-script-interrupt'"_string);
        while (survivor.title().to_utf8() != "alive-after-script-interrupt"sv && !timeout)
            Core::EventLoop::current().pump();
        VERIFY(!timeout && survivor.page().is_open());
    }
    {
        timeout = false;
        deadline->restart();
        auto& limited = *MUST(views.create(62, { 96, 64 }));
        bool loaded = false;
        bool closed = false;
        limited.on_load_finish = [&](auto const&) { loaded = true; };
        limited.on_close = [&] { closed = true; };
        limited.load_html("<!doctype html><title>buffer quota</title>"sv);
        while (!loaded && !timeout) Core::EventLoop::current().pump();
        VERIFY(!timeout);
        // Keep the first allocation alive across script turns. Both requests
        // fit individually, but together they exceed the page's budget.
        limited.run_javascript("window.kept = new ArrayBuffer(40 * 1024 * 1024); document.title = 'first-buffer-kept'"_string);
        while (limited.title().to_utf8() != "first-buffer-kept"sv && !timeout)
            Core::EventLoop::current().pump();
        VERIFY(!timeout && !closed);
        limited.run_javascript("window.second = new ArrayBuffer(32 * 1024 * 1024); document.title = 'second-buffer-allocated'"_string);
        while (!closed && !timeout) Core::EventLoop::current().pump();
        VERIFY(!timeout && limited.title().to_utf8() != "second-buffer-allocated"sv);
        VERIFY(views.close(62));
        survivor.run_javascript("document.title = 'alive-after-buffer-limit'"_string);
        while (survivor.title().to_utf8() != "alive-after-buffer-limit"sv && !timeout)
            Core::EventLoop::current().pump();
        VERIFY(!timeout && survivor.page().is_open());
    }
    VERIFY(views.close(60));
    AluminOS::native_diagnostic("AluminOS: DerpBird script watchdog and cumulative buffer quota PASS\n");
    {
        timeout = false;
        deadline->restart();
        auto& first = *MUST(views.create(63, { 96, 64 }));
        auto& second = *MUST(views.create(64, { 96, 64 }));
        first.load_html("<!doctype html><p id=marker>first document</p><title>first ready</title>"sv);
        second.load_html("<!doctype html><p id=marker>second document</p><title>second ready</title>"sv);
        while ((!first.metadata().complete || !second.metadata().complete
            || first.title().to_utf8() != "first ready"sv || second.title().to_utf8() != "second ready"sv) && !timeout)
            Core::EventLoop::current().pump();
        VERIFY(!timeout);
        auto old_child = first.page().client().child_id();
        auto first_page = first.page().id();
        auto second_page = second.page().id();
        bool first_restored = false;
        bool second_restored = false;
        first.on_load_finish = [&](auto const&) { first_restored = first.page().id() != first_page; };
        second.on_load_finish = [&](auto const&) { second_restored = second.page().id() != second_page; };
        MUST(WebView::Application::process_manager().terminate_child(old_child, Core::Process::TerminationMode::Graceful));
        while ((!first_restored || !second_restored) && !timeout) Core::EventLoop::current().pump();
        VERIFY(!timeout && first.page().client().child_id() != old_child);
        VERIFY(&first.page().client() == &second.page().client());
        // A provisional page can finish loading before the history traversal
        // activates its document. Observe the DOM on the replacement client.
        auto probe = Core::Timer::create_repeating(AK::Duration::from_milliseconds(50), [&] {
            auto script = "if (document.querySelector('#marker')) document.title = 'restored ' + document.querySelector('#marker').textContent"_string;
            if (first.title().to_utf8() != "restored first document"sv)
                first.run_javascript(script);
            if (second.title().to_utf8() != "restored second document"sv)
                second.run_javascript(script);
        });
        probe->start();
        while ((first.title().to_utf8() != "restored first document"sv
            || second.title().to_utf8() != "restored second document"sv) && !timeout)
            Core::EventLoop::current().pump();
        probe->stop();
        if (timeout) {
            for (auto* view : { &first, &second }) {
                auto title = view->title().to_utf8();
                auto url = view->url().serialize();
                AluminOS::native_diagnostic("AluminOS: recovery timed out url=%.*s title=%.*s\n",
                    static_cast<int>(url.bytes().size()), url.bytes().data(),
                    static_cast<int>(title.bytes().size()), title.bytes().data());
            }
        }
        VERIFY(!timeout);
        // Retirement of a closed producer may overlap reopening the logical tab.
        first.browser_window_id = second.browser_window_id = 1;
        first.browser_tab_id = second.browser_tab_id = 7;
        VERIFY(views.browser_tab(1, 7) == &second);
        VERIFY(!views.browser_tab(1, 0));
        VERIFY(views.close(63));
        VERIFY(views.browser_tab(1, 7) == &second);
        VERIFY(views.close(64));
        VERIFY(!views.browser_tab(1, 7));
    }
    AluminOS::native_diagnostic("AluminOS: DerpBird WebContent restart restored both documents PASS\n");
}
