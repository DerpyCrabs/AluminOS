/*
 * AluminOS 10-Primitive Scalability Oracle (COMMUTER / Will-It-Scale style)
 * Measures 1-thread vs N-thread throughput and latency across all ten
 * core OS invariants defined in docs/performance-invariants.md.
 *
 * Build: gcc -O2 -pthread -static os_scale_bench.c -o os_scale_bench
 * Run:   ./os_scale_bench [--threads 16] [--tmp /tmp] [--ext4-dir /tmp] [--gate-mind]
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

/* 8. Shared ELF ET_DYN (.so) loader cycle (simulates ld.so mapping libLLVM/librustc_driver):
 *    mmap(32M RO) -> MAP_FIXED(.text 24M RX) -> MAP_FIXED(.rodata 4M RO)
 *    -> MAP_FIXED(.data 2M RW + private write verification) -> mprotect(RELRO) -> munmap */
static void *w_elf_so_load(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    const size_t total_len = a->shared_size; /* 32 MiB */
    const size_t text_off  = 2 * 1024 * 1024;
    const size_t text_len  = 24 * 1024 * 1024;
    const size_t ro_off    = 26 * 1024 * 1024;
    const size_t ro_len    = 4 * 1024 * 1024;
    const size_t data_off  = 30 * 1024 * 1024;
    const size_t data_len  = 2 * 1024 * 1024;
    uint64_t acc = 0;
    for (int i = 0; i < a->iters; i++) {
        int fd = open(a->shared_file, O_RDONLY);
        if (fd < 0) { a->failed = 1; break; }
        unsigned char *base = (unsigned char *)mmap(NULL, total_len, PROT_READ, MAP_PRIVATE, fd, 0);
        if (base == MAP_FAILED) { close(fd); a->failed = 2; break; }
        void *t = mmap(base + text_off, text_len, PROT_READ | PROT_EXEC, MAP_PRIVATE | MAP_FIXED, fd, (off_t)text_off);
        if (t == MAP_FAILED) { munmap(base, total_len); close(fd); a->failed = 3; break; }
        void *r = mmap(base + ro_off, ro_len, PROT_READ, MAP_PRIVATE | MAP_FIXED, fd, (off_t)ro_off);
        if (r == MAP_FAILED) { munmap(base, total_len); close(fd); a->failed = 4; break; }
        void *d = mmap(base + data_off, data_len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_FIXED, fd, (off_t)data_off);
        if (d == MAP_FAILED) { munmap(base, total_len); close(fd); a->failed = 5; break; }

        /* Verify immutable ELF header, .text, .rodata across 2 MiB boundaries */
        if (base[0] != 0x7f || base[1] != 'E' || base[text_off + 4096] != 0x90 || base[ro_off + 4096] != 0xA5) {
            munmap(base, total_len); close(fd); a->failed = 6; break;
        }
        for (size_t off = text_off; off < ro_off + ro_len; off += 2 * 1024 * 1024) {
            acc += base[off];
        }
        /* Verify private writable .data isolation across concurrent threads */
        unsigned char tag = (unsigned char)((a->tid * 37 + i) & 0xFF);
        if (tag == 0x3C) tag = 0x3D;
        base[data_off] = tag;
        base[data_off + 4096] = (unsigned char)(tag ^ 0xFF);
        if (base[data_off] != tag || base[data_off + 4096] != (unsigned char)(tag ^ 0xFF)) {
            munmap(base, total_len); close(fd); a->failed = 7; break;
        }
        /* Simulate RELRO mprotect on first page of .data */
        if (mprotect(base + data_off, 4096, PROT_READ) != 0) {
            munmap(base, total_len); close(fd); a->failed = 8; break;
        }
        if (munmap(base, total_len) != 0) { close(fd); a->failed = 9; break; }
        close(fd);
    }
    a->ops = (uint64_t)a->iters + (acc & 0);
    return NULL;
}

