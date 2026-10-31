#include "Bindings.h"
#include "../browser-shell/Bindings.h"
#include <AK/Utf16FlyString.h>
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/NativeFunction.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/PrimitiveString.h>
#include <LibJS/Runtime/Promise.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <aluminos/browser-v1.h>
namespace AluminOSDerp {
static Native const* host;
static Utf16FlyString key(StringView text) { return Utf16FlyString::from_utf8(text); }
void configure(Native const& native)
{
    aluminos_browser_v1_assert_owner_thread();
    VERIFY(!host);
    VERIFY(native.live && native.ready && native.open && native.open_resolved && native.reopen_closed && native.copy && native.has_files && native.file_clipboard && native.complete_transfer && native.begin_close && native.finish_close);
    host = &native;
}
static JS::Value promise(JS::VM& vm, bool success, JS::Value value = JS::js_undefined())
{
    auto result = JS::Promise::create(*vm.current_realm());
    if (success) result->fulfill(value);
    else result->reject(JS::Error::create(*vm.current_realm(), "Native derp operation unavailable or failed"sv));
    return result;
}
static bool live(u64 view) { return host && host->live(view); }
static JS::ThrowCompletionOr<GC::Ref<JS::Object>> object(JS::VM& vm)
{
    auto value = TRY(vm.get_global_object().get(key("derpDesktop"sv)));
    if (!value.is_object()) return vm.throw_completion<JS::TypeError>("Missing desktop bridge"sv);
    return value.as_object();
}
static JS::ThrowCompletionOr<JS::Value> subscribe(u64 view, JS::VM& vm, StringView name)
{
    if (!live(view)) return vm.throw_completion<JS::TypeError>("Retired desktop view"sv);
    if (!vm.argument(0).is_function()) return vm.throw_completion<JS::TypeError>("Expected event callback"sv);
    auto bridge = TRY(object(vm));
    auto value = TRY(bridge->get(key(name)));
    GC::Ref<JS::Object> callbacks = value.is_object() ? GC::Ref(value.as_object()) : GC::Ref<JS::Object>(TRY(JS::Array::create(*vm.current_realm(), 0)));
    auto length = TRY(callbacks->get(vm.names.length)).to_length(vm);
    auto index = TRY(length);
    if (index >= 1024) return vm.throw_completion<JS::TypeError>("Too many desktop event subscriptions"sv);
    TRY(callbacks->create_data_property_or_throw(index, vm.argument(0)));
    bridge->define_direct_property(key(name), callbacks, JS::default_attributes);
    // The callbacks live in traced JS properties, never C++ GC captures.
    return JS::NativeFunction::create(*vm.current_realm(), [view, index, name](JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> {
        if (!live(view)) return JS::js_undefined();
        auto bridge = TRY(object(vm));
        auto value = TRY(bridge->get(key(name)));
        if (value.is_object()) value.as_object().define_direct_property(index, JS::js_undefined(), JS::default_attributes);
        return JS::js_undefined();
    }, 0);
}
static JS::ThrowCompletionOr<JS::Value> on_open(u64 v, JS::VM& vm) { return subscribe(v,vm,"_open"sv); }
static JS::ThrowCompletionOr<JS::Value> on_close(u64 v, JS::VM& vm) { return subscribe(v,vm,"_close"sv); }
static JS::ThrowCompletionOr<GC::Ref<JS::Array>> emit(JS::VM& vm, StringView name, JS::Value argument)
{
    auto bridge = TRY(object(vm));
    auto callbacks = TRY(bridge->get(key(name)));
    auto results = TRY(JS::Array::create(*vm.current_realm(), 0));
    if (!callbacks.is_object()) return results;
    auto& array = callbacks.as_object();
    auto length = TRY(TRY(array.get(vm.names.length)).to_length(vm));
    if (length > 1024) return vm.throw_completion<JS::TypeError>("Invalid desktop subscriptions"sv);
    for (u64 i=0; i<length; ++i) {
        auto callback = TRY(array.get(i));
        if (!callback.is_function()) continue;
        TRY(results->create_data_property_or_throw(i, TRY(JS::call(vm, callback, JS::js_undefined(), argument))));
    }
    return results;
}
static JS::ThrowCompletionOr<JS::Value> ready(u64 view, JS::VM& vm)
{
    if (!live(view)) return promise(vm,false);
    auto target = host->ready(view);
    if (target.is_error()) return promise(vm,false);
    auto value = JS::Object::create(*vm.current_realm(),nullptr);
    value->define_direct_property(key("path"sv), JS::PrimitiveString::create(vm, target.value().path), JS::default_attributes);
    value->define_direct_property(key("isDirectory"sv), JS::Value(target.value().directory), JS::default_attributes);
    value->define_direct_property(key("mediaType"sv), JS::PrimitiveString::create(vm, target.value().media_type), JS::default_attributes);
    value->define_direct_property(key("reader"sv), JS::Value(target.value().reader), JS::default_attributes);
    TRY(emit(vm,"_open"sv,value));
    dbgln("derp-native ready view={}",view);
    return promise(vm,true);
}
static JS::ThrowCompletionOr<JS::Value> open(u64 view, JS::VM& vm)
{
    if (!live(view)) return promise(vm,false);
    auto path = TRY(vm.argument(0).to_string(vm));
    if (path.bytes().size()>8192) return promise(vm,false);
    return promise(vm,!host->open(view,path,vm.argument(1).to_boolean()).is_error());
}
static JS::ThrowCompletionOr<JS::Value> open_resolved(u64 view, JS::VM& vm)
{
    if (!live(view) || !vm.argument(0).is_object()) return promise(vm,false);
    auto& value=vm.argument(0).as_object();
    auto path=TRY(value.get(key("path"sv)));
    auto directory=TRY(value.get(key("isDirectory"sv)));
    auto media=TRY(value.get(key("mediaType"sv)));
    auto reader=TRY(value.get(key("reader"sv)));
    if (!path.is_string() || !media.is_string() || !directory.is_boolean() || (!reader.is_undefined() && !reader.is_boolean())) return promise(vm,false);
    auto text=TRY(path.to_string(vm));auto media_type=TRY(media.to_string(vm));
    if (text.bytes().size()>8192 || media_type.bytes().size()>32) return promise(vm,false);
    Target target{move(text),directory.as_bool(),move(media_type),reader.to_boolean()};
    return promise(vm,!host->open_resolved(view,target).is_error());
}
static JS::ThrowCompletionOr<JS::Value> root(u64 view, JS::VM& vm)
{
    return promise(vm,live(view) && !host->open(view,""sv,false).is_error());
}
static JS::ThrowCompletionOr<JS::Value> reopen_closed(u64 view, JS::VM& vm)
{
    return promise(vm,live(view) && !host->reopen_closed(view).is_error());
}
static JS::ThrowCompletionOr<JS::Value> copy(u64 view, JS::VM& vm, bool cut)
{
    if (!live(view) || !vm.argument(0).is_object()) return promise(vm,false);
    auto& array = vm.argument(0).as_object();
    auto length = TRY(TRY(array.get(vm.names.length)).to_length(vm));
    if (!length || length>1024) return promise(vm,false);
    Vector<String> paths;
    for (size_t i=0; i<length; ++i) {
        auto path = TRY(TRY(array.get(i)).to_string(vm));
        if (path.bytes().size()>8192) return promise(vm,false);
        paths.append(move(path));
    }
    auto result=host->copy(view,paths,cut);
    dbgln("derp-native clipboard-set view={} count={} cut={} accepted={}",view,paths.size(),cut,!result.is_error());
    return promise(vm,!result.is_error());
}
static JS::ThrowCompletionOr<JS::Value> copy_files(u64 v,JS::VM& vm) { return copy(v,vm,false); }
static JS::ThrowCompletionOr<JS::Value> cut_files(u64 v,JS::VM& vm) { return copy(v,vm,true); }
static JS::ThrowCompletionOr<JS::Value> has_files(u64 view, JS::VM& vm)
{
    if (!live(view)) return promise(vm,false);
    auto result=host->has_files(view);
    return result.is_error() ? promise(vm,false) : promise(vm,true,JS::Value(result.value()));
}
static JS::ThrowCompletionOr<JS::Value> file_clipboard(u64 view,JS::VM& vm)
{
    if(!live(view))return promise(vm,false);
    auto files=host->file_clipboard(view);if(files.is_error())return promise(vm,false);
    dbgln("derp-native clipboard-read view={} generation={} count={} cut={}",view,files.value().generation,files.value().paths.size(),files.value().cut);
    auto paths=TRY(JS::Array::create(*vm.current_realm(),0));
    for(size_t i=0;i<files.value().paths.size();++i)
        TRY(paths->create_data_property_or_throw(i,JS::PrimitiveString::create(vm,files.value().paths[i])));
    auto result=JS::Object::create(*vm.current_realm(),nullptr);
    result->define_direct_property(key("paths"sv),paths,JS::default_attributes);
    result->define_direct_property(key("generation"sv),JS::PrimitiveString::create_from_unsigned_integer(vm,files.value().generation),JS::default_attributes);
    result->define_direct_property(key("cut"sv),JS::Value(files.value().cut),JS::default_attributes);
    return promise(vm,true,result);
}
static JS::ThrowCompletionOr<JS::Value> complete_transfer(u64 view,JS::VM& vm)
{
    if(!live(view) || !vm.argument(0).is_string() || !vm.argument(1).is_boolean())return promise(vm,false);
    auto text=TRY(vm.argument(0).to_string(vm));
    if(text.is_empty() || text.bytes().size()>20)return promise(vm,false);
    for(auto c:text.bytes())if(c<'0' || c>'9')return promise(vm,false);
    auto generation=text.to_number<u64>(TrimWhitespace::No);
    if(!generation.has_value())return promise(vm,false);
    auto result=host->complete_transfer(view,generation.value(),vm.argument(1).as_bool());
    dbgln("derp-native clipboard-complete view={} generation={} success={} accepted={}",view,generation.value(),vm.argument(1).as_bool(),!result.is_error());
    return promise(vm,!result.is_error());
}
static JS::ThrowCompletionOr<JS::Value> unavailable(u64,JS::VM& vm) { return promise(vm,false); }
JS::ThrowCompletionOr<JS::Value> request_close(u64 view, JS::VM& vm)
{
    if (!live(view)) return promise(vm,false);
    auto token=host->begin_close(view);
    if (token.is_error()) return promise(vm,false);
    auto results=emit(vm,"_close"sv,JS::js_undefined());
    if (results.is_error()) {
        (void)host->finish_close(view,token.value(),false);
        return results.release_error();
    }
    auto constructor=TRY(vm.get_global_object().get(vm.names.Promise));
    auto all=TRY(constructor.as_object().get(vm.names.all));
    auto pending=TRY(JS::call(vm,all,constructor,results.release_value()));
    auto success=JS::NativeFunction::create(*vm.current_realm(),[view,id=token.value()](JS::VM& vm)->JS::ThrowCompletionOr<JS::Value>{
        auto result=promise(vm,live(view) && !host->finish_close(view,id,true).is_error());
        auto bridge=TRY(object(vm));bridge->define_direct_property(key("_closing"sv),JS::js_undefined(),JS::default_attributes);
        return result;
    },0);
    auto failure=JS::NativeFunction::create(*vm.current_realm(),[view,id=token.value()](JS::VM& vm)->JS::ThrowCompletionOr<JS::Value>{
        if (live(view)) (void)host->finish_close(view,id,false);
        auto bridge=TRY(object(vm));bridge->define_direct_property(key("_closing"sv),JS::js_undefined(),JS::default_attributes);
        return promise(vm,false);
    },1);
    auto then=TRY(pending.as_object().get(vm.names.then));
    auto completion=TRY(JS::call(vm,then,pending,success,failure));
    auto bridge=TRY(object(vm));bridge->define_direct_property(key("_closing"sv),completion,JS::default_attributes);
    return completion;
}
void install_bindings(JS::Realm& realm, JS::Object& global, u64 view)
{
    VERIFY(live(view));
    static AluminOSShell::Method const methods[] = {
        {"onOpen"sv,1,on_open},{"onBeforeClose"sv,1,on_close},
        {"ready"sv,0,ready},{"open"sv,2,open},{"openResolved"sv,1,open_resolved},{"openRoot"sv,0,root},
        {"reopenClosed"sv,0,reopen_closed},{"copy"sv,1,copy_files},{"cut"sv,1,cut_files},{"hasFileClipboard"sv,0,has_files},{"readFileClipboard"sv,0,file_clipboard},{"completeFileClipboard"sv,2,complete_transfer},
        {"close"sv,0,request_close},{"drag"sv,1,unavailable},{"paste"sv,1,unavailable},
        {"importDrop"sv,2,unavailable},{"openDrop"sv,1,unavailable},
    };
    AluminOSShell::install_bindings(realm,global,view,"derpDesktop"sv,methods);
}
}
