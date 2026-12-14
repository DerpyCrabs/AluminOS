#include "NativeBridge.h"
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <math.h>
#include <unistd.h>

namespace AluminOS {
void set_default_device_pixel_ratio(double ratio);
double default_device_pixel_ratio();
}
#include "Bindings.h"
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/VM.h>
#include <LibJS/Runtime/PrimitiveString.h>
#include <LibJS/Runtime/HostObject.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/ValueInlines.h>
#include <LibJS/Runtime/Realm.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/DOM/Event.h>
#include <LibWeb/DOM/CustomEvent.h>
#include <LibWeb/WebDriver/JSON.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/Navigable.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/HTMLElement.h>
#include <LibWeb/Layout/Node.h>
#include <AK/Base64.h>
#include <AK/Debug.h>
#include <AK/JsonArray.h>
#include <AK/QuickSort.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <AK/ScopeGuard.h>
#include <AK/StringBuilder.h>
#include <AK/HashTable.h>
#include <LibCore/File.h>
#include <LibURL/Origin.h>
#include <LibURL/Parser.h>
#include <aluminos/browser-entry-v1.h>
#include "../libc/browser/OwnedTask.h"
#include "../libc/browser/include/aluminos/display-v1.h"
#include "../libc/browser/include/aluminos/shell-state-v1.h"

extern "C" {
struct ShellResources {
    u64 ram, free, heap, heap_capacity, ext4_read, ext4_written, nvme_read, nvme_written;
    u64 vram, vram_free, cpu_mask;
    u32 gt_mhz, temperature_dk;
};
struct ShellCpuTime { u64 observed_ns, idle_ns; };
ShellResources aluminos_shell_resources_v1();
ShellCpuTime aluminos_shell_cpu_time_v1(u32);
struct ShellPower { i32 flags, percent, ac, minutes; u8 profile; i32 rate_mw; };
ShellPower aluminos_shell_power_v1();
bool aluminos_shell_set_power_profile_v1(u8);
struct ShellMixer { u8 available, level, muted, brightness_percent; u32 volume_gen, brightness_gen; };
ShellMixer aluminos_shell_mixer_v1();
void aluminos_shell_request_shutdown_v1();
bool aluminos_shell_can_reboot_v1();
bool aluminos_shell_request_reboot_v1();
bool aluminos_shell_mixer_set_v1(bool mute, u8 value);
u8 aluminos_shell_input_method_v1();
bool aluminos_shell_select_input_method_v1(u8);
struct ClipboardAnchor { i32 x, y; u32 pending; };
ClipboardAnchor aluminos_shell_take_clipboard_anchor_v1();
ClipboardAnchor aluminos_shell_take_launcher_anchor_v1();
struct ClipboardPreview { u64 id; u32 length; u8 text[400]; };
ClipboardPreview aluminos_shell_clipboard_preview_v1(u32 index);
bool aluminos_shell_clipboard_restore_v1(u64 id);
struct WifiNetwork { u8 ssid[32], length, bssid[6], channel, personal, connected; };
u64 aluminos_shell_network_lease_v1();
struct NoticeState { u64 revision, toast; u32 quiet; };
u32 aluminos_shell_pointer_output_v1();
u64 aluminos_shell_blackout_v1(u32);
u64 aluminos_shell_overlay_v1(i32, i32, u32, u32, bool);
struct NoticeEntry { u64 id; u32 kind; };
NoticeState aluminos_shell_notice_state_v1(bool online);
NoticeEntry aluminos_shell_notice_entry_v1(u32 index);
bool aluminos_shell_notice_edit_v1(u32 op, u64 id);
u64 aluminos_shell_wifi_link_v1();
i32 aluminos_shell_wifi_count_v1();
u64 aluminos_shell_wifi_generation_v1();
bool aluminos_shell_wifi_scan_v1();
u32 aluminos_shell_wifi_connect_v1(u64, u32, u8 const*, size_t);
WifiNetwork aluminos_shell_wifi_network_v1(u64, u32);
struct WorkspaceCommand { u32 output; u8 kind, slot, mode; u64 group { 0 }; u8 const* text { nullptr }; size_t length { 0 }; };
size_t aluminos_shell_workspace_text_v1(u32, u8, bool, u8*, size_t);
size_t aluminos_shell_window_title_v1(u64, u8*, size_t);
bool aluminos_shell_workspace_batch_v1(u32, u64, WorkspaceCommand const*, size_t);
struct ShellOutput {i32 x,y;u32 width,height,workspace,workspace_count;};
u32 aluminos_shell_group_tab_v1(u64 group, u64 member, bool detach);
bool aluminos_shell_show_desktop_v1(u64 revision, u32 output);
bool aluminos_shell_maximize_v1(u64 revision, u64 id, bool maximize);
bool aluminos_shell_task_action_v1(u64 revision, u64 id, bool minimize);
u8 aluminos_shell_opening_v1(u32 output, u8 slot);
bool aluminos_shell_set_opening_v1(u64 revision, u32 output, u8 slot, u8 value);
u32 aluminos_shell_switch_workspace_v1(u64 revision, u32 output, u8 target);
ShellOutput aluminos_shell_output_v1(u32 index);
struct LaunchText { u8 const* bytes; size_t length; };
bool aluminos_shell_launch_rule_v1(u64, u64, LaunchText, LaunchText, LaunchText, u8);
u64 aluminos_shell_launch_source_v1();
ShellWindow aluminos_shell_new_browser_v1(u64, LaunchText, LaunchText);
u32 aluminos_shell_request_sdl_close_v1(u64 id);
u32 aluminos_shell_close_inspector_v1(u64 id);
u64 aluminos_shell_begin_browser_close_v1(u64 id);
u32 aluminos_shell_finish_browser_close_v1(u64 view,u32 proof);
u32 aluminos_shell_schedule_retirement_v1(AluminosBrowserTask);
u32 aluminos_shell_focus_v1(u64);
u64 aluminos_shell_decoration_v1(u64);
u64 aluminos_shell_decoration_revision_v1(u64);
void aluminos_shell_decoration_configured_v1(u64,u32,u32,u64);
u32 aluminos_shell_open_application_v1(u32);
struct ShellRegion {i32 x,y;u32 width,height;u64 target;};
u32 aluminos_shell_regions_v1(u64,u64,ShellRegion const*,size_t);
}
namespace {
u64 last_revision=0;
u64 last_viewport_revision=0;
HashTable<u64> frame_captures_pending;
u64 desktop_view=0;
Optional<String> media_origin;

JsonObject desktop_preferences;

ErrorOr<JsonObject> load_desktop_preferences()
{
    auto file = Core::File::open("/etc/aluminos/desktop.json"sv, Core::File::OpenMode::Read);
    if (file.is_error() && file.error().is_errno() && file.error().code() == ENOENT)
        file = Core::File::open("/home/desktop.json"sv, Core::File::OpenMode::Read);
    if (file.is_error()) {
        if (file.error().is_errno() && file.error().code() == ENOENT) return JsonObject {};
        return file.release_error();
    }
    auto size = TRY(file.value()->size());
    if (size > MiB) return Error::from_errno(EFBIG);
    auto bytes = TRY(ByteBuffer::create_uninitialized(size));
    TRY(file.value()->read_until_filled(bytes.bytes()));
    auto config = TRY(JsonValue::from_string(StringView(bytes.bytes())));
    if (!config.is_object() || config.as_object().get_integer<u32>("version"sv) != 1)
        return Error::from_errno(EINVAL);
    return move(config.as_object());
}

ErrorOr<Optional<String>> configured_media_origin(JsonObject const& config)
{
    if (!config.has("mediaServer"sv)) return Optional<String> {};
    auto address = config.get_string("mediaServer"sv);
    if (!address.has_value()) return Error::from_errno(EINVAL);
    auto url = URL::Parser::basic_parse(*address);
    if (!url.has_value() || !url->scheme().is_one_of("http"sv, "https"sv) || url->serialized_host().is_empty()
        || url->includes_credentials() || url->serialize_path() != "/"sv || url->query().has_value() || url->fragment().has_value())
        return Error::from_errno(EINVAL);
    return Optional<String> { url->origin().serialize() };
}

String saved_workspace_key(String const& output, u32 slot)
{
    return MUST(String::formatted("{}-workspace-{}", output, slot - 1));
}

LaunchText launch_text(Optional<String const&> value)
{
    if (!value.has_value()) return {};
    return { value->bytes().data(), value->byte_count() };
}

void restore_launch_rules()
{
    auto rules = desktop_preferences.get_array("rules"sv);
    if (!rules.has_value()) return;
    HashMap<String, u64> workspaces;
    auto snapshot = aluminos_shell_snapshot_v1();
    for (u32 output = 0; output < snapshot.output_count; ++output) {
        auto name = String::number(output + 1);
        auto count = aluminos_shell_output_v1(output).workspace_count;
        for (u32 slot = 1; slot <= count; ++slot) {
            u64 key = (u64(output) << 8) | slot;
            workspaces.set(saved_workspace_key(name, slot), key);
            workspaces.set(MUST(String::formatted("{}/{}", name, slot)), key);
        }
    }
    for (auto const& item : rules->values()) {
        if (!item.is_object()) continue;
        auto const& rule = item.as_object();
        auto from = rule.get_string("from"sv);
        auto to = rule.get_string("to"sv);
        auto app = rule.get_string("app"sv);
        if (!from.has_value() || !to.has_value() || !app.has_value() || !workspaces.contains(*from) || !workspaces.contains(*to)) continue;
        if (auto group = rule.get("group"sv); group.has_value() && !group->is_null()) continue;
        auto zone = rule.get_string("zone"sv);
        u8 index = 0;
        if (zone.has_value()) {
            for (auto value : { "none"sv, "max"sv, "left"sv, "right"sv, "top-left"sv, "top-right"sv, "bottom-left"sv, "bottom-right"sv }) {
                if (*zone == value) break;
                ++index;
            }
        }
        if (!aluminos_shell_launch_rule_v1(workspaces.get(*from).value(), workspaces.get(*to).value(),
            launch_text(app), launch_text(rule.get_string("directory"sv)), launch_text(rule.get_string("mediaType"sv)), index))
            dbgln("AluminOS: invalid desktop launch rule for {}", *app);
    }
}

Optional<String> native_window_title(u64 id)
{
    auto length = aluminos_shell_window_title_v1(id, nullptr, 0);
    if (!length) return {};
    auto bytes = MUST(ByteBuffer::create_uninitialized(length));
    VERIFY(aluminos_shell_window_title_v1(id, bytes.data(), length) == length);
    return MUST(String::from_utf8(StringView(bytes.bytes())));
}

Optional<String> workspace_text(u32 output, u8 slot, bool wallpaper)
{
    auto length = aluminos_shell_workspace_text_v1(output, slot, wallpaper, nullptr, 0);
    if (!length) return {};
    auto bytes = MUST(ByteBuffer::create_uninitialized(length));
    VERIFY(aluminos_shell_workspace_text_v1(output, slot, wallpaper, bytes.data(), length) == length);
    return MUST(String::from_utf8(StringView(bytes.bytes())));
}

String workspace_label(u32 output, u8 slot)
{
    return workspace_text(output, slot, false).value_or_lazy_evaluated([&] { return MUST(String::formatted("Desktop {}", slot)); });
}

String selected_wallpaper(u32 output)
{
    auto monitor = aluminos_shell_output_v1(output);
    if (auto override = workspace_text(output, monitor.workspace, true); override.has_value()) return *override;
    auto outputs = desktop_preferences.get_object("outputs"sv);
    if (outputs.has_value()) {
        auto settings = outputs->get_object(String::number(output + 1));
        if (settings.has_value()) {
            if (auto image = settings->get_string("wallpaper"sv); image.has_value()) return *image;
        }
    }
    return "forest.webp"_string;
}

ErrorOr<String> local_wallpaper_data(String const& image)
{
    auto path = image.bytes_as_string_view();
    if (!path.starts_with('/') && !path.starts_with("~/"sv)) return Error::from_errno(EINVAL);
    StringView mime;
    if (path.ends_with(".webp"sv, CaseSensitivity::CaseInsensitive)) mime = "image/webp"sv;
    else if (path.ends_with(".png"sv, CaseSensitivity::CaseInsensitive)) mime = "image/png"sv;
    else if (path.ends_with(".jpg"sv, CaseSensitivity::CaseInsensitive) || path.ends_with(".jpeg"sv, CaseSensitivity::CaseInsensitive)) mime = "image/jpeg"sv;
    else if (path.ends_with(".avif"sv, CaseSensitivity::CaseInsensitive)) mime = "image/avif"sv;
    else return Error::from_errno(EINVAL);
    auto local = path.starts_with("~/"sv) ? TRY(String::formatted("/home/{}", path.substring_view(2))) : image;
    auto file = TRY(Core::File::open(local, Core::File::OpenMode::Read));
    auto size = TRY(file->size());
    if (!size || size > 32 * MiB) return Error::from_errno(EFBIG);
    auto bytes = TRY(ByteBuffer::create_uninitialized(size));
    TRY(file->read_until_filled(bytes.bytes()));
    return String::formatted("data:{};base64,{}", mime, TRY(encode_base64(bytes.bytes())));
}

void restore_workspace_preferences()
{
    JsonObject const& config = desktop_preferences;
    auto configured_outputs = config.get_object("outputs"sv);
    auto spaces = config.get_object("spaces"sv);
    auto active = desktop_preferences.get_object("active"sv);
    auto snapshot = aluminos_shell_snapshot_v1();
    Vector<WorkspaceCommand> commands;
    auto outputs = snapshot.output_count;
    for (u32 output = 0; output < outputs; ++output) {
        auto name = String::number(output + 1);
        auto monitor = aluminos_shell_output_v1(output);
        u32 count = monitor.workspace_count;
        u32 selected = monitor.workspace;
        if (spaces.has_value()) {
            spaces->for_each_member([&](String const& key, JsonValue const& saved) {
                if (!saved.is_object() || saved.as_object().get_string("output"sv) != name) return;
                auto order = saved.as_object().get_integer<u32>("order"sv);
                if (order.has_value() && *order < 255 && key == saved_workspace_key(name, *order + 1))
                    count = max(count, *order + 1);
            });
        }
        auto settings = configured_outputs.has_value() ? configured_outputs->get_object(name) : Optional<JsonObject const&> {};
        auto declared = settings.has_value() ? settings->get_object("workspaces"sv) : Optional<JsonObject const&> {};
        if (declared.has_value()) {
            declared->for_each_member([&](String const& key, JsonValue const& value) {
                if (!value.is_object()) return;
                auto suffix = key.bytes_as_string_view().split_view('-');
                if (suffix.size() != 3) return;
                auto index = suffix[2].to_number<u32>();
                if (index.has_value() && *index < 255 && key == saved_workspace_key(name, *index + 1))
                    count = max(count, *index + 1);
            });
        }
        bool expanded = count > monitor.workspace_count;
        if (expanded) commands.append({ output, 0, static_cast<u8>(count), 0 });
        for (u32 slot = 1; slot <= count; ++slot) {
            auto key = saved_workspace_key(name, slot);
            auto saved = spaces.has_value() ? spaces->get_object(key) : Optional<JsonObject const&> {};
            if (saved.has_value() && (saved->get_string("output"sv) != name || saved->get_integer<u32>("order"sv) != slot - 1))
                saved.clear();
            auto workspace = declared.has_value() ? declared->get_object(key) : Optional<JsonObject const&> {};
            auto field = [&](StringView key) -> Optional<String const&> {
                if (workspace.has_value() && workspace->has(key)) return workspace->get_string(key);
                return saved.has_value() ? saved->get_string(key) : Optional<String const&> {};
            };
            if (auto label = field("name"sv); label.has_value() && *label != MUST(String::formatted("Desktop {}", slot)))
                commands.append({ output, 4, static_cast<u8>(slot), 0, 0, label->bytes().data(), label->byte_count() });
            if (auto image = field("wallpaper"sv); image.has_value())
                commands.append({ output, 5, static_cast<u8>(slot), 0, 0, image->bytes().data(), image->byte_count() });
            auto opening = field("opening"sv);
            if (opening.has_value() && opening->is_one_of("full"sv, "thirds"sv, "floating"sv, "default"sv)) {
                u8 mode = *opening == "full"sv ? 1 : *opening == "thirds"sv ? 2 : 0;
                if (mode != aluminos_shell_opening_v1(output, slot))
                    commands.append({ output, 1, static_cast<u8>(slot), mode });
            }
            if (active.has_value() && active->get_string(name) == key) selected = slot;
        }
        if (selected != (expanded ? count : monitor.workspace))
            commands.append({ output, 0, static_cast<u8>(selected), 0 });
    }
    if (auto scale_percent = static_cast<u64>(lround(AluminOS::default_device_pixel_ratio() * 100.0)); scale_percent >= 100 && scale_percent <= 300 && scale_percent != 100)
        commands.append({ 0, 6, 0, 0, scale_percent, nullptr, 0 });
    for (size_t offset = 0; offset < commands.size();) {
        auto count = min(commands.size() - offset, static_cast<size_t>(128));
        auto revision = aluminos_shell_snapshot_v1().revision;
        if (!aluminos_shell_workspace_batch_v1(1, revision, commands.data() + offset, count)) {
            dbgln("AluminOS: desktop workspace preferences rejected at command {}", offset);
            break;
        }
        offset += count;
    }
    auto keyboard = desktop_preferences.get_string("keyboard"sv);
    if (auto settings = desktop_preferences.get_object("keyboard"sv); settings.has_value())
        keyboard = settings->get_string("default"sv);
    if (keyboard.has_value() && keyboard->is_one_of("pinyin"sv, "us"sv))
        aluminos_shell_select_input_method_v1(*keyboard == "pinyin"sv);
}

// Keep disconnected outputs and fields owned by other preference editors.
JsonObject current_desktop_preferences(ShellSnapshot const& snapshot, u8 keyboard)
{
    auto config = desktop_preferences;
    JsonObject active, spaces, outputs;
    if (auto saved = config.get_object("outputs"sv); saved.has_value()) outputs = *saved;
    if (auto saved = config.get_object("active"sv); saved.has_value()) active = *saved;
    if (auto saved = config.get_object("spaces"sv); saved.has_value()) spaces = *saved;
    for (u32 output = 0; output < snapshot.output_count; ++output) {
        auto name = String::number(output + 1);
        auto monitor = aluminos_shell_output_v1(output);
        if (!monitor.workspace || monitor.workspace > monitor.workspace_count) continue;
        JsonObject settings, workspaces;
        if (auto saved = outputs.get_object(name); saved.has_value()) settings = *saved;
        if (auto saved = settings.get_object("workspaces"sv); saved.has_value()) workspaces = *saved;
        active.set(name, saved_workspace_key(name, monitor.workspace));
        for (u32 slot = 1; slot <= monitor.workspace_count; ++slot) {
            auto key = saved_workspace_key(name, slot);
            auto label = workspace_label(output, slot);
            auto mode = aluminos_shell_opening_v1(output, slot);
            auto opening = mode == 1 ? "full"sv : mode == 2 ? "thirds"sv : "floating"sv;
            JsonObject declared;
            if (auto saved = workspaces.get_object(key); saved.has_value()) declared = *saved;
            auto image = workspace_text(output, slot, true);
            if (image.has_value()) declared.set("wallpaper"sv, *image);
            declared.set("name"sv, label);
            declared.set("opening"sv, opening);
            workspaces.set(key, move(declared));
            if (auto legacy = spaces.get_object(key); legacy.has_value()) {
                if (image.has_value()) legacy->set("wallpaper"sv, *image);
                legacy->set("name"sv, label);
                legacy->set("opening"sv, opening);
            }
        }
        settings.set("workspaces"sv, move(workspaces));
        outputs.set(name, move(settings));
    }
    config.set("outputs"sv, move(outputs));
    config.set("version"sv, 1);
    config.set("active"sv, move(active));
    if (config.has("spaces"sv)) config.set("spaces"sv, move(spaces));
    JsonObject keyboard_settings;
    if (auto saved = config.get_object("keyboard"sv); saved.has_value()) keyboard_settings = *saved;
    auto layout = keyboard ? "pinyin"sv : "us"sv;
    JsonArray layouts;
    if (auto saved = keyboard_settings.get_array("layouts"sv); saved.has_value()) {
        layouts = *saved;
    } else {
        layouts.must_append("us"sv);
        layouts.must_append("pinyin"sv);
    }
    bool contains_layout = false;
    for (auto const& entry : layouts.values())
        if (entry.is_string() && entry.as_string() == layout) contains_layout = true;
    if (!contains_layout) layouts.must_append(layout);
    keyboard_settings.set("layouts"sv, move(layouts));
    keyboard_settings.set("default"sv, layout);
    config.set("keyboard"sv, move(keyboard_settings));
    return config;
}

ErrorOr<void> replace_desktop_preferences(String const& json)
{
    if (json.byte_count() > MiB) return Error::from_errno(EFBIG);
    char path[] = "/etc/aluminos/.desktop-XXXXXX";
    int fd = mkstemp(path);
    if (fd < 0) return Error::from_errno(errno);
    ArmedScopeGuard cleanup = [&] {
        if (fd >= 0) close(fd);
        unlink(path);
    };
    auto bytes = json.bytes();
    while (!bytes.is_empty()) {
        auto count = write(fd, bytes.data(), bytes.size());
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) return Error::from_errno(count < 0 ? errno : EIO);
        bytes = bytes.slice(count);
    }
    auto status = close(fd);
    fd = -1;
    if (status < 0 || rename(path, "/etc/aluminos/desktop.json") < 0) return Error::from_errno(errno);
    cleanup.disarm();
    return {};
}

