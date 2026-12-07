/*
 * AluminOS 7-Primitive Scalability Oracle (COMMUTER / Will-It-Scale style)
 * Measures 1-thread vs N-thread throughput and latency across all seven
 * core OS invariants defined in docs/performance-invariants.md.
 *
 * Build: gcc -O2 -pthread -static os_scale_bench.c -o os_scale_bench
 * Run:   ./os_scale_bench [--threads 16] [--tmp /tmp] [--ext4-dir /tmp]
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

static double now_sec(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

typedef struct {
    int tid;
    int nthreads;
    int iters;
    const char *dir;
    const char *shared_file;
    size_t shared_size;
    const char *self_exe;
    volatile int *stop_flag;
    uint64_t ops;
    double elapsed_ms;
    int failed;
} WorkerArg;

/* --- 1. Syscall scaling (PROCESSES.lock + THREAD_SLOTS scan) --- */
static void *w_syscall_getpid(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    long acc = 0;
    for (int i = 0; i < a->iters; i++) {
        acc += syscall(SYS_getpid);
    }
    a->ops = (uint64_t)a->iters + (acc == 0 ? 1 : 0);
    return NULL;
}

/* --- 2. VM mmap + #PF + mprotect + munmap (TLB shootdown & VM locking) --- */
static void *w_vm_cycle(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    const size_t sz = 4 * 1024 * 1024;
    for (int i = 0; i < a->iters; i++) {
        unsigned char *m = mmap(NULL, sz, PROT_READ | PROT_WRITE,
                                MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (m == MAP_FAILED) { a->failed = 1; return NULL; }
        m[0] = (unsigned char)i;
        m[2 * 1024 * 1024] = (unsigned char)(i ^ 0x55);
        if (mprotect(m, sz, PROT_READ) != 0) { a->failed = 2; munmap(m, sz); return NULL; }
        if (munmap(m, sz) != 0) { a->failed = 3; return NULL; }
    }
    a->ops = (uint64_t)a->iters;
    return NULL;
}

/* --- 3. File mmap RO shared (Unified Page Cache <-> VM, >= 1 MiB) --- */
static void *w_file_mmap_ro(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    uint64_t sum = 0;
    for (int i = 0; i < a->iters; i++) {
        int fd = open(a->shared_file, O_RDONLY);
        if (fd < 0) { a->failed = 1; return NULL; }
        unsigned char *m = mmap(NULL, a->shared_size, PROT_READ, MAP_PRIVATE, fd, 0);
        close(fd);
        if (m == MAP_FAILED) { a->failed = 2; return NULL; }
        for (size_t off = 0; off < a->shared_size; off += 65536) {
            sum += m[off];
        }
        if (munmap(m, a->shared_size) != 0) { a->failed = 3; return NULL; }
    }
    a->ops = (uint64_t)a->iters + (sum == 0xffffffffULL ? 1 : 0);
    return NULL;
}

/* --- 4. VFS stat positive + negative under concurrent sibling dir churn --- */
static void *w_vfs_stat_reader(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    char miss[256];
    snprintf(miss, sizeof(miss), "%s/does_not_exist_%d.h", a->dir, a->tid);
    struct stat st;
    for (int i = 0; i < a->iters; i++) {
        if (stat(a->shared_file, &st) != 0) { a->failed = 1; return NULL; }
        if (stat(miss, &st) == 0 || errno != ENOENT) { a->failed = 2; return NULL; }
    }
    a->ops = (uint64_t)a->iters * 2;
    return NULL;
}

static void *w_vfs_churn_writer(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    char p1[256], p2[256];
    int i = 0;
    while (!*a->stop_flag) {
        snprintf(p1, sizeof(p1), "%s/churn_%d_%d.tmp", a->dir, a->tid, i & 7);
        snprintf(p2, sizeof(p2), "%s/churn_%d_%d.out", a->dir, a->tid, i & 7);
        int fd = open(p1, O_CREAT | O_WRONLY | O_TRUNC, 0644);
        if (fd >= 0) {
            (void)write(fd, "ok", 2);
            close(fd);
            (void)rename(p1, p2);
            (void)unlink(p2);
        }
        i++;
    }
    a->ops = (uint64_t)i;
    return NULL;
}

/* --- 5. /tmp scratch lifecycle (create + write + lseek + read + rename + unlink) --- */
static void *w_tmp_scratch(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    char p1[256], p2[256];
    unsigned char buf[4096];
    memset(buf, 0x3c, sizeof(buf));
    for (int i = 0; i < a->iters; i++) {
        snprintf(p1, sizeof(p1), "%s/sc_%d_%d.tmp", a->dir, a->tid, i & 15);
        snprintf(p2, sizeof(p2), "%s/sc_%d_%d.obj", a->dir, a->tid, i & 15);
        int fd = open(p1, O_CREAT | O_RDWR | O_TRUNC, 0644);
        if (fd < 0) { a->failed = 1; return NULL; }
        if (write(fd, buf, sizeof(buf)) != (ssize_t)sizeof(buf)) { a->failed = 2; close(fd); return NULL; }
        if (lseek(fd, 0, SEEK_SET) != 0) { a->failed = 3; close(fd); return NULL; }
        if (read(fd, buf, sizeof(buf)) != (ssize_t)sizeof(buf)) { a->failed = 4; close(fd); return NULL; }
        close(fd);
        if (rename(p1, p2) != 0) { a->failed = 5; return NULL; }
        if (unlink(p2) != 0) { a->failed = 6; return NULL; }
    }
    a->ops = (uint64_t)a->iters;
    return NULL;
}

/* --- 6. pipe + poll/epoll_wait wakeup latency & idle spin check --- */
typedef struct {
    int rfd;
    int wfd;
    int iters;
    int use_epoll;
    int failed;
} PipeArg;

static void *w_pipe_echo(void *p) {
    PipeArg *a = (PipeArg *)p;
    int ep = -1;
    if (a->use_epoll) {
        ep = epoll_create1(0);
        struct epoll_event ev = { .events = EPOLLIN, .data.fd = a->rfd };
        if (ep < 0 || epoll_ctl(ep, EPOLL_CTL_ADD, a->rfd, &ev) != 0) {
            a->failed = 1;
            return NULL;
        }
    }
    char c = 0;
    for (int i = 0; i < a->iters; i++) {
        if (a->use_epoll) {
            struct epoll_event ev;
            int n = epoll_wait(ep, &ev, 1, 5000);
            if (n != 1) { a->failed = 2; break; }
        } else {
            struct pollfd pfd = { .fd = a->rfd, .events = POLLIN };
            int n = poll(&pfd, 1, 5000);
            if (n != 1) { a->failed = 2; break; }
        }
        if (read(a->rfd, &c, 1) != 1) { a->failed = 3; break; }
        if (write(a->wfd, &c, 1) != 1) { a->failed = 4; break; }
    }
    if (ep >= 0) close(ep);
    return NULL;
}

static double bench_pipe_poll(int use_epoll, int iters, int *failed_out) {
    int p1[2], p2[2];
    if (pipe(p1) != 0 || pipe(p2) != 0) { *failed_out = 1; return 0.0; }
    PipeArg arg = { .rfd = p1[0], .wfd = p2[1], .iters = iters, .use_epoll = use_epoll, .failed = 0 };
    pthread_t th;
    pthread_create(&th, NULL, w_pipe_echo, &arg);

    double t0 = now_sec();
    char c = 'x';
    for (int i = 0; i < iters; i++) {
        if (write(p1[1], &c, 1) != 1) { arg.failed = 10; break; }
        struct pollfd pfd = { .fd = p2[0], .events = POLLIN };
        if (poll(&pfd, 1, 5000) != 1) { arg.failed = 11; break; }
        if (read(p2[0], &c, 1) != 1) { arg.failed = 12; break; }
    }
    double dt = now_sec() - t0;
    pthread_join(th, NULL);
    close(p1[0]); close(p1[1]); close(p2[0]); close(p2[1]);
    *failed_out = arg.failed;
    return (dt * 1e6) / (double)iters; /* round-trip us */
}

/* --- 7. posix_spawn + exec + exit scaling --- */
static void *w_spawn_exec(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    char *argv[] = { (char *)a->self_exe, "--noop", NULL };
    for (int i = 0; i < a->iters; i++) {
        pid_t pid = 0;
        int rc = posix_spawn(&pid, a->self_exe, NULL, NULL, argv, environ);
        if (rc != 0) { a->failed = 1; return NULL; }
        int st = 0;
        if (waitpid(pid, &st, 0) < 0 || !WIFEXITED(st) || WEXITSTATUS(st) != 0) {
            a->failed = 2;
            return NULL;
        }
    }
    a->ops = (uint64_t)a->iters;
    return NULL;
}

static double run_parallel(void *(*fn)(void *), int nthreads, int iters,
                           const char *dir, const char *shared_file, size_t shared_size,
                           const char *self_exe, uint64_t *total_ops, int *any_fail) {
    pthread_t *ths = calloc((size_t)nthreads, sizeof(pthread_t));
    WorkerArg *args = calloc((size_t)nthreads, sizeof(WorkerArg));
    volatile int stop_flag = 0;
    double t0 = now_sec();
    for (int i = 0; i < nthreads; i++) {
        args[i] = (WorkerArg){
            .tid = i, .nthreads = nthreads, .iters = iters,
            .dir = dir, .shared_file = shared_file, .shared_size = shared_size,
            .self_exe = self_exe, .stop_flag = &stop_flag,
        };
        pthread_create(&ths[i], NULL, fn, &args[i]);
    }
    uint64_t ops = 0;
    int fail = 0;
    for (int i = 0; i < nthreads; i++) {
        pthread_join(ths[i], NULL);
        ops += args[i].ops;
        if (args[i].failed) fail = args[i].failed;
    }
    double dt = now_sec() - t0;
    free(ths);
    free(args);
    *total_ops = ops;
    *any_fail = fail;
    return dt;
}

static double run_vfs_under_churn(int nreaders, int nwriters, int iters,
                                  const char *dir, const char *shared_file,
                                  uint64_t *read_ops, uint64_t *write_ops, int *any_fail) {
    int total = nreaders + nwriters;
    pthread_t *ths = calloc((size_t)total, sizeof(pthread_t));
    WorkerArg *args = calloc((size_t)total, sizeof(WorkerArg));
    volatile int stop_flag = 0;
    for (int i = 0; i < nwriters; i++) {
        args[nreaders + i] = (WorkerArg){
            .tid = i, .nthreads = nwriters, .dir = dir, .stop_flag = &stop_flag,
        };
        pthread_create(&ths[nreaders + i], NULL, w_vfs_churn_writer, &args[nreaders + i]);
    }
    double t0 = now_sec();
    for (int i = 0; i < nreaders; i++) {
        args[i] = (WorkerArg){
            .tid = i, .nthreads = nreaders, .iters = iters,
            .dir = dir, .shared_file = shared_file,
        };
        pthread_create(&ths[i], NULL, w_vfs_stat_reader, &args[i]);
    }
    uint64_t rops = 0, wops = 0;
    int fail = 0;
    for (int i = 0; i < nreaders; i++) {
        pthread_join(ths[i], NULL);
        rops += args[i].ops;
        if (args[i].failed) fail = args[i].failed;
    }
    double dt = now_sec() - t0;
    stop_flag = 1;
    for (int i = 0; i < nwriters; i++) {
        pthread_join(ths[nreaders + i], NULL);
        wops += args[nreaders + i].ops;
    }
    free(ths);
    free(args);
    *read_ops = rops;
    *write_ops = wops;
    *any_fail = fail;
    return dt;
}

int main(int argc, char **argv) {
    int nthreads = 16;
    const char *tmp_dir = "/tmp";
    const char *ext4_dir = NULL;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--noop") == 0) {
            return 0;
        } else if (strcmp(argv[i], "--threads") == 0 && i + 1 < argc) {
            nthreads = atoi(argv[++i]);
        } else if (strcmp(argv[i], "--tmp") == 0 && i + 1 < argc) {
            tmp_dir = argv[++i];
        } else if (strcmp(argv[i], "--ext4-dir") == 0 && i + 1 < argc) {
            ext4_dir = argv[++i];
        }
    }
    if (!ext4_dir) ext4_dir = tmp_dir;
    if (nthreads < 1) nthreads = 1;

    char work_tmp[256], work_ext4[256], shared_path[256];
    /* Ensure /tmp exists (even on minimal ext4 images where /native/linux/tmp isn't pre-created) */
    if (strcmp(tmp_dir, "/tmp") == 0) {
        (void)mkdir("/native", 0755);
        (void)mkdir("/native/linux", 0755);
        (void)mkdir("/native/linux/tmp", 0755);
        (void)mkdir("/tmp", 0755);
    }
    snprintf(work_tmp, sizeof(work_tmp), "%s/os_scale_tmp_%d", tmp_dir, (int)getpid());
    snprintf(work_ext4, sizeof(work_ext4), "%s/os_scale_ext4_%d", ext4_dir, (int)getpid());
    if (mkdir(work_tmp, 0755) != 0 && errno != EEXIST) { perror("mkdir work_tmp"); return 1; }
    if (mkdir(work_ext4, 0755) != 0 && errno != EEXIST) { perror("mkdir work_ext4"); return 1; }

    /* Create 16 MiB shared RO file */
    const size_t shared_size = 16 * 1024 * 1024;
    snprintf(shared_path, sizeof(shared_path), "%s/shared_16m.bin", work_ext4);
    {
        int fd = open(shared_path, O_CREAT | O_WRONLY | O_TRUNC, 0644);
        if (fd < 0) { perror("open shared"); return 1; }
        unsigned char *chunk = malloc(1024 * 1024);
        memset(chunk, 0x5a, 1024 * 1024);
        for (size_t done = 0; done < shared_size; done += 1024 * 1024) {
            if (write(fd, chunk, 1024 * 1024) != 1024 * 1024) { perror("write shared"); return 1; }
        }
        free(chunk);
        close(fd);
    }

    int fail = 0, total_fail = 0;
    uint64_t ops1 = 0, opsN = 0, wops = 0;
    double t1, tN;

    /* 1. Syscall getpid */
    t1 = run_parallel(w_syscall_getpid, 1, 200000, work_tmp, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_syscall_getpid, nthreads, 200000, work_tmp, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    double r1 = ops1 / t1, rN = opsN / tN;
    printf("BENCH syscall_getpid     1T=%9.0f ops/s  %2dT=%10.0f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    /* 2. VM mmap + #PF + mprotect + munmap */
    t1 = run_parallel(w_vm_cycle, 1, 100, work_tmp, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_vm_cycle, nthreads, 100, work_tmp, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    printf("BENCH vm_mmap_pf_prot    1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    /* 3. File mmap RO 16 MiB */
    t1 = run_parallel(w_file_mmap_ro, 1, 16, work_ext4, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_file_mmap_ro, nthreads, 16, work_ext4, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    printf("BENCH file_mmap_ro_16m   1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    /* 4. VFS stat (+ and ENOENT) under concurrent sibling churn */
    int nreaders = nthreads > 4 ? nthreads - 4 : 1;
    int nwriters = nthreads > 4 ? 4 : 1;
    t1 = run_vfs_under_churn(1, 0, 10000, work_ext4, shared_path, &ops1, &wops, &fail);
    total_fail |= fail;
    tN = run_vfs_under_churn(nreaders, nwriters, 10000, work_ext4, shared_path, &opsN, &wops, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    printf("BENCH vfs_stat_churn     1T=%9.0f ops/s  %2dR+%dW=%9.0f ops/s  scale=%5.2fx  churn=%llu  fail=%d\n",
           r1, nreaders, nwriters, rN, rN / r1, (unsigned long long)wops, fail);

    /* 5. /tmp scratch cycle */
    t1 = run_parallel(w_tmp_scratch, 1, 200, work_tmp, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_tmp_scratch, nthreads, 200, work_tmp, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    printf("BENCH tmp_scratch_4k     1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    /* 6. Pipe + poll / epoll round-trip latency */
    double poll_us = bench_pipe_poll(0, 2000, &fail);
    total_fail |= fail;
    double epoll_us = bench_pipe_poll(1, 2000, &fail);
    total_fail |= fail;
    printf("BENCH pipe_wakeup_rtt    poll=%7.2f us    epoll=%7.2f us              fail=%d\n",
           poll_us, epoll_us, fail);

    /* 7. posix_spawn + exec + exit */
    int spawn_t = nthreads > 8 ? 8 : nthreads;
    t1 = run_parallel(w_spawn_exec, 1, 8, work_tmp, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_spawn_exec, spawn_t, 8, work_tmp, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    printf("BENCH spawn_exec_exit    1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, spawn_t, rN, rN / r1, fail);

    unlink(shared_path);
    rmdir(work_ext4);
    rmdir(work_tmp);

    printf("OS_SCALE_BENCH_%s\n", total_fail == 0 ? "PASS" : "FAIL");
    return total_fail == 0 ? 0 : 1;
}
