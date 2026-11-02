#include <cassert>
#include <map>
using u64=unsigned long long;
namespace JS {struct VM {}; template<class> using ThrowCompletionOr=int;}
enum class Producer {NeverStarted,Running,Draining};
struct Surface {Producer phase=Producer::Running;bool attached=true;u64 runtime=4;};
struct Runtime {bool ready=false;};
template<class T> struct Registry {
    struct Entry {T value;};
    std::map<u64,Entry> entries;
    struct Iterator {typename std::map<u64,Entry>::iterator it;Entry* operator->(){return &it->second;}bool operator==(Iterator const& b)const{return it==b.it;}};
    Iterator find(u64 id){return {entries.find(id)};}
    Iterator end(){return {entries.end()};}
};
Registry<Surface> producers; Registry<Runtime> runtimes;
int mounted=0;
template<class... T> void dbgln(char const*,T...) {}
#include "mount.inc"
int main(){
    JS::VM vm; producers.entries[5]={Surface{}};
    mount_surface(5,vm);assert(mounted==0); // no host yet
    runtimes.entries[4]={Runtime{false}};
    mount_surface(5,vm);assert(mounted==0); // child committed before host registration
    runtimes.entries[4].value.ready=true;
    mount_surface(5,vm);assert(mounted==1);
    producers.entries[5].value.phase=Producer::Draining;
    mount_surface(5,vm);assert(mounted==1);
    producers.entries[5].value.phase=Producer::Running;
    producers.entries[5].value.attached=false;
    mount_surface(5,vm);assert(mounted==1);
    mount_surface(999,vm);assert(mounted==1);
}
