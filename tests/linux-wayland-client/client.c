#define _GNU_SOURCE
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

enum {
    DISPLAY = 1,
    REGISTRY,
    SYNC,
    COMPOSITOR,
    SHM,
    BASE,
    SEAT,
    OUTPUT,
    SURFACE,
    XDG,
    TOP,
    POINTER,
    KEYBOARD,
    POOL,
    BUFFER,
    FRAME
};
enum { WIDTH = 160, HEIGHT = 96, STRIDE = WIDTH * 4 };

static int sock, keymap = -1;
static const char *interfaces[] = {
    [COMPOSITOR] = "wl_compositor", [SHM] = "wl_shm", [BASE] = "xdg_wm_base", [SEAT] = "wl_seat",
    [OUTPUT] = "wl_output",
};
static uint32_t names[OUTPUT + 1];

static void check(int ok, const char *what)
{
    if (!ok) {
        fprintf(stderr, "client error: %s\n", what);
        exit(1);
    }
}

static void connect_display(void)
{
    const char *dir = getenv("XDG_RUNTIME_DIR"), *name = getenv("WAYLAND_DISPLAY");
    if (!dir || !*dir) dir = "/run/user/0";
    if (!name || !*name) name = "wayland-0";
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    int n = *name == '/' ? snprintf(addr.sun_path, sizeof addr.sun_path, "%s", name)
                         : snprintf(addr.sun_path, sizeof addr.sun_path, "%s/%s", dir, name);
    check(n > 0 && (size_t)n < sizeof addr.sun_path, "socket path");
    sock = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    check(sock >= 0 &&
              !connect(sock, (void *)&addr, offsetof(struct sockaddr_un, sun_path) + n + 1),
          "connect");
}

union control {
    struct cmsghdr align;
    char data[CMSG_SPACE(sizeof(int))];
};

static void send_request(uint32_t *words, size_t count, int fd)
{
    words[1] |= (count * 4) << 16;
    struct iovec vec = {words, count * 4};
    struct msghdr msg = {.msg_iov = &vec, .msg_iovlen = 1};
    union control control = {0};
    if (fd >= 0) {
        msg.msg_control = control.data;
        msg.msg_controllen = sizeof control.data;
        struct cmsghdr *c = CMSG_FIRSTHDR(&msg);
        c->cmsg_level = SOL_SOCKET;
        c->cmsg_type = SCM_RIGHTS;
        c->cmsg_len = CMSG_LEN(sizeof fd);
        memcpy(CMSG_DATA(c), &fd, sizeof fd);
    }
    while (vec.iov_len) {
        ssize_t n = sendmsg(sock, &msg, MSG_NOSIGNAL);
        if (n < 0 && errno == EINTR) continue;
        check(n > 0, "sendmsg");
        msg.msg_controllen = 0;
        msg.msg_control = NULL;
        vec.iov_base = (char *)vec.iov_base + n;
        vec.iov_len -= n;
    }
}

#define REQUEST(...)                                                                               \
    do {                                                                                           \
        uint32_t words[] = {__VA_ARGS__};                                                          \
        send_request(words, sizeof words / 4, -1);                                                 \
    } while (0)

static size_t put_string(uint32_t *dst, const char *text)
{
    size_t n = strlen(text) + 1;
    dst[0] = n;
    memcpy(dst + 1, text, n);
    return 1 + (n + 3) / 4;
}

static void create_window(void)
{
    for (unsigned id = COMPOSITOR; id <= OUTPUT; ++id) {
        check(names[id] != 0, interfaces[id]);
        uint32_t bind[32] = {REGISTRY, 0, names[id]};
        size_t i = 3 + put_string(bind + 3, interfaces[id]);
        bind[i++] = 1;
        bind[i++] = id;
        send_request(bind, i, -1);
        printf("bound %s\n", interfaces[id]);
    }
    REQUEST(COMPOSITOR, 0, SURFACE);
    REQUEST(BASE, 2, XDG, SURFACE);
    REQUEST(XDG, 1, TOP);
    uint32_t title[32] = {TOP, 2}, app_id[32] = {TOP, 3};
    send_request(title, 2 + put_string(title + 2, "AluminOS Wayland Test"), -1);
    send_request(app_id, 2 + put_string(app_id + 2, "aluminos.wayland.test"), -1);
    REQUEST(SURFACE, 6);
}

static void draw(void)
{
    const int size = HEIGHT * STRIDE;
    int fd = memfd_create("wl-shm", MFD_CLOEXEC);
    check(fd >= 0 && !ftruncate(fd, size), "memfd");
    uint8_t *pixels = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    check(pixels != MAP_FAILED, "mmap");
    uint8_t *view = mmap(NULL, size, PROT_READ, MAP_SHARED, fd, 0);
    check(view != MAP_FAILED, "read-only view");
    for (int y = 0; y < HEIGHT; ++y) {
        for (int x = 0; x < WIDTH; ++x) {
            uint8_t *p = pixels + y * STRIDE + x * 4;
            p[0] = ((x / 16) ^ (y / 16)) & 1 ? 240 : 32;
            p[1] = 2 * y;
            p[2] = x;
            p[3] = 255;
        }
    }
    check(!memcmp(view, pixels, size), "shared pixels before unmap");
    check(!munmap(view, size), "release view");
    check(!munmap(pixels, size), "munmap");
    uint32_t pool[] = {SHM, 0, POOL, size};
    send_request(pool, 4, fd);
    close(fd);
    REQUEST(POOL, 0, BUFFER, 0, WIDTH, HEIGHT, STRIDE, 0);
    REQUEST(POOL, 1);
    REQUEST(SURFACE, 1, BUFFER, 0, 0);
    REQUEST(SURFACE, 2, 0, 0, WIDTH, HEIGHT);
    REQUEST(SURFACE, 3, FRAME);
    REQUEST(SURFACE, 6);
}

