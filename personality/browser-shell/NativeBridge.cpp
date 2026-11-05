#include <pthread.h>
#include <time.h>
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
#include "../libc/browser-entry/entry.h"
#include <AluminOSBrowser/OwnedTask.h>
#include "../libc/browser/include/aluminos/display-v1.h"
#include <LibWeb/HTML/TraversableNavigable.h>
extern "C" {
struct ShellSnapshot {u64 revision,focused;u32 output_width,output_height,count,output_count;};
struct ShellOutput {i32 x,y;u32 width,height;};
ShellOutput aluminos_shell_output_v1(u32 index);
struct ShellWindow {u64 id,view;i32 x,y;u32 width,height,application,closing;};
ShellWindow aluminos_shell_window_v1(u32 index);
ShellWindow aluminos_shell_new_browser_v1();
u64 aluminos_shell_begin_browser_close_v1(u64 id);
u32 aluminos_shell_finish_browser_close_v1(u64 view,u32 proof);
u32 aluminos_shell_schedule_retirement_v1(AluminosBrowserTask);
ShellSnapshot aluminos_shell_snapshot_v1();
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
u64 desktop_view=0;
bool refreshing_desktop=false;
HashMap<u64,u64> decoration_windows;
HashMap<u64,String> decoration_signatures;
String theme_palette="default"_string;
String theme_mode="dark"_string;
HashTable<u64> retired_decorations;
ShellBytes desktop_html {};
using JS::Value;
void put(JS::Object& object,StringView name,Value value) {object.define_direct_property(Utf16FlyString::from_utf8(name),value,JS::Attribute::Enumerable);}
struct Metadata {String title;String url;bool back=false,forward=false;u64 document=0;bool complete=false;};
Metadata metadata(u64 view) {
    // Copy non-GC metadata before any JS object allocation. Each browser keeps
    // its actual PageClient ownership; this adapter only reads its metadata.
    for (auto const& candidate:Web::HTML::all_navigables()) {
        if (!candidate->is_top_level_traversable() || candidate->has_been_destroyed() || candidate->page().client().id()!=view) continue;
        auto document=candidate->active_document();if (!document) break;
        auto& traversable=static_cast<Web::HTML::TraversableNavigable&>(*candidate);
        Metadata data{document->title().to_utf8(),document->url().serialize()};
        data.document=static_cast<u64>(static_cast<i64>(document->unique_id()));
        data.complete=document->ready_state()=="complete"sv;
        auto current=traversable.current_session_history_step();
        for (auto step:traversable.get_all_used_history_steps()) {data.back|=step<current;data.forward|=step>current;}
        return data;
    }
    return {};
}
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
    auto data=aluminos_shell_snapshot_v1();refresh_metadata(data);
    auto decoration=decoration_windows.get(surface_view);
    struct Record {ShellWindow native;Metadata metadata;};Vector<Record> records;
    for (u32 i=0;i<data.count;++i) {auto window=aluminos_shell_window_v1(i);if (window.id && (!decoration.has_value() || decoration.value()==window.id)) records.append({window,metadata(window.view)});}
    auto& realm=*vm.current_realm();auto result=JS::Object::create(realm,nullptr);
    auto configure=decoration.has_value()?aluminos_shell_decoration_revision_v1(surface_view):0;
    put(*result,"revision"sv,JS::PrimitiveString::create(vm,MUST(String::formatted("{}:{}",metadata_revision,configure))));
    put(*result,"surfaceWindowId"sv,decoration.has_value()?Value(JS::PrimitiveString::create_from_unsigned_integer(vm,decoration.value())):JS::js_null());
    auto theme=JS::Object::create(realm,nullptr);
    put(*theme,"palette"sv,JS::PrimitiveString::create(vm,theme_palette));
    put(*theme,"mode"sv,JS::PrimitiveString::create(vm,theme_mode));put(*result,"theme"sv,theme);
    put(*result,"layoutRevision"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,decoration.has_value()?aluminos_shell_decoration_revision_v1(surface_view):data.revision));
    auto output=JS::Object::create(realm,nullptr);
    put(*output,"width"sv,Value(data.output_width));put(*output,"height"sv,Value(data.output_height));put(*result,"output"sv,output);
    auto outputs=TRY(JS::Array::create(realm,data.output_count));
    for (u32 i=0;i<data.output_count;++i) {
        auto native=aluminos_shell_display_v1(i);auto item=JS::Object::create(realm,nullptr);
        put(*item,"x"sv,Value(native.x));put(*item,"y"sv,Value(native.y));
        put(*item,"width"sv,Value(native.width));put(*item,"height"sv,Value(native.height));
        put(*item,"displayId"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,native.id));
        put(*item,"refreshMilliHz"sv,Value(native.refresh_millihz));
        TRY(outputs->create_data_property_or_throw(i,item));
    }
    put(*result,"outputs"sv,outputs);
    put(*result,"focused"sv,data.focused?Value(JS::PrimitiveString::create_from_unsigned_integer(vm,data.focused)):JS::js_null());
    auto windows=TRY(JS::Array::create(realm,records.size()));
    for (size_t i=0;i<records.size();++i) {
        auto const& n=records[i].native;auto const& m=records[i].metadata;auto window=JS::Object::create(realm,nullptr);
        put(*window,"id"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,n.id));
        put(*window,"viewId"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,n.view));
        put(*window,"title"sv,JS::PrimitiveString::create(vm,m.title));put(*window,"url"sv,JS::PrimitiveString::create(vm,m.url));
        put(*window,"role"sv,JS::PrimitiveString::create(vm,n.application?"application"sv:"browser"sv));put(*window,"closing"sv,Value(n.closing!=0));
        put(*window,"canGoBack"sv,Value(m.back));put(*window,"canGoForward"sv,Value(m.forward));
        auto bounds=JS::Object::create(realm,nullptr);
        put(*bounds,"x"sv,Value(n.x));put(*bounds,"y"sv,Value(n.y));put(*bounds,"width"sv,Value(n.width));put(*bounds,"height"sv,Value(n.height));
        put(*window,"bounds"sv,bounds);TRY(windows->create_data_property_or_throw(i,window));
    }
    put(*result,"windows"sv,windows);return result;
}
JS::ThrowCompletionOr<Value> focus(u64,JS::VM& vm) {auto id=TRY(vm.argument(0).to_string(vm)).to_number<u64>();return Value(id.has_value() && aluminos_shell_focus_v1(id.value()));}
JS::ThrowCompletionOr<Value> bounds(u64,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_string(vm)).to_number<u64>();
    auto x=TRY(vm.argument(1).to_i32(vm));auto y=TRY(vm.argument(2).to_i32(vm));
    auto width=TRY(vm.argument(3).to_u32(vm));auto height=TRY(vm.argument(4).to_u32(vm));
    return Value(id.has_value() && aluminos_shell_bounds_v1(id.value(),x,y,width,height));
}
JS::ThrowCompletionOr<Value> regions(u64 view,JS::VM& vm) {
    auto revision=TRY(vm.argument(0).to_string(vm)).to_number<u64>();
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
    return Value(aluminos_shell_regions_v1(view,revision.value(),data.data(),data.size())!=0);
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
JS::ThrowCompletionOr<Value> create_browser(u64,JS::VM& vm) {
    auto url=TRY(vm.argument(0).to_string(vm));
    if (!browser_url(url)) return Value(false);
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
    return Value(aluminos_shell_schedule_retirement_v1(task)!=0);
}
JS::ThrowCompletionOr<Value> close_window(u64,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_string(vm)).to_number<u64>();if (!id.has_value()) return Value(false);
    auto window=window_by_id(id.value());if (!window.id || window.view==1 || window.closing) return Value(false);
    if (window.application) {
        auto task=AluminOSBrowser::owned_task([id=window.id,view=window.view] {
            if (!aluminos_shell_focus_v1(id)) return;
            auto status=aluminos_derp_v1_request_close(view);
            dbgln("Shell application close view={} request-status={}",view,status);
        });
        return Value(aluminos_shell_schedule_retirement_v1(task)!=0);
    }
    auto task=AluminOSBrowser::owned_task([id=id.value()] {
        if (!aluminos_shell_focus_v1(id)) return;
        auto view=aluminos_shell_begin_browser_close_v1(id);if (!view) return;
        VERIFY(!aluminos_shell_v1_close(view));browser_stops.set(view);
    });
    return Value(aluminos_shell_schedule_retirement_v1(task)!=0);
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
GC::Ptr<Web::HTML::TraversableNavigable> traversable(u64 view) {
    for (auto const& candidate:Web::HTML::all_navigables()) {
        if (candidate->is_top_level_traversable() && !candidate->has_been_destroyed() && candidate->page().client().id()==view)
            return static_cast<Web::HTML::TraversableNavigable&>(*candidate);
    }
    return nullptr;
}
JS::ThrowCompletionOr<Value> navigate(u64,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_string(vm)).to_number<u64>();if (!id.has_value()) return Value(false);
    auto window=window_by_id(id.value());if (!window.id || window.application || window.closing) return Value(false);
    auto url=TRY(vm.argument(1).to_string(vm));if (!browser_url(url)) return Value(false);
    auto task=AluminOSBrowser::owned_task([id=window.id,view=window.view,url=move(url)] {
        auto window=window_by_id(id);if (!window.id || window.view!=view || window.application || window.closing) return;
        auto bytes=url.bytes();
        auto status=window.view==1?aluminos_browser_entry_v1_navigate(bytes.data(),bytes.size())
            :aluminos_shell_v1_load_url(window.view,bytes.data(),bytes.size());
        dbgln("Shell browser navigate view={} status={}",window.view,status);
    });
    return Value(aluminos_shell_schedule_retirement_v1(task)!=0);
}
JS::ThrowCompletionOr<Value> history(JS::VM& vm,int delta) {
    auto id=TRY(vm.argument(0).to_string(vm)).to_number<u64>();if (!id.has_value()) return Value(false);
    auto window=window_by_id(id.value());if (!window.id || window.application || window.closing) return Value(false);
    auto state=metadata(window.view);if ((delta<0 && !state.back)||(delta>0 && !state.forward)) return Value(false);
    auto task=AluminOSBrowser::owned_task([id=window.id,view=window.view,delta] {
        auto window=window_by_id(id);if (!window.id || window.view!=view || window.application || window.closing) return;
        auto target=traversable(window.view);if (!target) return;
        if (delta) target->page().traverse_the_history_by_delta(delta);else target->page().reload();
        dbgln("Shell browser history view={} delta={}",window.view,delta);
    });
    return Value(aluminos_shell_schedule_retirement_v1(task)!=0);
}
JS::ThrowCompletionOr<Value> back(u64,JS::VM& vm) {return history(vm,-1);}
JS::ThrowCompletionOr<Value> forward(u64,JS::VM& vm) {return history(vm,1);}
JS::ThrowCompletionOr<Value> reload(u64,JS::VM& vm) {return history(vm,0);}
JS::ThrowCompletionOr<Value> open_application(u64,JS::VM& vm) {
    auto name=TRY(vm.argument(0).to_string(vm));
    return Value(name=="derp"sv && aluminos_shell_open_application_v1(1)!=0);
}
JS::ThrowCompletionOr<Value> set_theme(u64,JS::VM& vm) {
    auto palette=TRY(vm.argument(0).to_string(vm));auto mode=TRY(vm.argument(1).to_string(vm));
    if (palette!="default"sv && palette!="caffeine"sv && palette!="cosmic-night"sv) return Value(false);
    if (mode!="light"sv && mode!="dark"sv && mode!="system"sv) return Value(false);
    if (palette!=theme_palette || mode!=theme_mode) {theme_palette=move(palette);theme_mode=move(mode);++metadata_revision;}
    return Value(true);
}
// Menu payloads contain owned text and scalar action identities, never objects
// or callbacks from another realm. Every producer uses the same raster mailbox.
struct MenuItem {u32 id;String label;bool disabled;Vector<MenuItem> children;};
struct MenuRecord {u64 parent,token,root;Vector<MenuItem> items;u32 selected=0;bool native=false;String url;u64 document=0;};
struct MenuNotification {u64 parent,token;u32 selected;u64 document;};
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
        auto label=TRY(TRY(item->get("label"_utf16_fly_string)).to_string(vm));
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
    auto token=++next_menu_token;
    auto task=AluminOSBrowser::owned_task([parent,x,y,token,items=move(items)]() mutable {
        create_menu(parent,x,y,{parent,token,0,move(items),0,false,{}});
    });
    if (!aluminos_shell_schedule_retirement_v1(task)) return JS::js_null();
    return JS::PrimitiveString::create_from_unsigned_integer(vm,token);
}
JS::ThrowCompletionOr<Value> menu_snapshot(u64 view,JS::VM& vm) {
    auto entry=menus.find(view);if (entry==menus.end()) return JS::js_null();
    // Copy before allocations can run script/GC; no borrowed registry entry crosses it.
    auto items=entry->value.items;
    auto& realm=*vm.current_realm();auto result=JS::Object::create(realm,nullptr);
    put(*result,"palette"sv,JS::PrimitiveString::create(vm,theme_palette));put(*result,"mode"sv,JS::PrimitiveString::create(vm,theme_mode));
    auto array=TRY(JS::Array::create(realm,items.size()));
    for (size_t i=0;i<items.size();++i) {
        auto const& item=items[i];auto object=JS::Object::create(realm,nullptr);
        put(*object,"id"sv,Value(item.id));put(*object,"label"sv,JS::PrimitiveString::create(vm,item.label));
        put(*object,"disabled"sv,Value(item.disabled));put(*object,"submenu"sv,Value(!item.children.is_empty()));
        TRY(array->create_data_property_or_throw(i,object));
    }
    put(*result,"items"sv,array);return result;
}
JS::ThrowCompletionOr<Value> menu_choose(u64 view,JS::VM& vm) {
    auto id=TRY(vm.argument(0).to_u32(vm));
    auto row_y=TRY(vm.argument(1).to_i32(vm));
    auto entry=menus.find(view);if (entry==menus.end() || !aluminos_shell_popup_alive_v1(view)) return Value(false);
    auto const& record=entry->value;
    for (size_t i=0;i<record.items.size();++i) {
        auto const& item=record.items[i];if (item.id!=id || item.disabled) continue;
        if (!item.children.is_empty()) {
            MenuRecord child{record.parent,record.token,record.root,item.children,0,false,{}};
            auto task=AluminOSBrowser::owned_task([view,y=row_y,child=move(child)]() mutable {create_menu(view,256,y,move(child));});
            return Value(aluminos_shell_schedule_retirement_v1(task)!=0);
        }
        auto root=menus.find(record.root);if (root==menus.end()) return Value(false);
        root->value.selected=id;return Value(aluminos_shell_popup_close_v1(record.root)!=0);
    }
    return Value(false);
}
JS::ThrowCompletionOr<Value> menu_ready(u64 view,JS::VM&) {return Value(aluminos_shell_popup_ready_v1(view)!=0);}
JS::ThrowCompletionOr<Value> menu_dismiss(u64 view,JS::VM&) {return Value(aluminos_shell_popup_close_v1(view)!=0);}
u32 dispatch_menu_notification(u64 parent,JS::VM& vm) {
    if (menu_notifications.is_empty() || menu_notifications.first().parent!=parent) return 2;
    auto notice=menu_notifications.take_first();
    auto& realm=*vm.current_realm();auto detail=JS::Object::create(realm,nullptr);
    put(*detail,"token"sv,JS::PrimitiveString::create_from_unsigned_integer(vm,notice.token));
    put(*detail,"id"sv,Value(notice.selected));
    Web::DOM::CustomEventInit init;init.detail=detail;
    auto event=Web::DOM::CustomEvent::create(realm,"aluminos-menu"_fly_string,init);
    static_cast<Web::HTML::Window&>(realm.global_object()).dispatch_event(event);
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
            if (auto target=traversable(record.parent);target && record.selected) {
                if (record.selected==1) target->page().traverse_the_history_by_delta(-1);
                if (record.selected==2) target->page().traverse_the_history_by_delta(1);
                if (record.selected==3) target->page().reload();
                if (record.selected==4 && browser_url(record.url)) {auto bytes=record.url.bytes();aluminos_shell_v1_load_url(record.parent,bytes.data(),bytes.size());}
            }
        } else {menu_notifications.append({record.parent,record.token,record.selected,record.document});}
    }
    while (!menu_notifications.is_empty()) {
        auto const& notice=menu_notifications.first();
        if (metadata(notice.parent).document!=notice.document) {menu_notifications.take_first();continue;}
        auto status=aluminos_shell_v1_invoke(menu_notifications.first().parent,dispatch_menu_notification);
        if (status==ALUMINOS_INTERACTION_BUSY) break;
        if (status) menu_notifications.take_first();
    }
}

