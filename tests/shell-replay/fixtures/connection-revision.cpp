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
struct ShellWindow { u64 id, view; int x, y; u32 width, height, application, closing; };
struct Metadata { String title, url; bool back=false, forward=false; u64 document=0; bool complete=false; };
u64 current_connection_revision = 1;
namespace AluminOSDerp { u64 connection_revision() { return current_connection_revision; } }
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
    ++current_connection_revision;
    refresh_metadata(snapshot); assert(metadata_revision==first+1);
    refresh_metadata(snapshot); assert(metadata_revision==first+1);
    ++window_record.x;
    refresh_metadata(snapshot); assert(metadata_revision==first+2);
    refresh_metadata(snapshot); assert(metadata_revision==first+2);
    ++output_record.x;refresh_metadata(snapshot);assert(metadata_revision==first+3);
}
