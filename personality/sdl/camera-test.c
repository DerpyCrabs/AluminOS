// SPDX-License-Identifier: MIT
// Exercise the public capture contract without saving camera images.
#include <SDL3/SDL.h>
#include <stdio.h>
#include <limits.h>
#include <errno.h>
#include <stdlib.h>

static int positive_int(const char *text)
{
    char *end;
    errno = 0;
    long value = strtol(text, &end, 10);
    return !errno && *text && !*end && value > 0 && value <= INT_MAX ? (int)value : 0;
}

int main(int argc, char **argv)
{
    int width = 0, height = 0, fps = 0;
    if (argc != 1) {
        if (argc != 4 || !(width = positive_int(argv[1])) ||
            !(height = positive_int(argv[2])) || !(fps = positive_int(argv[3]))) {
            fprintf(stderr, "usage: camera-test [width height fps]\n");
            return 2;
        }
    }
    if (!SDL_Init(SDL_INIT_CAMERA)) {
        fprintf(stderr, "camera initialization: %s\n", SDL_GetError());
        return 1;
    }
    int count = 0;
    SDL_CameraID *devices = SDL_GetCameras(&count);
    SDL_Camera *camera = NULL;
    SDL_CameraSpec chosen = {0};
    for (int i = 0; devices && i < count && !camera; ++i) {
        int modes = 0;
        SDL_CameraSpec **formats = SDL_GetCameraSupportedFormats(devices[i], &modes);
        for (int j = 0; formats && j < modes && !camera; ++j) {
            if (formats[j]->format != SDL_PIXELFORMAT_YUY2)
                continue;
            if (width && (formats[j]->width != width || formats[j]->height != height ||
                formats[j]->framerate_denominator <= 0 ||
                formats[j]->framerate_numerator != (Sint64)fps * formats[j]->framerate_denominator))
                continue;
            chosen = *formats[j];
            camera = SDL_OpenCamera(devices[i], &chosen);
        }
        SDL_free(formats);
    }
    SDL_free(devices);

    unsigned received = 0;
    Uint64 first = 0, last = 0;
    Uint64 deadline = SDL_GetTicks() + 10000;
    while (camera && received < 24 && SDL_GetTicks() < deadline) {
        SDL_PumpEvents();
        Uint64 stamp = 0;
        SDL_Surface *frame = SDL_AcquireCameraFrame(camera, &stamp);
        if (!frame) {
            SDL_Delay(2);
            continue;
        }
        bool valid = frame->pixels && frame->format == chosen.format &&
            frame->w == chosen.width && frame->h == chosen.height &&
            frame->pitch >= frame->w * 2 && stamp > last;
        SDL_ReleaseCameraFrame(camera, frame);
        if (!valid)
            break;
        if (!received)
            first = stamp;
        last = stamp;
        ++received;
    }
    fprintf(stderr, "YUY2 %dx%d rate=%d/%d frames=%u span_ns=%llu\n", chosen.width,
            chosen.height, chosen.framerate_numerator, chosen.framerate_denominator, received, (unsigned long long)(last - first));
    if (camera)
        SDL_CloseCamera(camera);
    SDL_Quit();
    return received == 24 ? 0 : 1;
}
