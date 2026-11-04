#include <aluminos/native.h>
#include <aluminos/runtime-v1.h>
#include <mlibc/all-sysdeps.hpp>
#include <mlibc/allocator.hpp>
#include <mlibc/tcb.hpp>
#include <mlibc/thread.hpp>
#include <fcntl.h>
#include <errno.h>
#include <stdarg.h>
#include <pthread.h>
#include <sys/stat.h>

static_assert(static_cast<int>(mlibc::fsfd_target::none) == 0);
static_assert(static_cast<int>(mlibc::fsfd_target::path) == 1);
static_assert(static_cast<int>(mlibc::fsfd_target::fd) == 2);
static_assert(static_cast<int>(mlibc::fsfd_target::fd_path) == 3);

namespace mlibc {
int Sysdeps<Fcntl>::operator()(int fd, int request, va_list args, int *result) {
    uintptr_t argument;
    switch (request) {
    case F_GETFD: case F_GETFL: case F_GETOWN:
        argument = 0; // These commands have no third argument.
        break;
    case F_DUPFD: case F_DUPFD_CLOEXEC: case F_SETFD: case F_SETFL: case F_SETOWN:
        argument = static_cast<uintptr_t>(va_arg(args, int));
        break;
    case F_GETLK: case F_SETLK: case F_SETLKW:
        argument = reinterpret_cast<uintptr_t>(va_arg(args, struct flock *));
        break;
    default:
        return EINVAL; // Unrecognized command; no output or native call.
    }
    return aluminos_libc_v1_Fcntl(fd, request, argument, result);
}
}
extern "C" int aluminos_libc_getentropy(void *buffer, size_t length) {
    return aluminos_libc_v1_GetEntropy(buffer, length);
}
extern "C" int aluminos_libc_stack_bounds(void **base, size_t *length) {
    return aluminos_libc_v1_GetCurrentStackInfo(base, length);
}
// No ELF loader. Allocation/initialization remains an explicit native obligation.
extern "C" Tcb *__rtld_allocateTcb() {
    return static_cast<Tcb *>(aluminos_libc_v1_AllocateTcb());
}

#include <mlibc/rtld-config.hpp>
#include <mlibc/stack_protector.hpp>
#include <aluminos/startup-v1.h>

namespace mlibc {
// This is published only by the validated early-startup gate below.
bool tcb_available_flag = false;
}
extern "C" const mlibc::RtldConfig &__dlapi_get_config() {
    // Static image: secure environment filtering, no loader debug facility.
    static constexpr mlibc::RtldConfig config{true, false, false};
    return config;
}
extern "C" void __dlapi_exit() {
    aluminos_libc_v1_Fini();
}
extern "C" const struct aluminos_libc_tcb_layout_v1 aluminos_libc_tcb_layout_v1 = {
    1, sizeof(Tcb), alignof(Tcb), TP_TCB_OFFSET,
    offsetof(Tcb, selfPointer), offsetof(Tcb, dtvSize), offsetof(Tcb, dtvPointers),
    offsetof(Tcb, tid), offsetof(Tcb, didExit), offsetof(Tcb, stackCanary),
    offsetof(Tcb, cancelBits), offsetof(Tcb, localKeys), offsetof(Tcb, stackSize),
    offsetof(Tcb, stackAddr), offsetof(Tcb, guardSize), offsetof(Tcb, cxaThreadExitHandlers),
    sizeof(Tcb::LocalKey), PTHREAD_KEYS_MAX
};
extern "C" int aluminos_libc_publish_initial_tls_v1(void *expected_tcb, uintptr_t canary) {
    // Caller MUST establish TP before calling. No protected frame may precede
    // this gate. No signal/interrupt/thread concurrency is permitted yet.
    if (!expected_tcb || !canary || mlibc::tcb_available_flag)
        return EINVAL;
    auto *tcb = mlibc::get_current_tcb();
    if (tcb != expected_tcb || tcb->selfPointer != tcb || !tcb->localKeys
        || tcb->tid <= 0 || !tcb->stackAddr || !tcb->stackSize
        || tcb->dtvSize != 2 || !tcb->dtvPointers || !tcb->dtvPointers[1])
        return EINVAL;
    mlibc::initStackGuard(&canary);
    tcb->stackCanary = canary;
    mlibc::tcb_available_flag = true;
    return 0;
}

