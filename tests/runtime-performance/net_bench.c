#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static void put_be64(uint8_t *p, uint64_t v) {
    for (int i = 7; i >= 0; --i) {
        p[i] = (uint8_t)(v & 0xff);
        v >>= 8;
    }
}

static uint64_t get_be64(const uint8_t *p) {
    uint64_t v = 0;
    for (int i = 0; i < 8; ++i) {
        v = (v << 8) | p[i];
    }
    return v;
}

static int read_exact(int fd, void *buf, size_t len) {
    uint8_t *p = (uint8_t *)buf;
    size_t got = 0;
    while (got < len) {
        ssize_t n = recv(fd, p + got, len - got, 0);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (n == 0) return -1;
        got += (size_t)n;
    }
    return 0;
}

static int write_exact(int fd, const void *buf, size_t len) {
    const uint8_t *p = (const uint8_t *)buf;
    size_t sent = 0;
    while (sent < len) {
        ssize_t n = send(fd, p + sent, len - sent, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (n == 0) return -1;
        sent += (size_t)n;
    }
    return 0;
}

static void tune_socket(int fd) {
    int one = 1;
    (void)setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
    int buf = 4 * 1024 * 1024;
    (void)setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &buf, sizeof(buf));
    (void)setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &buf, sizeof(buf));
}

struct server_conn {
    int fd;
};

static void *server_worker(void *arg) {
    struct server_conn *sc = (struct server_conn *)arg;
    int fd = sc->fd;
    free(sc);
    tune_socket(fd);

    uint8_t hdr[16];
    if (read_exact(fd, hdr, sizeof(hdr)) != 0 || memcmp(hdr, "NB01", 4) != 0) {
        close(fd);
        return NULL;
    }
    uint8_t mode = hdr[4];
    uint64_t total = get_be64(hdr + 8);
    size_t chunk = 256 * 1024;
    uint8_t *buf = (uint8_t *)malloc(chunk);
    if (!buf) {
        close(fd);
        return NULL;
    }

    if (mode == 0) {
        /* Server sends `total` bytes to client (client RX / download). */
        for (size_t i = 0; i < chunk; ++i) buf[i] = (uint8_t)(i * 31 + 7);
        uint64_t left = total;
        while (left > 0) {
            size_t n = left < chunk ? (size_t)left : chunk;
            if (write_exact(fd, buf, n) != 0) break;
            left -= n;
        }
    } else if (mode == 1) {
        /* Server receives `total` bytes from client (client TX / upload). */
        uint64_t got = 0;
        while (got < total) {
            size_t want = (total - got) < chunk ? (size_t)(total - got) : chunk;
            ssize_t n = recv(fd, buf, want, 0);
            if (n < 0) {
                if (errno == EINTR) continue;
                break;
            }
            if (n == 0) break;
            got += (uint64_t)n;
        }
        uint8_t ack[8];
        put_be64(ack, got);
        (void)write_exact(fd, ack, sizeof(ack));
    }

    free(buf);
    close(fd);
    return NULL;
}

