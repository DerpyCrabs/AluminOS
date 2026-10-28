// Same private operations as the accepted adapters; no public ScopeTrace.
#include <pthread.h>
#include <errno.h>
#include <aluminos/runtime-v1.h>
namespace { int checked(int status) { if(status) aluminos_libc_v1_LibcPanic(); return status; } }
#include <mlibc/threads.hpp>
extern "C" int aluminos_je_key_create(pthread_key_t *k, void (*d)(void *)) { return mlibc::thread_key_create(k,d); }
extern "C" int aluminos_je_key_delete(pthread_key_t k) { return mlibc::thread_key_delete(k); }
extern "C" int aluminos_je_key_set(pthread_key_t k,const void *p) { return checked(mlibc::thread_key_set(k,p)); }
extern "C" void *aluminos_je_key_get(pthread_key_t k) { return mlibc::thread_key_get(k); }
extern "C" int aluminos_je_mutex_init(pthread_mutex_t *m) { return mlibc::thread_mutex_init(__mlibc_mutex::from(m),nullptr); }
extern "C" int aluminos_je_mutex_lock(pthread_mutex_t *m) { return checked(mlibc::thread_mutex_lock(__mlibc_mutex::from(m))); }
extern "C" int aluminos_je_mutex_trylock(pthread_mutex_t *m) { int status=mlibc::thread_mutex_trylock(__mlibc_mutex::from(m)); if(status != EBUSY) return checked(status); return status; }
extern "C" int aluminos_je_mutex_unlock(pthread_mutex_t *m) { return checked(mlibc::thread_mutex_unlock(__mlibc_mutex::from(m))); }
extern "C" int aluminos_je_mutex_destroy(pthread_mutex_t *m) { return checked(mlibc::thread_mutex_destroy(__mlibc_mutex::from(m))); }
