#include "Bindings.h"
#include <AK/Utf16FlyString.h>
#include <LibGC/Function.h>
#include <LibJS/Runtime/HostObject.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Realm.h>
#include <AK/ThreadID.h>
#include <LibJS/Runtime/ErrorTypes.h>
#include <LibJS/Runtime/VM.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Window.h>
namespace AluminOSShell {
static Web::HTML::Window* window_from_global(JS::Object const& global)
{
    if (!global.is_platform_object() || !JS::HostObject::is_engine_class_of(global))
        return nullptr;
    auto wrappable = static_cast<JS::HostObject const&>(global).wrappable();
    if (!wrappable || !GC::cell_was_allocated_from(*wrappable, Web::HTML::Window::cell_allocator))
        return nullptr;
    return static_cast<Web::HTML::Window*>(wrappable.ptr());
}
void install_bindings(JS::Realm& realm, JS::Object& global, u64 view_id,
    StringView object_name, ReadonlySpan<Method> methods)
{
    auto owner_id = AK::ThreadID::current().value();
    VERIFY(owner_id != 0);
    auto* window = window_from_global(global);
    VERIFY(window);
    auto& document = window->associated_document();
    auto document_id = document.id();
    auto object = object_name.is_empty() ? GC::Ref<JS::Object>(global) : JS::Object::create(realm, nullptr);
    for (auto const& method : methods) {
        VERIFY(method.invoke);
        auto invoke = method.invoke;
        object->define_native_function(realm, Utf16FlyString::from_utf8(method.name),
            GC::create_function<JS::ThrowCompletionOr<JS::Value>(JS::VM&)>(realm.heap(), GC::captures(view_id, invoke, owner_id, document_id),
                [](auto& view_id, auto& invoke, auto& owner_id, auto& document_id, JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> {
                    VERIFY(owner_id == AK::ThreadID::current().value());
                    auto* window = window_from_global(vm.current_realm()->global_object());
                    if (!window || window->associated_document().id() != document_id || !window->associated_document().is_fully_active())
                        return vm.throw_completion<JS::TypeError>("Native binding belongs to an inactive document"_utf16);
                    return invoke(view_id, vm);
                }),
            method.length, JS::Attribute::Enumerable);
    }
    if (object_name.is_empty()) return;
    global.define_direct_property(Utf16FlyString::from_utf8(object_name), object,
        JS::Attribute::Enumerable);
}
}
