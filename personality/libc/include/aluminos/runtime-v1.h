#pragma once
/* Frozen libc personality C FFI v1 (not the native OS API). See RUNTIME-ABI.md.
 * Generated from the pinned mlibc signatures by generate-runtime-contract.py.
 * Implement inside personality/libc; translate to typed native services below.
 * fd/errno/structures never cross the kernel/UI interface.
 */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/uio.h>
#include <sys/socket.h>
#include <sys/resource.h>
#include <poll.h>
#include <signal.h>
#include <time.h>
#include <termios.h>
#ifdef __cplusplus
extern "C" {
#endif
void aluminos_libc_v1_LibcLog(const char *message);
__attribute__((noreturn)) void aluminos_libc_v1_LibcPanic(void);
pid_t aluminos_libc_v1_FutexTid(void);
int aluminos_libc_v1_AnonAllocate(size_t size, void **pointer);
int aluminos_libc_v1_AnonAllocateAligned(size_t size, size_t alignment, void **pointer);
int aluminos_libc_v1_AnonFree(void *pointer, size_t size);
/* Additive allocator-port extension: reserve inaccessible VA, commit vacant
 * page ranges, release the exact reservation after every user has quiesced. */
int aluminos_libc_v1_AnonReserve(size_t size, size_t alignment, void **pointer);
int aluminos_libc_v1_AnonCommit(void *pointer, size_t size);
int aluminos_libc_v1_AnonDecommit(void *pointer, size_t size);
int aluminos_libc_v1_AnonRelease(void *pointer, size_t size);
int aluminos_libc_v1_Stat(int fsfdt, int fd, const char *path, int flags, struct stat *statbuf);
int aluminos_libc_v1_VmMap(void *hint, size_t size, int prot, int flags, int fd, off_t offset, void **window);
int aluminos_libc_v1_VmUnmap(void *pointer, size_t size);
int aluminos_libc_v1_VmProtect(void *pointer, size_t size, int prot);
int aluminos_libc_v1_TcbSet(void *pointer);
__attribute__((noreturn)) void aluminos_libc_v1_Exit(int status);
__attribute__((noreturn)) void aluminos_libc_v1_ThreadExit(void);
int aluminos_libc_v1_PrepareStack(void **stack, void *entry, void *user_arg, void* tcb, size_t *stack_size, size_t *guard_size, void **stack_base);
int aluminos_libc_v1_Clone(void *tcb, pid_t *pid_out, void *stack);
int aluminos_libc_v1_FutexWait(int *pointer, int expected, const struct timespec *time);
int aluminos_libc_v1_FutexWake(int *pointer, bool all);
int aluminos_libc_v1_FutexWakeCount(int *pointer, bool all);
int aluminos_libc_v1_Open(const char *pathname, int flags, mode_t mode, int *fd);
int aluminos_libc_v1_Flock(int fd, int options);
int aluminos_libc_v1_OpenDir(const char *path, int *handle);
int aluminos_libc_v1_ReadEntries(int handle, void *buffer, size_t max_size, size_t *bytes_read);
int aluminos_libc_v1_Read(int fd, void *buf, size_t count, ssize_t *bytes_read);
int aluminos_libc_v1_Write(int fd, const void *buf, size_t count, ssize_t *bytes_written);
struct iovec;
int aluminos_libc_v1_Readv(int fd, const struct iovec *vectors, int count, ssize_t *bytes_read);
int aluminos_libc_v1_Writev(int fd, const struct iovec *vectors, int count, ssize_t *bytes_written);
int aluminos_libc_v1_Pwrite(int fd, const void *buf, size_t n, off_t off, ssize_t *bytes_written);
int aluminos_libc_v1_Pread(int fd, void *buf, size_t n, off_t off, ssize_t *bytes_read);
int aluminos_libc_v1_Seek(int fd, off_t offset, int whence, off_t *new_offset);
int aluminos_libc_v1_Close(int fd);
int aluminos_libc_v1_ClockGet(int clock, time_t *secs, long *nanos);
int aluminos_libc_v1_ClockGetres(int clock, time_t *secs, long *nanos);
int aluminos_libc_v1_Sleep(time_t *secs, long *nanos);
int aluminos_libc_v1_Isatty(int fd);
int aluminos_libc_v1_Rmdir(const char *path);
int aluminos_libc_v1_Unlinkat(int dirfd, const char *path, int flags);
int aluminos_libc_v1_Rename(const char *path, const char *new_path);
int aluminos_libc_v1_FdToPath(int fd, char **out);
void aluminos_libc_v1_Yield(void);
pid_t aluminos_libc_v1_GetPid(void);
int aluminos_libc_v1_Readv(int fd, const struct iovec *iovs, int iovc, ssize_t *bytes_read);
int aluminos_libc_v1_Writev(int fd, const struct iovec *iovs, int iovc, ssize_t *bytes_written);
struct iovec;
int aluminos_libc_v1_Readv(int fd, const struct iovec *vectors, int count, ssize_t *bytes_read);
int aluminos_libc_v1_Writev(int fd, const struct iovec *vectors, int count, ssize_t *bytes_written);
int aluminos_libc_v1_Pwrite(int fd, const void *buf, size_t n, off_t off, ssize_t *bytes_read);
int aluminos_libc_v1_Access(const char *path, int mode);
int aluminos_libc_v1_Faccessat(int dirfd, const char *pathname, int mode, int flags);
int aluminos_libc_v1_Dup(int fd, int flags, int *newfd);
int aluminos_libc_v1_Dup2(int fd, int flags, int newfd);
int aluminos_libc_v1_Statvfs(const char *path, struct statvfs *out);
int aluminos_libc_v1_Fstatvfs(int fd, struct statvfs *out);
int aluminos_libc_v1_Readlink(const char *path, void *buffer, size_t max_size, ssize_t *length);
int aluminos_libc_v1_Readlinkat(int dirfd, const char *path, void *buffer, size_t max_size, ssize_t *length);
int aluminos_libc_v1_Truncate(const char *path, off_t length);
int aluminos_libc_v1_Ftruncate(int fd, size_t size);
int aluminos_libc_v1_Fallocate(int fd, off_t offset, size_t size);
int aluminos_libc_v1_Openat(int dirfd, const char *path, int flags, mode_t mode, int *fd);
int aluminos_libc_v1_Socket(int family, int type, int protocol, int *fd);
int aluminos_libc_v1_MsgSend(int fd, const struct msghdr *hdr, int flags, ssize_t *length);
int aluminos_libc_v1_Sendto(int fd, const void *buffer, size_t size, int flags, const struct sockaddr *sock_addr, socklen_t addr_length, ssize_t *length);
int aluminos_libc_v1_MsgRecv(int fd, struct msghdr *hdr, int flags, ssize_t *length);
int aluminos_libc_v1_Recvfrom(int fd, void *buffer, size_t size, int flags, struct sockaddr *sock_addr, socklen_t *addr_length, ssize_t *length);
int aluminos_libc_v1_Listen(int fd, int backlog);
gid_t aluminos_libc_v1_GetGid(void);
gid_t aluminos_libc_v1_GetEgid(void);
uid_t aluminos_libc_v1_GetUid(void);
uid_t aluminos_libc_v1_GetEuid(void);
pid_t aluminos_libc_v1_GetTid(void);
pid_t aluminos_libc_v1_GetPpid(void);
int aluminos_libc_v1_GetRusage(int scope, struct rusage *usage);
int aluminos_libc_v1_GetRlimit(int resource, struct rlimit *limit);
int aluminos_libc_v1_SetRlimit(int resource, const struct rlimit *limit);
int aluminos_libc_v1_GetCwd(char *buffer, size_t size);
int aluminos_libc_v1_Chdir(const char *path);
int aluminos_libc_v1_Fchdir(int fd);
int aluminos_libc_v1_Mkdir(const char *path, mode_t mode);
int aluminos_libc_v1_Mkdirat(int dirfd, const char *path, mode_t mode);
int aluminos_libc_v1_Link(const char *old_path, const char *new_path);
int aluminos_libc_v1_Linkat(int olddirfd, const char *old_path, int newdirfd, const char *new_path, int flags);
int aluminos_libc_v1_Symlink(const char *target_path, const char *link_path);
int aluminos_libc_v1_Symlinkat(const char *target_path, int dirfd, const char *link_path);
int aluminos_libc_v1_Renameat(int olddirfd, const char *old_path, int newdirfd, const char *new_path);
int aluminos_libc_v1_Fsync(int fd);
int aluminos_libc_v1_Fdatasync(int fd);
int aluminos_libc_v1_Chmod(const char *pathname, mode_t mode);
int aluminos_libc_v1_Fchmod(int fd, mode_t mode);
int aluminos_libc_v1_Fchmodat(int fd, const char *pathname, mode_t mode, int flags);
int aluminos_libc_v1_Utimensat(int dirfd, const char *pathname, const struct timespec times[2], int flags);
int aluminos_libc_v1_Tcgetattr(int fd, struct termios *attr);
int aluminos_libc_v1_Pipe(int *fds, int flags);
int aluminos_libc_v1_Socketpair(int domain, int type_and_flags, int proto, int *fds);
int aluminos_libc_v1_Poll(struct pollfd *fds, nfds_t count, int timeout, int *num_events);
int aluminos_libc_v1_Ppoll(struct pollfd *fds, nfds_t count, const struct timespec *ts, const sigset_t *mask, int *num_events);
int aluminos_libc_v1_Ioctl(int fd, unsigned long request, void *arg, int *result);
int aluminos_libc_v1_GetSockopt(int fd, int layer, int number, void *__restrict buffer, socklen_t *__restrict size);
int aluminos_libc_v1_SetSockopt(int fd, int layer, int number, const void *buffer, socklen_t size);
int aluminos_libc_v1_Shutdown(int sockfd, int how);
int aluminos_libc_v1_Accept(int fd, int *newfd, struct sockaddr *addr_ptr, socklen_t *addr_length, int flags);
int aluminos_libc_v1_Bind(int fd, const struct sockaddr *addr_ptr, socklen_t addr_length);
int aluminos_libc_v1_Connect(int fd, const struct sockaddr *addr_ptr, socklen_t addr_length);
int aluminos_libc_v1_Sockname(int fd, struct sockaddr *addr_ptr, socklen_t max_addr_length, socklen_t *actual_length);
int aluminos_libc_v1_Peername(int fd, struct sockaddr *addr_ptr, socklen_t max_addr_length, socklen_t *actual_length);
int aluminos_libc_v1_GetHostname(char *buffer, size_t bufsize);
int aluminos_libc_v1_GetEntropy(void *buffer, size_t length);
int aluminos_libc_v1_Umask(mode_t mode, mode_t *old);
int aluminos_libc_v1_Fchownat(int dirfd, const char *pathname, uid_t owner, gid_t group, int flags);
int aluminos_libc_v1_ThreadSetname(void *tcb, const char *name);
int aluminos_libc_v1_ThreadGetname(void *tcb, char *name, size_t size);
int aluminos_libc_v1_Sysconf(int num, long *ret);
int aluminos_libc_v1_GetCurrentStackInfo(void **stack_base, size_t *stack_size);
int aluminos_libc_v1_InetConfigured(bool *ipv4, bool *ipv6);
/* Normalize varargs here before calling the personality adapter. */
int aluminos_libc_v1_Fcntl(int fd, int command, uintptr_t argument, int *result);
/* Provide component startup vectors before libc's startup constructor. */
void aluminos_libc_v1_Startup(int *argc, char ***argv, char ***envp);
/* Must return fully initialized TCB+static TLS or fail fatally; see layout contract. */
void *aluminos_libc_v1_AllocateTcb(void);
#ifdef __cplusplus
}
#endif