/* 9. jemalloc-style lazy mmap + partial dirty + MADV_DONTNEED + MAP_FIXED|ANON commit/decommit */
static void *w_madvise_dontneed(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    if (a->tid == 0) {
        int ofd = open("/proc/sys/vm/overcommit_memory", O_RDONLY);
        char obuf[8] = {0};
        if (ofd < 0 || read(ofd, obuf, sizeof(obuf) - 1) <= 0 || (obuf[0] != '0' && obuf[0] != '1')) {
            if (ofd >= 0) close(ofd);
            a->failed = 10;
            return NULL;
        }
        close(ofd);
    }
    const size_t arena_sz = 32 * 1024 * 1024;
    const size_t dirty_sz = 64 * 1024;
    const size_t untouched_off = 8 * 1024 * 1024;
    const size_t untouched_sz = 16 * 1024 * 1024;
    unsigned char *m = (unsigned char *)mmap(NULL, arena_sz, PROT_NONE,
                                             MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (m == MAP_FAILED) { a->failed = 1; return NULL; }
    /* Verify MAP_FIXED|MAP_ANON over PROT_NONE stays lazy (jemalloc pages_commit pattern) */
    if (mmap(m, arena_sz, PROT_READ | PROT_WRITE,
             MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0) != m) {
        munmap(m, arena_sz); a->failed = 6; return NULL;
    }
    for (int i = 0; i < a->iters; i++) {
        for (size_t off = 0; off < dirty_sz; off += 4096) {
            m[off] = (unsigned char)((i + off) | 1);
        }
        if (madvise(m, dirty_sz, MADV_DONTNEED) != 0) { a->failed = 2; break; }
        if (madvise(m + untouched_off, untouched_sz, MADV_DONTNEED) != 0) { a->failed = 3; break; }
        /* Semantic check: MADV_DONTNEED on anon pages must yield zero pages */
        if (m[0] != 0 || m[dirty_sz - 4096] != 0) { a->failed = 4; break; }
    }
    if (munmap(m, arena_sz) != 0) a->failed = 5;
    a->ops = (uint64_t)a->iters * 2;
    return NULL;
}

/* 10. Small ext4 source-file tree read (stat + open + read 4 KiB + close) simulating rustc expand_crate */
#define SMALL_FILE_COUNT 128
static void *w_ext4_small_read(void *p) {
    WorkerArg *a = (WorkerArg *)p;
    char path[256];
    unsigned char buf[4096];
    struct stat st;
    uint64_t sum = 0;
    for (int i = 0; i < a->iters; i++) {
        int idx = (i + a->tid * 17) & (SMALL_FILE_COUNT - 1);
        snprintf(path, sizeof(path), "%s/src_%03d.rs", a->dir, idx);
        if (stat(path, &st) != 0 || st.st_size != 4096) { a->failed = 1; break; }
        int fd = open(path, O_RDONLY);
        if (fd < 0) { a->failed = 2; break; }
        ssize_t n = read(fd, buf, sizeof(buf));
        close(fd);
        if (n != 4096) { a->failed = 3; break; }
        sum += buf[0] + buf[4095];
    }
    a->ops = (uint64_t)a->iters + (sum == 0xffffffffULL ? 1 : 0);
    return NULL;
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
    int gate_mind = 0;
    const char *tmp_dir = "/tmp";
    const char *ext4_dir = NULL;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--noop") == 0) {
            return 0;
        } else if (strcmp(argv[i], "--gate-mind") == 0) {
            gate_mind = 1;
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

    char work_tmp[256], work_ext4[256], shared_path[256], elf_so_path[256];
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

    /* Create 16 MiB shared RO data file */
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

    /* Create 32 MiB ELF ET_DYN (.so) file simulating libLLVM/librustc_driver layout */
    const size_t elf_so_size = 32 * 1024 * 1024;
    snprintf(elf_so_path, sizeof(elf_so_path), "%s/fake_driver_32m.so", work_ext4);
    {
        int fd = open(elf_so_path, O_CREAT | O_WRONLY | O_TRUNC, 0755);
        if (fd < 0) { perror("open elf_so"); return 1; }
        unsigned char *chunk = malloc(1024 * 1024);
        for (size_t mb = 0; mb < 32; mb++) {
            if (mb == 0) {
                memset(chunk, 0, 1024 * 1024);
                chunk[0] = 0x7f; chunk[1] = 'E'; chunk[2] = 'L'; chunk[3] = 'F';
                chunk[4] = 2; chunk[5] = 1; chunk[6] = 1; /* ELF64 LE v1 */
                chunk[16] = 3; chunk[17] = 0;            /* e_type = ET_DYN (3) */
                chunk[18] = 62; chunk[19] = 0;           /* e_machine = EM_X86_64 */
            } else if (mb >= 2 && mb < 26) {
                memset(chunk, 0x90, 1024 * 1024);        /* .text */
            } else if (mb >= 26 && mb < 30) {
                memset(chunk, 0xA5, 1024 * 1024);        /* .rodata */
            } else {
                memset(chunk, 0x3C, 1024 * 1024);        /* .data */
            }
            if (write(fd, chunk, 1024 * 1024) != 1024 * 1024) { perror("write elf_so"); return 1; }
        }
        free(chunk);
        close(fd);
    }

    /* Create 128 x 4 KiB small ext4 source files for oracle #10 */
    {
        char spath[256];
        unsigned char sbuf[4096];
        memset(sbuf, 'a', sizeof(sbuf));
        for (int i = 0; i < SMALL_FILE_COUNT; i++) {
            snprintf(spath, sizeof(spath), "%s/src_%03d.rs", work_ext4, i);
            sbuf[0] = (unsigned char)('a' + (i % 26));
            int fd = open(spath, O_CREAT | O_WRONLY | O_TRUNC, 0644);
            if (fd < 0) { perror("open small_src"); return 1; }
            if (write(fd, sbuf, sizeof(sbuf)) != (ssize_t)sizeof(sbuf)) { perror("write small_src"); close(fd); return 1; }
            close(fd);
        }
    }

    int fail = 0, total_fail = 0;
    uint64_t ops1 = 0, opsN = 0, wops = 0;
    double t1, tN;
    double m_getpid = 0, m_vm = 0, m_mmap_ro = 0, m_vfs = 0, m_tmp = 0, m_spawn = 0, m_elf_so = 0;
    double m_madvise = 0, m_small_read = 0;

    /* 1. Syscall getpid */
    t1 = run_parallel(w_syscall_getpid, 1, 200000, work_tmp, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_syscall_getpid, nthreads, 200000, work_tmp, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    double r1 = ops1 / t1, rN = opsN / tN;
    m_getpid = rN;
    printf("BENCH syscall_getpid     1T=%9.0f ops/s  %2dT=%10.0f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    /* 2. VM mmap + #PF + mprotect + munmap */
    t1 = run_parallel(w_vm_cycle, 1, 100, work_tmp, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_vm_cycle, nthreads, 100, work_tmp, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    m_vm = rN;
    printf("BENCH vm_mmap_pf_prot    1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    /* 3. File mmap RO 16 MiB */
    t1 = run_parallel(w_file_mmap_ro, 1, 16, work_ext4, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_file_mmap_ro, nthreads, 16, work_ext4, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    m_mmap_ro = rN;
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
    m_vfs = rN;
    printf("BENCH vfs_stat_churn     1T=%9.0f ops/s  %2dR+%dW=%9.0f ops/s  scale=%5.2fx  churn=%llu  fail=%d\n",
           r1, nreaders, nwriters, rN, rN / r1, (unsigned long long)wops, fail);

    /* 5. /tmp scratch cycle */
    t1 = run_parallel(w_tmp_scratch, 1, 200, work_tmp, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_tmp_scratch, nthreads, 200, work_tmp, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    m_tmp = rN;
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
    m_spawn = rN;
    printf("BENCH spawn_exec_exit    1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, spawn_t, rN, rN / r1, fail);

    /* 8. Shared ELF ET_DYN (.so) 32 MiB loader cycle (ld.so simulation) */
    t1 = run_parallel(w_elf_so_load, 1, 8, work_ext4, elf_so_path, elf_so_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_elf_so_load, nthreads, 8, work_ext4, elf_so_path, elf_so_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    m_elf_so = rN;
    printf("BENCH elf_so_load_32m    1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    /* 9. jemalloc-style MADV_DONTNEED on dirty + untouched lazy anon spans */
    t1 = run_parallel(w_madvise_dontneed, 1, 200, work_tmp, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_madvise_dontneed, nthreads, 200, work_tmp, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    m_madvise = rN;
    printf("BENCH madvise_dontneed   1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    /* 10. Small ext4 source-file tree read (stat + open + read 4K + close) */
    t1 = run_parallel(w_ext4_small_read, 1, 2000, work_ext4, shared_path, shared_size, argv[0], &ops1, &fail);
    total_fail |= fail;
    tN = run_parallel(w_ext4_small_read, nthreads, 2000, work_ext4, shared_path, shared_size, argv[0], &opsN, &fail);
    total_fail |= fail;
    r1 = ops1 / t1; rN = opsN / tN;
    m_small_read = rN;
    printf("BENCH ext4_small_read    1T=%9.1f ops/s  %2dT=%10.1f ops/s  scale=%5.2fx  fail=%d\n",
           r1, nthreads, rN, rN / r1, fail);

    if (gate_mind) {
        int gfail = 0;
        if (m_getpid     < 97000000.0) { printf("GATE_FAIL syscall_getpid %.0f < 97000000\n", m_getpid); gfail = 1; }
        if (m_vm         <     8390.0) { printf("GATE_FAIL vm_mmap_pf_prot %.1f < 8390\n", m_vm); gfail = 1; }
        if (m_mmap_ro    <     8340.0) { printf("GATE_FAIL file_mmap_ro_16m %.1f < 8340\n", m_mmap_ro); gfail = 1; }
        if (m_vfs        <  4960000.0) { printf("GATE_FAIL vfs_stat_churn %.0f < 4960000\n", m_vfs); gfail = 1; }
        if (m_tmp        <   190000.0) { printf("GATE_FAIL tmp_scratch_4k %.1f < 190000\n", m_tmp); gfail = 1; }
        if (poll_us      >        6.0) { printf("GATE_FAIL pipe_wakeup_rtt poll %.2f > 6.0 us\n", poll_us); gfail = 1; }
        if (epoll_us     >        8.5) { printf("GATE_FAIL pipe_wakeup_rtt epoll %.2f > 8.5 us\n", epoll_us); gfail = 1; }
        if (m_spawn      <    17100.0) { printf("GATE_FAIL spawn_exec_exit %.1f < 17100\n", m_spawn); gfail = 1; }
        if (m_elf_so     <    22580.0) { printf("GATE_FAIL elf_so_load_32m %.1f < 22580\n", m_elf_so); gfail = 1; }
        if (m_madvise    <   317600.0) { printf("GATE_FAIL madvise_dontneed %.1f < 317600\n", m_madvise); gfail = 1; }
        if (m_small_read <  2112000.0) { printf("GATE_FAIL ext4_small_read %.1f < 2112000\n", m_small_read); gfail = 1; }
        total_fail |= gfail;
    }

    for (int i = 0; i < SMALL_FILE_COUNT; i++) {
        char spath[256];
        snprintf(spath, sizeof(spath), "%s/src_%03d.rs", work_ext4, i);
        unlink(spath);
    }
    unlink(elf_so_path);
    unlink(shared_path);
    rmdir(work_ext4);
    rmdir(work_tmp);

    printf("OS_SCALE_BENCH_%s\n", total_fail == 0 ? "PASS" : "FAIL");
    return total_fail == 0 ? 0 : 1;
}