static int run_server(int port) {
    signal(SIGPIPE, SIG_IGN);
    int lfd = socket(AF_INET, SOCK_STREAM, 0);
    if (lfd < 0) {
        perror("socket");
        return 1;
    }
    int one = 1;
    setsockopt(lfd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_ANY);
    addr.sin_port = htons((uint16_t)port);
    if (bind(lfd, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        perror("bind");
        close(lfd);
        return 1;
    }
    if (listen(lfd, 128) != 0) {
        perror("listen");
        close(lfd);
        return 1;
    }
    printf("net_bench server listening on 0.0.0.0:%d\n", port);
    fflush(stdout);
    for (;;) {
        int cfd = accept(lfd, NULL, NULL);
        if (cfd < 0) {
            if (errno == EINTR) continue;
            perror("accept");
            break;
        }
        struct server_conn *sc = (struct server_conn *)malloc(sizeof(*sc));
        if (!sc) {
            close(cfd);
            continue;
        }
        sc->fd = cfd;
        pthread_t th;
        pthread_attr_t attr;
        pthread_attr_init(&attr);
        pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
        if (pthread_create(&th, &attr, server_worker, sc) != 0) {
            free(sc);
            close(cfd);
        }
        pthread_attr_destroy(&attr);
    }
    close(lfd);
    return 0;
}

struct simple_barrier {
    pthread_mutex_t mu;
    pthread_cond_t cv;
    int target;
    int arrived;
};

static void barrier_init(struct simple_barrier *b, int target) {
    pthread_mutex_init(&b->mu, NULL);
    pthread_cond_init(&b->cv, NULL);
    b->target = target;
    b->arrived = 0;
}

static void barrier_wait(struct simple_barrier *b) {
    pthread_mutex_lock(&b->mu);
    b->arrived++;
    if (b->arrived >= b->target) {
        pthread_cond_broadcast(&b->cv);
    } else {
        while (b->arrived < b->target) {
            pthread_cond_wait(&b->cv, &b->mu);
        }
    }
    pthread_mutex_unlock(&b->mu);
}

static void barrier_destroy(struct simple_barrier *b) {
    pthread_cond_destroy(&b->cv);
    pthread_mutex_destroy(&b->mu);
}

struct client_job {
    const char *host;
    int port;
    int mode; /* 0 = rx, 1 = tx */
    uint64_t total_bytes;
    size_t chunk_bytes;
    struct simple_barrier *barrier;
    uint64_t done_bytes;
    uint64_t elapsed_ns;
    int err;
};

static void *client_worker(void *arg) {
    struct client_job *job = (struct client_job *)arg;
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        job->err = errno;
        if (job->barrier) barrier_wait(job->barrier);
        return NULL;
    }
    tune_socket(fd);

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)job->port);
    if (inet_pton(AF_INET, job->host, &addr.sin_addr) != 1) {
        job->err = EINVAL;
        close(fd);
        if (job->barrier) barrier_wait(job->barrier);
        return NULL;
    }
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        job->err = errno;
        close(fd);
        if (job->barrier) barrier_wait(job->barrier);
        return NULL;
    }

    uint8_t *buf = (uint8_t *)malloc(job->chunk_bytes);
    if (!buf) {
        job->err = ENOMEM;
        close(fd);
        if (job->barrier) barrier_wait(job->barrier);
        return NULL;
    }
    if (job->mode == 1) {
        for (size_t i = 0; i < job->chunk_bytes; ++i) buf[i] = (uint8_t)(i * 17 + 3);
    }

    if (job->barrier) barrier_wait(job->barrier);
    uint64_t t0 = now_ns();

    uint8_t hdr[16];
    memcpy(hdr, "NB01", 4);
    hdr[4] = (uint8_t)job->mode;
    hdr[5] = hdr[6] = hdr[7] = 0;
    put_be64(hdr + 8, job->total_bytes);

    if (write_exact(fd, hdr, sizeof(hdr)) != 0) {
        job->err = errno ? errno : EIO;
        free(buf);
        close(fd);
        return NULL;
    }

    uint64_t done = 0;
    if (job->mode == 0) {
        while (done < job->total_bytes) {
            size_t want = (job->total_bytes - done) < job->chunk_bytes
                              ? (size_t)(job->total_bytes - done)
                              : job->chunk_bytes;
            ssize_t n = recv(fd, buf, want, 0);
            if (n < 0) {
                if (errno == EINTR) continue;
                job->err = errno;
                break;
            }
            if (n == 0) {
                job->err = ECONNRESET;
                break;
            }
            done += (uint64_t)n;
        }
    } else {
        while (done < job->total_bytes) {
            size_t n = (job->total_bytes - done) < job->chunk_bytes
                           ? (size_t)(job->total_bytes - done)
                           : job->chunk_bytes;
            if (write_exact(fd, buf, n) != 0) {
                job->err = errno ? errno : EIO;
                break;
            }
            done += (uint64_t)n;
        }
        uint8_t ack[8];
        if (job->err == 0 && read_exact(fd, ack, sizeof(ack)) != 0) {
            job->err = errno ? errno : EIO;
        } else if (job->err == 0 && get_be64(ack) != job->total_bytes) {
            job->err = EIO;
        }
    }

    uint64_t t1 = now_ns();
    job->done_bytes = done;
    job->elapsed_ns = t1 - t0;
    free(buf);
    close(fd);
    return NULL;
}

