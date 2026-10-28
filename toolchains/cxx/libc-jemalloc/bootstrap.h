/* Included after system declarations, before upstream inline definitions. */
#include <pthread.h>
int aluminos_je_mutex_init(pthread_mutex_t *);
#define pthread_key_create aluminos_je_key_create
#define pthread_key_delete aluminos_je_key_delete
#define pthread_setspecific aluminos_je_key_set
#define pthread_getspecific aluminos_je_key_get
#define pthread_mutex_lock aluminos_je_mutex_lock
#define pthread_mutex_trylock aluminos_je_mutex_trylock
#define pthread_mutex_unlock aluminos_je_mutex_unlock
#define pthread_mutex_destroy aluminos_je_mutex_destroy
#define sysconf aluminos_je_sysconf
#define clock_gettime aluminos_je_clock_gettime
#define write aluminos_je_write
#define sched_yield aluminos_je_sched_yield
#define abort aluminos_je_abort
int aluminos_je_key_create(pthread_key_t *,void (*)(void *));
int aluminos_je_key_delete(pthread_key_t);
int aluminos_je_key_set(pthread_key_t,const void *);
void *aluminos_je_key_get(pthread_key_t);
int aluminos_je_mutex_lock(pthread_mutex_t *);
int aluminos_je_mutex_trylock(pthread_mutex_t *);
int aluminos_je_mutex_unlock(pthread_mutex_t *);
int aluminos_je_mutex_destroy(pthread_mutex_t *);
long aluminos_je_sysconf(int);
int aluminos_je_clock_gettime(clockid_t,struct timespec *);
ssize_t aluminos_je_write(int,const void *,size_t);
int aluminos_je_sched_yield(void);
_Noreturn void aluminos_je_abort(void);