bool preferences_writable = false;
u64 preferences_revision = 0;
u8 preferences_keyboard = 0;
String persisted_preferences;

void sync_desktop_preferences(ShellSnapshot const& snapshot, bool initial = false)
{
    if (!preferences_writable) return;
    auto keyboard = aluminos_shell_input_method_v1();
    if (!initial && snapshot.revision == preferences_revision && keyboard == preferences_keyboard) return;
    preferences_revision = snapshot.revision;
    preferences_keyboard = keyboard;
    auto config = current_desktop_preferences(snapshot, keyboard);
    auto json = config.serialized();
    if (initial || json == persisted_preferences) {
        persisted_preferences = move(json);
        return;
    }
    auto result = replace_desktop_preferences(json);
    if (result.is_error()) {
        dbgln("AluminOS: saving desktop preferences failed: {}", result.error());
        return;
    }
    desktop_preferences = move(config);
    persisted_preferences = move(json);
}

bool refreshing_desktop=false;
HashMap<u64,u64> decoration_windows;
HashMap<u64,String> decoration_signatures;
String theme_palette="default"_string;
String theme_mode="dark"_string;
HashTable<u64> retired_decorations;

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
    auto mixer = aluminos_shell_mixer_v1();
    signature.appendff("notices:{};", aluminos_shell_notice_state_v1(aluminos_shell_network_lease_v1() != 0).revision);
    signature.appendff("scan:{};", aluminos_shell_wifi_generation_v1());
    signature.appendff("network:{}:{}:{};", aluminos_shell_network_lease_v1(), aluminos_shell_wifi_link_v1(), aluminos_shell_wifi_count_v1());
    signature.appendff("ime:{};", aluminos_shell_input_method_v1());
    auto power = aluminos_shell_power_v1();
    signature.appendff("power:{}:{}:{}:{}:{};", power.flags, power.percent, power.ac, power.minutes, power.profile);
    signature.appendff("mixer:{}:{}:{};osd:{}:{};", mixer.available, mixer.level, mixer.muted, mixer.volume_gen, mixer.brightness_gen);
#ifdef ALUMINOS_SHELL_INPUT_PROBE
    StringBuilder documents;
