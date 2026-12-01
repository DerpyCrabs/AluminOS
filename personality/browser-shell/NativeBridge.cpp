#include "NativeBridge.h"
#include "Bindings.h"
#include "../derp-desktop/GuestEntry.h"
#include "../derp-desktop/Bindings.h"
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/VM.h>
#include <LibJS/Runtime/PrimitiveString.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/ValueInlines.h>
#include <LibJS/Runtime/Realm.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/DOM/Event.h>
#include <LibWeb/DOM/CustomEvent.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/Navigable.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/HTMLElement.h>
#include <LibWeb/Layout/Node.h>
#include <AK/Debug.h>
#include <AK/ScopeGuard.h>
#include <AK/StringBuilder.h>
#include <AK/HashTable.h>
#include <LibURL/Parser.h>
#include <aluminos/browser-entry-v1.h>
#include "../libc/browser/OwnedTask.h"
#include "../libc/browser/include/aluminos/display-v1.h"
#include "../libc/browser/include/aluminos/shell-state-v1.h"

extern "C" {
struct WifiNetwork { u8 ssid[32], length, bssid[6], channel, personal; };
i32 aluminos_shell_wifi_count_v1();
u32 aluminos_shell_wifi_connect_v1(u32, u8 const*, size_t);
WifiNetwork aluminos_shell_wifi_network_v1(u32);
struct ShellOutput {i32 x,y;u32 width,height;};
ShellOutput aluminos_shell_output_v1(u32 index);
ShellWindow aluminos_shell_new_browser_v1();
u32 aluminos_shell_request_sdl_close_v1(u64 id);
u64 aluminos_shell_begin_browser_close_v1(u64 id);
u32 aluminos_shell_finish_browser_close_v1(u64 view,u32 proof);
u32 aluminos_shell_schedule_retirement_v1(AluminosBrowserTask);
struct ShellBytes {uint8_t const* data;size_t length;};
ShellBytes aluminos_shell_initial_url_v1();
u32 aluminos_shell_focus_v1(u64);
u64 aluminos_shell_decoration_v1(u64);
u64 aluminos_shell_decoration_revision_v1(u64);
void aluminos_shell_decoration_configured_v1(u64,u32,u32);
u32 aluminos_shell_open_application_v1(u32);
u32 aluminos_shell_bounds_v1(u64,i32,i32,u32,u32);
struct ShellRegion {i32 x,y;u32 width,height;u64 target;};
u32 aluminos_shell_regions_v1(u64,u64,ShellRegion const*,size_t);
}
namespace {
u64 last_revision=0;
u64 last_viewport_revision=0;
HashTable<u64> frame_captures_pending;
u64 desktop_view=0;
bool refreshing_desktop=false;
HashMap<u64,u64> decoration_windows;
HashMap<u64,String> decoration_signatures;
String theme_palette="default"_string;
String theme_mode="dark"_string;
HashTable<u64> retired_decorations;
ShellBytes desktop_html {};
using JS::Value;
GC::Ref<JS::PrimitiveString> js_string(JS::VM& vm,StringView text) {return JS::PrimitiveString::create(vm,Utf16String::from_utf8(text));}
void put(JS::Object& object,StringView name,Value value) {object.define_direct_property(Utf16FlyString::from_utf8(name),value,JS::Attribute::Enumerable);}
using Metadata = AluminOSShell::ViewMetadata;
Metadata metadata(u64 view) { return AluminOSShell::view_metadata(view); }
u64 metadata_revision=1;
String previous_signature;
void refresh_metadata(ShellSnapshot const& data) {
    StringBuilder signature;signature.appendff("{}:{}:{}:{}:{};",data.revision,data.focused,data.output_width,data.output_height,data.count);
    for (u32 i=0;i<data.output_count;++i) {auto o=aluminos_shell_output_v1(i);signature.appendff("output:{}:{}:{}:{};",o.x,o.y,o.width,o.height);}
    signature.appendff("connection:{};",AluminOSDerp::connection_revision());
#ifdef ALUMINOS_SHELL_INPUT_PROBE
    StringBuilder documents;
#endif
    for (u32 i=0;i<data.count;++i) {auto window=aluminos_shell_window_v1(i);auto m=metadata(window.view);
        signature.appendff("{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{};",window.id,window.view,window.x,window.y,window.width,window.height,window.application,window.closing,m.title.byte_count(),m.title,m.url.byte_count(),m.url,m.back,m.forward);
#ifdef ALUMINOS_SHELL_INPUT_PROBE
        if (!window.application) documents.appendff("{}:{}:{}:{}:{};",window.view,m.document,m.complete,m.url.byte_count(),m.url);
#endif
    }
    auto next=signature.to_string_without_validation();
    if (next!=previous_signature) {previous_signature=move(next);++metadata_revision;}
#ifdef ALUMINOS_SHELL_INPUT_PROBE
    // Read-only finite observation. Document readiness/identity does NOT enter
    // the UI revision or dispatch any extra event/task/checkpoint to the page.
    static String previous_documents;
    auto current_documents=documents.to_string_without_validation();
    if (current_documents!=previous_documents) {
        previous_documents=move(current_documents);
        for (u32 i=0;i<data.count;++i) {
            auto window=aluminos_shell_window_v1(i);if (!window.id || window.application) continue;
            auto m=metadata(window.view);
            dbgln("Shell browser document view={} id={} complete={} url={}",window.view,m.document,m.complete,m.url);
        }
    }
#endif
}
JS::ThrowCompletionOr<Value> snapshot(u64 surface_view,JS::VM& vm)
{
    ShellSnapshot data {};
    Optional<u64> decoration;
    u64 revision = 0, configure = 0;
    String palette, mode;
    struct Record { ShellWindow native; Metadata metadata; };
    struct Output { AluminosDisplayOutput display; Vector<u32> rates; };
    Vector<Record> records;
    Vector<Output> displays;
    Optional<Vector<WifiNetwork>> wifi;
    if (!AluminOSShell::run_on_desktop([&] {
        data = aluminos_shell_snapshot_v1();
        refresh_metadata(data);
        revision = metadata_revision;
        decoration = decoration_windows.get(surface_view);
        configure = decoration.has_value() ? aluminos_shell_decoration_revision_v1(surface_view) : 0;
        palette = theme_palette;
        mode = theme_mode;
        for (u32 i = 0; i < data.count; ++i) {
            auto window = aluminos_shell_window_v1(i);
            if (window.id && (!decoration.has_value() || *decoration == window.id))
                records.append({ window, metadata(window.view) });
        }
        for (u32 i = 0; i < data.output_count; ++i) {
            Output output { aluminos_shell_display_v1(i), {} };
            for (u32 j = 0; auto rate = aluminos_shell_refresh_option_v1(i, j); ++j)
                output.rates.append(rate);
            displays.append(move(output));
        }
        if (!decoration.has_value()) {
            auto count = aluminos_shell_wifi_count_v1();
            if (count >= 0) {
                wifi.emplace();
                for (i32 i = 0; i < count; ++i)
                    wifi->append(aluminos_shell_wifi_network_v1(i));
            }
        }
    })) return JS::js_null();
    auto& realm=*vm.current_realm();auto result=JS::Object::create(realm,nullptr);
    put(*result,"revision"sv,js_string(vm,MUST(String::formatted("{}:{}",revision,configure))));
    put(*result,"surfaceWindowId"sv,decoration.has_value()?Value(JS::PrimitiveString::create_from_unsigned_integer(vm,decoration.value())):JS::js_null());
    auto theme=JS::Object::create(realm,nullptr);
    put(*theme,"palette"sv,js_string(vm,palette));
    put(*theme,"mode"sv,js_string(vm,mode));put(*result,"theme"sv,theme);
    put(*result,"layoutRevision"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,decoration.has_value()?configure:data.viewport_revision));
    auto output=JS::Object::create(realm,nullptr);
    put(*output,"width"sv,Value(data.output_width));put(*output,"height"sv,Value(data.output_height));put(*result,"output"sv,output);
    auto outputs=TRY(JS::Array::create(realm,data.output_count));
    for (u32 i=0;i<data.output_count;++i) {
        auto native=displays[i].display;auto item=JS::Object::create(realm,nullptr);
        put(*item,"x"sv,Value(native.x));put(*item,"y"sv,Value(native.y));
        put(*item,"width"sv,Value(native.width));put(*item,"height"sv,Value(native.height));
        put(*item,"displayId"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,native.id));
        put(*item,"refreshMilliHz"sv,Value(native.refresh_millihz));
        auto rates=TRY(JS::Array::create(realm,0));
        for (u32 j=0; j<displays[i].rates.size(); ++j)
            TRY(rates->create_data_property_or_throw(j,Value(displays[i].rates[j])));
        put(*item,"refreshOptions"sv,rates);
        TRY(outputs->create_data_property_or_throw(i,item));
    }
    if (!decoration.has_value()) {
        if (wifi.has_value()) {
            auto networks = TRY(JS::Array::create(realm, wifi->size()));
            for (size_t index = 0; index < wifi->size(); ++index) {
                auto network = (*wifi)[index];
                auto item = JS::Object::create(realm, nullptr);
                StringBuilder id;
                for (auto byte : network.bssid)
                    id.appendff("{:02x}", byte);
                auto name = String::from_utf8({ network.ssid, network.length });
                put(*item, "ssid"sv, js_string(vm, name.is_error() ? StringView {} : name.value().bytes_as_string_view()));
                put(*item, "bssid"sv, js_string(vm, id.to_string_without_validation()));
                put(*item, "channel"sv, Value(static_cast<u32>(network.channel)));
                put(*item, "personal"sv, Value(network.personal != 0));
                TRY(networks->create_data_property_or_throw(index, item));
            }
            put(*result, "wifi"sv, networks);
        }
    }
    put(*result,"outputs"sv,outputs);
    put(*result,"focused"sv,data.focused?Value(JS::PrimitiveString::create_from_unsigned_integer(vm,data.focused)):JS::js_null());
    auto windows=TRY(JS::Array::create(realm,records.size()));
    for (size_t i=0;i<records.size();++i) {
        auto const& n=records[i].native;auto const& m=records[i].metadata;auto window=JS::Object::create(realm,nullptr);
        put(*window,"id"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,n.id));
        put(*window,"viewId"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,n.view));
        put(*window,"title"sv,js_string(vm,m.title));put(*window,"url"sv,js_string(vm,m.url));
        put(*window,"role"sv,js_string(vm,n.application?"application"sv:"browser"sv));put(*window,"closing"sv,Value(n.closing!=0));
        put(*window,"canGoBack"sv,Value(m.back));put(*window,"canGoForward"sv,Value(m.forward));
        auto bounds=JS::Object::create(realm,nullptr);
        put(*bounds,"x"sv,Value(n.x));put(*bounds,"y"sv,Value(n.y));put(*bounds,"width"sv,Value(n.width));put(*bounds,"height"sv,Value(n.height));
        put(*window,"bounds"sv,bounds);TRY(windows->create_data_property_or_throw(i,window));
    }
    put(*result,"windows"sv,windows);return result;
}
template<typename Operation>
bool desktop_command(Operation operation)
{
    bool accepted = false;
    return AluminOSShell::run_on_desktop([&] { accepted = operation(); }) && accepted;
}
JS::ThrowCompletionOr<Value> select_refresh(u64 view, JS::VM& vm) {
    auto output = TRY(vm.argument(0).to_u32(vm));
    auto rate = TRY(vm.argument(1).to_u32(vm));
    return Value(desktop_command([&] { return view == desktop_view && aluminos_shell_refresh_select_v1(output,rate) != 0; }));
}
JS::ThrowCompletionOr<Value> connect_wifi(u64 view, JS::VM& vm) {
    auto index = TRY(vm.argument(0).to_u32(vm));
    auto password = TRY(vm.argument(1).to_utf16_string(vm)).to_utf8();
    auto bytes = password.bytes();
    return Value(desktop_command([&] { return view == desktop_view && aluminos_shell_wifi_connect_v1(index, bytes.data(), bytes.size()) != 0; }));
}
JS::ThrowCompletionOr<Value> focus(u64,JS::VM& vm) {auto id=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8().to_number<u64>();return Value(desktop_command([&] { return id.has_value() && aluminos_shell_focus_v1(id.value()); }));}
JS::ThrowCompletionOr<Value> bounds(u64,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8().to_number<u64>();
    auto x=TRY(vm.argument(1).to_i32(vm));auto y=TRY(vm.argument(2).to_i32(vm));
    auto width=TRY(vm.argument(3).to_u32(vm));auto height=TRY(vm.argument(4).to_u32(vm));
    return Value(desktop_command([&] { return id.has_value() && aluminos_shell_bounds_v1(id.value(),x,y,width,height); }));
}
JS::ThrowCompletionOr<Value> regions(u64 view,JS::VM& vm) {
    auto revision=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8().to_number<u64>();
    if (!revision.has_value()) return Value(false);
    auto array=TRY(vm.argument(1).to_object(vm));
    auto count=TRY(TRY(array->get("length"_utf16_fly_string)).to_length(vm));
    Vector<ShellRegion> data;
    if (data.try_ensure_capacity(count).is_error()) return Value(false);
    for (u64 i=0;i<count;++i) {
        auto object=TRY(TRY(array->get(i)).to_object(vm));
        auto x=TRY(TRY(object->get("x"_utf16_fly_string)).to_i32(vm));
        auto y=TRY(TRY(object->get("y"_utf16_fly_string)).to_i32(vm));
        auto width=TRY(TRY(object->get("width"_utf16_fly_string)).to_u32(vm));
        auto height=TRY(TRY(object->get("height"_utf16_fly_string)).to_u32(vm));
        auto target=TRY(TRY(object->get("target"_utf16_fly_string)).to_u32(vm));
        data.append({x,y,width,height,target});
    }
    return Value(desktop_command([&] {
    bool accepted=aluminos_shell_regions_v1(view,revision.value(),data.data(),data.size())!=0;
    // The next display list must retain the regions just committed by DOM.
    // This is independent of window movement and of viewport size changes.
    if (accepted) frame_captures_pending.set(view);
    return accepted;
    }));
}
HashTable<u64> browser_stops;
ShellWindow window_by_id(u64 id) {
    auto state=aluminos_shell_snapshot_v1();
    for (u32 i=0;i<state.count;++i) {auto window=aluminos_shell_window_v1(i);if (window.id==id) return window;}
    return {};
}
bool browser_url(String const& url) {
    if (!url.byte_count()) return false;
    auto parsed=URL::Parser::basic_parse(url);
    return parsed.has_value() && parsed->scheme()=="https"sv && !parsed->serialized_host().is_empty();
}
bool schedule_browser(String url) {
    // The complete UTF-8 launch is owned by a native task; neither VM nor native
    // State/Desktop borrows survive into document construction or callbacks.
    auto task=AluminOSBrowser::owned_task([url=move(url)] {
        auto window=aluminos_shell_new_browser_v1();if (!window.id) return;
        auto result=aluminos_shell_v1_open_url_result(window.view,window.width,window.height-36,
            reinterpret_cast<u8 const*>(url.bytes_as_string_view().characters_without_null_termination()),url.byte_count(),nullptr,nullptr);
        dbgln("Shell browser startup id={} view={} status={}",window.id,window.view,result.status);
        if (!result.status) {VERIFY(result.producer_state==1);VERIFY(aluminos_shell_focus_v1(window.id));return;}
        auto view=aluminos_shell_begin_browser_close_v1(window.id);VERIFY(view==window.view);
        if (result.producer_state==0) {VERIFY(aluminos_shell_finish_browser_close_v1(view,2));}
        else {VERIFY(result.producer_state==2);browser_stops.set(view);}
    });
    return aluminos_shell_schedule_retirement_v1(task)!=0;
}
extern "C" bool aluminos_desktop_launch_browser(u8 const* data, size_t length) {
    if (!length) return schedule_browser("https://ladybird.org/"_string);
    auto url = String::from_utf8({ data, length });
    if (url.is_error() || !browser_url(url.value())) return false;
    return schedule_browser(url.release_value());
}
JS::ThrowCompletionOr<Value> create_browser(u64,JS::VM& vm) {
    auto url=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8();
    if (!browser_url(url)) return Value(false);
    return Value(desktop_command([&] { return schedule_browser(move(url)); }));
}
JS::ThrowCompletionOr<Value> close_window(u64,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8().to_number<u64>();if (!id.has_value()) return Value(false);
    return Value(desktop_command([&] {
        auto window=window_by_id(id.value());if (!window.id || window.view==1 || window.closing) return false;
        if (window.application==2) return aluminos_shell_request_sdl_close_v1(window.id)!=0;
        if (window.application) {
            auto task=AluminOSBrowser::owned_task([id=window.id,view=window.view] {
                if (!aluminos_shell_focus_v1(id)) return;
                auto status=aluminos_derp_v1_request_close(view);
                dbgln("Shell application close view={} request-status={}",view,status);
            });
            return aluminos_shell_schedule_retirement_v1(task)!=0;
        }
        auto task=AluminOSBrowser::owned_task([id=id.value()] {
            if (!aluminos_shell_focus_v1(id)) return;
            auto view=aluminos_shell_begin_browser_close_v1(id);if (!view) return;
            VERIFY(!aluminos_shell_v1_close(view));browser_stops.set(view);
        });
        return aluminos_shell_schedule_retirement_v1(task)!=0;
    }));
}
void poll_browser_stops() {
    Vector<u64> decorations_done;
    for (auto view:retired_decorations) {if (aluminos_shell_v1_stopped(view)) decorations_done.append(view);}
    for (auto view:decorations_done) {aluminos_shell_v1_forget_stopped(view);retired_decorations.remove(view);}
    Vector<u64> ready;
    for (auto view:browser_stops) {if (aluminos_shell_v1_stopped(view)) ready.append(view);}
    for (auto view:ready) {
        VERIFY(aluminos_shell_finish_browser_close_v1(view,1));
        aluminos_shell_v1_forget_stopped(view);browser_stops.remove(view);
    }
}
JS::ThrowCompletionOr<Value> navigate(u64,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8().to_number<u64>();if (!id.has_value()) return Value(false);
    auto url=TRY(vm.argument(1).to_utf16_string(vm)).to_utf8();if (!browser_url(url)) return Value(false);
    return Value(desktop_command([&] {
        auto window=window_by_id(id.value());if (!window.id || window.application || window.closing) return false;
        auto task=AluminOSBrowser::owned_task([id=window.id,view=window.view,url=move(url)] {
            auto window=window_by_id(id);if (!window.id || window.view!=view || window.application || window.closing) return;
            auto bytes=url.bytes();
            auto status=window.view==1?aluminos_browser_entry_v1_navigate(bytes.data(),bytes.size())
                :aluminos_shell_v1_load_url(window.view,bytes.data(),bytes.size());
            dbgln("Shell browser navigate view={} status={}",window.view,status);
        });
        return aluminos_shell_schedule_retirement_v1(task)!=0;
    }));
}
JS::ThrowCompletionOr<Value> history(JS::VM& vm,int delta) {
    auto id=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8().to_number<u64>();if (!id.has_value()) return Value(false);
    return Value(desktop_command([&] {
        auto window=window_by_id(id.value());if (!window.id || window.application || window.closing) return false;
        auto state=metadata(window.view);if ((delta<0 && !state.back)||(delta>0 && !state.forward)) return false;
        auto task=AluminOSBrowser::owned_task([id=window.id,view=window.view,delta] {
            auto window=window_by_id(id);if (!window.id || window.view!=view || window.application || window.closing) return;
            auto status=AluminOSShell::navigate_history(window.view,delta);
            if (status) return;
            dbgln("Shell browser history view={} delta={}",window.view,delta);
        });
        return aluminos_shell_schedule_retirement_v1(task)!=0;
    }));
}
JS::ThrowCompletionOr<Value> back(u64,JS::VM& vm) {return history(vm,-1);}
JS::ThrowCompletionOr<Value> forward(u64,JS::VM& vm) {return history(vm,1);}
JS::ThrowCompletionOr<Value> reload(u64,JS::VM& vm) {return history(vm,0);}
JS::ThrowCompletionOr<Value> open_application(u64,JS::VM& vm) {
    auto name=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8();
    return Value(desktop_command([&] {
        if (name=="camera"sv) return aluminos_shell_open_application_v1(4)!=0;
        if (name=="vkquake"sv) return aluminos_shell_open_application_v1(3)!=0;
        return name=="derp"sv && aluminos_shell_open_application_v1(1)!=0;
    }));
}
JS::ThrowCompletionOr<Value> set_theme(u64,JS::VM& vm) {
    auto palette=TRY(vm.argument(0).to_utf16_string(vm)).to_utf8();auto mode=TRY(vm.argument(1).to_utf16_string(vm)).to_utf8();
    if (palette!="default"sv && palette!="caffeine"sv && palette!="cosmic-night"sv) return Value(false);
    if (mode!="light"sv && mode!="dark"sv && mode!="system"sv) return Value(false);
    return Value(desktop_command([&] {
        if (palette!=theme_palette || mode!=theme_mode) {theme_palette=move(palette);theme_mode=move(mode);++metadata_revision;}
        return true;
    }));
}
// Menu payloads contain owned text and scalar action identities, never objects
// or callbacks from another realm. Every producer uses the same raster mailbox.
struct MenuItem {u32 id;String label;bool disabled;Vector<MenuItem> children;};
struct MenuRecord {u64 parent,token,root;Vector<MenuItem> items;u32 selected=0;bool native=false;String url;Web::HTML::CrossProcessId document;};
struct MenuNotification {u64 parent,token;u32 selected;Web::HTML::CrossProcessId document;};
Vector<MenuNotification> menu_notifications;
HashMap<u64,MenuRecord> menus;
u64 next_menu_token=0;
void install(JS::Realm&,JS::Object&,u64);
extern "C" u64 aluminos_shell_popup_v1(u64,i32,i32,u32,u32);
extern "C" u32 aluminos_shell_popup_alive_v1(u64);
extern "C" u32 aluminos_shell_popup_ready_v1(u64);
extern "C" u32 aluminos_shell_popup_close_v1(u64);
u64 create_menu(u64 parent,i32 x,i32 y,MenuRecord record) {
    auto output=aluminos_shell_snapshot_v1();
    auto width=min(256u,output.output_width);
    auto height=min(static_cast<u32>(record.items.size()*32+10),output.output_height);
    auto view=aluminos_shell_popup_v1(parent,x,y,width,height);if (!view) {
        if (!record.root && !record.native) menu_notifications.append({record.parent,record.token,0,metadata(record.parent).document});
        return 0;
    }
    if (!record.root) {record.root=view;record.document=metadata(record.parent).document;}
    menus.set(view,move(record));
    auto status=aluminos_shell_v1_create(view,width,height,desktop_html.data,desktop_html.length,nullptr);
    VERIFY(!status);
    aluminos_shell_v1_configure_ready(view);return view;
}
JS::ThrowCompletionOr<Vector<MenuItem>> read_menu(JS::VM& vm,JS::Value value,HashTable<u32>& ids,u32 depth=0) {
    Vector<MenuItem> result;
    if (depth>8) return result;
    auto array=TRY(value.to_object(vm));auto length=TRY(TRY(array->get("length"_utf16_fly_string)).to_length(vm));
    if (!length || length>256 || ids.size()+length>256) return result;
    for (size_t i=0;i<length;++i) {
        auto item=TRY(TRY(array->get(i)).to_object(vm));
        auto id=TRY(TRY(item->get("id"_utf16_fly_string)).to_u32(vm));
        auto label=TRY(TRY(item->get("label"_utf16_fly_string)).to_utf16_string(vm)).to_utf8();
        auto disabled=TRY(item->get("disabled"_utf16_fly_string)).to_boolean();
        if (!id || ids.contains(id) || label.is_empty() || label.byte_count()>4096) return Vector<MenuItem>{};
        ids.set(id);Vector<MenuItem> children;
        auto nested=TRY(item->get("children"_utf16_fly_string));
        if (!nested.is_undefined() && !nested.is_null()) {children=TRY(read_menu(vm,nested,ids,depth+1));if (children.is_empty()) return Vector<MenuItem>{};}
        result.append({id,move(label),disabled,move(children)});
    }
    return result;
}
JS::ThrowCompletionOr<Value> menu_open(u64 parent,JS::VM& vm) {
    auto x=TRY(vm.argument(0).to_i32(vm)),y=TRY(vm.argument(1).to_i32(vm));
    HashTable<u32> ids;auto items=TRY(read_menu(vm,vm.argument(2),ids));if (items.is_empty()) return JS::js_null();
    u64 token {};
    if (!desktop_command([&] {
        token = ++next_menu_token;
        auto task = AluminOSBrowser::owned_task([parent, x, y, token, items = move(items)]() mutable {
            create_menu(parent, x, y, { parent, token, 0, move(items), 0, false, {} });
        });
        return aluminos_shell_schedule_retirement_v1(task) != 0;
    })) return JS::js_null();
    return JS::PrimitiveString::create_from_unsigned_integer(vm,token);
}
JS::ThrowCompletionOr<Value> menu_snapshot(u64 view,JS::VM& vm) {
    Vector<MenuItem> items;
    String palette, mode;
    if (!desktop_command([&] {
        auto entry = menus.find(view);
        if (entry == menus.end()) return false;
        items = entry->value.items;
        palette = theme_palette;
        mode = theme_mode;
        return true;
    })) return JS::js_null();
    auto& realm=*vm.current_realm();auto result=JS::Object::create(realm,nullptr);
    put(*result,"palette"sv,js_string(vm,palette));put(*result,"mode"sv,js_string(vm,mode));
    auto array=TRY(JS::Array::create(realm,items.size()));
    for (size_t i=0;i<items.size();++i) {
        auto const& item=items[i];auto object=JS::Object::create(realm,nullptr);
        put(*object,"id"sv,Value(item.id));put(*object,"label"sv,js_string(vm,item.label));
        put(*object,"disabled"sv,Value(item.disabled));put(*object,"submenu"sv,Value(!item.children.is_empty()));
        TRY(array->create_data_property_or_throw(i,object));
    }
    put(*result,"items"sv,array);return result;
}
JS::ThrowCompletionOr<Value> menu_choose(u64 view,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_u32(vm));
    auto row_y=TRY(vm.argument(1).to_i32(vm));
    return Value(desktop_command([&] {
        auto entry=menus.find(view);if (entry==menus.end() || !aluminos_shell_popup_alive_v1(view)) return false;
        auto const& record=entry->value;
        for (size_t i=0;i<record.items.size();++i) {
            auto const& item=record.items[i];if (item.id!=id || item.disabled) continue;
            if (!item.children.is_empty()) {
                MenuRecord child{record.parent,record.token,record.root,item.children,0,false,{}};
                auto task=AluminOSBrowser::owned_task([view,y=row_y,child=move(child)]() mutable {create_menu(view,256,y,move(child));});
                return aluminos_shell_schedule_retirement_v1(task)!=0;
            }
            auto root=menus.find(record.root);if (root==menus.end()) return false;
            root->value.selected=id;return aluminos_shell_popup_close_v1(record.root)!=0;
        }
        return false;
    }));
}
JS::ThrowCompletionOr<Value> menu_ready(u64 view,JS::VM&) {return Value(desktop_command([&] { return aluminos_shell_popup_ready_v1(view)!=0; }));}
JS::ThrowCompletionOr<Value> menu_dismiss(u64 view,JS::VM&) {return Value(desktop_command([&] { return aluminos_shell_popup_close_v1(view)!=0; }));}
u32 dispatch_menu_notification(MenuNotification const& notice, JS::VM& vm) {
    auto document = AluminOSShell::active_document(notice.parent);
    if (!document || document->id() != notice.document) return 2;
    auto& realm=*vm.current_realm();auto detail=JS::Object::create(realm,nullptr);
    put(*detail,"token"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,notice.token));
    put(*detail,"id"sv,Value(notice.selected));
    auto event = Web::DOM::create_custom_event(realm, "aluminos-menu"_utf16_fly_string, detail);
    auto* window=Web::HTML::window_from_global_object(realm.global_object());
    VERIFY(window);
    window->dispatch_event(event);
    return 0;
}
void poll_menus() {
    for (auto const& entry:menus) {
        if (entry.value.root==entry.key && metadata(entry.value.parent).document!=entry.value.document)
            aluminos_shell_popup_close_v1(entry.key);
    }
    Vector<u64> closed;for (auto const& entry:menus) {if (!aluminos_shell_popup_alive_v1(entry.key)) closed.append(entry.key);}
    for (auto view:closed) {
        auto record=menus.take(view).release_value();
        VERIFY(!aluminos_shell_v1_close(view));retired_decorations.set(view);
        if (record.root!=view || metadata(record.parent).document!=record.document) continue;
        if (record.native) {
            if (record.selected) {
                if (record.selected==1) AluminOSShell::navigate_history(record.parent,-1);
                if (record.selected==2) AluminOSShell::navigate_history(record.parent,1);
                if (record.selected==3) AluminOSShell::navigate_history(record.parent,0);
                if (record.selected==4 && browser_url(record.url)) {auto bytes=record.url.bytes();aluminos_shell_v1_load_url(record.parent,bytes.data(),bytes.size());}
            }
        } else {menu_notifications.append({record.parent,record.token,record.selected,record.document});}
    }
    while (!menu_notifications.is_empty()) {
        auto const& notice=menu_notifications.first();
        if (metadata(notice.parent).document!=notice.document) {menu_notifications.take_first();continue;}
        auto status = AluminOSShell::post_document_event(notice.parent, [notice](u64, JS::VM& vm) {
            return dispatch_menu_notification(notice, vm);
        });
        if (status==ALUMINOS_INTERACTION_BUSY) break;
        menu_notifications.take_first();
    }
}

