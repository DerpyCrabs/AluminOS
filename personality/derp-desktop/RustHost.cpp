#include "Bindings.h"
#include "../browser-shell/Embedding.h"
#include <AK/ByteBuffer.h>
namespace {
struct Bytes { uint8_t const* data; size_t size; };
struct ResolvedInput {Bytes path;Bytes media_type;uint32_t directory;uint32_t reader;};
struct TargetOutput { uint8_t* path; size_t capacity; size_t size; uint32_t kind; uint32_t reader; };
struct ClipboardInfo {uint64_t generation;uint32_t count;uint32_t cut;};
static_assert(sizeof(ClipboardInfo)==16);
extern "C" {
uint32_t aluminos_derp_v1_live(uint64_t);
uint32_t aluminos_derp_v1_reopen_closed(uint64_t);
uint32_t aluminos_derp_v1_ready(uint64_t, TargetOutput*);
uint32_t aluminos_derp_v1_open(uint64_t,Bytes,uint32_t);
uint32_t aluminos_derp_v1_open_resolved(uint64_t,ResolvedInput);
uint32_t aluminos_derp_v1_copy(uint64_t,Bytes const*,size_t,uint32_t);
uint32_t aluminos_derp_v1_has_files(uint64_t,uint32_t*);
uint32_t aluminos_derp_v1_clipboard_info(uint64_t,ClipboardInfo*);
uint32_t aluminos_derp_v1_clipboard_item(uint64_t,uint64_t,uint32_t,TargetOutput*);
uint32_t aluminos_derp_v1_complete_transfer(uint64_t,uint64_t,uint32_t);
uint32_t aluminos_derp_v1_begin_close(uint64_t,uint64_t*);
uint32_t aluminos_derp_v1_finish_close(uint64_t,uint64_t,uint32_t);
}
static_assert(sizeof(Bytes)==16 && sizeof(TargetOutput)==32 && sizeof(ResolvedInput)==40);
static Error failed() { return Error::from_string_literal("Native derp operation rejected"); }
static ErrorOr<ByteBuffer> output_bytes(auto&& read, TargetOutput& output)
{
    ByteBuffer bytes;
    for (;;) {
        output={bytes.data(),bytes.size(),0,0,0};
        auto status=read(output);
        if (status && output.size>bytes.size()) {
            TRY(bytes.try_resize(output.size));
            continue;
        }
        if (status || output.size>bytes.size()) return failed();
        return bytes;
    }
}
static ErrorOr<AluminOSDerp::Target> ready(u64 view)
{
    TargetOutput output{};
    auto path=TRY(output_bytes([view](auto& out){return aluminos_derp_v1_ready(view,&out);},output));
    if (output.kind>8 || output.reader>1) return failed();
    auto text=TRY(String::from_utf8({path.data(),output.size}));
    StringView media[]={"folder"sv,"image"sv,"video"sv,"audio"sv,"text"sv,"book"sv,"pdf"sv,"document"sv,"other"sv};
    auto media_type=media[output.kind];
    return AluminOSDerp::Target{move(text),output.kind==0,TRY(String::from_utf8(media_type)),output.reader!=0};
}
static ErrorOr<void> open(u64 view,StringView path,bool reader)
{
    if (aluminos_derp_v1_open(view,{reinterpret_cast<uint8_t const*>(path.characters_without_null_termination()),path.length()},reader)) return failed();
    return {};
}
static ErrorOr<void> open_resolved(u64 view,AluminOSDerp::Target const& target)
{
    auto path=target.path.bytes();auto media=target.media_type.bytes();
    ResolvedInput input{{path.data(),path.size()},{media.data(),media.size()},target.directory,target.reader};
    if (aluminos_derp_v1_open_resolved(view,input)) return failed();
    return {};
}
static ErrorOr<void> reopen_closed(u64 view) {if(aluminos_derp_v1_reopen_closed(view))return failed();return {};}
static ErrorOr<void> copy(u64 view,ReadonlySpan<String> paths,bool cut)
{
    Vector<Bytes> input;
    TRY(input.try_ensure_capacity(paths.size()));
    for(auto const& path:paths) input.append({reinterpret_cast<uint8_t const*>(path.bytes_as_string_view().characters_without_null_termination()),path.bytes().size()});
    if (aluminos_derp_v1_copy(view,input.data(),input.size(),cut)) return failed();
    return {};
}
static ErrorOr<bool> has_files(u64 view) {uint32_t result=0;if(aluminos_derp_v1_has_files(view,&result))return failed();return result!=0;}
static ErrorOr<AluminOSDerp::FileClipboard> file_clipboard(u64 view)
{
    ClipboardInfo info{};
    if(aluminos_derp_v1_clipboard_info(view,&info) || !info.generation || !info.count || info.cut>1)return failed();
    Vector<String> paths;
    TRY(paths.try_ensure_capacity(info.count));
    for(u32 i=0;i<info.count;++i){
        TargetOutput output{};
        auto path=TRY(output_bytes([&](auto& out){return aluminos_derp_v1_clipboard_item(view,info.generation,i,&out);},output));
        paths.append(TRY(String::from_utf8({path.data(),output.size})));
    }
    return AluminOSDerp::FileClipboard{move(paths),info.generation,info.cut!=0};
}
static ErrorOr<void> complete_transfer(u64 view,u64 generation,bool success)
{
    if(aluminos_derp_v1_complete_transfer(view,generation,success))return failed();return {};
}
static ErrorOr<u64> begin_close(u64 view)
{
    u64 token=0;auto status=aluminos_derp_v1_begin_close(view,&token);
    dbgln("derp-native close-begin view={} token={} status={}",view,token,status);
    if(status)return failed();return token;
}
static ErrorOr<void> finish_close(u64 view,u64 token,bool ready)
{
    auto status=aluminos_derp_v1_finish_close(view,token,ready);
    // ready=true admits owned stop work; it does not itself prove quiescence.
    dbgln("derp-native close-finish view={} token={} ready={} status={}",view,token,ready,status);
    if(status)return failed();return {};
}
// Each operation borrows native values only. The caller retains its inputs
// until the desktop owner returns and receives an owned result.
template<auto operation, typename... Args>
static auto on_desktop(Args... args) -> decltype(operation(args...))
{
    using Result = decltype(operation(args...));
    Optional<Result> result;
    if (!AluminOSShell::run_on_desktop([&] { result.emplace(operation(args...)); }))
        return failed();
    return result.release_value();
}

static bool live(u64 view)
{
    bool result = false;
    return AluminOSShell::run_on_desktop([&] { result = aluminos_derp_v1_live(view) != 0; }) && result;
}

}
extern "C" void aluminos_derp_v1_configure()
{
    static AluminOSDerp::Native const host{
        live, on_desktop<ready, u64>, on_desktop<open, u64, StringView, bool>,
        on_desktop<open_resolved, u64, AluminOSDerp::Target const&>, on_desktop<reopen_closed, u64>,
        on_desktop<copy, u64, ReadonlySpan<String>, bool>, on_desktop<has_files, u64>,
        on_desktop<file_clipboard, u64>, on_desktop<complete_transfer, u64, u64, bool>,
        on_desktop<begin_close, u64>, on_desktop<finish_close, u64, u64, bool>
    };
    AluminOSDerp::configure(host);
}