#endif
    for (u32 i=0;i<data.count;++i) {auto window=aluminos_shell_window_v1(i);auto m=metadata(window.view);
        auto title = window.application ? native_window_title(window.id).value_or(m.title) : m.title;
        signature.appendff("header:{}:{}:{}:{}:{}:{};", window.header_request, window.group,
            window.active, window.tab_index, window.workspace, window.hidden);
        signature.appendff("{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{};",window.id,window.view,window.output,window.width,window.height,window.application,window.closing,title.byte_count(),title,m.url.byte_count(),m.url,m.back,m.forward);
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
template<typename Operation>
bool desktop_command(Operation operation)
{
    bool accepted = false;
    return AluminOSShell::run_on_desktop([&] { accepted = operation(); }) && accepted;
}
HashTable<u64> browser_stops;
HashTable<u64> pending_inspector_closes;
ShellWindow window_by_id(u64 id) {
    auto state=aluminos_shell_snapshot_v1();
    for (u32 i=0;i<state.count;++i) {auto window=aluminos_shell_window_v1(i);if (window.id==id) return window;}
    return {};
}
bool browser_url(String const& url) {
    if (!url.byte_count()) return false;
    auto parsed=URL::Parser::basic_parse(url);
    return parsed.has_value() && parsed->scheme().is_one_of("https"sv, "http"sv) && !parsed->serialized_host().is_empty();
}
struct LibraryDocument {
    String address;
    String path;
    bool folder;
    bool reader;
    Optional<String> media_type;
};
HashMap<u64, LibraryDocument> library_documents;

bool schedule_browser(String url, bool private_window = false, Optional<LibraryDocument> document = {}, bool maximized = false) {
    // The complete UTF-8 launch is owned by a native task; neither VM nor native
    // State/Desktop borrows survive into document construction or callbacks.
    auto source = aluminos_shell_launch_source_v1();
    auto task=AluminOSBrowser::owned_task([url=move(url), private_window, document=move(document), maximized, source] {
        LaunchText path {}, media {};
        if (document.has_value()) {
            path = launch_text(document->path);
            if (document->media_type.has_value()) media = launch_text(*document->media_type);
        }
        auto window=aluminos_shell_new_browser_v1(source, path, media);if (!window.id) return;
        if (maximized) {
            aluminos_shell_maximize_v1(aluminos_shell_snapshot_v1().revision, window.id, true);
            window = window_by_id(window.id);
            if (!window.id) return;
        }
        auto title_height = static_cast<u32>(lround(32.0 * AluminOS::default_device_pixel_ratio()));
        auto body_height = window.height > title_height ? window.height - title_height : 1u;
        auto* url_bytes = reinterpret_cast<u8 const*>(url.bytes_as_string_view().characters_without_null_termination());
        auto result = document.has_value()
            ? aluminos_shell_v1_open_url_result(window.view, window.width, body_height, url_bytes, url.byte_count(), nullptr, nullptr, true)
            : aluminos_shell_v1_open_derpbird(window.view, window.width, body_height, url_bytes, url.byte_count(), private_window);
        dbgln("Shell browser startup id={} view={} status={}",window.id,window.view,result.status);
        if (!result.status) {
            VERIFY(result.producer_state == 1);
            if (document.has_value()) library_documents.set(window.view, *document);
            VERIFY(aluminos_shell_focus_v1(window.id));
            return;
        }
        auto view=aluminos_shell_begin_browser_close_v1(window.id);VERIFY(view==window.view);
        if (result.producer_state==0) {VERIFY(aluminos_shell_finish_browser_close_v1(view,2));}
        else {VERIFY(result.producer_state==2);browser_stops.set(view);}
    });
    return aluminos_shell_schedule_retirement_v1(task)!=0;
}
// The native chrome controller validates the content URL before scheduling.
extern "C" bool aluminos_shell_launch_derpbird_window(u8 const* data, size_t length, bool private_window) {
    auto url = String::from_utf8(StringView(data, length));
    return !url.is_error() && schedule_browser(url.release_value(), private_window);
}
extern "C" bool aluminos_desktop_launch_browser(u8 const* data, size_t length) {
    if (!length) return schedule_browser("https://ladybird.org/"_string);
    auto url = String::from_utf8({ data, length });
    if (url.is_error() || !browser_url(url.value())) return false;
    return schedule_browser(url.release_value());
}
bool schedule_browser_close(u64 id) {
    auto task = AluminOSBrowser::owned_task([id] {
        auto inspector = aluminos_shell_close_inspector_v1(id);
        if (inspector == 2) pending_inspector_closes.set(id);
        if (inspector) return;
        auto view = aluminos_shell_begin_browser_close_v1(id);
        if (!view) return;
        VERIFY(!aluminos_shell_v1_close(view));
        browser_stops.set(view);
    });
    return aluminos_shell_schedule_retirement_v1(task) != 0;
}
extern "C" bool aluminos_shell_close_derpbird_window(u64 view) {
    if (view == 1) return false;
    auto snapshot = aluminos_shell_snapshot_v1();
    for (u32 index = 0; index < snapshot.count; ++index) {
        auto window = aluminos_shell_window_v1(index);
        if (window.view == view && !window.application && !window.closing)
            return schedule_browser_close(window.id);
    }
    return false;
}
bool request_window_close(ShellWindow const& window)
{
    if (!window.id || window.view == 1 || window.closing) return false;
    if (window.application == 3 || window.application == 4) return aluminos_shell_request_sdl_close_v1(window.id) != 0;
    return !window.application && schedule_browser_close(window.id);
}

bool request_group_close(u64 group, Optional<u64> member, u64 revision)
{
    auto snapshot = aluminos_shell_snapshot_v1();
    if (!group || snapshot.revision != revision) return false;
    Vector<ShellWindow> targets;
    for (u32 index = 0; index < snapshot.count; ++index) {
        auto window = aluminos_shell_window_v1(index);
        if (window.group != group || (member.has_value() && *member != window.id) || window.closing) continue;
        if (window.view == 1) return false;
        targets.append(window);
    }
    for (auto const& window : targets) {
        if (!request_window_close(window)) return false;
    }
    return !targets.is_empty();
}
void poll_browser_stops() {
    Vector<u64> handled_inspectors;
    for (auto id : pending_inspector_closes) {
        if (aluminos_shell_close_inspector_v1(id) != 2) handled_inspectors.append(id);
    }
    for (auto id : handled_inspectors) pending_inspector_closes.remove(id);
    Vector<u64> decorations_done;
    for (auto view:retired_decorations) {if (aluminos_shell_v1_stopped(view)) decorations_done.append(view);}
    for (auto view:decorations_done) {aluminos_shell_v1_forget_stopped(view);retired_decorations.remove(view);}
    Vector<u64> ready;
    for (auto view:browser_stops) {if (aluminos_shell_v1_stopped(view)) ready.append(view);}
    for (auto view:ready) {
        if (!aluminos_shell_finish_browser_close_v1(view,1)) continue;
        aluminos_shell_v1_forget_stopped(view);browser_stops.remove(view);
        library_documents.remove(view);
    }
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
extern "C" u64 aluminos_shell_popup_extent_v1(u64);
extern "C" bool aluminos_shell_popup_height_v1(u64, u32);
extern "C" u32 aluminos_shell_popup_close_v1(u64);
HashTable<u64> applet_views;
struct AppletExtent { u32 width, max_height; };
HashMap<u64, AppletExtent> menu_extents;
HashMap<u64, u32> requested_menu_heights;
HashMap<u64, u64> task_groups;
HashTable<u64> clipboard_views;
HashTable<u64> notice_views;
HashTable<u64> power_views;
HashTable<u64> blackout_views;
u64 toast_view = 0;
u64 audio_osd_view = 0;
bool audio_osd_pending = false;
Optional<ShellMixer> previous_mixer;
bool osd_shows_brightness = false;
u64 displayed_toast = 0;
HashTable<u64> launcher_views;
struct ResourceView {
    String page { "Resources"_string };
    u32 width {};
    ShellCpuTime previous[64] {};
};
HashMap<u64, ResourceView> resource_views;

JsonObject sample_resources(ResourceView& view)
{
    auto data = aluminos_shell_resources_v1();
    JsonObject metrics;
    metrics.set("memoryTotal"sv, data.ram);
    metrics.set("memoryAvailable"sv, data.free);
    metrics.set("ram"sv, data.ram ? JsonValue(100 * (data.ram - min(data.ram, data.free)) / data.ram) : JsonValue {});
    metrics.set("heapUsed"sv, data.heap);
    metrics.set("heapCapacity"sv, data.heap_capacity);
    metrics.set("ext4Read"sv, data.ext4_read);
    metrics.set("ext4Written"sv, data.ext4_written);
    metrics.set("nvmeRead"sv, data.nvme_read);
    metrics.set("nvmeWritten"sv, data.nvme_written);
    if (data.temperature_dk) metrics.set("cpuTemperature"sv, static_cast<double>(data.temperature_dk) / 10 - 273.15);
    JsonArray cores;
    double busy_sum = 0;
    u32 measured = 0;
    for (u32 cpu = 0; cpu < 64; ++cpu) {
        if (!(data.cpu_mask & (1ull << cpu))) continue;
        auto now = aluminos_shell_cpu_time_v1(cpu);
        auto before = exchange(view.previous[cpu], now);
        JsonObject core;
        core.set("id"sv, cpu);
        JsonValue usage;
        if (before.observed_ns && now.observed_ns > before.observed_ns && now.idle_ns >= before.idle_ns) {
            auto elapsed = now.observed_ns - before.observed_ns;
            auto idle = now.idle_ns - before.idle_ns;
            if (idle <= elapsed) {
                double percent = 100.0 * static_cast<double>(elapsed - idle) / static_cast<double>(elapsed);
                usage = JsonValue(static_cast<u32>(percent + 0.5));
                busy_sum += percent;
                ++measured;
            }
        }
        core.set("busy"sv, move(usage));
        cores.must_append(move(core));
    }
    metrics.set("cores"sv, move(cores));
    metrics.set("cpu"sv, measured ? JsonValue(static_cast<u32>(busy_sum / measured + 0.5)) : JsonValue {});
    metrics.set("gpuUtilization"sv, JsonValue {});
    JsonArray devices;
    if (data.vram || data.gt_mhz) {
        JsonObject gpu;
        gpu.set("name"sv, data.vram ? "NVIDIA"sv : "Intel"sv);
        gpu.set("driver"sv, data.vram ? "NVK"sv : "ANV"sv);
        gpu.set("vramTotal"sv, data.vram ? JsonValue(data.vram) : JsonValue {});
        gpu.set("vramUsed"sv, data.vram ? JsonValue(data.vram - min(data.vram, data.vram_free)) : JsonValue {});
        gpu.set("utilization"sv, JsonValue {});
        devices.must_append(move(gpu));
    }
    metrics.set("gpu"sv, move(devices));
    JsonObject sample;
    sample.set("page"sv, view.page);
    sample.set("metrics"sv, move(metrics));
    return sample;
}

bool open_applet(u64 parent, String menu, i32 x, i32 y, bool keyboard, u64 group = 0, bool context = false)
{
    if (parent != desktop_view || !menu.is_one_of("task"sv, "launcher"sv, "sound"sv, "resources"sv, "clock"sv, "calendar"sv, "battery"sv, "power"sv, "network"sv, "clipboard"sv, "keyboard"sv, "notifications"sv, "toast"sv, "audio-osd"sv, "blackout"sv)) return false;
    auto output = aluminos_shell_pointer_output_v1();
    if (menu == "task"sv) {
        auto snapshot = aluminos_shell_snapshot_v1();
        bool found = false;
        for (u32 i = 0; i < snapshot.count; ++i) {
            auto window = aluminos_shell_window_v1(i);
            if (!group || window.group != group || window.id != window.active || window.closing) continue;
            output = window.output;
            found = true;
            break;
        }
        if (!found) return false;
    }
    auto task = AluminOSBrowser::owned_task([parent, menu = move(menu), x, y, keyboard, output, group, context] {
        auto display = aluminos_shell_output_v1(output);
        if (!display.width || !display.height) return;
        double scale = AluminOS::default_device_pixel_ratio();
        auto scaled_u32 = [scale](u32 v) { return static_cast<u32>(lround(v * scale)); };
        bool toast = menu == "toast"sv;
        bool osd = menu == "audio-osd"sv;
        bool blackout = menu == "blackout"sv;
        ScopeGuard clear_pending = [&] { if (osd) audio_osd_pending = false; };
        u32 css_output_h = static_cast<u32>(max(1L, lround(display.height / scale)));
        u32 inset = (toast || osd || blackout) ? 0u : scaled_u32(8u);
        u32 panel_h = scaled_u32(32u);
        u32 avail_w = display.width > 2 * inset ? display.width - 2 * inset : display.width;
        u32 avail_h = display.height > panel_h + 2 * inset ? display.height - panel_h - 2 * inset : display.height;
        u32 css_w = 312u;
        u32 css_h = 160u;
        if (menu == "task"sv && context) { css_w = 204u; css_h = 114u; }
        else if (menu == "launcher"sv) { css_w = 368u; css_h = min(524u, css_output_h > 60u ? css_output_h - 60u : 524u); }
        else if (menu == "clipboard"sv) { css_w = 360u; css_h = 160u; }
        else if (menu == "keyboard"sv) { css_w = 312u; css_h = 82u; }
        else if (menu == "clock"sv) { css_w = 264u; css_h = 146u; }
        else if (menu == "calendar"sv) { css_w = 264u; css_h = 286u; }
        else if (menu == "sound"sv) { css_w = 320u; css_h = 160u; }
        else if (menu == "resources"sv) { css_w = 352u; css_h = 160u; }
        else if (menu == "power"sv) { css_w = 312u; css_h = 180u; }
        auto width = min(avail_w, scaled_u32(css_w));
        auto height = min(avail_h, scaled_u32(css_h));
        if (toast) {
            width = min(display.width, scaled_u32(336u));
            height = min(display.height, scaled_u32(92u));
        }
        if (osd) {
            width = min(display.width, scaled_u32(240u));
            height = min(display.height, scaled_u32(96u));
        }
        if (blackout) {
            width = display.width;
            height = display.height;
        }
        i32 min_x = display.x + static_cast<i32>(inset);
        i32 max_x = max(min_x, display.x + static_cast<i32>(display.width) - static_cast<i32>(width) - static_cast<i32>(inset));
        i32 anchor_x = clamp(x, min_x, max_x);
        i32 panel_top = display.y + static_cast<i32>(display.height > panel_h ? display.height - panel_h : display.height);
        i32 raw_y = y > 0 ? y : panel_top;
        i32 anchor_y = raw_y >= display.y + static_cast<i32>(display.height / 2)
            ? max(display.y + static_cast<i32>(inset), raw_y - static_cast<i32>(inset))
            : clamp(raw_y, display.y, display.y + static_cast<i32>(display.height - 1));
        auto view = blackout ? aluminos_shell_blackout_v1(output) : osd ? aluminos_shell_overlay_v1(display.x + static_cast<i32>((display.width - width) / 2),
                              display.y + max(0, static_cast<i32>(display.height - height) - static_cast<i32>(scaled_u32(44u))), width, height, false)
                       : toast ? aluminos_shell_overlay_v1(display.x + static_cast<i32>(display.width - width), display.y, width, height, true)
                          : aluminos_shell_popup_v1(parent, anchor_x, anchor_y, width, height);
        if (!view) return;
        auto status = AluminOSShell::open_applet_surface(view, width, height, avail_h, display.height, output + 1, menu, keyboard, group, context, install);
        if (status) {
            aluminos_shell_popup_close_v1(view);
            return;
        }
        applet_views.set(view);
        if (!blackout && !toast && !osd) menu_extents.set(view, AppletExtent { width, avail_h });
        if (menu == "task"sv) task_groups.set(view, group);
        if (blackout) blackout_views.set(view);
        if (toast) toast_view = view;
        if (osd) audio_osd_view = view;
        if (menu == "power"sv || menu == "battery"sv) power_views.set(view);
        if (menu == "notifications"sv) notice_views.set(view);
        if (menu == "clipboard"sv) clipboard_views.set(view);
        if (menu == "launcher"sv) launcher_views.set(view);
        if (menu == "resources"sv) {
            ResourceView resource;
            resource.width = width;
            resource_views.set(view, move(resource));
        }
        aluminos_shell_v1_configure_ready(view);
    });
    return aluminos_shell_schedule_retirement_v1(task) != 0;
}
struct BuiltinApplication {
    StringView id;
    StringView name;
    u32 native_kind;
};
constexpr BuiltinApplication desktop_applications[] = {
    { "derpbird.desktop"sv, "DerpBird"sv, 0 },
    { "camera.desktop"sv, "Camera"sv, 4 },
    { "vkquake.desktop"sv, "vkQuake"sv, 3 },
};



String wifi_access_point(WifiNetwork const& network)
{
    StringBuilder id;
    for (auto byte : network.bssid) id.appendff("{:02x}", byte);
    return id.to_string_without_validation();
}

void append_wifi_state(JsonObject& state, i32 count)
{
    auto generation = aluminos_shell_wifi_generation_v1();
    JsonArray networks;
    for (i32 index = 0; index < count; ++index) {
        auto network = aluminos_shell_wifi_network_v1(generation, index);
        if (!network.channel) return;
        auto bssid = wifi_access_point(network);
        auto name = String::from_utf8({ network.ssid, network.length });
        JsonArray ssid;
        for (u8 i = 0; i < network.length; ++i) ssid.must_append(network.ssid[i]);
        JsonObject target;
        target.set("device"sv, "iwlwifi"sv);
        target.set("accessPoint"sv, bssid);
        target.set("ssid"sv, move(ssid));
        target.set("security"sv, network.personal ? "psk"sv : "unsupported"sv);
        JsonObject entry;
        entry.set("name"sv, name.is_error() || name.value().is_empty() ? bssid : name.release_value());
        entry.set("connected"sv, network.connected != 0);
        if (network.connected) {
            state.set("connection"sv, *entry.get_string("name"sv));
        }
        entry.set("target"sv, move(target));
        entry.set("saved"sv, JsonValue {});
        networks.must_append(move(entry));
    }
    JsonObject radio;
    radio.set("device"sv, "iwlwifi"sv);
    radio.set("interface"sv, "Intel Wi-Fi"sv);
    if (!aluminos_shell_wifi_link_v1()) radio.set("lastScan"sv, generation);
    radio.set("networks"sv, move(networks));
    JsonArray radios;
    radios.must_append(move(radio));
    state.set("wifiRadios"sv, move(radios));
    state.set("wifiEnabled"sv, true);
    state.set("networkGeneration"sv, String::number(generation));
}

bool join_wifi(JsonObject const& command)
{
    auto target = command.get_object("join"sv);
    auto password = command.get_string("password"sv);
    auto generation = aluminos_shell_wifi_generation_v1();
    if (!target.has_value() || !password.has_value() || command.get_string("generation"sv) != String::number(generation)
        || target->get_string("device"sv) != "iwlwifi"sv || target->get_string("security"sv) != "psk"sv) return false;
    auto id = target->get_string("accessPoint"sv);
    auto ssid = target->get_array("ssid"sv);
    if (!id.has_value() || !ssid.has_value()) return false;
    auto count = aluminos_shell_wifi_count_v1();
    for (i32 index = 0; index < count; ++index) {
        auto network = aluminos_shell_wifi_network_v1(generation, index);
        if (!network.personal || wifi_access_point(network) != *id || ssid->size() != network.length) continue;
        for (u8 i = 0; i < network.length; ++i) {
            if (ssid->at(i).get_integer<u8>() != network.ssid[i]) return false;
        }
        auto bytes = password->bytes();
        return aluminos_shell_wifi_connect_v1(generation, index, bytes.data(), bytes.size()) != 0;
    }
    return false;
}

String desktop_state(u64 view)
{
    auto snapshot = aluminos_shell_snapshot_v1();
    auto header_window = decoration_windows.get(view);
    JsonObject state, desktop, spaces, active, panels, styles, titles;
    auto wifi_count = aluminos_shell_wifi_count_v1();
    if (wifi_count >= 0) append_wifi_state(state, wifi_count);
    auto lease = aluminos_shell_network_lease_v1();
    auto history = aluminos_shell_notice_state_v1(lease != 0);
    state.set("notificationsAvailable"sv, true);
    state.set("dnd"sv, history.quiet != 0);
    JsonArray notices;
    for (u32 index = 0;; ++index) {
        auto entry = aluminos_shell_notice_entry_v1(index);
        if (!entry.id) break;
        JsonObject notice;
        notice.set("id"sv, entry.id);
        notice.set("title"sv, "Network"sv);
        notice.set("body"sv, entry.kind == 1 ? "Connected"sv : "Disconnected"sv);
        notice.set("urgency"sv, 1);
        notice.set("actions"sv, JsonArray {});
        if (history.toast == entry.id && view == toast_view) state.set("toast"sv, notice);
        notices.must_append(move(notice));
    }
    state.set("noticeCount"sv, notices.size());
    if (notice_views.contains(view)) state.set("notices"sv, move(notices));
    auto address = static_cast<u32>(lease);
    state.set("netOnline"sv, lease != 0);
    if (lease) {
        auto label = MUST(String::formatted("{} · {}.{}.{}.{}", lease >> 32 == 2 ? "Wi-Fi"sv : "Ethernet"sv,
            address >> 24, (address >> 16) & 255, (address >> 8) & 255, address & 255));
        state.set("connection"sv, label);
    } else if (!state.has("connection"sv)) state.set("connection"sv, "Offline"sv);
    auto power = aluminos_shell_power_v1();
    state.set("canReboot"sv, aluminos_shell_can_reboot_v1());
    {
        JsonObject profiles;
        auto active = power.profile == 0 ? "power-saver"sv : power.profile == 2 ? "performance"sv : "balanced"sv;
        profiles.set("active"sv, active);
        JsonArray available;
        available.must_append("power-saver"sv);
        available.must_append("balanced"sv);
        available.must_append("performance"sv);
        profiles.set("available"sv, move(available));
        state.set("powerProfiles"sv, move(profiles));
    }
    if (power.flags >= 0) {
        JsonObject battery;
        battery.set("online"sv, true);
        battery.set("onBattery"sv, power.ac < 0 ? JsonValue {} : JsonValue(power.ac == 0));
        battery.set("percent"sv, power.percent < 0 ? JsonValue {} : JsonValue(power.percent));
        battery.set("state"sv, (power.flags & 2) ? 1 : (power.flags & 1) ? 2 : power.percent == 100 ? 4 : 0);
        battery.set("minutes"sv, power.minutes > 0 ? power.minutes : 0);
        state.set("power"sv, move(battery));
    }
    auto audio = aluminos_shell_mixer_v1();
    if (view == audio_osd_view) {
        JsonObject reading;
        if (osd_shows_brightness) {
            reading.set("brightness"sv, audio.brightness_percent);
        } else {
            reading.set("microphone"sv, false);
            reading.set("volume"sv, audio.level);
            reading.set("muted"sv, audio.muted != 0);
        }
        state.set("audioOsd"sv, move(reading));
    }
    if (audio.available) {
        JsonObject mixer, output;
        output.set("id"sv, 1);
        output.set("label"sv, "System output"sv);
        output.set("name"sv, "master"sv);
        output.set("volume"sv, audio.level);
        output.set("muted"sv, audio.muted != 0);
        JsonArray sinks;
        sinks.must_append(move(output));
        mixer.set("cookie"sv, 1);
        mixer.set("sink"sv, "master"sv);
        mixer.set("sinks"sv, move(sinks));
        mixer.set("sources"sv, JsonArray {});
        mixer.set("playback"sv, JsonArray {});
        mixer.set("recording"sv, JsonArray {});
        state.set("mixer"sv, move(mixer));
        state.set("volume"sv, MUST(String::formatted("{}%", audio.level)));
        state.set("muted"sv, audio.muted != 0);
    } else {
        state.set("mixer"sv, JsonValue {});
        state.set("volume"sv, JsonValue {});
    }
    JsonArray decorated, maximized, secondary;
    JsonObject task_apps;
    JsonArray backgrounds;
    for (u32 output = 0; output < snapshot.output_count; ++output) {
        auto name = String::number(output + 1);
        auto monitor = aluminos_shell_output_v1(output);
        auto selected = monitor.workspace;
        active.set(name, MUST(String::formatted("{}/{}", name, selected)));
        JsonObject style;
        JsonArray modules;
        for (u32 slot = 1; slot <= monitor.workspace_count; ++slot) {
            auto workspace = MUST(String::formatted("{}/{}", name, slot));
            JsonObject space;
            JsonArray groups;
            space.set("focus"sv, JsonValue {});
            for (u32 i = 0; i < snapshot.count; ++i) {
                auto window = aluminos_shell_window_v1(i);
                if (!window.id || window.active != window.id || window.workspace != slot || window.output != output) continue;
                JsonArray tabs;
                Vector<ShellWindow> members;
                for (u32 j = 0; j < snapshot.count; ++j) {
                    auto tab = aluminos_shell_window_v1(j);
                    if (tab.group == window.group) members.append(tab);
                }
                quick_sort(members, [](auto const& a, auto const& b) { return a.tab_index < b.tab_index; });
                for (auto const& tab : members) {
                    tabs.must_append(tab.id);
                    auto key = String::number(tab.id);
                    auto native_title = tab.application ? native_window_title(tab.id) : Optional<String> {};
                    titles.set(key, native_title.value_or(metadata(tab.view).title));
                    for (auto entry : desktop_applications) {
                        if (entry.native_kind != tab.application) continue;
                        if (entry.native_kind && !native_title.has_value()) titles.set(key, entry.name);
                        JsonObject app;
                        app.set("app"sv, entry.name);
                        app.set("desktopEntry"sv, entry.id);
                        app.set("path"sv, JsonValue {});
                        app.set("folder"sv, false);
                        if (auto document = library_documents.get(tab.view); document.has_value() && media_origin.has_value()
                            && metadata(tab.view).url == document->address) {
                            app.set("origin"sv, *media_origin);
                            app.set("path"sv, document->path);
                            app.set("folder"sv, document->folder);
                            app.set("reader"sv, document->reader);
                        }
                        task_apps.set(key, move(app));
                        break;
                    }
                }
                JsonObject group;
                group.set("id"sv, window.group);
                group.set("tabs"sv, tabs);
                group.set("active"sv, window.id);
                group.set("hidden"sv, window.hidden != 0);
                if (window.third_slot_plus_one) group.set("third"sv, window.third_slot_plus_one - 1);
                else group.set("third"sv, JsonValue {});
                decorated.must_append(window.group);
                if (window.maximized) maximized.must_append(window.id);
                if (window.id == snapshot.focused) space.set("focus"sv, window.group);
                if (header_window == window.id) {
                    JsonObject header, paint, raster;
                    JsonArray origin;
                    origin.must_append(0);
                    origin.must_append(0);
                    raster.set("inset"sv, origin);
                    raster.set("position"sv, move(origin));
                    paint.set("raster"sv, move(raster));
                    paint.set("width"sv, static_cast<u32>(lround(window.header_width / AluminOS::default_device_pixel_ratio())));
                    paint.set("revision"sv, aluminos_shell_decoration_revision_v1(view));
                    paint.set("active"sv, window.id);
                    paint.set("tabs"sv, move(tabs));
                    header.set("group"sv, group);
                    header.set("revision"sv, snapshot.revision);
                    header.set("paint"sv, move(paint));
                    header.set("decorated"sv, true);
                    header.set("canResize"sv, window.can_maximize != 0);
                    header.set("canDetach"sv, members.size() > 1);
                    state.set("header"sv, move(header));
                }
                groups.must_append(move(group));
            }
            space.set("groups"sv, move(groups));
            if (auto image = workspace_text(output, slot, true); image.has_value()) space.set("wallpaper"sv, *image);
            space.set("name"sv, workspace_label(output, slot));
            auto opening = aluminos_shell_opening_v1(output, slot);
            space.set("opening"sv, opening == 1 ? "full"sv : opening == 2 ? "thirds"sv : "floating"sv);
            space.set("output"sv, name);
            space.set("order"sv, slot - 1);
            spaces.set(workspace, move(space));
        }
        for (auto module : { "windows"sv, "workspaces"sv }) modules.must_append(module);
        modules.must_append("blackout"sv);
        modules.must_append("system"sv);
        modules.must_append("notifications"sv);
        if (wifi_count >= 0 || lease) modules.must_append("network"sv);
        if (audio.available) modules.must_append("sound"sv);
        modules.must_append("keyboard"sv);
        modules.must_append("clock"sv);
        if (power.flags >= 0) modules.must_append("battery"sv);
        modules.must_append("power"sv);
        JsonObject const& config = desktop_preferences;
        auto outputs = config.get_object("outputs"sv);
        auto preferences = outputs.has_value() ? outputs->get_object(name) : Optional<JsonObject const&> {};
        auto saved_panels = config.get_object("panels"sv);
        auto order = preferences.has_value() ? preferences->get_array("panel"sv) : Optional<JsonArray const&> {};
        if (!order.has_value() && saved_panels.has_value()) order = saved_panels->get_array(name);
        if (order.has_value()) {
            JsonArray selected_modules;
            HashTable<String> selected;
            for (auto const& item : order->values()) {
                if (!item.is_string() || selected.contains(item.as_string())) continue;
                for (auto const& available : modules.values()) {
                    if (available.as_string() != item.as_string()) continue;
                    selected.set(item.as_string());
                    selected_modules.must_append(item);
                    break;
                }
            }
            modules = move(selected_modules);
        }
        if (view == desktop_view) {
            double scale = AluminOS::default_device_pixel_ratio();
            JsonObject background;
            background.set("output"sv, output);
            background.set("image"sv, selected_wallpaper(output));
            background.set("position"sv, preferences.has_value() ? preferences->get_string("wallpaperPosition"sv).value_or("center"_string) : "center"_string);
            background.set("x"sv, static_cast<i32>(lround(monitor.x / scale)));
            background.set("y"sv, static_cast<i32>(lround(monitor.y / scale)));
            background.set("width"sv, static_cast<u32>(lround(monitor.width / scale)));
            background.set("height"sv, static_cast<u32>(lround(monitor.height / scale)));
            backgrounds.must_append(move(background));
        }
        panels.set(name, move(modules));
        JsonArray pins;
        if (preferences.has_value()) {
            if (auto configured_pins = preferences->get_array("pins"sv); configured_pins.has_value()) {
                HashTable<String> seen;
                for (auto const& pin : configured_pins->values()) {
                    if (!pin.is_string() || pin.as_string().is_empty() || seen.contains(pin.as_string())) continue;
                    seen.set(pin.as_string());
                    pins.must_append(pin);
                }
            }
            if (preferences->get_bool("secondary"sv).value_or(false)) secondary.must_append(name);
        }
        style.set("pins"sv, move(pins));
        style.set("launcherButton"sv, preferences.has_value() ? preferences->get_bool("launcherButton"sv).value_or(true) : true);
        style.set("tasksWhenOccupied"sv, preferences.has_value() && preferences->get_bool("tasksWhenOccupied"sv).value_or(false));
        style.set("trailingClock"sv, preferences.has_value() && preferences->get_bool("trailingClock"sv).value_or(false));
        style.set("roundedCorners"sv, preferences.has_value() && preferences->get_bool("roundedCorners"sv).value_or(false));
        styles.set(name, move(style));
    }
    JsonArray choices;
    for (auto code : { "us"sv, "pinyin"sv }) {
        JsonArray choice;
        choice.must_append(code);
        choice.must_append(code == "us"sv ? "US · Latin"sv : "US · Pinyin (test dictionary)"sv);
        choices.must_append(move(choice));
    }
    JsonObject layouts;
    layouts.set("choices"sv, move(choices));
    if (media_origin.has_value()) {
        state.set("library"sv, *media_origin);
        desktop.set("mediaServer"sv, *media_origin);
    }
    desktop.set("layouts"sv, move(layouts));
    if (auto configured = desktop_preferences.get_object("applets"sv); configured.has_value()) {
        auto clock = configured->get_object("clock"sv);
        if (clock.has_value()) {
            if (auto zones = clock->get_object("timeZones"sv); zones.has_value()) {
                JsonObject names;
                zones->for_each_member([&](String const& name, JsonValue const& zone) {
                    if (!name.is_empty() && zone.is_string() && !zone.as_string().is_empty())
                        names.set(name, zone.as_string());
                });
                JsonObject settings, applets;
                settings.set("timeZones"sv, move(names));
                applets.set("clock"sv, move(settings));
                desktop.set("applets"sv, move(applets));
            }
        }
    }
    desktop.set("keyboard"sv, aluminos_shell_input_method_v1() ? "pinyin"sv : "us"sv);
    desktop.set("revision"sv, snapshot.revision);
    if (view == desktop_view) state.set("backgrounds"sv, move(backgrounds));
    desktop.set("active"sv, move(active));
    desktop.set("spaces"sv, move(spaces));
    desktop.set("panels"sv, move(panels));
    desktop.set("panelStyles"sv, move(styles));
    desktop.set("secondary"sv, move(secondary));
    desktop.set("decorated"sv, move(decorated));
    state.set("frameRevision"sv, header_window.has_value() ? aluminos_shell_decoration_revision_v1(view) : snapshot.viewport_revision);
    state.set("maximized"sv, move(maximized));
    state.set("desktop"sv, move(desktop));
    state.set("titles"sv, move(titles));
    state.set("taskApps"sv, move(task_apps));
    JsonObject envelope;
    envelope.set("state"sv, move(state));
    return envelope.serialized();
}

void deliver_desktop_state(u64 view, JS::VM&, String const& state)
{
    if (auto document = AluminOSShell::active_document(view); document && document->browsing_context()) {
        if (auto event = Web::WebDriver::json_deserialize_into_custom_event(*document->browsing_context(), "derp-shell-state"_utf16_fly_string, JsonValue(state)); !event.is_error())
            document->dispatch_event(event.release_value());
    }
}

bool publish_desktop_state(u64 view)
{
    return !AluminOSShell::post_document_event(view, [state = desktop_state(view)](u64 target, JS::VM& vm) {
        deliver_desktop_state(target, vm, state);
        return 0u;
    });
}

bool commit_desktop_frame(u64 view, JsonObject const& frame)
{
    auto revision = frame.get_integer<u64>("revision"sv);
    auto list = frame.get_array("regions"sv);
    if (!revision.has_value() || !list.has_value() || list->size() > 4096) return false;
    Vector<ShellRegion> regions;
    if (regions.try_ensure_capacity(list->size()).is_error()) return false;
    double scale = AluminOS::default_device_pixel_ratio();
    for (auto const& item : list->values()) {
        if (!item.is_object()) return false;
        auto const& rect = item.as_object();
        auto x = rect.get_integer<i32>("x"sv);
        auto y = rect.get_integer<i32>("y"sv);
        auto width = rect.get_integer<u32>("width"sv);
        auto height = rect.get_integer<u32>("height"sv);
        auto target = rect.get_integer<u64>("target"sv);
        if (!x.has_value() || !y.has_value() || !width.has_value() || !height.has_value() || !target.has_value()) return false;
        regions.append({
            static_cast<i32>(lround(*x * scale)),
            static_cast<i32>(lround(*y * scale)),
            static_cast<u32>(lround(*width * scale)),
            static_cast<u32>(lround(*height * scale)),
            *target
        });
    }
    return desktop_command([&] {
        if (!aluminos_shell_regions_v1(view, *revision, regions.data(), regions.size())) return false;
        frame_captures_pending.set(view);
        return true;
    });
}

bool open_library_document(u64 launcher, JsonObject const& spec, bool reuse)
{
    if (!media_origin.has_value() || !launcher_views.contains(launcher) || !aluminos_shell_popup_alive_v1(launcher)) return false;
    auto path = spec.get_string("path"sv);
    auto folder = spec.get_bool("folder"sv).value_or(false);
    auto reader = spec.get_bool("reader"sv).value_or(false);
    if (!path.has_value() || path->byte_count() > 4096 || (path->is_empty() && (!folder || reader))) return false;
    auto encoded = URL::percent_encode(path->bytes_as_string_view(), URL::PercentEncodeSet::Component);
    StringBuilder address;
    address.append(*media_origin);
    if (folder && !reader) {
        address.appendff("/?dir={}", encoded);
    } else {
        address.appendff("/desktop?mode=viewer&viewing={}", encoded);
        auto raw = path->bytes_as_string_view();
        if (auto slash = raw.find_last('/'); slash.has_value())
            address.appendff("&dir={}", URL::percent_encode(raw.substring_view(0, *slash), URL::PercentEncodeSet::Component));
        auto type = spec.get_string("mediaType"sv);
        if (reader) address.append("&kind=folder"sv);
        else if (type.has_value() && type->is_one_of("pdf"sv, "book"sv)) address.appendff("&kind={}", *type);
    }
    auto target = address.to_string_without_validation();
    if (target.byte_count() > 8192) return false;
    if (reuse) {
        auto snapshot = aluminos_shell_snapshot_v1();
        for (u32 i = 0; i < snapshot.count; ++i) {
            auto window = aluminos_shell_window_v1(i);
            if (window.closing || window.application || metadata(window.view).url != target) continue;
            if (aluminos_shell_task_action_v1(snapshot.revision, window.id, false)) {
                aluminos_shell_popup_close_v1(launcher);
                return true;
            }
        }
    }
    LibraryDocument document { target, *path, folder, reader, {} };
    if (auto type = spec.get_string("mediaType"sv); type.has_value()) document.media_type = *type;
    if (!schedule_browser(move(target), false, move(document))) return false;
    aluminos_shell_popup_close_v1(launcher);
    return true;
}

bool request_media_files(u64 view, u64 id, JsonObject const& args)
{
    if (!media_origin.has_value() || !launcher_views.contains(view)) return false;
    auto directory = args.get_string("dir"sv);
    auto term = directory.has_value() ? directory : args.get_string("q"sv);
    if (!term.has_value() || term->byte_count() > (directory.has_value() ? 4096u : 800u)) return false;
    auto encoded = URL::percent_encode(term->bytes_as_string_view(), URL::PercentEncodeSet::Component);
    auto address = MUST(String::formatted("{}{}{}", *media_origin,
        directory.has_value() ? "/api/files?dir="sv : "/api/files/search?limit=100&q="sv, encoded));
    auto url = URL::Parser::basic_parse(address);
    if (!url.has_value()) return false;
    return !AluminOSShell::query_media(url.release_value(), [view, id, listing = directory.has_value()](ErrorOr<String> result) {
        if (!launcher_views.contains(view) || !aluminos_shell_popup_alive_v1(view)) return;
        JsonObject reply;
        reply.set("reply"sv, id);
        if (!result.is_error()) {
            auto json = JsonValue::from_string(result.value());
            if (!json.is_error() && json.value().is_object()) {
                auto entries = json.value().as_object().get_array(listing ? "files"sv : "results"sv);
                if (entries.has_value()) {
                    JsonArray rows;
                    for (auto const& item : entries->values()) {
                        if (!item.is_object()) continue;
                        auto const& entry = item.as_object();
                        if (!entry.get_string("name"sv).has_value() || !entry.get_string("path"sv).has_value()) continue;
                        JsonObject row;
                        for (auto key : { "name"sv, "path"sv, "type"sv, "parentPath"sv }) {
                            if (auto value = entry.get_string(key); value.has_value()) row.set(key, *value);
                        }
                        row.set("isDirectory"sv, entry.get_bool("isDirectory"sv).value_or(false));
                        rows.must_append(move(row));
                    }
                    reply.set("value"sv, move(rows));
                }
            }
        }
        if (!reply.has("value"sv)) reply.set("error"sv, "Media server unavailable"sv);
        AluminOSShell::post_document_event(view, [message = reply.serialized()](u64 target, JS::VM& vm) {
            deliver_desktop_state(target, vm, message);
            return 0u;
        });
    });
}

JS::ThrowCompletionOr<Value> desktop_request(u64 view, JS::VM& vm)
{
    if (!vm.argument(0).is_string()) return Value(false);
    auto text = TRY(vm.argument(0).to_utf16_string(vm)).to_utf8();
    auto document = AluminOSShell::active_document(view);
    if (!document || text.byte_count() > 64 * 1024) return Value(false);
    auto packet = JsonValue::from_string(text);
    if (packet.is_error() || !packet.value().is_object()) return Value(false);
    auto const& request = packet.value().as_object();
    auto id = request.get_integer<u64>("id"sv);
    auto method = request.get_string("method"sv);
    if (!id.has_value() || !*id || !method.has_value()) return Value(false);
    JsonObject response;
    response.set("reply"sv, *id);
    if (*method == "desktopState"sv) {
        String state;
        if (!AluminOSShell::run_on_desktop([&] { state = desktop_state(view); })) return Value(false);
        deliver_desktop_state(view, vm, state);
        response.set("value"sv, true);
    } else if (*method == "wallpaper"sv) {
        auto output = request.get_integer<u32>("args"sv);
        bool accepted = output.has_value() && desktop_command([&] {
            if (view != desktop_view || *output >= aluminos_shell_snapshot_v1().output_count) return false;
            auto data = local_wallpaper_data(selected_wallpaper(*output));
            if (data.is_error()) return false;
            response.set("value"sv, data.release_value());
            return true;
        });
        if (!accepted) response.set("error"sv, "Wallpaper unavailable"sv);
    } else if (*method == "commitFrame"sv) {
        auto frame = request.get_object("args"sv);
        if (frame.has_value() && commit_desktop_frame(view, *frame)) response.set("value"sv, true);
        else response.set("error"sv, "Superseded desktop frame"sv);
    } else if (*method == "resourcePage"sv || *method == "resourceSample"sv) {
        bool accepted = desktop_command([&] {
            auto entry = resource_views.find(view);
            if (entry == resource_views.end()) return false;
            if (*method == "resourcePage"sv) {
                auto page = request.get_string("args"sv);
                if (!page.has_value() || !page->is_one_of("Resources"sv, "Processor"sv, "Memory"sv, "GPU"sv, "Disks"sv, "Listeners"sv)) return false;
                entry->value.page = *page;
                JsonObject geometry;
                geometry.set("left"sv, 0);
                geometry.set("width"sv, entry->value.width);
                response.set("value"sv, move(geometry));
            } else {
                response.set("value"sv, sample_resources(entry->value));
            }
            return true;
        });
        if (!accepted) response.set("error"sv, "Resource view unavailable"sv);
    } else if (*method == "clipboardList"sv || *method == "clipboardRestore"sv) {
        bool accepted = desktop_command([&] {
            if (!clipboard_views.contains(view) || !aluminos_shell_popup_alive_v1(view)) return false;
            if (*method == "clipboardRestore"sv) {
                auto item = request.get_integer<u64>("args"sv);
                if (!item.has_value() || !aluminos_shell_clipboard_restore_v1(*item)) return false;
                response.set("value"sv, true);
            } else {
                JsonArray items;
                for (u32 index = 0;; ++index) {
                    auto preview = aluminos_shell_clipboard_preview_v1(index);
                    if (!preview.id) break;
                    JsonObject entry;
                    entry.set("id"sv, preview.id);
                    entry.set("preview"sv, MUST(String::from_utf8({ preview.text, preview.length })));
                    items.must_append(move(entry));
                }
                JsonObject history;
                history.set("items"sv, move(items));
                response.set("value"sv, move(history));
            }
            return true;
        });
        if (!accepted) response.set("error"sv, "Clipboard history unavailable"sv);
    } else if (*method == "files"sv) {
        auto args = request.get_object("args"sv);
        if (args.has_value() && desktop_command([&] { return request_media_files(view, *id, *args); })) return Value(true);
        response.set("error"sv, "Media library unavailable"sv);
    } else if (*method == "applications"sv) {
        JsonArray applications;
        for (auto app : desktop_applications) {
            JsonObject entry;
            entry.set("id"sv, app.id);
            entry.set("name"sv, app.name);
            applications.must_append(move(entry));
        }
        response.set("value"sv, move(applications));
    } else if (*method == "action"sv) {
        auto args = request.get_object("args"sv);
        auto launch = args.has_value() ? args->get_string("launch"sv) : Optional<String const&> {};
        bool accepted = false;
        if (args.has_value()) {
            if (auto blackout = args->get_bool("blackout"sv); blackout.has_value()) {
                accepted = desktop_command([&] {
                    if (*blackout) return view == desktop_view && open_applet(view, "blackout"_string, 0, 0, false);
                    return blackout_views.contains(view) && aluminos_shell_popup_close_v1(view) != 0;
                });
            } else if (args->has("notice"sv)) {
                accepted = desktop_command([&] {
                    if (!aluminos_shell_popup_alive_v1(view)) return false;
                    if (view == toast_view && displayed_toast && args->get_integer<u64>("notice"sv) == displayed_toast)
                        return aluminos_shell_notice_edit_v1(0, displayed_toast);
                    if (!notice_views.contains(view)) return false;
                    if (auto id = args->get_integer<u64>("notice"sv); id.has_value())
                        return aluminos_shell_notice_edit_v1(0, *id);
                    auto op = args->get_string("notice"sv);
                    if (op == "toggle-dnd"sv) return aluminos_shell_notice_edit_v1(1, 0);
                    if (op == "clear"sv) return aluminos_shell_notice_edit_v1(2, 0);
                    return false;
                });
            } else if (auto menu = args->get_string("menu"sv); menu.has_value()) {
                // DOMRect anchors may be fractional after CSS layout.
                double scale = AluminOS::default_device_pixel_ratio();
                auto coordinate = [&](StringView key) {
                    auto value = args->get_double_with_precision_loss(key).value_or(0.0) * scale;
                    return static_cast<i32>(clamp(value, -2147483648.0, 2147483647.0));
                };
                auto x = coordinate("x"sv);
                auto y = coordinate("panelY"sv);
                auto keyboard = args->get_bool("keyboardOpen"sv).value_or(false);
                accepted = desktop_command([&] {
                    if (*menu == "close"sv) return applet_views.contains(view) && aluminos_shell_popup_close_v1(view) != 0;
                    if (args->has("prepareApplet"sv)) return true;
                    if (view == toast_view && *menu == "notifications"sv)
                        return open_applet(desktop_view, *menu, x, y, keyboard);
                    if (*menu == "task"sv) return open_applet(view, *menu, x, y, keyboard,
                        args->get_integer<u64>("group"sv).value_or(0), args->get_bool("context"sv).value_or(false));
                    return open_applet(view, *menu, x, y, keyboard);
                });
            } else if (args->has("fitMenu"sv)) {
                accepted = desktop_command([&] {
                    if (!applet_views.contains(view)) return false;
                    auto measured = args->get_integer<u32>("height"sv);
                    if (auto extent = menu_extents.get(view); extent.has_value() && measured.has_value() && *measured) {
                        auto scaled = static_cast<u32>(lround(*measured * AluminOS::default_device_pixel_ratio()));
                        auto height = min(scaled, extent->max_height);
                        requested_menu_heights.set(view, height);
                        return true;
                    }
                    if (!aluminos_shell_popup_ready_v1(view)) return false;
                    aluminos_shell_v1_configure_ready(view);
                    return true;
                });
            }
            if (auto profile = args->get_string("powerProfile"sv); profile.has_value() && profile->is_one_of("power-saver"sv, "balanced"sv, "performance"sv)) {
                accepted = desktop_command([&] {
                    if (!power_views.contains(view) || !aluminos_shell_popup_alive_v1(view)) return false;
                    u8 mode = *profile == "power-saver"sv ? 0 : *profile == "performance"sv ? 2 : 1;
                    return aluminos_shell_set_power_profile_v1(mode);
                });
            }
            if (auto action = args->get_string("powerAction"sv); action.has_value() && action->is_one_of("power_off"sv, "reboot"sv)) {
                accepted = desktop_command([&] {
                    if ((!power_views.contains(view) && !launcher_views.contains(view)) || !aluminos_shell_popup_alive_v1(view)) return false;
                    if (*action == "reboot"sv) return aluminos_shell_request_reboot_v1();
                    aluminos_shell_request_shutdown_v1();
                    return true;
                });
            }
            if (auto spec = args->get_object("document"sv); spec.has_value()) {
                auto reuse = args->get_bool("reuse"sv).value_or(false);
                accepted = desktop_command([&] { return open_library_document(view, *spec, reuse); });
            }
            if (auto folder = args->get_string("browseFolder"sv); folder.has_value()) {
                // Folder navigation is local to the launcher. Its subsequent files
                // request reads the directory from the configured library.
                accepted = desktop_command([&] { return media_origin.has_value() && launcher_views.contains(view); });
            }
            if (auto layout = args->get_string("keyboardLayout"sv); layout.has_value() && layout->is_one_of("us"sv, "pinyin"sv)) {
                accepted = desktop_command([&] { return aluminos_shell_select_input_method_v1(*layout == "pinyin"sv); });
            }
            if (auto network = args->get_object("network"sv); network.has_value())
                accepted = desktop_command([&] { return network->get_string("scan"sv) == "iwlwifi"sv ? aluminos_shell_wifi_scan_v1() : join_wifi(*network); });
            if (auto audio = args->get_object("audio"sv); audio.has_value()
                && audio->get_integer<u32>("cookie"sv) == 1 && audio->get_integer<u32>("id"sv) == 1
                && audio->get_string("kind"sv) == "sinks"sv) {
                auto operation = audio->get_string("action"sv);
                if (operation == "mute"sv) {
                    auto muted = audio->get_bool("value"sv);
                    if (muted.has_value()) accepted = aluminos_shell_mixer_set_v1(true, *muted);
                } else if (operation == "volume"sv) {
                    auto level = audio->get_integer<u8>("value"sv);
                    if (level.has_value()) accepted = aluminos_shell_mixer_set_v1(false, *level);
                }
            }
            if (auto window = args->get_integer<u64>("taskSize"sv); window.has_value()) {
                auto revision = args->get_integer<u64>("revision"sv);
                auto maximize = args->get_bool("maximized"sv);
                if (revision.has_value() && maximize.has_value())
                    accepted = desktop_command([&] { return aluminos_shell_maximize_v1(*revision, *window, *maximize); });
            }
            if (auto close = args->get_integer<u64>("groupClose"sv); close.has_value()) {
                auto revision = args->get_integer<u64>("revision"sv);
                auto member = args->get_integer<u64>("window"sv);
                if (revision.has_value() && (!args->has("window"sv) || member.has_value()))
                    accepted = desktop_command([&] { return request_group_close(*close, member, *revision); });
            }
            auto detach = args->get_integer<u64>("groupDetach"sv);
            auto group = detach.has_value() ? detach : args->get_integer<u64>("groupSelect"sv);
            auto member = args->get_integer<u64>("window"sv);
            if (group.has_value() && member.has_value()) {
                accepted = desktop_command([&] {
                    auto header = decoration_windows.get(view);
                    if (!header.has_value() || window_by_id(*header).group != *group) return false;
                    if (auto paint = args->get_integer<u64>("paint"sv); paint.has_value() && *paint != aluminos_shell_decoration_revision_v1(view)) return false;
                    auto window = window_by_id(*member);
                    if (!window.id || window.closing || window.group != *group) return false;
                    return aluminos_shell_group_tab_v1(*group, *member, detach.has_value()) != 0;
                });
            }
            auto command = args->get_object("command"sv);
            auto revision = args->get_integer<u64>("revision"sv);
            if (command.has_value() && revision.has_value()) {
                auto type = command->get_string("type"sv);
                if (type == "rename"sv || type == "wallpaper"sv) {
                    auto name = command->get_string("output"sv);
                    auto space = command->get_string("space"sv);
                    auto label = command->get_string("value"sv);
                    if (name.has_value() && space.has_value() && label.has_value()) {
                        auto parts = space->bytes_as_string_view().split_view('/');
                        auto output = name->to_number<u32>();
                        if (output.has_value() && *output && parts.size() == 2 && parts[0] == *name) {
                            if (auto slot = parts[1].to_number<u8>(); slot.has_value() && *slot) {
                                WorkspaceCommand change { *output - 1, static_cast<u8>(type == "rename"sv ? 4 : 5), *slot, 0, 0, label->bytes().data(), label->byte_count() };
                                accepted = desktop_command([&] { return aluminos_shell_workspace_batch_v1(1, *revision, &change, 1); });
                            }
                        }
                    }
                }
                if (type == "transfer"sv) {
                    auto group = command->get_integer<u64>("group"sv);
                    auto to = command->get_string("to"sv);
                    if (group.has_value() && to.has_value()) {
                        auto parts = to->bytes_as_string_view().split_view('/');
                        if (parts.size() == 2) {
                            auto output = parts[0].to_number<u32>();
                            auto slot = parts[1].to_number<u8>();
                            if (output.has_value() && *output && slot.has_value() && *slot) {
                                WorkspaceCommand transfer { *output - 1, 3, *slot, 0, *group };
                                accepted = desktop_command([&] { return aluminos_shell_workspace_batch_v1(1, *revision, &transfer, 1); });
                            }
                        }
                    }
                }
                if (type == "show_desktop"sv) {
                    auto name = command->get_string("output"sv);
                    auto output = name.has_value() ? name->to_number<u32>() : Optional<u32> {};
                    if (output.has_value() && *output)
                        accepted = desktop_command([&] { return aluminos_shell_show_desktop_v1(*revision, *output - 1); });
                }
                if (type == "select"sv || type == "minimize"sv) {
                    bool minimize = type == "minimize"sv;
                    auto target = command->get_integer<u64>(minimize ? "group"sv : "window"sv);
                    if (target.has_value() && *target)
                        accepted = desktop_command([&] { return aluminos_shell_task_action_v1(*revision, *target, minimize); });
                }
            }
            if (command.has_value() && revision.has_value() && command->get_string("type"sv) == "opening"sv) {
                auto name = command->get_string("output"sv);
                auto value = command->get_string("value"sv);
                auto output = name.has_value() ? name->to_number<u32>() : Optional<u32> {};
                if (output.has_value() && *output && value.has_value() && value->is_one_of("default"sv, "floating"sv, "full"sv, "thirds"sv)) {
                    Optional<u8> slot = 0;
                    if (auto space = command->get_string("space"sv); space.has_value()) {
                        auto parts = space->bytes_as_string_view().split_view('/');
                        slot = parts.size() == 2 && parts[0] == *name ? parts[1].to_number<u8>() : Optional<u8> {};
                        if (slot == 0) slot.clear();
                    }
                    if (slot.has_value()) {
                        u8 mode = *value == "full"sv ? 1 : *value == "thirds"sv ? 2 : 0;
                        accepted = desktop_command([&] { return aluminos_shell_set_opening_v1(*revision, *output - 1, *slot, mode); });
                    }
                }
            }
            if (command.has_value() && revision.has_value() && command->get_string("type"sv) == "switch"sv) {
                auto output_name = command->get_string("output"sv);
                auto destination = command->get_string("to"sv);
                if (output_name.has_value() && destination.has_value()) {
                    auto output = output_name->to_number<u32>();
                    auto pieces = destination->bytes_as_string_view().split_view('/');
                    if (output.has_value() && *output && pieces.size() == 2 && pieces[0] == *output_name) {
                        auto slot = pieces[1].to_number<u8>();
                        if (slot.has_value() && *slot)
                            accepted = desktop_command([&] { return aluminos_shell_switch_workspace_v1(*revision, *output - 1, *slot) != 0; });
                    }
                }
            }
        }
        for (auto app : desktop_applications) {
            if (!launch.has_value() || *launch != app.id) continue;
            accepted = desktop_command([&] {
                if (launcher_views.contains(view) && !aluminos_shell_popup_alive_v1(view)) return false;
                bool started = app.native_kind ? aluminos_shell_open_application_v1(app.native_kind) != 0
                                               : schedule_browser("about:newtab"_string);
                if (started && launcher_views.contains(view)) aluminos_shell_popup_close_v1(view);
                return started;
            });
            break;
        }
        if (accepted && args.has_value()) {
            if (args->get_bool("dismiss"sv).value_or(false) && launcher_views.contains(view))
                desktop_command([&] { return aluminos_shell_popup_close_v1(view) != 0; });
            if (auto dismiss = args->get_integer<u64>("dismissGroup"sv); dismiss.has_value() && task_groups.get(view) == *dismiss)
                desktop_command([&] { return aluminos_shell_popup_close_v1(view) != 0; });
        }
        if (accepted) response.set("value"sv, true);
        else response.set("error"sv, "Desktop action unavailable"sv);
    } else {
        response.set("error"sv, "Unknown desktop method"sv);
    }
    if (document->browsing_context()) {
        if (auto event = Web::WebDriver::json_deserialize_into_custom_event(*document->browsing_context(), "derp-shell-state"_utf16_fly_string, JsonValue(response.serialized())); !event.is_error())
            document->dispatch_event(event.release_value());
    }
    return Value(true);
}

u32 css_to_device_u32(u32 value) {
    return static_cast<u32>(lround(value * AluminOS::default_device_pixel_ratio()));
}
i32 css_to_device_i32(i32 value) {
    return static_cast<i32>(lround(value * AluminOS::default_device_pixel_ratio()));
}
u64 create_menu(u64 parent,i32 x,i32 y,MenuRecord record) {
    auto output=aluminos_shell_snapshot_v1();
    auto width=min(css_to_device_u32(256u),output.output_width);
    auto height=min(css_to_device_u32(static_cast<u32>(record.items.size()*32+10)),output.output_height);
    auto view=aluminos_shell_popup_v1(parent,x,y,width,height);if (!view) {
        if (!record.root && !record.native) menu_notifications.append({record.parent,record.token,0,metadata(record.parent).document});
        return 0;
    }
    auto extent = aluminos_shell_popup_extent_v1(view);
    width = static_cast<u32>(extent >> 32);
    height = static_cast<u32>(extent);
    if (!record.root) {record.root=view;record.document=metadata(record.parent).document;}
    menus.set(view,move(record));
    auto status = AluminOSShell::open_context_menu(view, width, height, AluminOSShell::install_menu_bindings);
    if (status) {
        auto failed = menus.take(view).release_value();
        if (failed.root == view && !failed.native)
            menu_notifications.append({failed.parent, failed.token, 0, failed.document});
        aluminos_shell_popup_close_v1(view);
        return 0;
    }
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
    auto x=css_to_device_i32(TRY(vm.argument(0).to_i32(vm))),y=css_to_device_i32(TRY(vm.argument(1).to_i32(vm)));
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
                auto task=AluminOSBrowser::owned_task([view,x=css_to_device_i32(256),y=css_to_device_i32(row_y),child=move(child)]() mutable {create_menu(view,x,y,move(child));});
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
static Web::HTML::Window* window_from_global(JS::Object const& global)
{
    if (!global.is_platform_object() || !JS::HostObject::is_engine_class_of(global))
        return nullptr;
    auto wrappable = static_cast<JS::HostObject const&>(global).wrappable();
    if (!wrappable || !GC::cell_was_allocated_from(*wrappable, Web::HTML::Window::cell_allocator))
        return nullptr;
    return static_cast<Web::HTML::Window*>(wrappable.ptr());
}
u32 dispatch_menu_notification(MenuNotification const& notice, JS::VM& vm) {
    auto document = AluminOSShell::active_document(notice.parent);
    if (!document || document->id() != notice.document || !document->browsing_context()) return 2;
    auto& realm=*vm.current_realm();
    JsonObject detail;
    detail.set("token"sv, String::number(notice.token));
    detail.set("id"sv, notice.selected);
    auto event = Web::WebDriver::json_deserialize_into_custom_event(*document->browsing_context(), "aluminos-menu"_utf16_fly_string, JsonValue(move(detail)));
    if (event.is_error()) return 2;
    auto* window=window_from_global(realm.global_object());
    VERIFY(window);
    window->dispatch_event(event.release_value());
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
    AluminOSShell::Method const methods[] = { { "derpShellSend"sv, 1, desktop_request } };
    AluminOSShell::install_bindings(realm, global, view, {}, methods);
    auto* window = window_from_global(global);
    VERIFY(window);
    window->associated_document().dispatch_event(Web::DOM::Event::create(window->associated_document().relevant_settings_object(), "derp-shell-ready"_utf16_fly_string));
    String state;
    if (AluminOSShell::run_on_desktop([&] { state = desktop_state(view); }))
        deliver_desktop_state(view, realm.vm(), state);
}
}
extern "C" uint32_t aluminos_shell_v1_start_desktop(uint64_t view)
{
    auto data=aluminos_shell_snapshot_v1();
    for (u32 i=0;i<data.output_count;++i) {
        auto output=aluminos_shell_display_v1(i);
        fprintf(stderr,"AluminOS: shell-display index=%u id=%llu x=%d y=%d width=%u height=%u refresh-millihz=%u\n",
            i,static_cast<unsigned long long>(output.id),output.x,output.y,output.width,output.height,output.refresh_millihz);
    }
    auto preferences = load_desktop_preferences();
    if (preferences.is_error()) dbgln("AluminOS: invalid desktop configuration: {}", preferences.error());
    preferences_writable = !preferences.is_error();
    desktop_preferences = preferences.is_error() ? JsonObject {} : preferences.release_value();
    double configured_scale = 1.0;
    if (auto outputs = desktop_preferences.get_object("outputs"sv); outputs.has_value()) {
        if (auto settings = outputs->get_object("1"sv); settings.has_value()) {
            if (auto s = settings->get_double_with_precision_loss("scale"sv); s.has_value() && *s >= 1.0 && *s <= 4.0)
                configured_scale = *s;
        }
    }
    AluminOS::set_default_device_pixel_ratio(configured_scale);
    restore_workspace_preferences();
    restore_launch_rules();
    sync_desktop_preferences(aluminos_shell_snapshot_v1(), true);
    auto origin = configured_media_origin(desktop_preferences);
    if (origin.is_error()) dbgln("AluminOS: invalid media server: {}", origin.error());
    media_origin = origin.is_error() ? Optional<String> {} : origin.release_value();
    auto wallpaper_name = selected_wallpaper(0);
    fprintf(stderr, "AluminOS: desktop-config scale=%.2f wallpaper=%.*s\n",
        configured_scale, static_cast<int>(wallpaper_name.byte_count()), wallpaper_name.bytes_as_string_view().characters_without_null_termination());
    desktop_view = view;
    auto status=AluminOSShell::open_desktop_surface(view, data.output_width, data.output_height,
        1, {}, install);
    if (status) {
        desktop_view = 0;
        return status;
    }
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
        if (!view) continue;
        live.set(view);
        auto m=metadata(window.view);
        auto window_title = window.application ? native_window_title(window.id).value_or(m.title) : m.title;
        StringBuilder signature;
        for (u32 tab_index = 0; tab_index < snapshot.count; ++tab_index) {
            auto tab = aluminos_shell_window_v1(tab_index);
            if (tab.group != window.group) continue;
            auto title = tab.application ? native_window_title(tab.id).value_or(metadata(tab.view).title) : metadata(tab.view).title;
            signature.appendff("tab:{}:{}:{}:{};", tab.id, tab.tab_index, title.byte_count(), title);
        }
        signature.appendff("group:{}:{}:{}:{};",window.group,window.active,snapshot.revision,window.header_request);
        signature.appendff("{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{};",window.header_width,window.header_height,
            snapshot.focused==window.id,window.closing,window_title.byte_count(),window_title,m.url.byte_count(),m.url,m.back,m.forward,theme_palette,theme_mode);
        auto next=signature.to_string_without_validation();
        if (auto previous=decoration_signatures.get(view);previous.has_value() && previous.value()==next) continue;
        if (!decoration_windows.contains(view)) {
            decoration_windows.set(view,window.id);
            VERIFY(!AluminOSShell::open_desktop_surface(view, window.header_width, window.header_height,
                window.output + 1, window.id, install));
            aluminos_shell_decoration_configured_v1(view,window.header_width,window.header_height,window.header_request);
            if (!publish_desktop_state(view)) { ready = false; continue; }
        } else {
            auto status=aluminos_shell_v1_resize(view,window.header_width,window.header_height);
            VERIFY(status==0 || status==ALUMINOS_INTERACTION_BUSY);
            if (status==ALUMINOS_INTERACTION_BUSY) {ready=false;continue;}
            if (!status) {
                aluminos_shell_decoration_configured_v1(view,window.header_width,window.header_height,window.header_request);
                if (!publish_desktop_state(view)) { ready = false; continue; }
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
static bool startup_documents_restored = false;
static void restore_startup_documents()
{
    if (startup_documents_restored || !aluminos_shell_network_lease_v1() || !media_origin.has_value())
        return;
    startup_documents_restored = true;
    auto docs = desktop_preferences.get_object("documents"sv);
    if (!docs.has_value())
        return;
    docs->for_each_member([&](String const&, JsonValue const& entry) {
        if (!entry.is_object()) return;
        auto spec = entry.as_object().get_object("spec"sv);
        if (!spec.has_value()) return;
        auto path = spec->get_string("path"sv);
        auto folder = spec->get_bool("folder"sv).value_or(false);
        auto reader = spec->get_bool("reader"sv).value_or(false);
        if (!path.has_value() || path->byte_count() > 4096 || (path->is_empty() && (!folder || reader)))
            return;
        auto encoded = URL::percent_encode(path->bytes_as_string_view(), URL::PercentEncodeSet::Component);
        StringBuilder address;
        address.append(*media_origin);
        if (folder && !reader) {
            address.appendff("/?dir={}", encoded);
        } else {
            address.appendff("/desktop?mode=viewer&viewing={}", encoded);
            auto raw = path->bytes_as_string_view();
            if (auto slash = raw.find_last('/'); slash.has_value())
                address.appendff("&dir={}", URL::percent_encode(raw.substring_view(0, *slash), URL::PercentEncodeSet::Component));
            auto type = spec->get_string("mediaType"sv);
            if (reader) address.append("&kind=folder"sv);
            else if (type.has_value() && type->is_one_of("pdf"sv, "book"sv)) address.appendff("&kind={}", *type);
        }
        auto target = address.to_string_without_validation();
        if (target.byte_count() > 8192) return;
        LibraryDocument document { target, *path, folder, reader, {} };
        if (auto type = spec->get_string("mediaType"sv); type.has_value()) document.media_type = *type;
        bool maximized = false;
        if (auto placement = entry.as_object().get_object("placement"sv); placement.has_value())
            maximized = placement->get_string("zone"sv) == "max"sv;
        schedule_browser(move(target), false, move(document), maximized);
    });
}
static void poll_desktop_applets(uint64_t view)
{
    poll_menus();
    restore_startup_documents();
    auto notice = aluminos_shell_notice_state_v1(aluminos_shell_network_lease_v1() != 0);
    if (toast_view && !notice.toast) aluminos_shell_popup_close_v1(toast_view);
    if (notice.toast != displayed_toast) {
        if (!notice.toast || toast_view || open_applet(view, "toast"_string, 0, 0, false))
            displayed_toast = notice.toast;
    }
    auto mixer = aluminos_shell_mixer_v1();
    bool volume_changed = previous_mixer.has_value()
        && (mixer.volume_gen != previous_mixer->volume_gen
            || (mixer.available && previous_mixer->available
                && (mixer.level != previous_mixer->level || mixer.muted != previous_mixer->muted)));
    bool brightness_changed = previous_mixer.has_value() && mixer.brightness_gen != previous_mixer->brightness_gen;
    if (brightness_changed) osd_shows_brightness = true;
    else if (volume_changed) osd_shows_brightness = false;
    if ((volume_changed || brightness_changed)
        && !audio_osd_pending && (!audio_osd_view || !aluminos_shell_popup_alive_v1(audio_osd_view)))
        audio_osd_pending = open_applet(view, "audio-osd"_string, 0, 0, false);
    previous_mixer = mixer;
    auto launcher = aluminos_shell_take_launcher_anchor_v1();
    if (launcher.pending) open_applet(view, "launcher"_string, launcher.x, launcher.y, true);
    auto clipboard = aluminos_shell_take_clipboard_anchor_v1();
    if (clipboard.pending) open_applet(desktop_view, "clipboard"_string, clipboard.x, clipboard.y, true);
    Vector<u64> dismissed;
    for (auto applet : applet_views) {
        if (!aluminos_shell_popup_alive_v1(applet)) dismissed.append(applet);
    }
    for (auto applet : dismissed) {
        if (!aluminos_shell_v1_close(applet)) {
            clipboard_views.remove(applet);
            notice_views.remove(applet);
            power_views.remove(applet);
            blackout_views.remove(applet);
            if (applet == audio_osd_view) audio_osd_view = 0;
            if (applet == toast_view) toast_view = 0;
            launcher_views.remove(applet);
            resource_views.remove(applet);
            requested_menu_heights.remove(applet);
            menu_extents.remove(applet);
            task_groups.remove(applet);
            applet_views.remove(applet);
            retired_decorations.set(applet);
        }
    }
    auto pending_heights = move(requested_menu_heights);
    for (auto const& entry : pending_heights) {
        auto extent = menu_extents.get(entry.key);
        if (!extent.has_value() || !aluminos_shell_popup_alive_v1(entry.key)) continue;
        auto status = aluminos_shell_v1_resize(entry.key, extent->width, entry.value);
        if (status == ALUMINOS_INTERACTION_BUSY) {
            if (!requested_menu_heights.contains(entry.key)) requested_menu_heights.set(entry.key, entry.value);
            continue;
        }
        if (!status && aluminos_shell_popup_height_v1(entry.key, entry.value) && aluminos_shell_popup_ready_v1(entry.key))
            aluminos_shell_v1_configure_ready(entry.key);
    }
    poll_browser_stops();
}
extern "C" void aluminos_shell_v1_tick(uint64_t view)
{
    if (refreshing_desktop) return;
    refreshing_desktop=true;
    ScopeGuard finish_refresh=[] {refreshing_desktop=false;};
    poll_desktop_applets(view);
    auto data=aluminos_shell_snapshot_v1();
    sync_desktop_preferences(data);
    refresh_metadata(data);
    if (last_revision!=metadata_revision) {
        if (!sync_decoration_surfaces(data)) return;
        if (last_viewport_revision!=data.viewport_revision) {
            auto status=aluminos_shell_v1_resize(view,data.output_width,data.output_height);
            if (status==ALUMINOS_INTERACTION_BUSY) return;
            VERIFY(!status);
            last_viewport_revision=data.viewport_revision;
        }
        for (auto applet : applet_views) {
            if (!publish_desktop_state(applet)) return;
        }
        if (publish_desktop_state(view)) last_revision=metadata_revision;
    }
    Vector<u64> captured;
    for (auto target:frame_captures_pending) {
        u32 width=data.output_width,height=data.output_height;
        if (target!=desktop_view) {
            auto id=decoration_windows.get(target);
            if (!id.has_value()) {captured.append(target);continue;}
            auto window=window_by_id(id.value());
            if (!window.id || window.closing) {captured.append(target);continue;}
            width=window.header_width;height=window.header_height;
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
    if (auto document = active_document(view))
        document->dispatch_event(Web::DOM::Event::create(document->relevant_settings_object(), "aluminos-menu-ready"_utf16_fly_string));
}
void context_menu(u64 parent,Web::CSSPixelPoint position,String url) {
    run_on_desktop([&] {
        auto m=metadata(parent);
        Vector<MenuItem> items;items.append({1,"Back"_string,!m.back,{}});items.append({2,"Forward"_string,!m.forward,{}});items.append({3,"Reload"_string,false,{}});
        if (browser_url(url)) items.append({4,"Open link"_string,false,{}});
        auto task=AluminOSBrowser::owned_task([parent,x=css_to_device_i32(position.x().to_int()),y=css_to_device_i32(position.y().to_int()),items=move(items),url=move(url)]() mutable {
            create_menu(parent,x,y,{parent,++next_menu_token,0,move(items),0,true,move(url)});
        });
        aluminos_shell_schedule_retirement_v1(task);
    });
}
}
