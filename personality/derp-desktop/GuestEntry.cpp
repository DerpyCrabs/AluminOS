#include "GuestEntry.h"
#include "Feed.h"
#include <LibURL/URL.h>
#include <LibURL/Parser.h>
#include "AppProfile.h"
#include "Bindings.h"
#include "../browser-shell/Embedding.h"
#include <AK/HashMap.h>
#include <AK/Utf16FlyString.h>
#include <LibGC/Root.h>
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Promise.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/WindowProxy.h>
#include "../browser-shell/Bindings.h"
#include <aluminos/browser-v1.h>
namespace {
enum class Producer : uint32_t { NeverStarted=0, Running=1, Draining=2 };
struct AppProducer { Producer phase; URL::URL origin; u64 runtime; bool attached=false; bool unmounting=false; bool closed=false; };
struct AppRuntime { URL::URL origin; bool obsolete=false; bool closed=false; bool ready=false; };
HashMap<u64,AppRuntime> runtimes;
u64 current_runtime=0;
static Utf16FlyString key(StringView text) { return Utf16FlyString::from_utf8(text); }
bool same_origin(URL::URL const& a,URL::URL const& b) {
    return a.scheme()==b.scheme() && a.serialized_host()==b.serialized_host() && a.port_or_default()==b.port_or_default();
}
HashMap<uint64_t,AppProducer> producers;
uint64_t last_attempt=2;
void request_started(u64 view,u64 request,URL::URL const& url)
{
    auto producer=producers.find(view);
    if(producer!=producers.end() && url.scheme()==producer->value.origin.scheme()
        && url.serialized_host()==producer->value.origin.serialized_host()
        && url.port_or_default()==producer->value.origin.port_or_default()
        && url.serialize_path()=="/api/events/stream"sv)
        aluminos_derp_v1_feed_request_started(view,request);
}
AluminOSShell::ViewProfile const& profile()
{
    static AluminOSShell::ViewProfile descriptor { &AluminOSDerp::app_cookies(), &AluminOSDerp::app_local_storage(), request_started, aluminos_derp_v1_feed_request_finished };
    return descriptor;
}

JS::ThrowCompletionOr<JS::Value> runtime_bridge(u64 id,JS::VM& vm)
{
    auto document=GC::make_root(AluminOSShell::active_document(id));
    auto entry=runtimes.find(id);
    if (!document || entry==runtimes.end() || !same_origin(document->url(),entry->value.origin))
        return vm.throw_completion<JS::TypeError>("Runtime document is unavailable"sv);
    return document->realm().global_object().get(key("derpRuntime"sv));
}
JS::ThrowCompletionOr<void> mount_surface(u64 view,JS::VM& vm)
{
    auto entry=producers.find(view);
    if (entry==producers.end() || !entry->value.attached || entry->value.phase!=Producer::Running) return {};
    auto runtime=runtimes.find(entry->value.runtime);
    if (runtime==runtimes.end() || !runtime->value.ready) {
        dbgln("derp-runtime pending host={} view={}",entry->value.runtime,view);
        return {};
    }
    auto bridge=TRY(runtime_bridge(entry->value.runtime,vm));
    if (!bridge.is_object()) return {};
    auto callback=TRY(bridge.as_object().get(key("_mount"sv)));
    if (!callback.is_function()) return {}; // Host module is still loading.
    auto document=GC::make_root(AluminOSShell::active_document(view));
    if (!document || !same_origin(document->url(),entry->value.origin))
        return vm.throw_completion<JS::TypeError>("Surface document changed origin"sv);
    // Use the web-visible identity shared by defaultView, window and event.view.
    auto window=document->default_view();
    if (!window) return vm.throw_completion<JS::TypeError>("Surface window is unavailable"sv);
    TRY(JS::call(vm,callback,JS::js_undefined(),window.ptr()));
    dbgln("derp-runtime mounted host={} view={}",entry->value.runtime,view);
    return {};
}
JS::ThrowCompletionOr<JS::Value> register_runtime(u64 id,JS::VM& vm)
{
    auto bridge=TRY(runtime_bridge(id,vm));
    if (!bridge.is_object() || !vm.argument(0).is_function() || !vm.argument(1).is_function() || !vm.argument(2).is_function())
        return vm.throw_completion<JS::TypeError>("Expected runtime mount, unmount and shutdown callbacks"sv);
    auto previous=TRY(bridge.as_object().get(key("_mount"sv)));
    if (!previous.is_undefined()) return vm.throw_completion<JS::TypeError>("Runtime already registered"sv);
    bridge.as_object().define_direct_property(key("_mount"sv),vm.argument(0),JS::default_attributes);
    bridge.as_object().define_direct_property(key("_unmount"sv),vm.argument(1),JS::default_attributes);
    bridge.as_object().define_direct_property(key("_shutdown"sv),vm.argument(2),JS::default_attributes);
    runtimes.find(id)->value.ready=true;
    Vector<u64> pending;
    for (auto const& entry:producers) if(entry.value.runtime==id && entry.value.attached) pending.append(entry.key);
    for (auto view:pending) TRY(mount_surface(view,vm));
    dbgln("derp-runtime ready host={} surfaces={}",id,pending.size());
    return JS::js_undefined();
}
JS::ThrowCompletionOr<JS::Value> attach_surface(u64 view,JS::VM& vm)
{
    auto entry=producers.find(view);
    auto document=GC::make_root(AluminOSShell::active_document(view));
    if (entry==producers.end() || entry->value.phase!=Producer::Running || !document
        || &document->realm().global_object()!=&vm.get_global_object()
        || !same_origin(document->url(),entry->value.origin)
        || document->url().serialize_path()!="/desktop-surface.html"sv)
        return vm.throw_completion<JS::TypeError>("Invalid app surface document"sv);
    if (entry->value.attached) return vm.throw_completion<JS::TypeError>("Surface already attached"sv);
    entry->value.attached=true;
    TRY(mount_surface(view,vm));
    return JS::js_undefined();
}
void install_runtime(JS::Realm& realm,JS::Object& global,u64 id)
{
    global.define_direct_property(key("SharedWorker"sv),JS::js_undefined(),JS::default_attributes);
    static AluminOSShell::Method const methods[]={{"register"sv,3,register_runtime}};
    AluminOSShell::install_bindings(realm,global,id,"derpRuntime"sv,methods);
}
void install_surface(JS::Realm& realm,JS::Object& global,u64 id)
{
    AluminOSDerp::install_bindings(realm,global,id);
    static AluminOSShell::Method const methods[]={{"attach"sv,0,attach_surface}};
    AluminOSShell::install_bindings(realm,global,id,"derpSurface"sv,methods);
}
JS::ThrowCompletionOr<void> unmount_surface(u64 view,JS::VM& vm)
{
    auto entry=producers.find(view);VERIFY(entry!=producers.end());
    auto bridge=TRY(runtime_bridge(entry->value.runtime,vm));
    if (!bridge.is_object()) return {};
    auto callback=TRY(bridge.as_object().get(key("_unmount"sv)));
    if (!callback.is_function()) return {}; // No app code mounted yet.
    auto document=GC::make_root(AluminOSShell::active_document(view));
    if (!document) return {};
    auto window=document->default_view();
    if (!window) return vm.throw_completion<JS::TypeError>("Surface window is unavailable"sv);
    auto result=TRY(JS::call(vm,callback,JS::js_undefined(),window.ptr()));
    if (!result.is_object() || !is<JS::Promise>(result.as_object()))
        return vm.throw_completion<JS::TypeError>("Runtime unmount must return a Promise"sv);
    vm.get_global_object().define_direct_property(key("_derpUnmount"sv),result,JS::default_attributes);
    entry->value.unmounting=true;
    return {};
}
u32 start_unmount(u64 view,JS::VM& vm)
{
    auto result=unmount_surface(view,vm);
    if(result.is_error()) { dbgln("derp-runtime unmount failed view={}: {}",view,result.error().value().to_string_without_side_effects());return 6; }
    return 0;
}
u32 unmount_ready(u64,JS::VM& vm)
{
    auto value=vm.get_global_object().get(key("_derpUnmount"sv));
    if(value.is_error() || !value.value().is_object() || !is<JS::Promise>(value.value().as_object())) return 6;
    auto& promise=as<JS::Promise>(value.value().as_object());
    if(promise.state()==JS::Promise::State::Pending) return 0;
    if(promise.state()==JS::Promise::State::Rejected) {
        dbgln("derp-runtime disposal rejected: {}",promise.result().to_string_without_side_effects());return 6;
    }
    return 1;
}
JS::ThrowCompletionOr<u32> shutdown_runtime(u64 id,JS::VM& vm)
{
    auto bridge=TRY(runtime_bridge(id,vm));
    if(!bridge.is_object()) return 1;
    auto callback=TRY(bridge.as_object().get(key("_shutdown"sv)));
    if(!callback.is_function()) return 1;
    auto pending=TRY(bridge.as_object().get(key("_shutdownPending"sv)));
    if(pending.is_undefined()) {
        pending=TRY(JS::call(vm,callback,JS::js_undefined()));
        if(!pending.is_object() || !is<JS::Promise>(pending.as_object()))
            return vm.throw_completion<JS::TypeError>("Runtime shutdown must return a Promise"sv);
        bridge.as_object().define_direct_property(key("_shutdownPending"sv),pending,JS::default_attributes);
    }
    auto& promise=as<JS::Promise>(pending.as_object());
    if(promise.state()==JS::Promise::State::Rejected)
        return vm.throw_completion<JS::TypeError>("Runtime shutdown rejected"sv);
    return promise.state()==JS::Promise::State::Fulfilled?1u:0u;
}
u32 poll_shutdown(u64 id,JS::VM& vm)
{
    auto result=shutdown_runtime(id,vm);
    if(result.is_error()){dbgln("derp-runtime shutdown failed host={}: {}",id,result.error().value().to_string_without_side_effects());return 6;}
    return result.value();
}
u32 retire_runtime(u64 id)
{
    auto runtime=runtimes.find(id);
    if(runtime==runtimes.end())return 1;
    for(auto const& entry:producers)if(entry.value.runtime==id)return 0;
    runtime->value.obsolete=true;
    if(current_runtime==id)current_runtime=0;
    if(!runtime->value.closed) {
        if(aluminos_shell_v1_invoke(id,poll_shutdown)!=1)return 0;
        if(aluminos_shell_v1_close(id))return 0;
        runtime->value.closed=true;
    }
    aluminos_shell_v1_collect_retired();
    if(!aluminos_shell_v1_stopped(id))return 0;
    aluminos_shell_v1_forget_stopped(id);runtimes.remove(id);
    dbgln("derp-runtime retired host={}",id);
    return 1;
}
void retire_unused_runtimes()
{
    Vector<u64> obsolete;
    for(auto const& runtime:runtimes)if(runtime.value.obsolete)obsolete.append(runtime.key);
    for(auto id:obsolete)retire_runtime(id);
}
}
extern "C" DerpCreateResult aluminos_derp_v1_create(uint64_t runtime,uint64_t view,uint32_t width,uint32_t height,uint8_t const* url,size_t length)
{
    aluminos_browser_v1_assert_owner_thread();
    // The native Registry allocates identities; the same owner allocates then
    // invokes this function without yielding. A retry never reuses an identity.
    if (view<=last_attempt || producers.contains(view)) return {1,static_cast<uint32_t>(Producer::Draining),0};
    last_attempt=view;
    if (!width || !height || !url || !length)
        return {1,static_cast<uint32_t>(Producer::NeverStarted),0};
    auto parsed=URL::Parser::basic_parse(StringView{reinterpret_cast<char const*>(url),length});
    if(!parsed.has_value() || parsed->scheme()!="https"sv || parsed->serialized_host().is_empty())
        return {1,static_cast<uint32_t>(Producer::NeverStarted),0};
    if (!runtime || runtime>=view) return {1,0,0};
    if(!runtimes.contains(runtime)) {
        runtimes.set(runtime,{parsed.value()});
        auto host=aluminos_shell_v1_open_url_result(runtime,1,1,url,length,install_runtime,&profile(),false);
        if(host.status) {
            if(host.producer_state==2) {auto& failed=runtimes.find(runtime)->value;failed.obsolete=true;failed.closed=true;aluminos_shell_v1_collect_retired();}
            else runtimes.remove(runtime);
            return {host.status,0,0};
        }
        if(current_runtime) runtimes.find(current_runtime)->value.obsolete=true;
        current_runtime=runtime;
        retire_unused_runtimes();
    } else if(runtimes.find(runtime)->value.obsolete || !same_origin(runtimes.find(runtime)->value.origin,parsed.value())) return {1,0,0};
    // Request observers can run inside factory construction. Retain origin in
    // the existing producer lifetime record before the first ordinary request.
    producers.set(view,{Producer::NeverStarted,parsed.value(),runtime});
    auto surface=URL::Parser::basic_parse("/desktop-surface.html"sv,parsed.value());
    VERIFY(surface.has_value());
    constexpr auto bootstrap = R"HTML(<!doctype html><html lang="en"><head><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="icon" href="data:,"><title>Derp</title></head><body><div id="root"></div><script>window.derpSurface.attach()</script></body></html>)HTML"sv;
    auto result=AluminOSShell::open_document(view,width,height,*surface,bootstrap,install_surface,&profile());
    // Only the factory's construction lifetime can prove NeverStarted.
    auto producer=static_cast<Producer>(result.producer_state);
    VERIFY(result.producer_state<=2);
    if (producer!=Producer::NeverStarted) producers.find(view)->value.phase=producer;
    else producers.remove(view);
    return {result.status,result.producer_state,1};
}
extern "C" uint32_t aluminos_derp_v1_stop(uint64_t view)
{
    aluminos_browser_v1_assert_owner_thread();
    auto producer=producers.find(view);if (producer==producers.end()) return 2;
    if (producer->value.phase==Producer::Running && producer->value.attached) {
        auto status=aluminos_shell_v1_invoke(view,start_unmount);
        if(status) return status;
    }
    if(producer->value.unmounting) {producer->value.phase=Producer::Draining;return 0;}
    auto status=aluminos_shell_v1_close(view);
    // An initialization failure is already in the factory's retiring roots.
    if (status && !(status==2 && producer->value.phase==Producer::Draining)) return status;
    producer->value.phase=Producer::Draining;producer->value.closed=true;
    aluminos_shell_v1_collect_retired();return 0;
}
extern "C" uint32_t aluminos_derp_v1_quiescent(uint64_t view)
{
    aluminos_browser_v1_assert_owner_thread();
    auto producer=producers.find(view);if (producer==producers.end() || producer->value.phase!=Producer::Draining) return 2;
    if(!producer->value.closed && producer->value.unmounting) {
        auto ready=aluminos_shell_v1_invoke(view,unmount_ready);
        if(ready!=1) return 0;
        if(aluminos_shell_v1_close(view)) return 0;
        producer->value.closed=true;
    }
    aluminos_shell_v1_collect_retired();
    return aluminos_shell_v1_stopped(view);
}
extern "C" void aluminos_derp_v1_forget(uint64_t view)
{
    aluminos_browser_v1_assert_owner_thread();
    VERIFY(aluminos_shell_v1_stopped(view));
    aluminos_shell_v1_forget_stopped(view);producers.remove(view);retire_unused_runtimes();
}
namespace {
uint32_t request_close(uint64_t view,JS::VM& vm)
{
    auto result=AluminOSDerp::request_close(view,vm);
    if (result.is_error()) {
        // Error reporting must not call user getters/toString or retain a GC
        // value beyond this owner call. Bound emitted UTF-8, including diagnostic
        // scalar snapshots; close-veto behavior remains in request_close.
        auto detail=result.error().value().to_string_without_side_effects();
        auto text=detail.bytes_as_string_view();
        dbgln("Derp close callback rejected for view {}: {}",view,text);
        return 6;
    }
    return 0;
}
}
extern "C" uint32_t aluminos_derp_v1_request_close(uint64_t view)
{
    aluminos_browser_v1_assert_owner_thread();
    return aluminos_shell_v1_request_close(view,request_close);
}

extern "C" void aluminos_derp_v1_feed_cancel(uint64_t request)
{
    aluminos_browser_v1_assert_owner_thread();
    // Native adapter revalidates this ID in its view/lease set immediately
    // before the call. Finish remains necessary after cancellation.
    aluminos_browser_v1_request_cancel(request);
    aluminos_browser_v1_response_finish(request,ALUMINOS_BROWSER_NETWORK_CANCELLED);
}

extern "C" uint32_t aluminos_derp_v1_retire_runtime(uint64_t id)
{
    aluminos_browser_v1_assert_owner_thread();
    return retire_runtime(id);
}
