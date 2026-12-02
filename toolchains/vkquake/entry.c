/* SPDX-License-Identifier: MIT */
#include <stdint.h>
#include <setjmp.h>
#include <stdbool.h>
#include <stdatomic.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

extern int aluminos_vkquake_main(int, char **);
/* Sys_Quit finishes Host_Shutdown before returning to the application's
 * launcher. Only the calling thread owns this continuation. */
static _Thread_local jmp_buf *quit_target;

_Noreturn void aluminos_vkquake_exit(int failed)
{
    if (!quit_target)
        abort();
    longjmp(*quit_target, failed ? 2 : 1);
}

extern unsigned char __vkquake_data_start[], __vkquake_data_end[];
extern unsigned char __vkquake_bss_start[], __vkquake_bss_end[];
extern void aluminos_vkquake_allocator_done(void);

/* Capture relocated initializers before the first entry. All game workers
 * must have joined before another entry may restore the private image. */
static unsigned char *initial_data;
static atomic_flag game_image_in_use = ATOMIC_FLAG_INIT;
static bool prepare_game_image(void)
{
    size_t bytes = (uintptr_t)__vkquake_data_end - (uintptr_t)__vkquake_data_start;
    size_t zeros = (uintptr_t)__vkquake_bss_end - (uintptr_t)__vkquake_bss_start;
    if (!bytes || !zeros) return false;
    if (!initial_data) {
        initial_data = malloc(bytes);
        if (!initial_data) return false;
        memcpy(initial_data, __vkquake_data_start, bytes);
    } else {
        memcpy(__vkquake_data_start, initial_data, bytes);
        memset(__vkquake_bss_start, 0, zeros);
    }
    return true;
}

uint32_t aluminos_vkquake_run(int argc, char **argv)
{
    /* Both the desktop and direct entry use the same writable game image. */
    if (atomic_flag_test_and_set_explicit(&game_image_in_use, memory_order_acquire))
        return 253;
    if (!prepare_game_image()) {
        atomic_flag_clear_explicit(&game_image_in_use, memory_order_release);
        return 253;
    }
    jmp_buf target;
    quit_target = &target;
    uint32_t result = 0;
    switch (setjmp(target)) {
    case 0:
        printf("AluminOS: vkQuake native entry argc=%d\n", argc);
        fflush(stdout);
        result = (uint32_t)aluminos_vkquake_main(argc, argv);
        break;
    case 1:
        break;
    default:
        result = 1;
        break;
    }
    aluminos_vkquake_allocator_done();
    quit_target = NULL;
    atomic_flag_clear_explicit(&game_image_in_use, memory_order_release);
    return result;
}

/* The desktop task alone starts and joins the application. Its worker owns
 * argv and the game loop until Host_Shutdown and SDL_Quit have returned. */
struct launch_args {
    uint64_t source;
    char *argv[33];
    char data[];
};
static pthread_t worker;
static bool joinable;
static atomic_bool finished, stopping;

bool aluminos_vkquake_stop_requested(void)
{
    return atomic_load(&stopping);
}

static void *run_application(void *context)
{
    struct launch_args *args = context;
    int argc = 0;
    while (args->argv[argc]) argc++;
    extern bool aluminos_desktop_sdl_start(unsigned int application, uint64_t source);
    extern void aluminos_desktop_sdl_stop(void);
    int status = 253;
    if (aluminos_desktop_sdl_start(3, args->source)) {
        status = (int)aluminos_vkquake_run(argc, args->argv);
        aluminos_desktop_sdl_stop();
    }
    free(args);
    printf("AluminOS: vkQuake application exited status=%d\n", status);
    fflush(stdout);
    atomic_store(&finished, true);
    return NULL;
}

void aluminos_vkquake_join(void)
{
    if (!joinable) return;
    atomic_store(&stopping, true);
    if (pthread_join(worker, NULL) != 0) abort();
    joinable = false;
}

bool aluminos_vkquake_launch(const char *data, size_t size, uint64_t source)
{
    if (size > 4096 || (size && (!data || data[size - 1]))) return false;
    if (joinable && !atomic_load(&finished)) return false;
    aluminos_vkquake_join();
    struct launch_args *args = calloc(1, sizeof(*args) + size);
    if (!args) return false;
    args->source = source;
    if (size) memcpy(args->data, data, size);
    args->argv[0] = "vkquake";
    args->argv[1] = "-basedir";
    args->argv[2] = "/native/quake";
    int argc = 3;
    /* A desktop launch without options uses the active output mode. */
    if (!size) args->argv[argc++] = "-current";
    for (size_t pos = 0; pos < size;) {
        if (argc == 32) { free(args); return false; }
        args->argv[argc++] = args->data + pos;
        pos += strlen(args->data + pos) + 1;
    }
    atomic_store(&finished, false);
    atomic_store(&stopping, false);
    // This thread runs the application entry point, including the Vulkan
    // compiler. Give it the same stack as the system's initial application.
    pthread_attr_t attributes;
    if (pthread_attr_init(&attributes) != 0) {
        free(args);
        return false;
    }
    int error = pthread_attr_setstacksize(&attributes, 16u * 1024u * 1024u);
    if (!error)
        error = pthread_create(&worker, &attributes, run_application, args);
    pthread_attr_destroy(&attributes);
    if (error) {
        free(args);
        return false;
    }
    joinable = true;
    return true;
}

uint32_t aluminos_vkquake_entry_v1(void)
{
    /* Launch policy lives on the mounted volume, separate from the executable
     * and copyrighted assets. The runner writes bounded NUL-separated argv. */
    char command[4096];
    char *argv[33];
    FILE *file = fopen("/native/quake-command", "rb");
    if (!file) return 253;
    size_t length = fread(command, 1, sizeof(command), file);
    int bad = ferror(file) || !feof(file) || !length || command[length - 1];
    if (fclose(file) || bad) return 253;
    int argc = 0;
    for (size_t offset = 0; offset < length;) {
        if (argc == 32 || !command[offset]) return 253;
        argv[argc++] = command + offset;
        offset += strlen(command + offset) + 1;
    }
    argv[argc] = NULL;
    setvbuf(stdout, NULL, _IONBF, 0);
    setvbuf(stderr, NULL, _IONBF, 0);
    umask(0022);
    /* The application runs as the desktop user. /native contains read-only
     * installed assets; user preferences/caches need the writable home. */
    if (setenv("HOME", "/home/browser", 1)) return 254;
    return aluminos_vkquake_run(argc, argv);
}