// The single FD in this event stream may precede the keymap header.
static void receive(void *dst, size_t size)
{
    while (size) {
        struct iovec vec = {dst, size};
        union control control;
        struct msghdr msg = {.msg_iov = &vec,
                             .msg_iovlen = 1,
                             .msg_control = control.data,
                             .msg_controllen = sizeof control.data};
        ssize_t n = recvmsg(sock, &msg, MSG_CMSG_CLOEXEC);
        if (n < 0 && errno == EINTR) continue;
        check(n > 0 && !(msg.msg_flags & MSG_CTRUNC), "recvmsg");
        struct cmsghdr *c = CMSG_FIRSTHDR(&msg);
        if (c) {
            check(c->cmsg_level == SOL_SOCKET && c->cmsg_type == SCM_RIGHTS &&
                      c->cmsg_len == CMSG_LEN(sizeof keymap) && keymap == -1,
                  "SCM_RIGHTS");
            memcpy(&keymap, CMSG_DATA(c), sizeof keymap);
        }
        dst = (char *)dst + n;
        size -= n;
    }
}

static void keyboard(uint32_t op, const uint32_t *a, size_t n)
{
    if (op == 0) {
        char prefix[10], last;
        check(n == 2 && a[0] == 1 && keymap >= 0 && a[1] > sizeof prefix &&
                  pread(keymap, prefix, sizeof prefix, 0) == sizeof prefix &&
                  !memcmp(prefix, "xkb_keymap", sizeof prefix) &&
                  pread(keymap, &last, 1, a[1] - 1) == 1 && last == 0,
              "XKB keymap");
        close(keymap);
        keymap = -1;
        printf("keyboard.keymap xkb_v1 %u\n", a[1]);
    } else if (op == 1 && n >= 3) {
        printf("keyboard.enter %u %u\n", a[1], a[2]);
    } else if (op == 3 && n == 4) {
        printf("keyboard.key %u %u %u\n", a[1], a[2], a[3]);
    } else if (op == 4 && n == 5) {
        printf("keyboard.modifiers %u %u %u %u\n", a[1], a[2], a[3], a[4]);
    }
}

static void pointer(uint32_t op, const uint32_t *a, size_t n)
{
    if (op == 0 && n == 4) printf("pointer.enter %u %d %d\n", a[1], (int)a[2], (int)a[3]);
    if (op == 2 && n == 3) printf("pointer.motion %u %d %d\n", a[0], (int)a[1], (int)a[2]);
    if (op == 3 && n == 4) printf("pointer.button %u %u %u\n", a[1], a[2], a[3]);
    if (op == 4 && n == 3) printf("pointer.axis %u %u %d\n", a[0], a[1], (int)a[2]);
}

int main(int argc, char **argv)
{
    int oneshot = argc == 2 && !strcmp(argv[1], "--oneshot");
    check(argc == 1 || oneshot, "usage: client [--oneshot]");
    setvbuf(stdout, NULL, _IOLBF, 0);
    connect_display();
    REQUEST(DISPLAY, 1, REGISTRY);
    REQUEST(DISPLAY, 0, SYNC);
    int drawn = 0, devices = 0;
    for (;;) {
        uint32_t header[2], a[16384];
        receive(header, 8);
        uint32_t id = header[0], op = header[1] & 65535, size = header[1] >> 16;
        check(size >= 8 && size % 4 == 0, "event length");
        receive(a, size - 8);
        size_t n = (size - 8) / 4;
        check(id != DISPLAY || op != 0, "wl_display.error");
        if (id == REGISTRY && op == 0) {
            check(n >= 4 && a[1] && a[1] <= (n - 3) * 4 && a[n - 1], "global");
            for (unsigned i = COMPOSITOR; i <= OUTPUT; ++i)
                if (!names[i] && a[1] == strlen(interfaces[i]) + 1 &&
                    !memcmp(a + 2, interfaces[i], a[1]))
                    names[i] = a[0];
        } else if (id == SYNC && op == 0) {
            create_window();
        } else if (id == SEAT && op == 0 && n == 1 && !devices) {
            check((a[0] & 3) == 3, "seat capabilities");
            REQUEST(SEAT, 0, POINTER);
            REQUEST(SEAT, 1, KEYBOARD);
            devices = 1;
        } else if (id == BASE && op == 0 && n == 1) {
            REQUEST(BASE, 3, a[0]);
            printf("wm.pong %u\n", a[0]);
        } else if (id == TOP && op == 0 && n >= 3) {
            check(a[2] == (n - 3) * 4, "toplevel states");
            printf("toplevel.configure %u %u %u\n", a[0], a[1], a[2] ? a[3] : 0);
        } else if (id == XDG && op == 0 && n == 1) {
            REQUEST(XDG, 4, a[0]);
            printf("surface.ack %u\n", a[0]);
            if (!drawn)
                draw();
            else
                REQUEST(SURFACE, 6);
            drawn = 1;
        } else if (id == KEYBOARD) {
            keyboard(op, a, n);
        } else if (id == POINTER) {
            pointer(op, a, n);
        } else if (id == SURFACE && op == 0 && n == 1) {
            printf("surface.enter %u\n", a[0]);
        } else if (id == FRAME && op == 0 && n == 1) {
            printf("frame.done %u\n", a[0]);
            if (oneshot) break;
        } else if (id == TOP && op == 1) {
            puts("toplevel.close");
            break;
        }
    }
    if (keymap >= 0) close(keymap);
    close(sock);
    return 0;
}