static int run_client(const char *host, int port, int mode, int streams, uint64_t mb_per_stream,
                      size_t chunk_kb) {
    signal(SIGPIPE, SIG_IGN);
    if (streams < 1 || streams > 64) {
        fprintf(stderr, "invalid streams=%d\n", streams);
        return 1;
    }
    struct client_job jobs[64];
    pthread_t threads[64];
    uint64_t per_stream = mb_per_stream * 1024ULL * 1024ULL;
    size_t chunk_bytes = chunk_kb * 1024ULL;
    uint64_t t0, t1;

    if (streams == 1) {
        memset(&jobs[0], 0, sizeof(jobs[0]));
        jobs[0].host = host;
        jobs[0].port = port;
        jobs[0].mode = mode;
        jobs[0].total_bytes = per_stream;
        jobs[0].chunk_bytes = chunk_bytes;
        jobs[0].barrier = NULL;
        t0 = now_ns();
        client_worker(&jobs[0]);
        t1 = now_ns();
    } else {
        struct simple_barrier barrier;
        barrier_init(&barrier, streams + 1);
        for (int i = 0; i < streams; ++i) {
            memset(&jobs[i], 0, sizeof(jobs[i]));
            jobs[i].host = host;
            jobs[i].port = port;
            jobs[i].mode = mode;
            jobs[i].total_bytes = per_stream;
            jobs[i].chunk_bytes = chunk_bytes;
            jobs[i].barrier = &barrier;
            if (pthread_create(&threads[i], NULL, client_worker, &jobs[i]) != 0) {
                perror("pthread_create");
                return 1;
            }
        }
        barrier_wait(&barrier);
        t0 = now_ns();
        for (int i = 0; i < streams; ++i) {
            pthread_join(threads[i], NULL);
        }
        t1 = now_ns();
        barrier_destroy(&barrier);
    }

    uint64_t total_done = 0;
    int errs = 0;
    for (int i = 0; i < streams; ++i) {
        total_done += jobs[i].done_bytes;
        if (jobs[i].err != 0) {
            errs++;
            fprintf(stderr, "stream %d error=%d (%s) done=%llu\n", i, jobs[i].err,
                    strerror(jobs[i].err), (unsigned long long)jobs[i].done_bytes);
        }
    }
    double sec = (double)(t1 - t0) / 1e9;
    double mib = (double)total_done / (1024.0 * 1024.0);
    double mbps = ((double)total_done * 8.0) / (sec * 1e6);
    double mib_s = mib / sec;
    printf("NET_BENCH mode=%s streams=%d total_mib=%.1f elapsed_s=%.3f throughput_mibs=%.1f throughput_mbps=%.1f errs=%d\n",
           mode == 0 ? "rx" : "tx", streams, mib, sec, mib_s, mbps, errs);
    fflush(stdout);
    return errs ? 1 : 0;
}

int main(int argc, char **argv) {
    if (argc >= 3 && strcmp(argv[1], "server") == 0) {
        return run_server(atoi(argv[2]));
    }
    if (argc >= 4 && strcmp(argv[1], "suite") == 0) {
        const char *host = argv[2];
        int port = atoi(argv[3]);
        uint64_t total_mb = argc >= 5 ? (uint64_t)strtoull(argv[4], NULL, 10) : 128;
        int rc = 0;
        rc |= run_client(host, port, 0, 1, total_mb, 256);
        rc |= run_client(host, port, 0, 4, (total_mb + 3) / 4, 256);
        rc |= run_client(host, port, 0, 8, (total_mb + 7) / 8, 256);
        rc |= run_client(host, port, 0, 16, (total_mb + 15) / 16, 256);
        rc |= run_client(host, port, 1, 1, total_mb, 256);
        rc |= run_client(host, port, 1, 4, (total_mb + 3) / 4, 256);
        rc |= run_client(host, port, 1, 8, (total_mb + 7) / 8, 256);
        return rc;
    }
    if (argc >= 7 && strcmp(argv[1], "client") == 0) {
        const char *host = argv[2];
        int port = atoi(argv[3]);
        int mode = strcmp(argv[4], "tx") == 0 ? 1 : 0;
        int streams = atoi(argv[5]);
        uint64_t mb = (uint64_t)strtoull(argv[6], NULL, 10);
        size_t chunk_kb = argc >= 8 ? (size_t)strtoull(argv[7], NULL, 10) : 256;
        return run_client(host, port, mode, streams, mb, chunk_kb);
    }
    fprintf(stderr,
            "Usage:\n"
            "  %s server <port>\n"
            "  %s client <host> <port> <rx|tx> <streams> <mb_per_stream> [chunk_kb]\n",
            argv[0], argv[0]);
    return 2;
}
