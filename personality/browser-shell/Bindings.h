#pragma once
#include <AK/Span.h>
#include <AK/StringView.h>
#include <LibJS/Runtime/Completion.h>
#include <LibJS/Runtime/Value.h>
namespace JS { class Object; class Realm; class VM; }
namespace AluminOSShell {
using InstallBindings = void (*)(JS::Realm&, JS::Object&, u64 view_id);
// Function pointers have component lifetime. Arguments are borrowed from VM
// only during invocation. The callback validates live view identity before work.
struct Method {
    StringView name;
    i32 length;
    JS::ThrowCompletionOr<JS::Value> (*invoke)(u64 view_id, JS::VM&);
};
void install_bindings(JS::Realm&, JS::Object& global, u64 view_id,
    StringView object_name, ReadonlySpan<Method>);
}
