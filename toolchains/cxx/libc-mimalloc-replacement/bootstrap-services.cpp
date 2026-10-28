// Mimalloc-private wrappers: same mlibc operations, no public ScopeTrace lookup.
// Startup50 can allocate while importing environment, before GlobalConfig exists.
#include <pthread.h>
#include <mlibc/threads.hpp>
#if defined(ALUMINOS_MIMALLOC_DIAGNOSTIC)
#include <retention-log.h>
namespace { constinit unsigned bootstrap_log_events=0;
void diagnostic(const char*operation,bool entering,int status){
 unsigned event=__atomic_fetch_add(&bootstrap_log_events,1,__ATOMIC_RELAXED);
 if(event>=64)return;
 AluminosRetention12::Log log("AluminOS-mimalloc BOOTSTRAP");log.text(" operation=");log.text(operation);log.field("enter",entering);log.field("status",static_cast<unsigned>(status));log.field("event",event);log.emit();
}}
#define BEFORE(operation) diagnostic(operation,true,0)
#define AFTER(operation,status) diagnostic(operation,false,status)
#else
#define BEFORE(operation) ((void)0)
#define AFTER(operation,status) ((void)0)
#endif
extern "C" int aluminos_mimalloc_key_create(pthread_key_t*k,void(*d)(void*)) { BEFORE("key_create");int status=mlibc::thread_key_create(k,d);AFTER("key_create",status);return status; }
extern "C" int aluminos_mimalloc_key_delete(pthread_key_t k) { BEFORE("key_delete");int status=mlibc::thread_key_delete(k);AFTER("key_delete",status);return status; }
extern "C" int aluminos_mimalloc_key_set(pthread_key_t k,const void*p) { BEFORE("key_set");int status=mlibc::thread_key_set(k,p);AFTER("key_set",status);return status; }
extern "C" int aluminos_mimalloc_mutex_lock(pthread_mutex_t*m) { BEFORE("mutex_lock");int status=mlibc::thread_mutex_lock(__mlibc_mutex::from(m));AFTER("mutex_lock",status);return status; }
extern "C" int aluminos_mimalloc_mutex_trylock(pthread_mutex_t*m) { BEFORE("mutex_trylock");int status=mlibc::thread_mutex_trylock(__mlibc_mutex::from(m));AFTER("mutex_trylock",status);return status; }
extern "C" int aluminos_mimalloc_mutex_unlock(pthread_mutex_t*m) { BEFORE("mutex_unlock");int status=mlibc::thread_mutex_unlock(__mlibc_mutex::from(m));AFTER("mutex_unlock",status);return status; }
extern "C" int aluminos_mimalloc_mutex_destroy(pthread_mutex_t*m) { BEFORE("mutex_destroy");int status=mlibc::thread_mutex_destroy(__mlibc_mutex::from(m));AFTER("mutex_destroy",status);return status; }
