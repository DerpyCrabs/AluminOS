#!/usr/bin/env python3
"""Generate frozen, reviewable direct-call adapters from the pinned signatures.
Run only on a runner; outputs are committed source, not generated during linking.
"""
from pathlib import Path
import re, sys, socket
if socket.gethostname().split('.')[0] not in ('spark-a862', 'spark-acb5'):
    raise SystemExit('Use Spark 2/3 only')
src, dest = map(Path, sys.argv[1:])
(dest/'include/aluminos').mkdir(parents=True, exist_ok=True)
(dest/'sysdeps/aluminos/include/mlibc').mkdir(parents=True, exist_ok=True)
tags = '''LibcLog LibcPanic FutexTid AnonAllocate AnonFree Stat VmMap VmUnmap VmProtect TcbSet Exit ThreadExit PrepareStack Clone FutexWait FutexWake Open Flock OpenDir ReadEntries Read Write Pread Seek Close ClockGet ClockGetres Sleep Isatty Rmdir Unlinkat Rename FdToPath Yield GetPid Readv Writev Pwrite Access Faccessat Dup Dup2 Statvfs Fstatvfs Readlink Readlinkat Truncate Ftruncate Fallocate Openat Socket MsgSend Sendto MsgRecv Recvfrom Listen GetGid GetEgid GetUid GetEuid GetTid GetPpid GetRusage GetRlimit SetRlimit GetCwd Chdir Fchdir Mkdir Mkdirat Link Linkat Symlink Symlinkat Renameat Fsync Fdatasync Chmod Fchmod Fchmodat Utimensat Tcgetattr Pipe Socketpair Poll Ppoll Ioctl GetSockopt SetSockopt Shutdown Accept Bind Connect Sockname Peername GetHostname GetEntropy Umask Fchownat ThreadSetname ThreadGetname Sysconf GetCurrentStackInfo InetConfigured'''.split()
text=(src/'options/internal/include/mlibc/sysdep-signatures.hpp').read_text()
entries={}
for kind, body in re.findall(r'^SYSDEP_FUNC(_RET|_NORETURN)?\((.*)\);$', text, re.M):
    fields=body.split(', ')
    ret='int'
    if kind=='_RET': ret=fields.pop(0)
    if kind=='_NORETURN': ret='void'
    name=fields.pop(0)
    entries[name]=(ret, ', '.join(fields), kind=='_NORETURN')
headers='''#pragma once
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
'''
impl='#include <aluminos/runtime-v1.h>\n#include <mlibc/all-sysdeps.hpp>\nnamespace mlibc {\n'
for tag in tags:
    ret,params,noreturn=entries[tag]
    args=[]
    for p in params.split(', ') if params else []:
        args.append(re.search(r'(\w+)(?:\[.*\])?$',p).group(1))
    cparams=params.replace('mlibc::fsfd_target','int')
    if tag=='Stat': args[0]='static_cast<int>(fsfdt)'
    headers+=f'{"__attribute__((noreturn)) " if noreturn else ""}{ret} aluminos_libc_v1_{tag}({cparams or "void"});\n'
    impl+=f'{ret} Sysdeps<{tag}>::operator()({params}) {{\n    '
    impl+=('return ' if ret!='void' else '')+f'aluminos_libc_v1_{tag}({", ".join(args)});\n}}\n'
headers+='''/* Normalize varargs here before calling the personality adapter. */
int aluminos_libc_v1_Fcntl(int fd, int command, uintptr_t argument, int *result);
/* Provide component startup vectors before libc's startup constructor. */
void aluminos_libc_v1_Startup(int *argc, char ***argv, char ***envp);
/* Must return fully initialized TCB+static TLS or fail fatally; see layout contract. */
void *aluminos_libc_v1_AllocateTcb(void);
#ifdef __cplusplus
}
#endif
'''
impl+='}\n'
(dest/'include/aluminos/runtime-v1.h').write_text(headers)
(dest/'sysdeps/aluminos/sysdeps.cpp').write_text(impl)
(dest/'sysdeps/aluminos/include/mlibc/sysdeps.hpp').write_text('''#pragma once
#include <aluminos/runtime-v1.h>
#include <mlibc/sysdep-signatures.hpp>
namespace mlibc {
struct AluminOSSysdepTags :
    '''+',\n    '.join(tags+['Fcntl'])+''' {};
template<typename Tag> using Sysdeps = SysdepOf<AluminOSSysdepTags, Tag>;
struct SysdepTraits { static constexpr bool usesRtNetlink = false; };
}
''')
