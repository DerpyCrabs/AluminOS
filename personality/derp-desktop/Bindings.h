#pragma once
#include <AK/Error.h>
#include <AK/Span.h>
#include <AK/String.h>
#include <AK/Vector.h>
#include <LibJS/Runtime/Completion.h>
#include <LibJS/Runtime/Value.h>
namespace JS { class Object; class Realm; class VM; }
namespace AluminOSDerp {
struct Target { String path; bool directory; String media_type; bool reader; };
struct FileClipboard { Vector<String> paths; u64 generation; bool cut; };
// Image-owned callbacks convert at the Rust/C++ boundary and directly borrow
// the composition's Windows + shared Registry. No callback may pump JS while
// a native borrow/allocator guard is live. Returned Target strings are owned.
// Function table has image lifetime; live() rejects every retired ViewId.
struct Native {
    bool (*live)(u64);
    ErrorOr<Target> (*ready)(u64);
    ErrorOr<void> (*open)(u64, StringView, bool);
    ErrorOr<void> (*open_resolved)(u64, Target const&);
    ErrorOr<void> (*reopen_closed)(u64);
    ErrorOr<void> (*copy)(u64, ReadonlySpan<String>, bool cut);
    ErrorOr<bool> (*has_files)(u64);
    ErrorOr<FileClipboard> (*file_clipboard)(u64);
    ErrorOr<void> (*complete_transfer)(u64,u64 generation,bool success);
    ErrorOr<u64> (*begin_close)(u64);
    ErrorOr<void> (*finish_close)(u64, u64 token, bool ready);
};
void configure(Native const&);
void install_bindings(JS::Realm&, JS::Object& global, u64 view_id);
// UI shell calls once in its own realm; kernel admits Shell-role views only.
void install_connection_bindings(JS::Realm&, JS::Object& global, u64 view_id);
u64 connection_revision();
// Shell close routing must enter the app realm on the engine owner first,
// outside every native borrow/mask. Result Promise is rooted on derpDesktop.
JS::ThrowCompletionOr<JS::Value> request_close(u64 view_id, JS::VM&);
}
extern "C" void aluminos_derp_v1_configure();