void install(JS::Realm& realm,JS::Object& global,u64 view)
{
    AluminOSShell::Method const methods[]={ {"setTheme"sv,2,set_theme},{"commitFrame"sv,2,regions},{"snapshot"sv,0,snapshot},{"focus"sv,1,focus},
        {"openApplication"sv,1,open_application},{"createBrowser"sv,1,create_browser},{"close"sv,1,close_window},{"setBounds"sv,5,bounds},
        {"navigate"sv,2,navigate},{"back"sv,1,back},{"forward"sv,1,forward},{"reload"sv,1,reload} };
    AluminOSShell::install_bindings(realm,global,view,"aluminosShell"sv,methods);
    AluminOSDerp::install_connection_bindings(realm,global,view);
}
}
extern "C" void aluminos_compositor_v1_enter();
extern "C" uint32_t aluminos_compositor_v1_tick();
static void* compositor_main(void*)
{
    aluminos_compositor_v1_enter();
    for (;;) {
        // Presentation may have waited through arrivals and already crossed a
        // native preemption boundary. Drain that input without a second idle
        // delay/yield; ordinary scheduler preemption still bounds CPU service.
        auto progress=aluminos_compositor_v1_tick();
        if (progress==2) return nullptr; // native owner confirmed GPU teardown
        if (progress)
            continue;
        timespec delay { 0, 4'000'000 };
        while (nanosleep(&delay, &delay) != 0) { }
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
    pthread_t compositor;
    VERIFY(pthread_create(&compositor,nullptr,compositor_main,nullptr)==0);
    VERIFY(pthread_detach(compositor)==0);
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
    AluminOSShell::report_notification_counts();
    auto data=aluminos_shell_snapshot_v1();
    refresh_metadata(data);
    if (last_revision!=metadata_revision) {
        if (!sync_decoration_surfaces(data)) return;
        auto status=aluminos_shell_v1_resize(view,data.output_width,data.output_height);
        if (status==ALUMINOS_INTERACTION_BUSY) return;
        VERIFY(!status);
        aluminos_shell_v1_notify(view);last_revision=metadata_revision;
    }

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
    auto m=metadata(parent);
    Vector<MenuItem> items;items.append({1,"Back"_string,!m.back,{}});items.append({2,"Forward"_string,!m.forward,{}});items.append({3,"Reload"_string,false,{}});
    if (browser_url(url)) items.append({4,"Open link"_string,false,{}});
    auto task=AluminOSBrowser::owned_task([parent,x=position.x().to_int(),y=position.y().to_int(),items=move(items),url=move(url)]() mutable {
        create_menu(parent,x,y,{parent,++next_menu_token,0,move(items),0,true,move(url)});
    });
    aluminos_shell_schedule_retirement_v1(task);
}
}
