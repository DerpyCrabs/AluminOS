// SPDX-License-Identifier: MIT
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>

extern bool aluminos_desktop_sdl_start(void);
extern void aluminos_desktop_sdl_stop(void);
extern int camera_main(void);

static pthread_t worker;
static bool joinable;
static atomic_bool stopping, finished;

bool camera_stop_requested(void)
{
    return atomic_load(&stopping);
}

static void *run(void *unused)
{
    (void)unused;
    if (aluminos_desktop_sdl_start()) {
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

bool aluminos_camera_launch(void)
{
    if (joinable && !atomic_load(&finished)) return false;
    aluminos_camera_join();
    atomic_store(&stopping, false);
    atomic_store(&finished, false);
    pthread_attr_t attr;
    if (pthread_attr_init(&attr)) return false;
    int error = pthread_attr_setstacksize(&attr, 16u * 1024u * 1024u);
    if (!error) error = pthread_create(&worker, &attr, run, NULL);
    pthread_attr_destroy(&attr);
    joinable = error == 0;
    return joinable;
}
