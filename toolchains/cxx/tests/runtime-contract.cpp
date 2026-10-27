#include <aluminos/runtime-v1.h>
#include <mlibc/all-sysdeps.hpp>
static_assert(mlibc::IsImplemented<Open>);
static_assert(mlibc::IsImplemented<Read>);
static_assert(mlibc::IsImplemented<Write>);
static_assert(mlibc::IsImplemented<Clone>);
static_assert(mlibc::IsImplemented<PrepareStack>);
static_assert(mlibc::IsImplemented<VmMap>);
static_assert(mlibc::IsImplemented<VmUnmap>);
static_assert(mlibc::IsImplemented<Poll>);
static_assert(!mlibc::IsImplemented<Fork>);
static_assert(!mlibc::IsImplemented<Execve>);
static_assert(__MLIBC_LINUX_OPTION == 0);
#if defined(__linux__) || !defined(__aluminos__)
#error Wrong target OS
#endif