extern "C" int aluminos_libc_construct_tcb_v1(void *storage, size_t bytes,
    void *keys_storage, size_t keys_bytes, void **dtv, size_t dtv_count,
    void *tls_image, uintptr_t canary) {
    using Keys = frg::array<Tcb::LocalKey, PTHREAD_KEYS_MAX>;
    static_assert(sizeof(Keys) == sizeof(Tcb::LocalKey) * PTHREAD_KEYS_MAX);
    static_assert(alignof(Keys) <= 8);
    if (!storage || !keys_storage || !dtv || !tls_image || !canary
        || bytes < sizeof(Tcb) || keys_bytes < sizeof(Keys) || dtv_count < 2
        || reinterpret_cast<uintptr_t>(storage) % alignof(Tcb)
        || reinterpret_cast<uintptr_t>(keys_storage) % alignof(Keys)
        || reinterpret_cast<uintptr_t>(dtv) % alignof(void *))
        return EINVAL;
    // Use the upstream C++ constructors, including intrusive-list initialization.
    auto *tcb = new (storage) Tcb{};
    tcb->selfPointer = tcb;
    tcb->stackCanary = canary;
    tcb->cancelBits = tcbCancelEnableBit;
    tcb->isJoinable = 1;
    tcb->localKeys = new (keys_storage) Keys{};
    dtv[0] = nullptr;
    dtv[1] = tls_image;
    tcb->dtvSize = 2;
    tcb->dtvPointers = dtv;
    return 0;
}
extern "C" void aluminos_libc_thread_enter_v1(void *entry, void *argument, void *opaque_tcb) {
    auto *tcb = static_cast<Tcb *>(opaque_tcb);
    if (mlibc::sysdep<TcbSet>(tcb))
        mlibc::sysdep<LibcPanic>();
    while (!__atomic_load_n(&tcb->tid, __ATOMIC_ACQUIRE)) {
        int error = mlibc::sysdep<FutexWait>(&tcb->tid, 0, nullptr);
        if (error && error != EAGAIN && error != EINTR)
            mlibc::sysdep<LibcPanic>();
    }
    __atomic_fetch_or(&tcb->cancelBits, tcbCancelEnableBit, __ATOMIC_RELAXED);
    tcb->invokeThreadFunc(entry, argument);
    mlibc::thread_exit(tcb->returnValue);
}

extern "C" size_t aluminos_libc_allocation_size(void const* pointer) {
    return pointer ? getAllocator().get_size(const_cast<void*>(pointer)) : 0;
}

extern "C" int aluminos_libc_thread_create(size_t stack, void *(*entry)(void *), void *argument, void **output) {
    if (!entry || !output) return EINVAL;
    pthread_attr_t attributes;
    int status = pthread_attr_init(&attributes);
    if (status) return status;
    if (stack < PTHREAD_STACK_MIN) stack = PTHREAD_STACK_MIN;
    status = pthread_attr_setstacksize(&attributes, stack);
    pthread_t thread;
    if (!status) status = pthread_create(&thread, &attributes, entry, argument);
    pthread_attr_destroy(&attributes);
    if (!status) *output = thread;
    return status;
}

extern "C" int aluminos_libc_file_size(int descriptor, uint64_t *output) {
    if (!output) return EINVAL;
    struct stat status;
    if (fstat(descriptor, &status) != 0) return errno;
    if (status.st_size < 0) return EOVERFLOW;
    *output = static_cast<uint64_t>(status.st_size);
    return 0;
}
