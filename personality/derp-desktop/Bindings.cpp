#include "../browser-shell/Trace.h"
#include "Bindings.h"
#include "ScriptValues.h"
#include "Feed.h"
#include "../browser-shell/Embedding.h"
#include "../browser-shell/Bindings.h"
#include <AK/Utf16FlyString.h>
#include <AK/ByteBuffer.h>
#include <AK/NumericLimits.h>
#include <LibGC/Root.h>
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/JSONObject.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/NativeFunction.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/PrimitiveString.h>
#include <LibJS/Runtime/Promise.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Window.h>
#include <aluminos/browser-v1.h>
extern "C" uint32_t aluminos_derp_v1_reopen_trace(uint64_t, uint32_t, uint32_t);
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
static bool live(u64 view) { return host && host->live(view); }
static JS::ThrowCompletionOr<GC::Ref<JS::Object>> object(JS::VM& vm)
{
    auto value = TRY(vm.global_object().get(key("derpDesktop"sv)));
    if (!value.is_object()) return vm.throw_completion<JS::TypeError>(u"Missing desktop bridge"sv);
    return value.as_object();
}
static JS::ThrowCompletionOr<JS::Value> subscribe(u64 view, JS::VM& vm, StringView name)
{
    if (!live(view)) return vm.throw_completion<JS::TypeError>(u"Retired desktop view"sv);
    if (!vm.argument(0).is_function()) return vm.throw_completion<JS::TypeError>(u"Expected event callback"sv);
    auto bridge = TRY(object(vm));
    auto value = TRY(bridge->get(key(name)));
    GC::Ref<JS::Object> callbacks = value.is_object() ? GC::Ref(value.as_object()) : GC::Ref<JS::Object>(TRY(JS::Array::create(*vm.current_realm(), 0)));
    auto length = TRY(callbacks->get(vm.names.length)).to_length(vm);
    auto index = TRY(length);
    if (index >= NumericLimits<u32>::max()) return vm.throw_completion<JS::RangeError>(u"Desktop callback array index exhausted"sv);
    TRY(callbacks->create_data_property_or_throw(index, vm.argument(0)));
    bridge->define_direct_property(key(name), callbacks, JS::default_attributes);
    return JS::NativeFunction::create(*vm.current_realm(), GC::create_function(GC::Heap::the(),
        GC::captures(view, index, *callbacks), [](u64 view, u64 index, JS::Object& callbacks, JS::VM&) -> JS::ThrowCompletionOr<JS::Value> {
        if (live(view)) callbacks.define_direct_property(index, JS::js_undefined(), JS::default_attributes);
        return JS::js_undefined();
    }), 0);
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
    if (length > NumericLimits<u32>::max()) return vm.throw_completion<JS::RangeError>(u"Invalid desktop callback array length"sv);
    for (u64 i=0; i<length; ++i) {
        auto callback = TRY(array.get(i));
        if (!callback.is_function()) continue;
        TRY(results->create_data_property_or_throw(i, TRY(JS::call(vm, callback, JS::js_undefined(), argument))));
    }
    return results;
}
static JS::ThrowCompletionOr<JS::Value> trace(u64 view, JS::VM& vm)
{
    if (!live(view)) return JS::js_undefined();
    for (size_t i=0;i<4;++i) if (!vm.argument(i).is_number()) return JS::js_undefined();
    auto phase=TRY(vm.argument(0).to_u32(vm));
    auto operation=TRY(vm.argument(1).to_u32(vm));
    auto kind=TRY(vm.argument(2).to_u32(vm));
    auto path=TRY(vm.argument(3).to_u32(vm));
    // 15..17 are execution observations, deliberately separate from model
    // readiness (10): an animation heartbeat must not acknowledge file data.
    if (!((phase>=10 && phase<=13) || (phase>=15 && phase<=17))
        || !operation || (kind!=1 && kind!=2)) return JS::js_undefined();
    aluminos_ux_trace_v1_record(phase,view,operation,(static_cast<u64>(kind)<<32)|path);
    return JS::js_undefined();
}
static JS::ThrowCompletionOr<JS::Value> ready(u64 view, JS::VM& vm)
{
    if (!live(view)) return promise(vm,false);
    auto target = host->ready(view);
    if (target.is_error()) return promise(vm,false);
    auto value = JS::Object::create(*vm.current_realm(),nullptr);
    value->define_direct_property(key("path"sv), js_string(vm, target.value().path), JS::default_attributes);
    value->define_direct_property(key("isDirectory"sv), JS::Value(target.value().directory), JS::default_attributes);
    value->define_direct_property(key("mediaType"sv), js_string(vm, target.value().media_type), JS::default_attributes);
    value->define_direct_property(key("reader"sv), JS::Value(target.value().reader), JS::default_attributes);
    TRY(emit(vm,"_open"sv,value));
    AluminOSShell::Trace::record(AluminOSShell::Trace::BridgeReady,view);
    dbgln("derp-native ready view={}",view);
    return promise(vm,true);
}
static Optional<Web::HTML::CrossProcessId> source_document(u64 view, JS::VM& vm)
{
    if (!live(view)) return {};
    return source_document(vm, AluminOSShell::active_document(view));
}
static JS::ThrowCompletionOr<JS::Value> launch_target(u64 view, JS::VM& vm, JS::Value input, Optional<bool> reader_override={}, Optional<Web::HTML::CrossProcessId> expected_document={})
{
    if (!live(view) || !input.is_object()) return promise(vm,false);
    auto& value=input.as_object();
    auto path=TRY(value.get(key("path"sv)));
    auto directory=TRY(value.get(key("isDirectory"sv)));
    auto media=TRY(value.get(key("mediaType"sv)));
    auto reader=TRY(value.get(key("reader"sv)));
    if (!path.is_string() || !media.is_string() || !directory.is_boolean() || (!reader.is_undefined() && !reader.is_boolean())) return promise(vm,false);
    auto text=TRY(path.to_utf16_string(vm)).to_utf8();auto media_type=TRY(media.to_utf16_string(vm)).to_utf8();
    if (expected_document.has_value() && source_document(view,vm)!=expected_document.value()) return promise(vm,false);
    Target target{move(text),directory.as_bool(),move(media_type),reader_override.value_or(reader.to_boolean())};
    return promise(vm,!host->open_resolved(view,target).is_error());
}
static JS::ThrowCompletionOr<JS::Value> continue_open(JS::VM& vm, JS::Value pending, GC::Ref<JS::NativeFunction> callback)
{
    if (!pending.is_object()) return vm.throw_completion<JS::TypeError>(u"Invalid metadata response promise"sv);
    auto then=TRY(pending.as_object().get(vm.names.then));
    return JS::call(vm,then,pending,callback);
}
static JS::ThrowCompletionOr<JS::Value> open(u64 view, JS::VM& vm)
{
    if (!live(view)) return promise(vm,false);
    auto path=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8();
    auto reader=vm.argument(1).to_boolean();
    if (path.is_empty()) return promise(vm,!host->open(view,path,reader).is_error());
    auto document=source_document(view,vm);
    if (!document.has_value()) return promise(vm,false);
    // The ordinary client API supplies a path, just like Qt. Resolve it through
    // authenticated app HTTP before using the existing typed native launcher.
    auto payload=GC::make_root(JS::Object::create(*vm.current_realm(),nullptr));
    payload->define_direct_property(key("path"sv),js_string(vm,path),JS::default_attributes);
    payload->define_direct_property(key("absolute"sv),JS::Value(false),JS::default_attributes);
    auto body=TRY(JS::JSONObject::stringify_impl(vm,payload,JS::js_undefined(),JS::js_undefined()));
    if (!body.has_value()) return promise(vm,false);
    auto headers=GC::make_root(JS::Object::create(*vm.current_realm(),nullptr));
    headers->define_direct_property(key("Content-Type"sv),js_string(vm,"application/json"sv),JS::default_attributes);
    auto options=GC::make_root(JS::Object::create(*vm.current_realm(),nullptr));
    options->define_direct_property(key("method"sv),js_string(vm,"POST"sv),JS::default_attributes);
    options->define_direct_property(key("credentials"sv),js_string(vm,"same-origin"sv),JS::default_attributes);
    options->define_direct_property(key("headers"sv),headers,JS::default_attributes);
    options->define_direct_property(key("body"sv),js_string(vm,body.release_value()),JS::default_attributes);
    auto fetch=TRY(vm.global_object().get(key("fetch"sv)));
    auto pending=TRY(JS::call(vm,fetch,&vm.global_object(),js_string(vm,"https://aluminos.test/api/desktop/resolve"sv),options));
    // Promise reactions trace the callbacks. C++ captures retain only scalars,
    // never an untraced Document, Realm, response or JS value across the fetch.
    auto resolved=JS::NativeFunction::create(*vm.current_realm(),GC::create_function(GC::Heap::the(), GC::captures(view, document.value(), reader), [](u64 view, Web::HTML::CrossProcessId id, bool reader, JS::VM& vm)->JS::ThrowCompletionOr<JS::Value> {
        if (source_document(view,vm)!=id || !vm.argument(0).is_object()) return promise(vm,false);
        auto response=vm.argument(0);
        auto ok=TRY(response.as_object().get(key("ok"sv)));
        if (!ok.is_boolean() || !ok.as_bool()) return promise(vm,false);
        auto json=TRY(response.as_object().get(key("json"sv)));
        auto pending=TRY(JS::call(vm,json,response));
        auto launch=JS::NativeFunction::create(*vm.current_realm(),GC::create_function(GC::Heap::the(), GC::captures(view, id, reader), [](u64 view, Web::HTML::CrossProcessId id, bool reader, JS::VM& vm)->JS::ThrowCompletionOr<JS::Value> {
            if (source_document(view,vm)!=id) return promise(vm,false);
            return launch_target(view,vm,vm.argument(0),reader,id);
        }), 1);
        return continue_open(vm,pending,launch);
    }), 1);
    return continue_open(vm,pending,resolved);
}
static JS::ThrowCompletionOr<JS::Value> open_resolved(u64 view, JS::VM& vm)
{
    return launch_target(view,vm,vm.argument(0));
}
static JS::ThrowCompletionOr<JS::Value> root(u64 view, JS::VM& vm)
{
    return promise(vm,live(view) && !host->open(view,""sv,false).is_error());
}
static JS::ThrowCompletionOr<JS::Value> reopen_closed(u64 view, JS::VM& vm)
{
    AluminOSShell::run_on_desktop([&] { (void)aluminos_derp_v1_reopen_trace(view,0,0); });
    auto valid=live(view);
    AluminOSShell::run_on_desktop([&] { (void)aluminos_derp_v1_reopen_trace(view,1,valid?0:1); });
    auto accepted=valid && !host->reopen_closed(view).is_error();
    AluminOSShell::run_on_desktop([&] { (void)aluminos_derp_v1_reopen_trace(view,2,accepted?0:1); });
    return promise(vm,accepted);
}
static JS::ThrowCompletionOr<JS::Value> copy(u64 view, JS::VM& vm, bool cut)
{
    if (!live(view) || !vm.argument(0).is_object()) return promise(vm,false);
    auto& array = vm.argument(0).as_object();
    auto length = TRY(TRY(array.get(vm.names.length)).to_length(vm));
    if (!length) return promise(vm,false);
    Vector<String> paths;
    for (size_t i=0; i<length; ++i) {
        auto path = TRY(TRY(array.get(i)).to_utf16_string(vm)).to_utf8();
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
        TRY(paths->create_data_property_or_throw(i,js_string(vm,files.value().paths[i])));
    auto result=JS::Object::create(*vm.current_realm(),nullptr);
    result->define_direct_property(key("paths"sv),paths,JS::default_attributes);
    result->define_direct_property(key("generation"sv),JS::PrimitiveString::create_from_unsigned_integer(vm,files.value().generation),JS::default_attributes);
    result->define_direct_property(key("cut"sv),JS::Value(files.value().cut),JS::default_attributes);
    return promise(vm,true,result);
}
static JS::ThrowCompletionOr<JS::Value> complete_transfer(u64 view,JS::VM& vm)
{
    if(!live(view) || !vm.argument(0).is_string() || !vm.argument(1).is_boolean())return promise(vm,false);
    auto text=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8();
    if(text.is_empty())return promise(vm,false);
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
    auto constructor=TRY(vm.global_object().get(vm.names.Promise));
    auto all=TRY(constructor.as_object().get(vm.names.all));
    auto pending=TRY(JS::call(vm,all,constructor,results.release_value()));
    auto success=JS::NativeFunction::create(*vm.current_realm(),GC::create_function(GC::Heap::the(), GC::captures(view, token.value()), [](u64 view, u64 id, JS::VM& vm)->JS::ThrowCompletionOr<JS::Value>{
        auto result=promise(vm,live(view) && !host->finish_close(view,id,true).is_error());
        auto bridge=TRY(object(vm));bridge->define_direct_property(key("_closing"sv),JS::js_undefined(),JS::default_attributes);
        return result;
    }), 0);
    auto failure=JS::NativeFunction::create(*vm.current_realm(),GC::create_function(GC::Heap::the(), GC::captures(view, token.value()), [](u64 view, u64 id, JS::VM& vm)->JS::ThrowCompletionOr<JS::Value>{
        if (live(view)) (void)host->finish_close(view,id,false);
        auto bridge=TRY(object(vm));bridge->define_direct_property(key("_closing"sv),JS::js_undefined(),JS::default_attributes);
        return promise(vm,false);
    }), 1);
    auto then=TRY(pending.as_object().get(vm.names.then));
    auto completion=TRY(JS::call(vm,then,pending,success,failure));
    auto bridge=TRY(object(vm));bridge->define_direct_property(key("_closing"sv),completion,JS::default_attributes);
    return completion;
}
// Feed calls are synchronous. No Promise continuation can reorder subscription
// authority relative to a source callback or its refcount transition.
static JS::ThrowCompletionOr<u64> feed_id(JS::VM& vm,JS::Value value,bool optional=false)
{
    if(optional && value.is_undefined())return 0;
    if(!value.is_string())return vm.throw_completion<JS::TypeError>(u"Expected opaque feed ID"sv);
    auto text=TRY(value.to_utf16_string(vm)).to_utf8();
    if(text.is_empty())return vm.throw_completion<JS::TypeError>(u"Invalid feed ID"sv);
    for(auto c:text.bytes())if(c<'0'||c>'9')return vm.throw_completion<JS::TypeError>(u"Invalid feed ID"sv);
    auto id=text.to_number<u64>(TrimWhitespace::No);
    if(!id.has_value()||!id.value())return vm.throw_completion<JS::TypeError>(u"Invalid feed ID"sv);
    return id.value();
}
static JS::ThrowCompletionOr<JS::Value> feed_result(JS::VM& vm,FeedResult result,bool subscription=false)
{
    if(result.status==2)return vm.throw_completion<JS::RangeError>(u"Native feed mailbox is full; resync required"sv);
    if(result.status)return vm.throw_completion<JS::TypeError>(u"Native feed rejected: capacity or lifecycle"sv);
    if(!subscription)return JS::Value(result.accepted!=0);
    auto value=JS::Object::create(*vm.current_realm(),nullptr);
    value->define_direct_property(key("channel"sv),JS::PrimitiveString::create_from_unsigned_integer(vm,result.channel),JS::default_attributes);
    value->define_direct_property(key("subscription"sv),JS::PrimitiveString::create_from_unsigned_integer(vm,result.epoch),JS::default_attributes);
    return value;
}
template<typename Operation, typename... Args>
static FeedResult desktop_feed(Operation operation, Args... args)
{
    FeedResult result { 1, 0, 0, 0 };
    AluminOSShell::run_on_desktop([&] { result = operation(args...); });
    return result;
}

static JS::ThrowCompletionOr<JS::Value> feed_subscribe(u64 view,JS::VM& vm)
{
    return feed_result(vm,desktop_feed(aluminos_derp_v1_feed_subscribe,view,TRY(feed_id(vm,vm.argument(0),true))),true);
}
static JS::ThrowCompletionOr<JS::Value> feed_unsubscribe(u64 view,JS::VM& vm)
{
    return feed_result(vm,desktop_feed(aluminos_derp_v1_feed_unsubscribe,view,TRY(feed_id(vm,vm.argument(0))),TRY(feed_id(vm,vm.argument(1)))));
}
static JS::ThrowCompletionOr<JS::Value> feed_online(u64 view,JS::VM& vm)
{
    if(!vm.argument(1).is_boolean())return vm.throw_completion<JS::TypeError>(u"Expected online state"sv);
    return feed_result(vm,desktop_feed(aluminos_derp_v1_feed_online,view,TRY(feed_id(vm,vm.argument(0))),vm.argument(1).as_bool()));
}
static JS::ThrowCompletionOr<JS::Value> feed_disconnected(u64 view,JS::VM& vm)
{
    return feed_result(vm,desktop_feed(aluminos_derp_v1_feed_disconnected,view,TRY(feed_id(vm,vm.argument(0))),TRY(feed_id(vm,vm.argument(1)))));
}
static JS::ThrowCompletionOr<JS::Value> feed_resync(u64 view,JS::VM& vm)
{
    return feed_result(vm,desktop_feed(aluminos_derp_v1_feed_resync,view,TRY(feed_id(vm,vm.argument(0))),TRY(feed_id(vm,vm.argument(1)))));
}
static JS::ThrowCompletionOr<JS::Value> feed_drain(u64 view,JS::VM& vm)
{
    return feed_result(vm,desktop_feed(aluminos_derp_v1_feed_drain,view,TRY(feed_id(vm,vm.argument(0))),TRY(feed_id(vm,vm.argument(1)))));
}
static JS::ThrowCompletionOr<JS::Value> feed_publish(u64 view,JS::VM& vm)
{
    auto channel=TRY(feed_id(vm,vm.argument(0)));auto lease=TRY(feed_id(vm,vm.argument(1)));
    if(!vm.argument(2).is_object())return vm.throw_completion<JS::TypeError>(u"Expected typed feed event"sv);
    auto& event=vm.argument(2).as_object();String fields[4];uint32_t present=0;
    StringView names[]={"type"sv,"path"sv,"oldPath"sv,"newPath"sv};
    for(size_t i=0;i<4;++i){
        auto value=TRY(event.get(key(names[i])));
        if(i && value.is_undefined())continue;
        if(!value.is_string())return vm.throw_completion<JS::TypeError>(u"Expected event string"sv);
        fields[i]=TRY(value.to_utf16_string(vm)).to_utf8();
        if(i)present|=1<<(i-1);
    }
    auto bytes=[](String const& s){return FeedBytes{s.bytes().data(),s.bytes().size()};};
    return feed_result(vm,desktop_feed(aluminos_derp_v1_feed_publish,view,channel,lease,FeedEvent {bytes(fields[0]),bytes(fields[1]),bytes(fields[2]),bytes(fields[3]),present}));
}
static JS::ThrowCompletionOr<JS::Value> on_feed(u64 view,JS::VM& vm){return subscribe(view,vm,"_feed"sv);}
struct FeedInvocation {
    u64 channel, epoch;
    u32 kind, present;
    String fields[4];
};

static uint32_t deliver_feed(FeedInvocation const& input, JS::VM& vm)
{
    auto message=JS::Object::create(*vm.current_realm(),nullptr);
    StringView names[]={"start"sv,"stop"sv,"data"sv};
    if(input.kind>2)return 1;
    message->define_direct_property(key("kind"sv),js_string(vm,names[input.kind]),JS::default_attributes);
    message->define_direct_property(key("channel"sv),JS::PrimitiveString::create_from_unsigned_integer(vm,input.channel),JS::default_attributes);
    message->define_direct_property(key("epoch"sv),JS::PrimitiveString::create_from_unsigned_integer(vm,input.epoch),JS::default_attributes);
    if(input.kind==2){
        auto event=JS::Object::create(*vm.current_realm(),nullptr);
        StringView keys[]={"type"sv,"path"sv,"oldPath"sv,"newPath"sv};
        for(size_t i=0;i<4;++i){
            if(i && !(input.present&(1<<(i-1))))continue;
            event->define_direct_property(key(keys[i]),js_string(vm,input.fields[i]),JS::default_attributes);
        }
        message->define_direct_property(key("data"sv),event,JS::default_attributes);
    }
    auto result=emit(vm,"_feed"sv,message);return result.is_error()?6:0;
}
namespace {
struct ConnectionOutput {
    u64 generation;u32 state,selected,pending,switching,error,in_os_available;
    u8* origin;size_t capacity,size;
    u8* pending_origin;size_t pending_capacity,pending_size;
};
static_assert(sizeof(ConnectionOutput)==80);
struct ConnectionBytes {u8 const* data;size_t size;};
extern "C" u64 aluminos_derp_v1_connection_revision();
extern "C" u32 aluminos_derp_v1_connection_snapshot(u64,ConnectionOutput*);
extern "C" u32 aluminos_derp_v1_connection_command(u64,u32,ConnectionBytes);
Utf16View connection_error(u32 status){
    Utf16View names[]={u""sv,u"InvalidOrigin"sv,u"UnsupportedTransport"sv,u"InOsUnavailable"sv,u"Busy"sv,u"NotDrained"sv,u"CloseVeto"sv,u"Capacity"sv,u"Stale"sv,u"Exhausted"sv,u"Transport"sv};
    return status<sizeof(names)/sizeof(names[0])?names[status]:u"NativeConnectionError"sv;
}
JS::Value connection_choice(JS::VM& vm,u32 kind,StringView origin){
    if(!kind)return JS::js_null();
    auto choice=JS::Object::create(*vm.current_realm(),nullptr);
    choice->define_direct_property(key("kind"sv),js_string(vm,kind==1?"in-os"sv:"external"sv),JS::default_attributes);
    if(kind==2)choice->define_direct_property(key("origin"sv),js_string(vm,origin),JS::default_attributes);
    return choice;
}
JS::ThrowCompletionOr<JS::Value> get_connection(u64 view,JS::VM& vm){
    ConnectionOutput out{};ByteBuffer origin,pending;
    for(;;){
        out.origin=origin.data();out.capacity=origin.size();out.pending_origin=pending.data();out.pending_capacity=pending.size();
        u32 status = 6;
        AluminOSShell::run_on_desktop([&] { status = aluminos_derp_v1_connection_snapshot(view, &out); });
        if(status==7 && (out.size>origin.size()||out.pending_size>pending.size())){
            auto a=origin.try_resize(out.size);auto b=pending.try_resize(out.pending_size);
            if(a.is_error()||b.is_error())return vm.throw_completion<JS::RangeError>(u"Capacity"sv);
            continue;
        }
        if(status)return vm.throw_completion<JS::TypeError>(connection_error(status));
        if(out.size>origin.size()||out.pending_size>pending.size()||out.state>3||out.selected>2||out.pending>2||out.in_os_available>1)
            return vm.throw_completion<JS::TypeError>(u"Invalid native connection snapshot"sv);
        break;
    }
    auto result=JS::Object::create(*vm.current_realm(),nullptr);
    StringView states[]={"disconnected"sv,"connecting"sv,"connected"sv,"failed"sv};
    result->define_direct_property(key("generation"sv),JS::PrimitiveString::create_from_unsigned_integer(vm,out.generation),JS::default_attributes);
    result->define_direct_property(key("state"sv),js_string(vm,states[out.state]),JS::default_attributes);
    result->define_direct_property(key("selected"sv),connection_choice(vm,out.selected,{reinterpret_cast<char const*>(origin.data()),out.size}),JS::default_attributes);
    result->define_direct_property(key("pending"sv),connection_choice(vm,out.pending,{reinterpret_cast<char const*>(pending.data()),out.pending_size}),JS::default_attributes);
    result->define_direct_property(key("switching"sv),JS::Value(out.switching!=0),JS::default_attributes);
    result->define_direct_property(key("inOsAvailable"sv),JS::Value(out.in_os_available!=0),JS::default_attributes);
    result->define_direct_property(key("error"sv),out.error?JS::Value(JS::PrimitiveString::create(vm, connection_error(out.error))):JS::js_null(),JS::default_attributes);
    return result;
}
JS::ThrowCompletionOr<JS::Value> connection_command(u64 view,JS::VM& vm,u32 action){
    String text;
    if(action==1){
        if(!vm.argument(0).is_string())return vm.throw_completion<JS::TypeError>(u"InvalidOrigin"sv);
        text=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8();
    }
    auto bytes = text.bytes();
    u32 status = 6;
    AluminOSShell::run_on_desktop([&] { status = aluminos_derp_v1_connection_command(view, action, {bytes.data(), bytes.size()}); });
    if(status==7)return vm.throw_completion<JS::RangeError>(connection_error(status));
    if(status)return vm.throw_completion<JS::TypeError>(connection_error(status));
    return get_connection(view,vm);
}
JS::ThrowCompletionOr<JS::Value> connect_external(u64 v,JS::VM& vm){return connection_command(v,vm,1);}
JS::ThrowCompletionOr<JS::Value> disconnect(u64 v,JS::VM& vm){return connection_command(v,vm,2);}
JS::ThrowCompletionOr<JS::Value> retry(u64 v,JS::VM& vm){return connection_command(v,vm,3);}
JS::ThrowCompletionOr<JS::Value> select_in_os(u64 v,JS::VM& vm){return connection_command(v,vm,4);}
}
u64 connection_revision(){return aluminos_derp_v1_connection_revision();}
void install_connection_bindings(JS::Realm& realm,JS::Object& global,u64 view){
    static AluminOSShell::Method const methods[]={
        {"getConnection"sv,0,get_connection},{"connectExternal"sv,1,connect_external},
        {"disconnect"sv,0,disconnect},{"retry"sv,0,retry},{"selectInOs"sv,0,select_in_os},
    };
    AluminOSShell::install_bindings(realm,global,view,"derpConnection"sv,methods);
}
void install_bindings(JS::Realm& realm, JS::Object& global, u64 view)
{
    VERIFY(live(view));
    // The native engine has no shared-worker agent scheduler. Advertise that
    // absence before app scripts run so their existing EventSource fallback is
    // selected instead of an exposed constructor which always rejects.
    global.define_direct_property(key("SharedWorker"sv), JS::js_undefined(), JS::default_attributes);
    dbgln("derp-native capability view={} SharedWorker=unavailable",view);
    static AluminOSShell::Method const methods[] = {
        {"onAdminFeed"sv,1,on_feed},{"feedSubscribe"sv,1,feed_subscribe},{"feedUnsubscribe"sv,2,feed_unsubscribe},{"feedOnline"sv,2,feed_online},{"feedDisconnected"sv,2,feed_disconnected},{"feedResync"sv,2,feed_resync},{"feedDrain"sv,2,feed_drain},{"feedPublish"sv,3,feed_publish},
        {"onOpen"sv,1,on_open},{"onBeforeClose"sv,1,on_close},
        {"trace"sv,4,trace},{"ready"sv,0,ready},{"open"sv,2,open},{"openResolved"sv,1,open_resolved},{"openRoot"sv,0,root},
        {"reopenClosed"sv,0,reopen_closed},{"copy"sv,1,copy_files},{"cut"sv,1,cut_files},{"hasFileClipboard"sv,0,has_files},{"readFileClipboard"sv,0,file_clipboard},{"completeFileClipboard"sv,2,complete_transfer},
        {"close"sv,0,request_close},{"drag"sv,1,unavailable},{"paste"sv,1,unavailable},
        {"importDrop"sv,2,unavailable},{"openDrop"sv,1,unavailable},
    };
    AluminOSShell::install_bindings(realm,global,view,"derpDesktop"sv,methods);
}
}

extern "C" uint32_t aluminos_derp_v1_feed_deliver(uint64_t view,uint64_t channel,uint64_t epoch,uint32_t kind,AluminOSDerp::FeedEvent event, void (*completed)(u64, u32), u64 sequence)
{
    aluminos_browser_v1_assert_owner_thread();
    AluminOSDerp::FeedInvocation invocation { channel, epoch, kind, event.present, {} };
    AluminOSDerp::FeedBytes fields[] { event.type, event.path, event.old_path, event.new_path };
    if (kind == 2) {
        for (size_t i = 0; i < 4; ++i) {
            if (i && !(event.present & (1u << (i - 1)))) continue;
            auto text = String::from_utf8({ fields[i].data, fields[i].size });
            if (text.is_error()) return 1;
            invocation.fields[i] = text.release_value();
        }
    }
    return AluminOSShell::post_document_event(view, [invocation = move(invocation)](u64, JS::VM& vm) {
        return AluminOSDerp::deliver_feed(invocation, vm);
    }, [completed, sequence](u32 status) { completed(sequence, status); });
}
