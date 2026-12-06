#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

static uint64_t now_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000ULL + (uint64_t)(ts.tv_nsec / 1000);
}

static void fill_pattern(uint8_t *buf, size_t len, uint64_t seed) {
    uint64_t x = seed ^ 0x9E3779B97F4A7C15ULL;
    for (size_t i = 0; i + 8 <= len; i += 8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        memcpy(buf + i, &x, 8);
    }
}

static int create_sized_file(const char *path, size_t total, uint64_t seed) {
    int fd = open(path, O_CREAT | O_TRUNC | O_RDWR, 0644);
    if (fd < 0) return -1;
    uint8_t *buf = malloc(256 * 1024);
    fill_pattern(buf, 256 * 1024, seed);
    size_t off = 0;
    while (off < total) {
        size_t want = total - off;
        if (want > 256 * 1024) want = 256 * 1024;
        ssize_t n = pwrite(fd, buf, want, (off_t)off);
        if (n != (ssize_t)want) { free(buf); close(fd); return -1; }
        off += (size_t)n;
    }
    fdatasync(fd);
    free(buf);
    close(fd);
    return 0;
}

static void drop_file_cache(const char *path) {
    int fd = open(path, O_RDONLY);
    if (fd >= 0) {
        posix_fadvise(fd, 0, 0, POSIX_FADV_DONTNEED);
        close(fd);
    }
}

static void report(const char *name, uint64_t bytes, uint64_t ops, uint64_t elapsed_us, int ok) {
    uint64_t us = elapsed_us ? elapsed_us : 1;
    double mbps = ((double)bytes / (1024.0 * 1024.0)) / ((double)us / 1000000.0);
    uint64_t ops_s = (ops * 1000000ULL) / us;
    printf("Linux: ext4-stress case=%s ok=%s bytes=%llu ops=%llu elapsed_us=%llu mbps=%.1f ops_s=%llu\n",
           name, ok ? "true" : "false",
           (unsigned long long)bytes, (unsigned long long)ops,
           (unsigned long long)elapsed_us, mbps, (unsigned long long)ops_s);
    fflush(stdout);
}

typedef struct {
    int wid;
    const char *base;
    const char *path;
    size_t size;
    size_t blk;
    uint64_t ops;
    uint64_t bytes;
    int ok;
    pthread_barrier_t *bar;
} WorkerArg;

static void *fn_seq_read(void *arg) {
    WorkerArg *a = (WorkerArg *)arg;
    pthread_barrier_wait(a->bar);
    int fd = open(a->path, O_RDONLY);
    if (fd < 0) { a->ok = 0; return NULL; }
    uint8_t *buf = malloc(a->blk);
    size_t off = 0;
    uint64_t ops = 0;
    while (off < a->size) {
        ssize_t n = pread(fd, buf, a->blk, (off_t)off);
        if (n <= 0) { free(buf); close(fd); a->ok = 0; return NULL; }
        off += (size_t)n;
        ops++;
    }
    free(buf);
    close(fd);
    a->bytes = off;
    a->ops = ops;
    a->ok = (off == a->size);
    return NULL;
}

static void *fn_rand_read_4k(void *arg) {
    WorkerArg *a = (WorkerArg *)arg;
    pthread_barrier_wait(a->bar);
    int fd = open(a->path, O_RDONLY);
    if (fd < 0) { a->ok = 0; return NULL; }
    uint8_t buf[4096];
    uint64_t pages = a->size / 4096;
    uint64_t x = 0x123456789abcdef0ULL ^ ((uint64_t)(a->wid + 1) * 0x9e3779b97f4a7c15ULL);
    for (uint64_t i = 0; i < 50000; i++) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        off_t off = (off_t)((x % pages) * 4096);
        if (pread(fd, buf, 4096, off) != 4096) { close(fd); a->ok = 0; return NULL; }
    }
    close(fd);
    a->ops = 50000;
    a->bytes = 50000ULL * 4096ULL;
    a->ok = 1;
    return NULL;
}

