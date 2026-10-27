#include <aluminos/runtime-v1.h>
#include <mlibc/all-sysdeps.hpp>
namespace mlibc {
void Sysdeps<LibcLog>::operator()(const char *message) {
    aluminos_libc_v1_LibcLog(message);
}
void Sysdeps<LibcPanic>::operator()() {
    aluminos_libc_v1_LibcPanic();
}
pid_t Sysdeps<FutexTid>::operator()() {
    return aluminos_libc_v1_FutexTid();
}
int Sysdeps<AnonAllocate>::operator()(size_t size, void **pointer) {
    return aluminos_libc_v1_AnonAllocate(size, pointer);
}
int Sysdeps<AnonFree>::operator()(void *pointer, size_t size) {
    return aluminos_libc_v1_AnonFree(pointer, size);
}
int Sysdeps<Stat>::operator()(mlibc::fsfd_target fsfdt, int fd, const char *path, int flags, struct stat *statbuf) {
    return aluminos_libc_v1_Stat(static_cast<int>(fsfdt), fd, path, flags, statbuf);
}
int Sysdeps<VmMap>::operator()(void *hint, size_t size, int prot, int flags, int fd, off_t offset, void **window) {
    return aluminos_libc_v1_VmMap(hint, size, prot, flags, fd, offset, window);
}
int Sysdeps<VmUnmap>::operator()(void *pointer, size_t size) {
    return aluminos_libc_v1_VmUnmap(pointer, size);
}
int Sysdeps<VmProtect>::operator()(void *pointer, size_t size, int prot) {
    return aluminos_libc_v1_VmProtect(pointer, size, prot);
}
int Sysdeps<TcbSet>::operator()(void *pointer) {
    return aluminos_libc_v1_TcbSet(pointer);
}
void Sysdeps<Exit>::operator()(int status) {
    aluminos_libc_v1_Exit(status);
}
void Sysdeps<ThreadExit>::operator()() {
    aluminos_libc_v1_ThreadExit();
}
int Sysdeps<PrepareStack>::operator()(void **stack, void *entry, void *user_arg, void* tcb, size_t *stack_size, size_t *guard_size, void **stack_base) {
    return aluminos_libc_v1_PrepareStack(stack, entry, user_arg, tcb, stack_size, guard_size, stack_base);
}
int Sysdeps<Clone>::operator()(void *tcb, pid_t *pid_out, void *stack) {
    return aluminos_libc_v1_Clone(tcb, pid_out, stack);
}
int Sysdeps<FutexWait>::operator()(int *pointer, int expected, const struct timespec *time) {
    return aluminos_libc_v1_FutexWait(pointer, expected, time);
}
int Sysdeps<FutexWake>::operator()(int *pointer, bool all) {
    return aluminos_libc_v1_FutexWake(pointer, all);
}
int Sysdeps<Open>::operator()(const char *pathname, int flags, mode_t mode, int *fd) {
    return aluminos_libc_v1_Open(pathname, flags, mode, fd);
}
int Sysdeps<Flock>::operator()(int fd, int options) {
    return aluminos_libc_v1_Flock(fd, options);
}
int Sysdeps<OpenDir>::operator()(const char *path, int *handle) {
    return aluminos_libc_v1_OpenDir(path, handle);
}
int Sysdeps<ReadEntries>::operator()(int handle, void *buffer, size_t max_size, size_t *bytes_read) {
    return aluminos_libc_v1_ReadEntries(handle, buffer, max_size, bytes_read);
}
int Sysdeps<Read>::operator()(int fd, void *buf, size_t count, ssize_t *bytes_read) {
    return aluminos_libc_v1_Read(fd, buf, count, bytes_read);
}
int Sysdeps<Write>::operator()(int fd, const void *buf, size_t count, ssize_t *bytes_written) {
    return aluminos_libc_v1_Write(fd, buf, count, bytes_written);
}
int Sysdeps<Pread>::operator()(int fd, void *buf, size_t n, off_t off, ssize_t *bytes_read) {
    return aluminos_libc_v1_Pread(fd, buf, n, off, bytes_read);
}
int Sysdeps<Seek>::operator()(int fd, off_t offset, int whence, off_t *new_offset) {
    return aluminos_libc_v1_Seek(fd, offset, whence, new_offset);
}
int Sysdeps<Close>::operator()(int fd) {
    return aluminos_libc_v1_Close(fd);
}
int Sysdeps<ClockGet>::operator()(int clock, time_t *secs, long *nanos) {
    return aluminos_libc_v1_ClockGet(clock, secs, nanos);
}
int Sysdeps<ClockGetres>::operator()(int clock, time_t *secs, long *nanos) {
    return aluminos_libc_v1_ClockGetres(clock, secs, nanos);
}
int Sysdeps<Sleep>::operator()(time_t *secs, long *nanos) {
    return aluminos_libc_v1_Sleep(secs, nanos);
}
int Sysdeps<Isatty>::operator()(int fd) {
    return aluminos_libc_v1_Isatty(fd);
}
int Sysdeps<Rmdir>::operator()(const char *path) {
    return aluminos_libc_v1_Rmdir(path);
}
int Sysdeps<Unlinkat>::operator()(int dirfd, const char *path, int flags) {
    return aluminos_libc_v1_Unlinkat(dirfd, path, flags);
}
int Sysdeps<Rename>::operator()(const char *path, const char *new_path) {
    return aluminos_libc_v1_Rename(path, new_path);
}
int Sysdeps<FdToPath>::operator()(int fd, char **out) {
    return aluminos_libc_v1_FdToPath(fd, out);
}
void Sysdeps<Yield>::operator()() {
    aluminos_libc_v1_Yield();
}
pid_t Sysdeps<GetPid>::operator()() {
    return aluminos_libc_v1_GetPid();
}
int Sysdeps<Readv>::operator()(int fd, const struct iovec *iovs, int iovc, ssize_t *bytes_read) {
    return aluminos_libc_v1_Readv(fd, iovs, iovc, bytes_read);
}
int Sysdeps<Writev>::operator()(int fd, const struct iovec *iovs, int iovc, ssize_t *bytes_written) {
    return aluminos_libc_v1_Writev(fd, iovs, iovc, bytes_written);
}
int Sysdeps<Pwrite>::operator()(int fd, const void *buf, size_t n, off_t off, ssize_t *bytes_read) {
    return aluminos_libc_v1_Pwrite(fd, buf, n, off, bytes_read);
}
int Sysdeps<Access>::operator()(const char *path, int mode) {
    return aluminos_libc_v1_Access(path, mode);
}
int Sysdeps<Faccessat>::operator()(int dirfd, const char *pathname, int mode, int flags) {
    return aluminos_libc_v1_Faccessat(dirfd, pathname, mode, flags);
}
int Sysdeps<Dup>::operator()(int fd, int flags, int *newfd) {
    return aluminos_libc_v1_Dup(fd, flags, newfd);
}
int Sysdeps<Dup2>::operator()(int fd, int flags, int newfd) {
    return aluminos_libc_v1_Dup2(fd, flags, newfd);
}
int Sysdeps<Statvfs>::operator()(const char *path, struct statvfs *out) {
    return aluminos_libc_v1_Statvfs(path, out);
}
int Sysdeps<Fstatvfs>::operator()(int fd, struct statvfs *out) {
    return aluminos_libc_v1_Fstatvfs(fd, out);
}
int Sysdeps<Readlink>::operator()(const char *path, void *buffer, size_t max_size, ssize_t *length) {
    return aluminos_libc_v1_Readlink(path, buffer, max_size, length);
}
int Sysdeps<Readlinkat>::operator()(int dirfd, const char *path, void *buffer, size_t max_size, ssize_t *length) {
    return aluminos_libc_v1_Readlinkat(dirfd, path, buffer, max_size, length);
}
int Sysdeps<Truncate>::operator()(const char *path, off_t length) {
    return aluminos_libc_v1_Truncate(path, length);
}
int Sysdeps<Ftruncate>::operator()(int fd, size_t size) {
    return aluminos_libc_v1_Ftruncate(fd, size);
}
int Sysdeps<Fallocate>::operator()(int fd, off_t offset, size_t size) {
    return aluminos_libc_v1_Fallocate(fd, offset, size);
}
int Sysdeps<Openat>::operator()(int dirfd, const char *path, int flags, mode_t mode, int *fd) {
    return aluminos_libc_v1_Openat(dirfd, path, flags, mode, fd);
}
int Sysdeps<Socket>::operator()(int family, int type, int protocol, int *fd) {
    return aluminos_libc_v1_Socket(family, type, protocol, fd);
}
int Sysdeps<MsgSend>::operator()(int fd, const struct msghdr *hdr, int flags, ssize_t *length) {
    return aluminos_libc_v1_MsgSend(fd, hdr, flags, length);
}
int Sysdeps<Sendto>::operator()(int fd, const void *buffer, size_t size, int flags, const struct sockaddr *sock_addr, socklen_t addr_length, ssize_t *length) {
    return aluminos_libc_v1_Sendto(fd, buffer, size, flags, sock_addr, addr_length, length);
}
int Sysdeps<MsgRecv>::operator()(int fd, struct msghdr *hdr, int flags, ssize_t *length) {
    return aluminos_libc_v1_MsgRecv(fd, hdr, flags, length);
}
int Sysdeps<Recvfrom>::operator()(int fd, void *buffer, size_t size, int flags, struct sockaddr *sock_addr, socklen_t *addr_length, ssize_t *length) {
    return aluminos_libc_v1_Recvfrom(fd, buffer, size, flags, sock_addr, addr_length, length);
}
int Sysdeps<Listen>::operator()(int fd, int backlog) {
    return aluminos_libc_v1_Listen(fd, backlog);
}
gid_t Sysdeps<GetGid>::operator()() {
    return aluminos_libc_v1_GetGid();
}
gid_t Sysdeps<GetEgid>::operator()() {
    return aluminos_libc_v1_GetEgid();
}
uid_t Sysdeps<GetUid>::operator()() {
    return aluminos_libc_v1_GetUid();
}
uid_t Sysdeps<GetEuid>::operator()() {
    return aluminos_libc_v1_GetEuid();
}
pid_t Sysdeps<GetTid>::operator()() {
    return aluminos_libc_v1_GetTid();
}
pid_t Sysdeps<GetPpid>::operator()() {
    return aluminos_libc_v1_GetPpid();
}
int Sysdeps<GetRusage>::operator()(int scope, struct rusage *usage) {
    return aluminos_libc_v1_GetRusage(scope, usage);
}
int Sysdeps<GetRlimit>::operator()(int resource, struct rlimit *limit) {
    return aluminos_libc_v1_GetRlimit(resource, limit);
}
int Sysdeps<SetRlimit>::operator()(int resource, const struct rlimit *limit) {
    return aluminos_libc_v1_SetRlimit(resource, limit);
}
int Sysdeps<GetCwd>::operator()(char *buffer, size_t size) {
    return aluminos_libc_v1_GetCwd(buffer, size);
}
int Sysdeps<Chdir>::operator()(const char *path) {
    return aluminos_libc_v1_Chdir(path);
}
int Sysdeps<Fchdir>::operator()(int fd) {
    return aluminos_libc_v1_Fchdir(fd);
}
int Sysdeps<Mkdir>::operator()(const char *path, mode_t mode) {
    return aluminos_libc_v1_Mkdir(path, mode);
}
int Sysdeps<Mkdirat>::operator()(int dirfd, const char *path, mode_t mode) {
    return aluminos_libc_v1_Mkdirat(dirfd, path, mode);
}
int Sysdeps<Link>::operator()(const char *old_path, const char *new_path) {
    return aluminos_libc_v1_Link(old_path, new_path);
}
int Sysdeps<Linkat>::operator()(int olddirfd, const char *old_path, int newdirfd, const char *new_path, int flags) {
    return aluminos_libc_v1_Linkat(olddirfd, old_path, newdirfd, new_path, flags);
}
int Sysdeps<Symlink>::operator()(const char *target_path, const char *link_path) {
    return aluminos_libc_v1_Symlink(target_path, link_path);
}
int Sysdeps<Symlinkat>::operator()(const char *target_path, int dirfd, const char *link_path) {
    return aluminos_libc_v1_Symlinkat(target_path, dirfd, link_path);
}
int Sysdeps<Renameat>::operator()(int olddirfd, const char *old_path, int newdirfd, const char *new_path) {
    return aluminos_libc_v1_Renameat(olddirfd, old_path, newdirfd, new_path);
}
int Sysdeps<Fsync>::operator()(int fd) {
    return aluminos_libc_v1_Fsync(fd);
}
int Sysdeps<Fdatasync>::operator()(int fd) {
    return aluminos_libc_v1_Fdatasync(fd);
}
int Sysdeps<Chmod>::operator()(const char *pathname, mode_t mode) {
    return aluminos_libc_v1_Chmod(pathname, mode);
}
int Sysdeps<Fchmod>::operator()(int fd, mode_t mode) {
    return aluminos_libc_v1_Fchmod(fd, mode);
}
int Sysdeps<Fchmodat>::operator()(int fd, const char *pathname, mode_t mode, int flags) {
    return aluminos_libc_v1_Fchmodat(fd, pathname, mode, flags);
}
int Sysdeps<Utimensat>::operator()(int dirfd, const char *pathname, const struct timespec times[2], int flags) {
    return aluminos_libc_v1_Utimensat(dirfd, pathname, times, flags);
}
int Sysdeps<Tcgetattr>::operator()(int fd, struct termios *attr) {
    return aluminos_libc_v1_Tcgetattr(fd, attr);
}
int Sysdeps<Pipe>::operator()(int *fds, int flags) {
    return aluminos_libc_v1_Pipe(fds, flags);
}
int Sysdeps<Socketpair>::operator()(int domain, int type_and_flags, int proto, int *fds) {
    return aluminos_libc_v1_Socketpair(domain, type_and_flags, proto, fds);
}
int Sysdeps<Poll>::operator()(struct pollfd *fds, nfds_t count, int timeout, int *num_events) {
    return aluminos_libc_v1_Poll(fds, count, timeout, num_events);
}
int Sysdeps<Ppoll>::operator()(struct pollfd *fds, nfds_t count, const struct timespec *ts, const sigset_t *mask, int *num_events) {
    return aluminos_libc_v1_Ppoll(fds, count, ts, mask, num_events);
}
int Sysdeps<Ioctl>::operator()(int fd, unsigned long request, void *arg, int *result) {
    return aluminos_libc_v1_Ioctl(fd, request, arg, result);
}
int Sysdeps<GetSockopt>::operator()(int fd, int layer, int number, void *__restrict buffer, socklen_t *__restrict size) {
    return aluminos_libc_v1_GetSockopt(fd, layer, number, buffer, size);
}
int Sysdeps<SetSockopt>::operator()(int fd, int layer, int number, const void *buffer, socklen_t size) {
    return aluminos_libc_v1_SetSockopt(fd, layer, number, buffer, size);
}
int Sysdeps<Shutdown>::operator()(int sockfd, int how) {
    return aluminos_libc_v1_Shutdown(sockfd, how);
}
int Sysdeps<Accept>::operator()(int fd, int *newfd, struct sockaddr *addr_ptr, socklen_t *addr_length, int flags) {
    return aluminos_libc_v1_Accept(fd, newfd, addr_ptr, addr_length, flags);
}
int Sysdeps<Bind>::operator()(int fd, const struct sockaddr *addr_ptr, socklen_t addr_length) {
    return aluminos_libc_v1_Bind(fd, addr_ptr, addr_length);
}
int Sysdeps<Connect>::operator()(int fd, const struct sockaddr *addr_ptr, socklen_t addr_length) {
    return aluminos_libc_v1_Connect(fd, addr_ptr, addr_length);
}
int Sysdeps<Sockname>::operator()(int fd, struct sockaddr *addr_ptr, socklen_t max_addr_length, socklen_t *actual_length) {
    return aluminos_libc_v1_Sockname(fd, addr_ptr, max_addr_length, actual_length);
}
int Sysdeps<Peername>::operator()(int fd, struct sockaddr *addr_ptr, socklen_t max_addr_length, socklen_t *actual_length) {
    return aluminos_libc_v1_Peername(fd, addr_ptr, max_addr_length, actual_length);
}
int Sysdeps<GetHostname>::operator()(char *buffer, size_t bufsize) {
    return aluminos_libc_v1_GetHostname(buffer, bufsize);
}
int Sysdeps<GetEntropy>::operator()(void *buffer, size_t length) {
    return aluminos_libc_v1_GetEntropy(buffer, length);
}
int Sysdeps<Umask>::operator()(mode_t mode, mode_t *old) {
    return aluminos_libc_v1_Umask(mode, old);
}
int Sysdeps<Fchownat>::operator()(int dirfd, const char *pathname, uid_t owner, gid_t group, int flags) {
    return aluminos_libc_v1_Fchownat(dirfd, pathname, owner, group, flags);
}
int Sysdeps<ThreadSetname>::operator()(void *tcb, const char *name) {
    return aluminos_libc_v1_ThreadSetname(tcb, name);
}
int Sysdeps<ThreadGetname>::operator()(void *tcb, char *name, size_t size) {
    return aluminos_libc_v1_ThreadGetname(tcb, name, size);
}
int Sysdeps<Sysconf>::operator()(int num, long *ret) {
    return aluminos_libc_v1_Sysconf(num, ret);
}
int Sysdeps<GetCurrentStackInfo>::operator()(void **stack_base, size_t *stack_size) {
    return aluminos_libc_v1_GetCurrentStackInfo(stack_base, stack_size);
}
int Sysdeps<InetConfigured>::operator()(bool *ipv4, bool *ipv6) {
    return aluminos_libc_v1_InetConfigured(ipv4, ipv6);
}
}
