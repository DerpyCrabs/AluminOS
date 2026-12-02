// SPDX-License-Identifier: MIT
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

extern bool aluminos_desktop_sdl_start(unsigned int application, uint64_t source);
extern void aluminos_desktop_sdl_stop(void);
extern int camera_main(void);

static pthread_t worker;
static bool joinable;
static atomic_bool stopping, finished;

bool camera_stop_requested(void)
{
    return atomic_load(&stopping);
}

static void *run(void *context)
{
    uint64_t source = *(uint64_t *)context;
    if (aluminos_desktop_sdl_start(4, source)) {
        int result = camera_main();
        aluminos_desktop_sdl_stop();
        printf("AluminOS: Camera exited status=%d\n", result);
    }
    atomic_store(&finished, true);
    return NULL;
}

void aluminos_camera_join(void)
{
    if (joinable) {
        atomic_store(&stopping, true);
        if (pthread_join(worker, NULL)) abort();
        joinable = false;
    }
}

static uint64_t launch_source;

bool aluminos_camera_launch(uint64_t source)
{
    if (joinable && !atomic_load(&finished)) return false;
    aluminos_camera_join();
    launch_source = source;
    atomic_store(&stopping, false);
    atomic_store(&finished, false);
    pthread_attr_t attr;
    if (pthread_attr_init(&attr)) return false;
    int error = pthread_attr_setstacksize(&attr, 16u * 1024u * 1024u);
    if (!error) error = pthread_create(&worker, &attr, run, &launch_source);
    pthread_attr_destroy(&attr);
    joinable = error == 0;
    return joinable;
}