static void *fn_seq_write_sync(void *arg) {
    WorkerArg *a = (WorkerArg *)arg;
    pthread_barrier_wait(a->bar);
    char p[512];
    snprintf(p, sizeof(p), "%s/write_4t_%d.bin", a->base, a->wid);
    int fd = open(p, O_CREAT | O_TRUNC | O_RDWR, 0644);
    if (fd < 0) { a->ok = 0; return NULL; }
    uint8_t *buf = malloc(65536);
    fill_pattern(buf, 65536, 0x5000ULL + (uint64_t)a->wid);
    size_t off = 0;
    uint64_t ops = 0;
    while (off < a->size) {
        if (pwrite(fd, buf, 65536, (off_t)off) != 65536) { free(buf); close(fd); a->ok = 0; return NULL; }
        off += 65536;
        ops++;
    }
    int r = fdatasync(fd);
    free(buf);
    close(fd);
    a->bytes = off;
    a->ops = ops;
    a->ok = (r == 0);
    return NULL;
}

static void *fn_mixed_rw(void *arg) {
    WorkerArg *a = (WorkerArg *)arg;
    pthread_barrier_wait(a->bar);
    if (a->wid < 4) {
        int fd = open(a->path, O_RDONLY);
        if (fd < 0) { a->ok = 0; return NULL; }
        uint8_t *buf = malloc(8192);
        size_t off = 0;
        uint64_t ops = 0;
        while (off < a->size) {
            ssize_t n = pread(fd, buf, 8192, (off_t)off);
            if (n <= 0) { free(buf); close(fd); a->ok = 0; return NULL; }
            off += (size_t)n;
            ops++;
        }
        free(buf);
        close(fd);
        a->bytes = off;
        a->ops = ops;
        a->ok = (off == a->size);
    } else {
        char p[512];
        snprintf(p, sizeof(p), "%s/mixed_w_%d.bin", a->base, a->wid);
        int fd = open(p, O_CREAT | O_TRUNC | O_RDWR, 0644);
        if (fd < 0) { a->ok = 0; return NULL; }
        uint8_t *buf = malloc(65536);
        fill_pattern(buf, 65536, 0x6000ULL + (uint64_t)a->wid);
        size_t w_each = 32 * 1024 * 1024;
        size_t off = 0;
        uint64_t ops = 0;
        while (off < w_each) {
            if (pwrite(fd, buf, 65536, (off_t)off) != 65536) { free(buf); close(fd); a->ok = 0; return NULL; }
            off += 65536;
            ops++;
            if (off % (8 * 1024 * 1024) == 0 && fdatasync(fd) != 0) { free(buf); close(fd); a->ok = 0; return NULL; }
        }
        free(buf);
        close(fd);
        a->bytes = off;
        a->ops = ops;
        a->ok = 1;
    }
    return NULL;
}

static void *fn_meta_par(void *arg) {
    WorkerArg *a = (WorkerArg *)arg;
    pthread_barrier_wait(a->bar);
    char fp[512];
    uint8_t buf[512];
    uint64_t ops = 0;
    for (int d = 0; d < 10; d++) {
        for (int i = 0; i < 100; i++) {
            snprintf(fp, sizeof(fp), "%s/d%d/f%d.dat", a->base, d, i);
            struct stat st;
            if (stat(fp, &st) != 0 || st.st_size != 512) { a->ok = 0; return NULL; }
            ops++;
            int fd = open(fp, O_RDONLY);
            if (fd < 0) { a->ok = 0; return NULL; }
            if (pread(fd, buf, 512, 0) != 512 || buf[0] != 0xA5) { close(fd); a->ok = 0; return NULL; }
            close(fd);
            ops++;
        }
    }
    a->ops = ops;
    a->ok = 1;
    return NULL;
}

