#include "NativeBridge.h"
#include "Bindings.h"
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/VM.h>
#include <LibJS/Runtime/PrimitiveString.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/ValueInlines.h>
#include <LibJS/Runtime/Realm.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/DOM/Event.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/Navigable.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/HTMLElement.h>
#include <LibWeb/Layout/Node.h>
#include <AK/Debug.h>
extern "C" {
struct ShellSnapshot {u64 revision;u32 output_width,output_height;i32 x,y;u32 width,height,focused;};
ShellSnapshot aluminos_shell_snapshot_v1();
struct ShellBytes {uint8_t const* data;size_t length;};
ShellBytes aluminos_shell_initial_url_v1();
u32 aluminos_shell_focus_v1(u64);
u32 aluminos_shell_open_application_v1(u32);
u32 aluminos_shell_bounds_v1(u64,i32,i32,u32,u32);
struct ShellRegion {i32 x,y;u32 width,height;};
u32 aluminos_shell_regions_v1(ShellRegion const*,size_t);
}
namespace {
u64 last_revision=0;
using JS::Value;
void put(JS::Object& object,StringView name,Value value) {object.define_direct_property(Utf16FlyString::from_utf8(name),value,JS::Attribute::Enumerable);}
JS::ThrowCompletionOr<Value> snapshot(u64,JS::VM& vm)
{
    auto data=aluminos_shell_snapshot_v1();
    auto& realm=*vm.current_realm();
    auto result=JS::Object::create(realm,nullptr);
    put(*result,"revision"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,data.revision));
    auto output=JS::Object::create(realm,nullptr);
    put(*output,"width"sv,Value(data.output_width));put(*output,"height"sv,Value(data.output_height));put(*result,"output"sv,output);
    auto id=JS::PrimitiveString::create(vm,"1"sv);
    put(*result,"focused"sv,data.focused?Value(id):JS::js_null());
    auto windows=TRY(JS::Array::create(realm,1));auto window=JS::Object::create(realm,nullptr);
    put(*window,"id"sv,id);put(*window,"viewId"sv,id);
    put(*window,"title"sv,JS::PrimitiveString::create(vm,"Ladybird"sv));
    auto url=aluminos_shell_initial_url_v1();
    put(*window,"url"sv,JS::PrimitiveString::create(vm,StringView{reinterpret_cast<char const*>(url.data),url.length}));
    put(*window,"role"sv,JS::PrimitiveString::create(vm,"browser"sv));put(*window,"closing"sv,Value(false));
    auto bounds=JS::Object::create(realm,nullptr);
    put(*bounds,"x"sv,Value(data.x));put(*bounds,"y"sv,Value(data.y));put(*bounds,"width"sv,Value(data.width));put(*bounds,"height"sv,Value(data.height));
    put(*window,"bounds"sv,bounds);TRY(windows->create_data_property_or_throw(0,window));put(*result,"windows"sv,windows);
    return result;
}
JS::ThrowCompletionOr<Value> focus(u64,JS::VM& vm) {auto id=TRY(vm.argument(0).to_string(vm));return Value(id=="1"sv && aluminos_shell_focus_v1(1));}
JS::ThrowCompletionOr<Value> bounds(u64,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_string(vm));
    auto x=TRY(vm.argument(1).to_i32(vm));auto y=TRY(vm.argument(2).to_i32(vm));
    auto width=TRY(vm.argument(3).to_u32(vm));auto height=TRY(vm.argument(4).to_u32(vm));
    return Value(id=="1"sv && aluminos_shell_bounds_v1(1,x,y,width,height));
}
JS::ThrowCompletionOr<Value> regions(u64,JS::VM& vm) {
    auto array=TRY(vm.argument(0).to_object(vm));
    auto count=TRY(TRY(array->get("length"_utf16_fly_string)).to_length(vm));
    if (count>64) return Value(false);
    Vector<ShellRegion> data;
    for (u64 i=0;i<count;++i) {
        auto object=TRY(TRY(array->get(i)).to_object(vm));
        auto x=TRY(TRY(object->get("x"_utf16_fly_string)).to_i32(vm));
        auto y=TRY(TRY(object->get("y"_utf16_fly_string)).to_i32(vm));
        auto width=TRY(TRY(object->get("width"_utf16_fly_string)).to_u32(vm));
        auto height=TRY(TRY(object->get("height"_utf16_fly_string)).to_u32(vm));
        data.append({x,y,width,height});
    }
    return Value(aluminos_shell_regions_v1(data.data(),data.size())!=0);
}
JS::ThrowCompletionOr<Value> open_application(u64,JS::VM& vm) {
    auto name=TRY(vm.argument(0).to_string(vm));
    return Value(name=="derp"sv && aluminos_shell_open_application_v1(1)!=0);
}
JS::ThrowCompletionOr<Value> unsupported(u64,JS::VM&) {return Value(false);}
void install(JS::Realm& realm,JS::Object& global,u64 view)
{
    AluminOSShell::Method const methods[]={ {"setInteractiveRegions"sv,1,regions},{"snapshot"sv,0,snapshot},{"focus"sv,1,focus},
        {"openApplication"sv,1,open_application},{"createBrowser"sv,1,unsupported},{"close"sv,1,unsupported},{"setBounds"sv,5,bounds},
        {"navigate"sv,2,unsupported},{"back"sv,1,unsupported},{"forward"sv,1,unsupported},{"reload"sv,1,unsupported} };
    AluminOSShell::install_bindings(realm,global,view,"aluminosShell"sv,methods);
}
}
extern "C" uint32_t aluminos_shell_v1_start_desktop(uint64_t view,uint8_t const* html,size_t length)
{
    auto data=aluminos_shell_snapshot_v1();
    return aluminos_shell_v1_create(view,data.output_width,data.output_height,html,length,install);
}
extern "C" void aluminos_shell_v1_tick(uint64_t view)
{
    static unsigned retirement_ticks=0;
    if ((++retirement_ticks%256)==0) aluminos_shell_v1_collect_retired();
    auto data=aluminos_shell_snapshot_v1();
    if (last_revision!=data.revision) {
        aluminos_shell_v1_resize(view,data.output_width,data.output_height);
        aluminos_shell_v1_notify(view);last_revision=data.revision;
    }

}
