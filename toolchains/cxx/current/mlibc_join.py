# SPDX-License-Identifier: MIT
"""Pinned mlibc join handoff: native retirement remains a separate authority."""
def prepare(source):
    declaration = 'extern "C" Tcb *__rtld_allocateTcb();'
    release = '\t// FIXME: destroy tcb here, currently we leak it'
    if source.count(declaration) != 1 or source.count(release) != 1:
        raise ValueError('mlibc join source changed; review the final TCB access')
    source = source.replace(declaration, declaration + '\nextern "C" int aluminos_thread_v1_release_joined(void *);')
    return source.replace(release, '''\t// Return value is copied; the joiner will never access this TCB again.
\t// Native retirement waits for the exiting task to leave its stack too.
\tif (int error = aluminos_thread_v1_release_joined(tcb); error) {
\t\tmlibc::infoLogger() << "mlibc: joined TCB retirement failed: " << error << frg::endlog;
\t\treturn error;
\t}''')
