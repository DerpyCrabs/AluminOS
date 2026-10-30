#include "Bindings.h"
#include <AK/Utf16FlyString.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Realm.h>
#include <aluminos/browser-v1.h>
namespace AluminOSShell {
void install_bindings(JS::Realm& realm, JS::Object& global, u64 view_id,
    StringView object_name, ReadonlySpan<Method> methods)
{
    aluminos_browser_v1_assert_owner_thread();
    auto object = JS::Object::create(realm, nullptr);
    for (auto const& method : methods) {
        VERIFY(method.invoke);
        auto invoke = method.invoke;
        object->define_native_function(realm, Utf16FlyString::from_utf8(method.name),
            [view_id, invoke](JS::VM& vm) { return invoke(view_id, vm); },
            method.length, JS::Attribute::Enumerable);
    }
    global.define_direct_property(Utf16FlyString::from_utf8(object_name), object,
        JS::Attribute::Enumerable);
}
}
