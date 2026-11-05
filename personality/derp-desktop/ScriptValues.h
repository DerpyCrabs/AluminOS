// SPDX-License-Identifier: MIT
#pragma once
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/Intrinsics.h>
#include <LibJS/Runtime/PrimitiveString.h>
#include <LibJS/Runtime/PromiseCapability.h>
#include <LibJS/Runtime/PromiseConstructor.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Window.h>

namespace AluminOSDerp {
inline GC::Ref<JS::PrimitiveString> js_string(JS::VM& vm, StringView value)
{
    return JS::PrimitiveString::create(vm, Utf16String::from_utf8(value));
}
inline GC::Ref<JS::PrimitiveString> js_string(JS::VM& vm, Utf16String const& value)
{
    return JS::PrimitiveString::create(vm, value);
}
inline JS::ThrowCompletionOr<JS::Value> promise(JS::VM& vm, bool success, JS::Value value = JS::js_undefined())
{
    auto result = TRY(JS::new_promise_capability(vm, vm.realm().intrinsics().promise_constructor()));
    if (success) TRY(JS::call(vm, *result->resolve(), JS::js_undefined(), value));
    else TRY(JS::call(vm, *result->reject(), JS::js_undefined(), JS::Error::create(vm.realm(), "Native derp operation unavailable or failed"sv)));
    return result->promise();
}
// A native view mapping grants authority to one active document. An upstream
// page ID is not an OS view ID. Carry the full document identity across awaits.
inline Optional<Web::HTML::CrossProcessId> source_document(JS::VM& vm, GC::Ptr<Web::DOM::Document> bound)
{
    auto* window = Web::Bindings::window_from_global_object(vm.global_object());
    if (!window || !bound || !bound->is_fully_active() || &window->associated_document() != bound.ptr()) return {};
    return bound->id();
}
}
