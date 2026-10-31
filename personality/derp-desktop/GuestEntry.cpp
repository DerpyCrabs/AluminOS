#include "GuestEntry.h"
#include "Feed.h"
#include <LibURL/URL.h>
#include <LibURL/Parser.h>
#include "AppProfile.h"
#include "Bindings.h"
#include "../browser-shell/Embedding.h"
#include <AK/HashMap.h>
#include <aluminos/browser-v1.h>
namespace {
enum class Producer : uint32_t { NeverStarted=0, Running=1, Draining=2 };
struct AppProducer { Producer phase; URL::URL origin; };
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
}
extern "C" DerpCreateResult aluminos_derp_v1_create(uint64_t view,uint32_t width,uint32_t height,uint8_t const* url,size_t length)
{
    aluminos_browser_v1_assert_owner_thread();
    // The native Registry allocates identities; the same owner allocates then
    // invokes this function without yielding. A retry never reuses an identity.
    if (view<=last_attempt || producers.contains(view)) return {1,static_cast<uint32_t>(Producer::Draining)};
    last_attempt=view;
    if (!width || !height || !url || !length)
        return {1,static_cast<uint32_t>(Producer::NeverStarted)};
    auto parsed=URL::Parser::basic_parse(StringView{reinterpret_cast<char const*>(url),length});
    if(!parsed.has_value() || parsed->scheme()!="https"sv || parsed->serialized_host().is_empty())
        return {1,static_cast<uint32_t>(Producer::NeverStarted)};
    // Request observers can run inside factory construction. Retain origin in
    // the existing producer lifetime record before the first ordinary request.
    producers.set(view,{Producer::NeverStarted,parsed.release_value()});
    auto result=aluminos_shell_v1_open_url_result(view,width,height,url,length,AluminOSDerp::install_bindings,&profile());
    // Only the factory's construction lifetime can prove NeverStarted.
    auto producer=static_cast<Producer>(result.producer_state);
    VERIFY(result.producer_state<=2);
    if (producer!=Producer::NeverStarted) producers.find(view)->value.phase=producer;
    else producers.remove(view);
    return {result.status,result.producer_state};
}
extern "C" uint32_t aluminos_derp_v1_stop(uint64_t view)
{
    aluminos_browser_v1_assert_owner_thread();
    auto producer=producers.find(view);if (producer==producers.end()) return 2;
    auto status=aluminos_shell_v1_close(view);
    // An initialization failure is already in the factory's retiring roots.
    if (status && !(status==2 && producer->value.phase==Producer::Draining)) return status;
    producer->value.phase=Producer::Draining;
    aluminos_shell_v1_collect_retired();return 0;
}
extern "C" uint32_t aluminos_derp_v1_quiescent(uint64_t view)
{
    aluminos_browser_v1_assert_owner_thread();
    auto producer=producers.find(view);if (producer==producers.end() || producer->value.phase!=Producer::Draining) return 2;
    aluminos_shell_v1_collect_retired();
    return aluminos_shell_v1_stopped(view);
}
extern "C" void aluminos_derp_v1_forget(uint64_t view)
{
    aluminos_browser_v1_assert_owner_thread();
    VERIFY(aluminos_shell_v1_stopped(view));
    aluminos_shell_v1_forget_stopped(view);producers.remove(view);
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
