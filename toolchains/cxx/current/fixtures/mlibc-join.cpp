// SPDX-License-Identifier: MIT
#include <cassert>
#include <cerrno>
#include <cstdint>
struct __mlibc_thread_data {};
enum class TcbThreadReturnValue {Pointer, Integer};
struct Tcb {int isJoinable=1,didExit=0;TcbThreadReturnValue returnValueType;union {void *voidPtr;int integer;} returnValue;};
struct FutexWait {};
namespace frg {inline int endlog;}
namespace mlibc {
struct Logger {template<class T> Logger& operator<<(T){return *this;}};
Logger infoLogger(){return {};}
void thread_testcancel(){}
template<class T> int sysdep(int *didExit,int,void*){*didExit=1;return EINTR;}
}
static unsigned releases;
static unsigned detached_releases;
static void *expected_pointer;
static int *integer_result;
static void **pointer_result;
int aluminos_thread_v1_release_joined(void *raw){
 auto *tcb=static_cast<Tcb*>(raw);assert(tcb->didExit);
 if(integer_result)assert(*integer_result==42);
 if(pointer_result)assert(*pointer_result==expected_pointer);
 ++releases;delete tcb;return 0;
}
int aluminos_thread_v1_release_detached(void *raw){
 auto *tcb=static_cast<Tcb*>(raw);assert(!tcb->isJoinable);
 ++detached_releases;return 0;
}
namespace mlibc {
/* JOIN */
}
int main(){
 int result=0;integer_result=&result;
 auto *a=new Tcb;a->returnValueType=TcbThreadReturnValue::Integer;a->returnValue.integer=42;
 assert(mlibc::thread_join(reinterpret_cast<__mlibc_thread_data*>(a),&result)==0&&releases==1);
 integer_result=nullptr;
 void *p=nullptr;pointer_result=&p;expected_pointer=&result;
 auto *b=new Tcb;b->didExit=1;b->returnValueType=TcbThreadReturnValue::Pointer;b->returnValue.voidPtr=expected_pointer;
 assert(mlibc::thread_join(reinterpret_cast<__mlibc_thread_data*>(b),&p)==0&&releases==2);
 pointer_result=nullptr;
 auto *c=new Tcb;c->isJoinable=0;
 assert(mlibc::thread_join(reinterpret_cast<__mlibc_thread_data*>(c),nullptr)==EINVAL&&releases==2);
 assert(mlibc::thread_detach(reinterpret_cast<__mlibc_thread_data*>(c))==EINVAL&&detached_releases==0);delete c;
 auto *d=new Tcb;d->returnValueType=TcbThreadReturnValue::Integer;
 assert(mlibc::thread_join(reinterpret_cast<__mlibc_thread_data*>(d),nullptr)==0&&releases==3);
 auto *e=new Tcb;
 assert(mlibc::thread_detach(reinterpret_cast<__mlibc_thread_data*>(e))==0&&detached_releases==1);
 assert(mlibc::thread_detach(reinterpret_cast<__mlibc_thread_data*>(e))==EINVAL&&detached_releases==1);
 assert(mlibc::thread_join(reinterpret_cast<__mlibc_thread_data*>(e),nullptr)==EINVAL&&releases==3);
 delete e;
}
