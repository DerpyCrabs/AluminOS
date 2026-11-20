
#include <sys/mman.h>
#include <sys/uio.h>
/* Compile only, with -nostdinc and the pinned architecture target headers. */
#include <stddef.h>
#include <sys/stat.h>
#include <errno.h>
#include <fcntl.h>
#include <time.h>
#include <aluminos/runtime-v1.h>
#include <aluminos/startup-v1.h>
#define EQ(a,b) _Static_assert((a)==(b), #a)
EQ(sizeof(struct iovec),16); EQ(_Alignof(struct iovec),8);
EQ(offsetof(struct iovec,iov_base),0); EQ(offsetof(struct iovec,iov_len),8);
EQ(sizeof(void *),8); EQ(sizeof(pid_t),4); EQ(sizeof(mode_t),4);
EQ(sizeof(off_t),8); EQ(sizeof(time_t),8); EQ(sizeof(long),8);
EQ(sizeof(struct timespec),16); EQ(_Alignof(struct timespec),8);
EQ(offsetof(struct timespec,tv_sec),0); EQ(offsetof(struct timespec,tv_nsec),8);
EQ(_Alignof(struct stat),8);
#if defined(__x86_64__)
EQ(sizeof(struct stat),144); EQ(sizeof(nlink_t),8); EQ(sizeof(blksize_t),8);
#elif defined(__aarch64__)
EQ(sizeof(struct stat),128); EQ(sizeof(nlink_t),4); EQ(sizeof(blksize_t),4);
#else
#error Unsupported native libc architecture
#endif
EQ(offsetof(struct stat,st_dev),0); EQ(offsetof(struct stat,st_ino),8);
#if defined(__x86_64__)
EQ(offsetof(struct stat,st_nlink),16); EQ(offsetof(struct stat,st_mode),24);
EQ(offsetof(struct stat,st_uid),28); EQ(offsetof(struct stat,st_gid),32);
EQ(offsetof(struct stat,__pad0),36); EQ(offsetof(struct stat,st_rdev),40);
#else
EQ(offsetof(struct stat,st_mode),16); EQ(offsetof(struct stat,st_nlink),20);
EQ(offsetof(struct stat,st_uid),24); EQ(offsetof(struct stat,st_gid),28);
EQ(offsetof(struct stat,st_rdev),32); EQ(offsetof(struct stat,__pad1),40);
EQ(offsetof(struct stat,__pad2),60);
#endif
EQ(offsetof(struct stat,st_size),48); EQ(offsetof(struct stat,st_blksize),56);
EQ(offsetof(struct stat,st_blocks),64); EQ(offsetof(struct stat,st_atim),72);
EQ(offsetof(struct stat,st_mtim),88); EQ(offsetof(struct stat,st_ctim),104);
#if defined(__x86_64__)
EQ(offsetof(struct stat,__unused),120); EQ(sizeof(((struct stat*)0)->__unused),24);
#else
EQ(offsetof(struct stat,__pad3),120); EQ(sizeof(((struct stat*)0)->__pad3),8);
#endif
EQ(EMFILE,24); EQ(EINVAL,22); EQ(ENOENT,2); EQ(EACCES,13); EQ(ENOMEM,12); EQ(EBUSY,16);
EQ(EINTR,4); EQ(ETIMEDOUT,110); EQ(EAGAIN,11); EQ(ENOTDIR,20); EQ(EISDIR,21);
EQ(EROFS,30); EQ(EEXIST,17); EQ(ESPIPE,29); EQ(ENOTTY,25); EQ(ENAMETOOLONG,36);
EQ(EOVERFLOW,75); EQ(EIO,5); EQ(EOPNOTSUPP,95); EQ(EBADF,9);
#if defined(__x86_64__)
EQ(O_LARGEFILE,0100000); EQ(O_DIRECTORY,0200000); EQ(O_NOFOLLOW,0400000);
#else
EQ(O_LARGEFILE,0400000); EQ(O_DIRECTORY,040000); EQ(O_NOFOLLOW,0100000);
#endif
EQ(O_CLOEXEC,02000000); EQ(O_CREAT,0100); EQ(O_EXCL,0200); EQ(O_TRUNC,01000);
EQ(O_APPEND,02000);
EQ(O_RDONLY,0); EQ(O_WRONLY,1); EQ(O_RDWR,2);
EQ(CLOCK_REALTIME,0); EQ(CLOCK_MONOTONIC,1);
EQ(ESRCH,3); EQ(ERANGE,34);
EQ(AT_FDCWD,-100); EQ(AT_SYMLINK_NOFOLLOW,0x100);
EQ(AT_NO_AUTOMOUNT,0x800); EQ(AT_EMPTY_PATH,0x1000);
/* Verify every boundary's signature with the actual generated target types. */
#define FN(name,type) _Static_assert(__builtin_types_compatible_p(__typeof__(&aluminos_libc_v1_##name),type),#name)
FN(AnonAllocate,int (*)(size_t,void **)); FN(AnonAllocateAligned,int (*)(size_t,size_t,void **)); FN(AnonFree,int (*)(void *,size_t));
FN(Open,int (*)(const char *,int,mode_t,int *)); FN(Close,int (*)(int));
FN(Dup2,int (*)(int,int,int)); FN(Read,int (*)(int,void *,size_t,ssize_t *));
FN(Write,int (*)(int,const void *,size_t,ssize_t *)); FN(Seek,int (*)(int,off_t,int,off_t *));
FN(Isatty,int (*)(int)); FN(Stat,int (*)(int,int,const char *,int,struct stat *));
FN(FdToPath,int (*)(int,char **)); FN(ClockGet,int (*)(int,time_t *,long *));
FN(GetEntropy,int (*)(void *,size_t)); FN(FutexWait,int (*)(int *,int,const struct timespec *));
FN(FutexWakeCount,int (*)(int *,bool)); FN(FutexWake,int (*)(int *,bool)); FN(ThreadGetname,int (*)(void *,char *,size_t));
FN(Startup,void (*)(int *,char ***,char ***)); FN(LibcLog,void (*)(const char *));
FN(LibcPanic,void (*)(void)); FN(GetPid,pid_t (*)(void)); FN(FutexTid,pid_t (*)(void));
FN(Yield,void (*)(void)); FN(ThreadExit,void (*)(void)); FN(Fini,void (*)(void));
#include <dirent.h>
#include <unistd.h>
#include <aluminos/native.h>
EQ(sizeof(struct dirent),280); EQ(_Alignof(struct dirent),8);
EQ(offsetof(struct dirent,d_ino),0); EQ(offsetof(struct dirent,d_off),8);
EQ(offsetof(struct dirent,d_reclen),16); EQ(sizeof(((struct dirent*)0)->d_reclen),2);
EQ(offsetof(struct dirent,d_type),18); EQ(offsetof(struct dirent,d_name),19);
EQ(sizeof(((struct dirent*)0)->d_name),256); EQ(DT_REG,8); EQ(DT_DIR,4); EQ(DT_CHR,2);
EQ(F_DUPFD,0); EQ(F_DUPFD_CLOEXEC,1030); EQ(F_GETFD,1); EQ(F_SETFD,2);
EQ(F_GETFL,3); EQ(F_SETFL,4); EQ(FD_CLOEXEC,1); EQ(AT_EACCESS,0x200);
EQ(F_OK,0); EQ(R_OK,4); EQ(W_OK,2); EQ(X_OK,1);
EQ(_SC_PAGESIZE,30); EQ(_SC_OPEN_MAX,4); EQ(_SC_NPROCESSORS_CONF,83);
EQ(_SC_NPROCESSORS_ONLN,84); EQ(_SC_CLK_TCK,2); EQ(_SC_PHYS_PAGES,85);
EQ(sizeof(nfds_t),8); EQ(sizeof(socklen_t),4); EQ(sizeof(uid_t),4); EQ(sizeof(gid_t),4);
FN(OpenDir,int (*)(const char *,int *)); FN(ReadEntries,int (*)(int,void *,size_t,size_t *));
FN(Openat,int (*)(int,const char *,int,mode_t,int *)); FN(Pread,int (*)(int,void *,size_t,off_t,ssize_t *));
FN(Access,int (*)(const char *,int)); FN(Faccessat,int (*)(int,const char *,int,int));
FN(GetCwd,int (*)(char *,size_t)); FN(Chdir,int (*)(const char *));
FN(Dup,int (*)(int,int,int *)); FN(Fcntl,int (*)(int,int,uintptr_t,int *));
FN(Sysconf,int (*)(int,long *)); FN(GetUid,uid_t (*)(void)); FN(GetEuid,uid_t (*)(void));
FN(GetGid,gid_t (*)(void)); FN(GetEgid,gid_t (*)(void)); FN(GetHostname,int (*)(char *,size_t));
FN(Umask,int (*)(mode_t,mode_t *)); FN(InetConfigured,int (*)(bool *,bool *));
FN(Sleep,int (*)(time_t *,long *));
_Static_assert(__builtin_types_compatible_p(__typeof__(&aluminos_libc_executable_path),int (*)(char *,size_t)),"executable path");
#include "exports.inc"

EQ(PROT_NONE,0); EQ(PROT_READ,1); EQ(PROT_WRITE,2); EQ(PROT_EXEC,4);
EQ(MAP_SHARED,1); EQ(MAP_PRIVATE,2); EQ(MAP_FIXED,0x10); EQ(MAP_ANONYMOUS,0x20);
FN(VmMap,int (*)(void *,size_t,int,int,int,off_t,void **));
FN(VmProtect,int (*)(void *,size_t,int)); FN(VmUnmap,int (*)(void *,size_t));

EQ(sizeof(struct flock),32); EQ(_Alignof(struct flock),8);
EQ(offsetof(struct flock,l_type),0); EQ(offsetof(struct flock,l_whence),2);
EQ(offsetof(struct flock,l_start),8); EQ(offsetof(struct flock,l_len),16); EQ(offsetof(struct flock,l_pid),24);
EQ(F_GETLK,5); EQ(F_SETLK,6); EQ(F_SETLKW,7); EQ(F_RDLCK,0); EQ(F_WRLCK,1); EQ(F_UNLCK,2);