void install(JS::Realm& realm,JS::Object& global,u64 view)
{
    AluminOSShell::Method const methods[]={ {"selectRefresh"sv,2,select_refresh},{"connectWifi"sv,2,connect_wifi},{"setTheme"sv,2,set_theme},{"commitFrame"sv,2,regions},{"snapshot"sv,0,snapshot},{"focus"sv,1,focus},
        {"openApplication"sv,1,open_application},{"createBrowser"sv,1,create_browser},{"close"sv,1,close_window},{"setBounds"sv,5,bounds},
        {"navigate"sv,2,navigate},{"back"sv,1,back},{"forward"sv,1,forward},{"reload"sv,1,reload} };
    AluminOSShell::install_bindings(realm,global,view,"aluminosShell"sv,methods);
    AluminOSDerp::install_connection_bindings(realm,global,view);
}
}
extern "C" uint32_t aluminos_shell_v1_start_desktop(uint64_t view,uint8_t const* html,size_t length)
{
    auto data=aluminos_shell_snapshot_v1();
    for (u32 i=0;i<data.output_count;++i) {
        auto output=aluminos_shell_display_v1(i);
        fprintf(stderr,"AluminOS: shell-display index=%u id=%llu x=%d y=%d width=%u height=%u refresh-millihz=%u\n",
            i,static_cast<unsigned long long>(output.id),output.x,output.y,output.width,output.height,output.refresh_millihz);
    }
    desktop_html={html,length};
    auto status=aluminos_shell_v1_create(view,data.output_width,data.output_height,html,length,install);
    if (status) return status;
    desktop_view=view;
    last_viewport_revision=0;
    return 0;
}
static bool sync_decoration_surfaces(ShellSnapshot const& snapshot)
{
    bool ready=true;
    HashTable<u64> live;
    for (u32 index=0;index<snapshot.count;++index) {
        auto window=aluminos_shell_window_v1(index);
        if (!window.id) continue;
        auto view=aluminos_shell_decoration_v1(window.id);
        VERIFY(view);
        live.set(view);
        auto m=metadata(window.view);
        StringBuilder signature;
        signature.appendff("{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{};",window.width,window.height,
            snapshot.focused==window.id,window.closing,m.title.byte_count(),m.title,m.url.byte_count(),m.url,m.back,m.forward,theme_palette,theme_mode);
        auto next=signature.to_string_without_validation();
        if (auto previous=decoration_signatures.get(view);previous.has_value() && previous.value()==next) continue;
        if (!decoration_windows.contains(view)) {
            decoration_windows.set(view,window.id);
            VERIFY(!aluminos_shell_v1_create(view,window.width,window.height,
                desktop_html.data,desktop_html.length,install));
            aluminos_shell_decoration_configured_v1(view,window.width,window.height);
            aluminos_shell_v1_notify(view);
        } else {
            auto status=aluminos_shell_v1_resize(view,window.width,window.height);
            VERIFY(status==0 || status==ALUMINOS_INTERACTION_BUSY);
            if (status==ALUMINOS_INTERACTION_BUSY) {ready=false;continue;}
            if (!status) {
                aluminos_shell_decoration_configured_v1(view,window.width,window.height);
                aluminos_shell_v1_notify(view);
            }
        }
        decoration_signatures.set(view,move(next));
    }
    Vector<u64> retired;
    for (auto const& entry:decoration_windows) {
        if (!live.contains(entry.key)) retired.append(entry.key);
    }
    for (auto view:retired) {
        VERIFY(!aluminos_shell_v1_close(view));
        decoration_windows.remove(view);decoration_signatures.remove(view);retired_decorations.set(view);
    }
    return ready;
}
extern "C" void aluminos_shell_v1_tick(uint64_t view)
{
    if (refreshing_desktop) return;
    refreshing_desktop=true;
    ScopeGuard finish_refresh=[] {refreshing_desktop=false;};
    poll_menus();
    poll_browser_stops();
    auto data=aluminos_shell_snapshot_v1();
    refresh_metadata(data);
    if (last_revision!=metadata_revision) {
        if (!sync_decoration_surfaces(data)) return;
        if (last_viewport_revision!=data.viewport_revision) {
            auto status=aluminos_shell_v1_resize(view,data.output_width,data.output_height);
            if (status==ALUMINOS_INTERACTION_BUSY) return;
            VERIFY(!status);
            last_viewport_revision=data.viewport_revision;
        }
        aluminos_shell_v1_notify(view);last_revision=metadata_revision;
    }
    Vector<u64> captured;
    for (auto target:frame_captures_pending) {
        u32 width=data.output_width,height=data.output_height;
        if (target!=desktop_view) {
            auto id=decoration_windows.get(target);
            if (!id.has_value()) {captured.append(target);continue;}
            auto window=window_by_id(id.value());
            if (!window.id || window.closing) {captured.append(target);continue;}
            width=window.width;height=window.height;
        }
        auto status=aluminos_shell_v1_resize(target,width,height);
        if (status==ALUMINOS_INTERACTION_BUSY) continue;
        VERIFY(!status);
        captured.append(target);
    }
    for (auto target:captured) frame_captures_pending.remove(target);

}

