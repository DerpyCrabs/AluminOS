// Same internal mlibc TLS-key operations as the accepted mimalloc adapter.
// Early allocator initialization precedes GlobalConfig / public ScopeTrace.
#include <pthread.h>
#include <mlibc/threads.hpp>
extern "C" int aluminos_rpmalloc_key_create(pthread_key_t* k,void(*d)(void*)) {return mlibc::thread_key_create(k,d);}
extern "C" int aluminos_rpmalloc_key_delete(pthread_key_t k) {return mlibc::thread_key_delete(k);}
extern "C" int aluminos_rpmalloc_key_set(pthread_key_t k,const void* p) {return mlibc::thread_key_set(k,p);}