int main(int argc, char **argv) {
    const char *base = (argc > 1) ? argv[1] : "/tmp/_ext4_stress";
    mkdir(base, 0755);
    char big_path[512];
    snprintf(big_path, sizeof(big_path), "%s/big128.bin", base);
    size_t big_size = 128 * 1024 * 1024;
    size_t p4_size = 64 * 1024 * 1024;
    char p4_paths[4][512];

    if (create_sized_file(big_path, big_size, 0x1111) != 0) { perror("big128"); return 1; }
    for (int i = 0; i < 4; i++) {
        snprintf(p4_paths[i], sizeof(p4_paths[i]), "%s/part_%d.bin", base, i);
        if (create_sized_file(p4_paths[i], p4_size, 0x2000 + i) != 0) { perror("part"); return 1; }
    }

    // 1. seq_read_1t_8k_cold
    drop_file_cache(big_path);
    {
        uint64_t t0 = now_us();
        int fd = open(big_path, O_RDONLY);
        uint8_t buf[8192];
        size_t off = 0; uint64_t ops = 0;
        while (off < big_size) {
            ssize_t n = pread(fd, buf, 8192, (off_t)off);
            if (n <= 0) break;
            off += (size_t)n; ops++;
        }
        close(fd);
        report("seq_read_1t_8k_cold", big_size, ops, now_us() - t0, off == big_size);
    }

    // 2. seq_read_1t_8k_warm
    {
        uint64_t t0 = now_us();
        int fd = open(big_path, O_RDONLY);
        uint8_t buf[8192];
        size_t off = 0; uint64_t ops = 0;
        while (off < big_size) {
            ssize_t n = pread(fd, buf, 8192, (off_t)off);
            if (n <= 0) break;
            off += (size_t)n; ops++;
        }
        close(fd);
        report("seq_read_1t_8k_warm", big_size, ops, now_us() - t0, off == big_size);
    }

    // 3. seq_read_8t_8k_warm
    {
        pthread_t th[8]; WorkerArg a[8]; pthread_barrier_t bar;
        pthread_barrier_init(&bar, NULL, 8);
        uint64_t t0 = now_us();
        for (int i = 0; i < 8; i++) {
            a[i] = (WorkerArg){ i, base, big_path, big_size, 8192, 0, 0, 0, &bar };
            pthread_create(&th[i], NULL, fn_seq_read, &a[i]);
        }
        int ok = 1; uint64_t ops = 0;
        for (int i = 0; i < 8; i++) { pthread_join(th[i], NULL); ok &= a[i].ok; ops += a[i].ops; }
        pthread_barrier_destroy(&bar);
        report("seq_read_8t_8k_warm", (uint64_t)big_size * 8, ops, now_us() - t0, ok);
    }

    // 4. seq_read_1t_1m_cold
    drop_file_cache(big_path);
    {
        uint64_t t0 = now_us();
        int fd = open(big_path, O_RDONLY);
        uint8_t *buf = malloc(1024 * 1024);
        size_t off = 0; uint64_t ops = 0;
        while (off < big_size) {
            ssize_t n = pread(fd, buf, 1024 * 1024, (off_t)off);
            if (n <= 0) break;
            off += (size_t)n; ops++;
        }
        free(buf); close(fd);
        report("seq_read_1t_1m_cold", big_size, ops, now_us() - t0, off == big_size);
    }

    // 5. seq_read_4t_1m_cold
    for (int i = 0; i < 4; i++) drop_file_cache(p4_paths[i]);
    {
        pthread_t th[4]; WorkerArg a[4]; pthread_barrier_t bar;
        pthread_barrier_init(&bar, NULL, 4);
        uint64_t t0 = now_us();
        for (int i = 0; i < 4; i++) {
            a[i] = (WorkerArg){ i, base, p4_paths[i], p4_size, 1024 * 1024, 0, 0, 0, &bar };
            pthread_create(&th[i], NULL, fn_seq_read, &a[i]);
        }
        int ok = 1; uint64_t ops = 0;
        for (int i = 0; i < 4; i++) { pthread_join(th[i], NULL); ok &= a[i].ok; ops += a[i].ops; }
        pthread_barrier_destroy(&bar);
        report("seq_read_4t_1m_cold", (uint64_t)p4_size * 4, ops, now_us() - t0, ok);
    }

    // Warm big_path
    {
        int fd = open(big_path, O_RDONLY);
        uint8_t buf[65536];
        size_t off = 0;
        while (off < big_size) { ssize_t n = pread(fd, buf, 65536, (off_t)off); if (n <= 0) break; off += (size_t)n; }
        close(fd);
    }

    // 6. rand_read_1t_4k_warm
    {
        uint64_t t0 = now_us();
        int fd = open(big_path, O_RDONLY);
        uint8_t buf[4096];
        uint64_t pages = big_size / 4096;
        uint64_t x = 0x123456789abcdef0ULL;
        int ok = 1;
        for (uint64_t i = 0; i < 50000; i++) {
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            if (pread(fd, buf, 4096, (off_t)((x % pages) * 4096)) != 4096) { ok = 0; break; }
        }
        close(fd);
        report("rand_read_1t_4k_warm", 50000ULL * 4096ULL, 50000, now_us() - t0, ok);
    }

    // 7. rand_read_8t_4k_warm
    {
        pthread_t th[8]; WorkerArg a[8]; pthread_barrier_t bar;
        pthread_barrier_init(&bar, NULL, 8);
        uint64_t t0 = now_us();
        for (int i = 0; i < 8; i++) {
            a[i] = (WorkerArg){ i, base, big_path, big_size, 4096, 0, 0, 0, &bar };
            pthread_create(&th[i], NULL, fn_rand_read_4k, &a[i]);
        }
        int ok = 1; uint64_t ops = 0;
        for (int i = 0; i < 8; i++) { pthread_join(th[i], NULL); ok &= a[i].ok; ops += a[i].ops; }
        pthread_barrier_destroy(&bar);
        report("rand_read_8t_4k_warm", ops * 4096ULL, ops, now_us() - t0, ok);
    }

    // 8. seq_write_1t_64k_buf
    char w1[512]; snprintf(w1, sizeof(w1), "%s/write_1t_buf.bin", base);
    size_t w_size = 64 * 1024 * 1024;
    {
        uint8_t *buf = malloc(65536); fill_pattern(buf, 65536, 0x3333);
        uint64_t t0 = now_us();
        int fd = open(w1, O_CREAT | O_TRUNC | O_RDWR, 0644);
        size_t off = 0; uint64_t ops = 0; int ok = 1;
        while (off < w_size) {
            if (pwrite(fd, buf, 65536, (off_t)off) != 65536) { ok = 0; break; }
            off += 65536; ops++;
        }
        close(fd); free(buf);
        report("seq_write_1t_64k_buf", w_size, ops, now_us() - t0, ok);
    }

    // 9. seq_write_1t_64k_sync
    char w2[512]; snprintf(w2, sizeof(w2), "%s/write_1t_sync.bin", base);
    {
        uint8_t *buf = malloc(65536); fill_pattern(buf, 65536, 0x4444);
        uint64_t t0 = now_us();
        int fd = open(w2, O_CREAT | O_TRUNC | O_RDWR, 0644);
        size_t off = 0; uint64_t ops = 0; int ok = 1;
        while (off < w_size) {
            if (pwrite(fd, buf, 65536, (off_t)off) != 65536) { ok = 0; break; }
            off += 65536; ops++;
        }
        if (ok && fdatasync(fd) != 0) ok = 0;
        close(fd); free(buf);
        report("seq_write_1t_64k_sync", w_size, ops, now_us() - t0, ok);
    }

    // 10. seq_write_4t_64k_sync
    {
        pthread_t th[4]; WorkerArg a[4]; pthread_barrier_t bar;
        pthread_barrier_init(&bar, NULL, 4);
        uint64_t t0 = now_us();
        for (int i = 0; i < 4; i++) {
            a[i] = (WorkerArg){ i, base, NULL, 32 * 1024 * 1024, 65536, 0, 0, 0, &bar };
            pthread_create(&th[i], NULL, fn_seq_write_sync, &a[i]);
        }
        int ok = 1; uint64_t ops = 0, bytes = 0;
        for (int i = 0; i < 4; i++) { pthread_join(th[i], NULL); ok &= a[i].ok; ops += a[i].ops; bytes += a[i].bytes; }
        pthread_barrier_destroy(&bar);
        report("seq_write_4t_64k_sync", bytes, ops, now_us() - t0, ok);
    }

    // 11. mixed_rw_4r2w
    for (int i = 0; i < 4; i++) drop_file_cache(p4_paths[i]);
    {
        pthread_t th[6]; WorkerArg a[6]; pthread_barrier_t bar;
        pthread_barrier_init(&bar, NULL, 6);
        uint64_t t0 = now_us();
        for (int i = 0; i < 6; i++) {
            a[i] = (WorkerArg){ i, base, i < 4 ? p4_paths[i] : NULL, p4_size, 8192, 0, 0, 0, &bar };
            pthread_create(&th[i], NULL, fn_mixed_rw, &a[i]);
        }
        int ok = 1; uint64_t ops = 0, bytes = 0;
        for (int i = 0; i < 6; i++) { pthread_join(th[i], NULL); ok &= a[i].ok; ops += a[i].ops; bytes += a[i].bytes; }
        pthread_barrier_destroy(&bar);
        report("mixed_rw_4r2w", bytes, ops, now_us() - t0, ok);
    }

    // 12. meta_dir_storm
    {
        uint8_t payload[512]; memset(payload, 0xA5, sizeof(payload));
        uint64_t t0 = now_us();
        int ok = 1; uint64_t ops = 0;
        char dp[512], fp[512];
        for (int d = 0; d < 10; d++) {
            snprintf(dp, sizeof(dp), "%s/d%d", base, d);
            if (mkdir(dp, 0755) != 0 && errno != EEXIST) ok = 0;
            for (int i = 0; i < 100; i++) {
                snprintf(fp, sizeof(fp), "%s/f%d.dat", dp, i);
                int fd = open(fp, O_CREAT | O_TRUNC | O_RDWR, 0644);
                if (fd < 0 || pwrite(fd, payload, 512, 0) != 512) ok = 0;
                if (fd >= 0) close(fd);
                ops++;
            }
        }
        for (int d = 0; d < 10; d++) {
            snprintf(dp, sizeof(dp), "%s/d%d", base, d);
            DIR *dir = opendir(dp);
            if (!dir) { ok = 0; continue; }
            int cnt = 0;
            while (readdir(dir)) cnt++;
            closedir(dir);
            if (cnt < 100) ok = 0;
            ops += (uint64_t)cnt;
        }
        pthread_t th[4]; WorkerArg a[4]; pthread_barrier_t bar;
        pthread_barrier_init(&bar, NULL, 4);
        for (int i = 0; i < 4; i++) {
            a[i] = (WorkerArg){ i, base, NULL, 0, 0, 0, 0, 0, &bar };
            pthread_create(&th[i], NULL, fn_meta_par, &a[i]);
        }
        for (int i = 0; i < 4; i++) { pthread_join(th[i], NULL); ok &= a[i].ok; ops += a[i].ops; }
        pthread_barrier_destroy(&bar);
        for (int d = 0; d < 10; d++) {
            snprintf(dp, sizeof(dp), "%s/d%d", base, d);
            for (int i = 0; i < 100; i++) {
                snprintf(fp, sizeof(fp), "%s/f%d.dat", dp, i);
                unlink(fp);
                ops++;
            }
            rmdir(dp);
        }
        report("meta_dir_storm", 10 * 100 * 512, ops, now_us() - t0, ok);
    }

    // Cleanup
    unlink(big_path);
    for (int i = 0; i < 4; i++) unlink(p4_paths[i]);
    unlink(w1); unlink(w2);
    char tmp[512];
    for (int i = 0; i < 4; i++) { snprintf(tmp, sizeof(tmp), "%s/write_4t_%d.bin", base, i); unlink(tmp); }
    for (int i = 4; i < 6; i++) { snprintf(tmp, sizeof(tmp), "%s/mixed_w_%d.bin", base, i); unlink(tmp); }
    rmdir(base);
    return 0;
}
