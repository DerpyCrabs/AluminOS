#include <cassert>
#include <climits>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <new>
#include <utility>
#include <unistd.h>
#include "source/personality/browser-shell/ThemeLoadDiagnostic.h"
using u64=uint64_t;using u32=uint32_t;using std::move;
static bool forbid_allocation;static unsigned allocation_attempts,logs,theme_calls,palette_calls,vm_calls,heap_calls,page_calls,closes;
static unsigned trace_calls,cache_calls;
namespace Web::Fetch::Fetching {void set_http_memory_cache_enabled(bool enabled){assert(enabled);++cache_calls;}}
namespace AluminOSShell::Trace {
enum Kind { ViewCreate=4 };
void record(Kind kind,u64 view) { assert(kind==ViewCreate && (view==7 || view==8));++trace_calls; }
}
static char message[1024];
static void forbidden(){++allocation_attempts;static constexpr char text[]="diagnostic allocated\n";write(2,text,sizeof(text)-1);_exit(88);}
extern "C" void* __real_malloc(size_t);extern "C" void* __real_calloc(size_t,size_t);extern "C" void* __real_realloc(void*,size_t);extern "C" void __real_free(void*);
extern "C" void* __wrap_malloc(size_t n){if(forbid_allocation)forbidden();return __real_malloc(n);}
extern "C" void* __wrap_calloc(size_t n,size_t s){if(forbid_allocation)forbidden();return __real_calloc(n,s);}
extern "C" void* __wrap_realloc(void*p,size_t n){if(forbid_allocation)forbidden();return __real_realloc(p,n);}
extern "C" void __wrap_free(void*p){if(forbid_allocation)forbidden();__real_free(p);}
void* operator new(size_t n){if(forbid_allocation)forbidden();auto*p=__real_malloc(n);assert(p);return p;}
void* operator new[](size_t n){return ::operator new(n);}
void operator delete(void*p) noexcept{if(forbid_allocation)forbidden();__real_free(p);}
void operator delete[](void*p) noexcept{::operator delete(p);}
void operator delete(void*p,size_t) noexcept{::operator delete(p);}
void operator delete[](void*p,size_t) noexcept{::operator delete(p);}
extern "C" void aluminos_libc_v1_LibcLog(char const* text){++logs;size_t i=0;for(;text[i];++i){assert(i+1<sizeof(message));message[i]=text[i];}message[i]=0;}
struct View {char const* data;size_t size;size_t length()const{return size;}char operator[](size_t i)const{assert(i<size);return data[i];}};
struct Error {
    enum class Kind:uint8_t{Errno,Syscall,Windows,StringLiteral};
    Kind category;int number;View literal;
    Kind kind()const{return category;}int code()const{return number;}
    bool is_errno()const{return category==Kind::Errno||category==Kind::Syscall;}
    View string_literal()const{return literal;}
};
static Error injected{Error::Kind::Errno,24,{"",0}};
static bool theme_error=true,page_exception=false,collection_requested=false;
struct ThemeBuffer{};
struct ThemeResult{bool is_error()const{return theme_error;}Error const& error()const{return injected;}ThemeBuffer release_value(){return {};}};
namespace Gfx {
struct PaletteImpl{static int create_with_anonymous_buffer(ThemeBuffer){++palette_calls;return 0;}};
struct Palette{explicit Palette(int){}};
ThemeResult load_system_theme(char const* path){++theme_calls;assert(!strcmp(path,"/res/themes/Default.ini"));return {};}
}
struct VM;
namespace Web {struct DevicePixelRect{int x,y,width,height;};namespace Bindings {VM& main_thread_vm();}}
namespace AluminOSShell {
struct ViewProfile{};
struct ShellView {
    using InstallBindings=void(*)();u64 id=0;
    bool displayed=true;
    ShellView()=default;
    ShellView(u64 value,Gfx::Palette,Web::DevicePixelRect,InstallBindings,ViewProfile const*,bool visible=true):id(value),displayed(visible){}
    struct Initialized{bool is_exception()const{return page_exception;}};
    Initialized initialize_page(VM&){++page_calls;return {};}
    void close(){++closes;}
};
}
static AluminOSShell::ShellView slots[4];
struct Heap{template<class T,class... A>T* allocate(A&&...args){assert(heap_calls<4);return new(&slots[heap_calls++])T(static_cast<A&&>(args)...);}};
struct VM{Heap storage;Heap& heap(){return storage;}};
VM& Web::Bindings::main_thread_vm(){++vm_calls;static VM vm;return vm;}
namespace GC {
struct Root{AluminOSShell::ShellView* value;auto* operator->()const{return value;}auto* ptr()const{return value;}};
Root make_root(AluminOSShell::ShellView* value){return {value};}
}
struct Roots{unsigned count=0;void append(GC::Root){++count;}};
static Roots views,retired_views;static u64 last_view=7;
static bool dimensions(u32 width,u32 height){return width&&height;}
#include "initialize-client.inc"
static uint64_t field(char const* name){auto* p=strstr(message,name);assert(p);p+=strlen(name);assert(*p++=='=');uint64_t n=0;while(*p>='0'&&*p<='9')n=n*10+static_cast<unsigned>(*p++-'0');return n;}
static uint64_t fnv(View value){uint64_t h=14695981039346656037ULL;for(size_t i=0;i<value.size;++i)h=(h^static_cast<unsigned char>(value.data[i]))*1099511628211ULL;return h;}
int main(int argc,char**argv){
    assert(argc==2);auto* scenario=argv[1];
    if(!strcmp(scenario,"syscall"))injected={Error::Kind::Syscall,9,{"open",4}};
    if(!strcmp(scenario,"literal")){static constexpr char value[]="theme-invalid\0detail";injected={Error::Kind::StringLiteral,0,{value,sizeof(value)-1}};}
    if(!strcmp(scenario,"negative"))injected={Error::Kind::Errno,INT_MIN,{"",0}};
    if(!strcmp(scenario,"success")||!strcmp(scenario,"exception")||!strcmp(scenario,"service"))theme_error=false;
    page_exception=!strcmp(scenario,"exception");
    AluminOSShell::ShellView* output=&slots[3];
    bool invalid_id=!strcmp(scenario,"invalid"),invalid_size=!strcmp(scenario,"dimensions");
    bool invalid=invalid_id||invalid_size;
    forbid_allocation=true;auto status=initialize_client(invalid_id?7:8,invalid_size?0:800,600,nullptr,nullptr,output
#if EXPECT_ROLE
        ,strcmp(scenario,"service")!=0
#endif
    );forbid_allocation=false;
    assert(trace_calls==EXPECT_TRACE);
    assert(!allocation_attempts);
    if(invalid){assert(status==1&&!output&&last_view==7&&theme_calls==0&&logs==0&&vm_calls==0);return 0;}
    if(!theme_error){
        assert(cache_calls==EXPECT_CACHE);
        assert(logs==0&&last_view==8&&theme_calls==1&&palette_calls==1&&vm_calls==1&&heap_calls==1&&page_calls==1);
        if(page_exception)assert(status==6&&!output&&retired_views.count==1&&views.count==0&&collection_requested&&closes==1);
        else assert(status==0&&output==&slots[0]&&output->id==8&&views.count==1&&retired_views.count==0&&!collection_requested&&closes==0);
        if(!page_exception)assert(output->displayed==(strcmp(scenario,"service")!=0));
        return 0;
    }
    assert(cache_calls==0);
    assert(status==5&&!output&&last_view==7&&theme_calls==1&&palette_calls==0&&vm_calls==0&&heap_calls==0&&page_calls==0&&views.count==0&&retired_views.count==0&&!collection_requested&&closes==0);
    assert(logs==1&&!strncmp(message,"AluminOS-shell-theme-load-error ",31)&&strchr(message,'\n'));
    assert(field("view")==8&&field("width")==800&&field("height")==600&&field("last-view")==7);
    assert(field("kind")==static_cast<uint64_t>(injected.kind())&&field("is-errno")==injected.is_errno());
    auto code=static_cast<int64_t>(injected.code());assert(field("code")==static_cast<uint64_t>(code<0?-code:code)&&field("code-negative")==static_cast<uint64_t>(code<0));
    assert(field("literal-length")==injected.literal.size&&field("literal-hash")==fnv(injected.literal));
    write(1,message,strlen(message));return 0;
}
