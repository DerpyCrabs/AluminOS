#include <cassert>
#include <cstdint>
#include <sstream>
#include <string>
#include <utility>
using u32 = uint32_t;
using u64 = uint64_t;
using std::move;
struct String : std::string { using std::string::string; String() = default; String(std::string s) : std::string(move(s)) {} size_t byte_count() const { return size(); } };
struct StringBuilder {
    std::ostringstream output;
    template<class... T> void appendff(char const* format, T const&... args) { output << format; ((output << ':' << args), ...); }
    String to_string_without_validation() { return String(output.str()); }
};
struct ShellSnapshot { u64 revision, focused; u32 output_width, output_height, count, output_count; };
struct ShellOutput {int x,y;u32 width,height;};
ShellOutput output_record{0,0,1024,768};
ShellOutput aluminos_shell_output_v1(u32) {return output_record;}
struct ShellWindow { u64 id, view; int x, y; u32 width, height, application, closing; u32 header_request=0, group=1, active=1, tab_index=0, workspace=1, hidden=0, output=0; };
struct Metadata { String title, url; bool back=false, forward=false; u64 document=0; bool complete=false; };
u64 lease = 0;
u64 aluminos_shell_network_lease_v1() { return lease; }
u64 aluminos_shell_wifi_link_v1() { return 0; }
u64 aluminos_shell_wifi_generation_v1() { return 0; }
struct Notice { u64 revision; };
Notice aluminos_shell_notice_state_v1(bool) { return {1}; }
struct Power { int flags, percent, ac, minutes; unsigned char profile; int rate_mw; };
Power aluminos_shell_power_v1() { return {-1, 0, 0, 0, 1, -1}; }
int aluminos_shell_wifi_count_v1() { return -1; }
unsigned aluminos_shell_input_method_v1() { return 0; }
struct Mixer { unsigned available, level, muted, brightness_percent, volume_gen, brightness_gen; };
Mixer aluminos_shell_mixer_v1() { return {1, 80, 0, 50, 0, 0}; }
ShellWindow window_record{1, 1, 32, 72, 960, 640, 0, 0};
ShellWindow aluminos_shell_window_v1(u32) { return window_record; }
Metadata metadata(u64) { return {String("Browser"), String("https://aluminos.test")}; }
u64 metadata_revision = 1;
String previous_signature;
#include "connection-revision.inc"
int main() {
    ShellSnapshot snapshot{4, 1, 1024, 768, 1, 1};
    refresh_metadata(snapshot); auto first=metadata_revision;
    refresh_metadata(snapshot); assert(metadata_revision==first);
    lease = (u64{1} << 32) | 0x0a00020f;
    refresh_metadata(snapshot); assert(metadata_revision==first+1);
    refresh_metadata(snapshot); assert(metadata_revision==first+1);
    ++window_record.x;
    refresh_metadata(snapshot); assert(metadata_revision==first+1);
    ++window_record.header_request;
    refresh_metadata(snapshot); assert(metadata_revision==first+2);
    refresh_metadata(snapshot); assert(metadata_revision==first+2);
    ++output_record.x;refresh_metadata(snapshot);assert(metadata_revision==first+3);
}