namespace AluminOSShell {
void refresh_desktop() {
    // The engine can dispatch a nested event loop without returning to the
    // outer native pump. Keep UI snapshots current in that same owner loop;
    // conservative GC/retirement remains at the outer safe boundary.
    if (desktop_view) aluminos_shell_v1_tick(desktop_view);
}
void install_menu_bindings(JS::Realm& realm,JS::Object& global,u64 view) {
    Method const methods[]={{"open"sv,3,menu_open},{"snapshot"sv,0,menu_snapshot},{"ready"sv,0,menu_ready},{"choose"sv,2,menu_choose},{"dismiss"sv,0,menu_dismiss}};
    install_bindings(realm,global,view,"aluminosMenu"sv,methods);
}
void context_menu(u64 parent,Web::CSSPixelPoint position,String url) {
    run_on_desktop([&] {
        auto m=metadata(parent);
        Vector<MenuItem> items;items.append({1,"Back"_string,!m.back,{}});items.append({2,"Forward"_string,!m.forward,{}});items.append({3,"Reload"_string,false,{}});
        if (browser_url(url)) items.append({4,"Open link"_string,false,{}});
        auto task=AluminOSBrowser::owned_task([parent,x=position.x().to_int(),y=position.y().to_int(),items=move(items),url=move(url)]() mutable {
            create_menu(parent,x,y,{parent,++next_menu_token,0,move(items),0,true,move(url)});
        });
        aluminos_shell_schedule_retirement_v1(task);
    });
}
}
