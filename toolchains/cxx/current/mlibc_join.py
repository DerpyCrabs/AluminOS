# SPDX-License-Identifier: MIT
"""Pinned mlibc join/detach handoff: native retirement remains a separate authority."""
def prepare(source):
    declaration = 'extern "C" Tcb *__rtld_allocateTcb();'
    create_wake = '\t__atomic_store_n(&new_tcb->tid, tid, __ATOMIC_RELAXED);\n\tmlibc::sysdep<FutexWake>(&new_tcb->tid, true);'
    release = '\t// FIXME: destroy tcb here, currently we leak it'
    detach = ('\tint expected = 1;\n'
              '\tif(!__atomic_compare_exchange_n(&tcb->isJoinable, &expected, 0, false, __ATOMIC_RELEASE,\n'
              '\t\t\t\t__ATOMIC_RELAXED))\n'
              '\t\treturn EINVAL;\n\n'
              '\treturn 0;')
    if any(source.count(anchor) != 1 for anchor in (declaration, create_wake, release, detach)):
        raise ValueError('mlibc thread lifecycle source changed; review the final TCB access')
    source = source.replace(
        declaration,
        declaration
        + '\nextern "C" int aluminos_thread_v1_release_joined(void *);'
        + '\nextern "C" int aluminos_thread_v1_release_detached(void *);',
    )
    source = source.replace(
        create_wake,
        create_wake
        + '\n\tif (attr.__detachstate != __MLIBC_THREAD_CREATE_JOINABLE) {\n'
        + '\t\tif (int error = aluminos_thread_v1_release_detached(new_tcb); error) {\n'
        + '\t\t\tmlibc::infoLogger() << "mlibc: detached TCB registration failed: " << error << frg::endlog;\n'
        + '\t\t}\n'
        + '\t}',
    )
    source = source.replace(release, '''\t// Return value is copied; the joiner will never access this TCB again.
\t// Native retirement waits for the exiting task to leave its stack too.
\tif (int error = aluminos_thread_v1_release_joined(tcb); error) {
\t\tmlibc::infoLogger() << "mlibc: joined TCB retirement failed: " << error << frg::endlog;
\t\treturn error;
\t}''')
    return source.replace(
        detach,
        '\tint expected = 1;\n'
        '\tif(!__atomic_compare_exchange_n(&tcb->isJoinable, &expected, 0, false, __ATOMIC_RELEASE,\n'
        '\t\t\t\t__ATOMIC_RELAXED))\n'
        '\t\treturn EINVAL;\n\n'
        '\t// No future joiner may touch this TCB; native retirement reclaims it\n'
        '\t// once the thread leaves its stack (non-blocking if still running).\n'
        '\tif (int error = aluminos_thread_v1_release_detached(tcb); error) {\n'
        '\t\tmlibc::infoLogger() << "mlibc: detached TCB retirement failed: " << error << frg::endlog;\n'
        '\t\treturn error;\n'
        '\t}\n\n'
        '\treturn 0;',
    )
