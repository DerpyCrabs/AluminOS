#include <initializer_list>

#include <stddef.h>
#include <stdint.h>
#include <errno.h>
#include <cstdio>
#include <cstdlib>
struct Event {int kind;uintptr_t value;};
Event events[64];unsigned used;bool debug;void* allocation;size_t requested;void* freed;
void event(int k,uintptr_t v=0){if(used==64)abort();events[used++]={k,v};}
namespace frg {struct End{};End endlog;}
namespace mlibc {
struct Config {bool debugMalloc;};Config config;
Config const& globalConfig(){event(1);config.debugMalloc=debug;return config;}
struct Logger {Logger& operator<<(const char* s){event(2,s[15]=='f'?1:2);return *this;} Logger& operator<<(void* p){event(3,reinterpret_cast<uintptr_t>(p));return *this;} Logger& operator<<(frg::End){event(4);return *this;}};
Logger infoLogger(){event(5);return {};}
}
struct Allocator {void* allocate(size_t n){event(6,n);requested=n;errno=ENOMEM;return allocation;}void free(void* p){event(7,reinterpret_cast<uintptr_t>(p));freed=p;}} allocator;
Allocator& getAllocator(){event(8);return allocator;}
namespace original {
__attribute__((noinline)) void test_free(void *ptr) {
	// TODO: Print PID only if POSIX option is enabled.
	if (mlibc::globalConfig().debugMalloc) {
		mlibc::infoLogger() << "mlibc (PID ?): free() on "
				<< ptr << frg::endlog;
		if((uintptr_t)ptr & 1)
			mlibc::infoLogger() << __builtin_return_address(0) << frg::endlog;
	}
	getAllocator().free(ptr);
}

__attribute__((noinline)) void *test_malloc(size_t size) {
	auto nptr = getAllocator().allocate(size);
	// TODO: Print PID only if POSIX option is enabled.
	if (mlibc::globalConfig().debugMalloc)
		mlibc::infoLogger() << "mlibc (PID ?): malloc() returns "
				<< nptr << frg::endlog;
	return nptr;
}

}
namespace candidate {
// Debug-only logger construction stays out of the common allocation frame.
// Capture the free caller in free(), not in this helper.
[[gnu::noinline, gnu::cold]] static void log_free_debug(void *ptr, void *caller) {
	mlibc::infoLogger() << "mlibc (PID ?): free() on " << ptr << frg::endlog;
	if ((uintptr_t)ptr & 1)
		mlibc::infoLogger() << caller << frg::endlog;
}

[[gnu::noinline, gnu::cold]] static void log_malloc_debug(void *ptr) {
	mlibc::infoLogger() << "mlibc (PID ?): malloc() returns " << ptr << frg::endlog;
}

__attribute__((noinline)) void test_free(void *ptr) {
	// TODO: Print PID only if POSIX option is enabled.
	if (mlibc::globalConfig().debugMalloc)
		log_free_debug(ptr, __builtin_return_address(0));
	getAllocator().free(ptr);
}

__attribute__((noinline)) void *test_malloc(size_t size) {
	auto nptr = getAllocator().allocate(size);
	// TODO: Print PID only if POSIX option is enabled.
	if (mlibc::globalConfig().debugMalloc)
		log_malloc_debug(nptr);
	return nptr;
}

}

void require(bool b){if(!b)abort();}
int main(){
 for(bool enabled:{false,true})for(uintptr_t value:{uintptr_t(0),uintptr_t(0x1000),uintptr_t(0x1001)}){
 debug=enabled;Event reference[64];unsigned count;
 for(int mode=0;mode<2;mode++){
 used=0;errno=EDOM;freed=reinterpret_cast<void*>(0x77);
 (mode?candidate::test_free:original::test_free)(reinterpret_cast<void*>(value));
 require(freed==reinterpret_cast<void*>(value)&&errno==EDOM);
 // Only the caller instruction address differs between the two source functions.
 if(enabled&&(value&1)) {require(used>3);for(unsigned i=0;i<used;i++)if(events[i].kind==3&&events[i].value!=value){require(events[i].value!=0);events[i].value=0xfeed;}}
 if(!mode){count=used;for(unsigned i=0;i<used;i++)reference[i]=events[i];}
 else{require(used==count);for(unsigned i=0;i<used;i++)require(events[i].kind==reference[i].kind&&events[i].value==reference[i].value);}
 }
 for(size_t size:{size_t(0),size_t(8),size_t(-1)})for(uintptr_t result:{uintptr_t(0),uintptr_t(0x2000)}){
 allocation=reinterpret_cast<void*>(result);
 for(int mode=0;mode<2;mode++){
 used=0;errno=EDOM;void* p=(mode?candidate::test_malloc:original::test_malloc)(size);
 require(p==allocation&&requested==size&&errno==ENOMEM);
 if(!mode){count=used;for(unsigned i=0;i<used;i++)reference[i]=events[i];}
 else{require(used==count);for(unsigned i=0;i<used;i++)require(events[i].kind==reference[i].kind&&events[i].value==reference[i].value);}
 }
 }
 }
 puts("PASS source-derived original/candidate dynamic-debug, ordering, null, zero, failure, errno, odd-pointer caller-log checks");
}
