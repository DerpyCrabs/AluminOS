#include "Bindings.h"
namespace {
struct Bytes { uint8_t const* data; size_t size; };
struct TargetOutput { uint8_t* path; size_t capacity; size_t size; uint32_t kind; uint32_t reader; };
extern "C" {
uint32_t aluminos_derp_v1_live(uint64_t);
uint32_t aluminos_derp_v1_ready(uint64_t, TargetOutput*);
uint32_t aluminos_derp_v1_open(uint64_t,Bytes,uint32_t);
uint32_t aluminos_derp_v1_copy(uint64_t,Bytes const*,size_t,uint32_t);
uint32_t aluminos_derp_v1_has_files(uint64_t,uint32_t*);
uint32_t aluminos_derp_v1_begin_close(uint64_t,uint64_t*);
uint32_t aluminos_derp_v1_finish_close(uint64_t,uint64_t,uint32_t);
}
static_assert(sizeof(Bytes)==16 && sizeof(TargetOutput)==32);
static Error failed() { return Error::from_string_literal("Native derp operation rejected"); }
static ErrorOr<AluminOSDerp::Target> ready(u64 view)
{
    uint8_t path[8192];
    TargetOutput output{path,sizeof(path),0,0,0};
    if (aluminos_derp_v1_ready(view,&output) || output.size>sizeof(path) || output.kind>5 || output.reader>1) return failed();
    auto text=TRY(String::from_utf8({path,output.size}));
    StringView media[]={"directory"sv,"image"sv,"video"sv,"audio"sv,"text"sv,"book"sv};
    auto media_type=output.kind==5 && text.bytes_as_string_view().ends_with(".pdf"sv,CaseSensitivity::CaseInsensitive) ? "pdf"sv : media[output.kind];
    return AluminOSDerp::Target{move(text),output.kind==0,TRY(String::from_utf8(media_type)),output.reader!=0};
}
static ErrorOr<void> open(u64 view,StringView path,bool reader)
{
    if (aluminos_derp_v1_open(view,{reinterpret_cast<uint8_t const*>(path.characters_without_null_termination()),path.length()},reader)) return failed();
    return {};
}
static ErrorOr<void> copy(u64 view,ReadonlySpan<String> paths,bool cut)
{
    Vector<Bytes> input;
    for(auto const& path:paths) input.append({reinterpret_cast<uint8_t const*>(path.bytes_as_string_view().characters_without_null_termination()),path.bytes().size()});
    if (aluminos_derp_v1_copy(view,input.data(),input.size(),cut)) return failed();
    return {};
}
static ErrorOr<bool> has_files(u64 view) {uint32_t result=0;if(aluminos_derp_v1_has_files(view,&result))return failed();return result!=0;}
static ErrorOr<u64> begin_close(u64 view) {u64 token=0;if(aluminos_derp_v1_begin_close(view,&token))return failed();return token;}
static ErrorOr<void> finish_close(u64 view,u64 token,bool ready) {if(aluminos_derp_v1_finish_close(view,token,ready))return failed();return {};}
}
extern "C" void aluminos_derp_v1_configure()
{
    static AluminOSDerp::Native const host{
        [](u64 view){return aluminos_derp_v1_live(view)!=0;},ready,open,copy,has_files,begin_close,finish_close
    };
    AluminOSDerp::configure(host);
}
