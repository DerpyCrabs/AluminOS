// OS-owned opt-in candidate. Initial native TLS/context must already be published.
#include <aluminos/runtime-v1.h>
#include <errno.h>
#include <mimalloc.h>
extern "C" void _mi_auto_process_init(void);
extern "C" void mi_thread_init(void) noexcept;
#if defined(ALUMINOS_MIMALLOC_DIAGNOSTIC)
#define INIT_STAGE(stage) aluminos_libc_v1_LibcLog("AluminOS-mimalloc INIT " stage "\n")
#else
#define INIT_STAGE(stage) ((void)0)
#endif
namespace { constinit unsigned initialized=0; }
extern "C" void aluminos_mimalloc_ensure_ready() noexcept {
 if(__atomic_load_n(&initialized,__ATOMIC_ACQUIRE)==2)return;
 INIT_STAGE("ensure.enter");
 // The immortal sole-CPU native image initializes before it creates workers.
 // Recursive or competing initialization violates that explicit startup contract.
 unsigned expected=0;
 if(!__atomic_compare_exchange_n(&initialized,&expected,1,false,__ATOMIC_ACQ_REL,__ATOMIC_ACQUIRE)){
  if(expected==2)return;
  aluminos_libc_v1_LibcLog("AluminOS-mimalloc initialization recursion or competing startup\n");
  aluminos_libc_v1_LibcPanic();
 }
 INIT_STAGE("claimed");
 int saved_errno=errno;
 INIT_STAGE("errno.saved");
 (void)aluminos_libc_v1_GetPid();
 INIT_STAGE("foreground.validated");
 // Official setters only assign static descriptors; do not parse through libc
 // strtol/ctype before the C++ locale constructors have run.
 INIT_STAGE("fixed_options.before");
 mi_option_set(mi_option_eager_commit,1);
 mi_option_set(mi_option_eager_commit_delay,0);
 mi_option_set(mi_option_arena_reserve,0);
 mi_option_set(mi_option_purge_delay,-1);
 INIT_STAGE("fixed_options.after");
 INIT_STAGE("auto_process_init.before");
 _mi_auto_process_init();
 INIT_STAGE("auto_process_init.after");
 INIT_STAGE("thread_init.before");
 mi_thread_init();
 INIT_STAGE("thread_init.after");
 errno=saved_errno;
 __atomic_store_n(&initialized,2,__ATOMIC_RELEASE);
 INIT_STAGE("ready");
}
__attribute__((constructor(101))) static void initialize_native_allocator(){
 INIT_STAGE("constructor101.enter");
 aluminos_mimalloc_ensure_ready();
 INIT_STAGE("constructor101.exit");
}
