/* SPDX-License-Identifier: MIT */
#include "SDL_internal.h"
#include "SDL_sysaudio.h"
#include "NativeAudioApi.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

extern AudioBootStrap ALUMINOSAUDIO_bootstrap;
static bool usb_available, hda_available = true;
static bool worker, active, refuse_open, fail_begin, fail_submit, fail_clock;
static uint64_t now, writable_at;
static unsigned submitted, closed, logged;
static int16_t received[2048];
static size_t placement=3;
static bool fail_thread;
static unsigned created,joined,iterations;
static SDL_AudioDriverImpl *driver;
struct SDL_Thread {int (*entry)(void *);void *argument;};
static SDL_Thread *latest_thread;
int32_t aluminos_hda_v1_home(void) {return hda_available ? 0 : -1;}
int aluminos_thread_v1_creation_home(size_t home,size_t *previous) {*previous=placement;placement=home;return 0;}
SDL_Thread *SDL_CreateThread(int (*entry)(void *),const char *name,void *argument) {
    (void)name;assert(placement==0);
    if(fail_thread)return NULL;
    SDL_Thread *thread=malloc(sizeof(*thread));assert(thread);
    *thread=(SDL_Thread){entry,argument};created++;latest_thread=thread;return thread;
}
void SDL_WaitThread(SDL_Thread *thread,int *result) {(void)result;assert(!worker && !active);joined++;free(thread);}
void SDL_PlaybackAudioThreadSetup(SDL_AudioDevice *d) {assert(worker);driver->ThreadInit(d);}
bool SDL_PlaybackAudioThreadIterate(SDL_AudioDevice *d) {
    if(iterations++==2)return false;
    int size=0;Uint8 *buffer=driver->GetDeviceBuf(d,&size);assert(buffer);
    return driver->PlayDevice(d,buffer,size);
}
void SDL_PlaybackAudioThreadShutdown(SDL_AudioDevice *d) {driver->ThreadDeinit(d);}
void SDL_AudioDeviceDisconnected(SDL_AudioDevice *d) {(void)d;assert(!"unexpected disconnect");}
bool SDL_SetError(const char *format, ...) { (void)format; return false; }
void SDL_LogError(int category, const char *format, ...) { (void)category; (void)format; logged++; }
Uint64 SDL_GetTicksNS(void) { return now; }
void SDL_DelayNS(Uint64 ns) { now += ns; }
void SDL_UpdatedAudioDeviceFormat(SDL_AudioDevice *d) { d->buffer_size=d->sample_frames*d->spec.channels*2; }
uint64_t aluminos_hda_v1_open(void) { assert(worker && !active); active=!refuse_open; return active ? 7 : 0; }
uint32_t aluminos_hda_v1_begin(uint64_t token) { assert(worker && active && token==7); return fail_begin ? 2 : 0; }
AluminOSAudioClock aluminos_hda_v1_clock(uint64_t token) {
    assert(worker && active && token==7);
    return (AluminOSAudioClock){.period_frames=1024, .buffer_frames=4096, .writable=now>=writable_at, .status=fail_clock ? 2 : 0};
}
uint32_t aluminos_hda_v1_submit(uint64_t token, const int16_t *samples, size_t count) {
    assert(worker && active && token==7 && count==2048 && now>=writable_at);
    if (fail_submit) return 2;
    memcpy(received,samples,sizeof(received)); submitted++; writable_at=now+21000000; return 0;
}
uint32_t aluminos_hda_v1_end(uint64_t token) { assert(worker && active && token==7); return 0; }
uint32_t aluminos_hda_v1_close(uint64_t token) { assert(worker && active && token==7); active=false; closed++; return 0; }

int32_t aluminos_usb_audio_v1_home(void) { return usb_available ? 0 : -1; }
uint64_t aluminos_usb_audio_v1_open(void) { assert(usb_available && worker && !active); active=true; return 8; }
uint32_t aluminos_usb_audio_v1_begin(uint64_t token) { assert(active && token==8); return 0; }
AluminOSAudioClock aluminos_usb_audio_v1_clock(uint64_t token) {
    assert(active && token==8);
    return (AluminOSAudioClock){.period_frames=480, .buffer_frames=1440, .writable=1};
}
uint32_t aluminos_usb_audio_v1_submit(uint64_t token,const int16_t *pcm,size_t count) {
    assert(active && token==8 && count==960); memcpy(received,pcm,count*sizeof(*pcm)); return 0;
}
uint32_t aluminos_usb_audio_v1_close(uint64_t token) { assert(active && token==8); active=false; return 0; }

int32_t aluminos_virtio_audio_v1_home(void) { return 0; }
uint64_t aluminos_virtio_audio_v1_open(void) {
    assert(!usb_available && !hda_available && worker && !active);
    active = true;
    return 9;
}
uint32_t aluminos_virtio_audio_v1_begin(uint64_t token) { assert(active && token == 9); return 0; }
AluminOSAudioClock aluminos_virtio_audio_v1_clock(uint64_t token) {
    assert(active && token == 9);
    return (AluminOSAudioClock){.period_frames=480, .buffer_frames=480, .writable=1};
}
uint32_t aluminos_virtio_audio_v1_submit(uint64_t token, const int16_t *pcm, size_t count) {
    assert(active && token == 9 && count == 960);
    memcpy(received, pcm, count * sizeof(*pcm));
    return 0;
}
uint32_t aluminos_virtio_audio_v1_close(uint64_t token) { assert(active && token == 9); active=false; return 0; }

static SDL_AudioDevice start(SDL_AudioDriverImpl *impl) {
    SDL_AudioDevice d={0}; worker=false;
    assert(impl->OpenDevice(&d)); assert(!active);assert(placement==3);
    assert(d.spec.format==SDL_AUDIO_S16 && d.spec.freq==48000 && d.spec.channels==2);
    worker=true; impl->ThreadInit(&d); return d;
}
static void finish(SDL_AudioDriverImpl *impl, SDL_AudioDevice *d) {
    assert(worker); impl->ThreadDeinit(d); assert(!active);
    worker=false; impl->CloseDevice(d); assert(!d->hidden);
}
int main(void) {
    SDL_AudioDriverImpl impl={0}; assert(ALUMINOSAUDIO_bootstrap.init(&impl));
    driver=&impl;assert(impl.ProvidesOwnCallbackThread);
    SDL_AudioDevice capture={.recording=true}; assert(!impl.OpenDevice(&capture));
    fail_thread=true;SDL_AudioDevice failed={0};assert(!impl.OpenDevice(&failed));
    assert(placement==3);impl.CloseDevice(&failed);fail_thread=false;
    SDL_AudioDevice d=start(&impl); int bytes=0;
    Uint8 *buffer=impl.GetDeviceBuf(&d,&bytes); assert(bytes==4096);
    for (int i=0;i<2048;i++) ((int16_t *)buffer)[i]=(int16_t)(i-1024);
    assert(impl.PlayDevice(&d,buffer,bytes)); assert(submitted==1);
    assert(!memcmp(buffer,received,bytes));
    assert(impl.WaitDevice(&d)); assert(now==21000000 && submitted==1);
    assert(impl.PlayDevice(&d,buffer,bytes)); assert(submitted==2);
    d.shutdown.value=1; uint64_t before=now;
    assert(impl.WaitDevice(&d)); assert(now==before); finish(&impl,&d);
    refuse_open=true; d=start(&impl); assert(!impl.GetDeviceBuf(&d,&bytes));
    assert(!impl.WaitDevice(&d)); finish(&impl,&d); refuse_open=false;
    fail_begin=true; d=start(&impl); assert(!impl.GetDeviceBuf(&d,&bytes)); finish(&impl,&d); fail_begin=false;
    writable_at=now; d=start(&impl); fail_submit=true;
    buffer=impl.GetDeviceBuf(&d,&bytes); assert(!impl.PlayDevice(&d,buffer,bytes));
    assert(submitted==2); finish(&impl,&d); fail_submit=false;
    d=start(&impl); fail_clock=true; assert(!impl.WaitDevice(&d)); finish(&impl,&d); fail_clock=false;
    d=start(&impl); writable_at=now+2000000000; before=now;
    assert(!impl.WaitDevice(&d)); assert(now-before==1000000000); finish(&impl,&d);
    assert(closed==5 && logged==0 && created==joined);
    // Exercise the driver's actual thread entry through SDL's mixer helpers.
    d=(SDL_AudioDevice){.WaitDevice=impl.WaitDevice};writable_at=now+21000000;
    assert(impl.OpenDevice(&d) && placement==3);worker=true;
    assert(latest_thread->entry(latest_thread->argument)==0);
    assert(!active && iterations==3 && submitted==4);worker=false;
    impl.CloseDevice(&d);assert(created==joined && closed==6);
    usb_available=true;
    d=start(&impl); buffer=impl.GetDeviceBuf(&d,&bytes);
    assert(d.sample_frames==480 && bytes==1920 && impl.WaitDevice(&d));
    ((int16_t *)buffer)[959]=123;
    assert(impl.PlayDevice(&d,buffer,bytes) && received[959]==123);
    finish(&impl,&d);
    usb_available = hda_available = false;
    d = start(&impl);
    buffer = impl.GetDeviceBuf(&d, &bytes);
    assert(d.sample_frames == 480 && bytes == 1920 && impl.WaitDevice(&d));
    ((int16_t *)buffer)[959] = -321;
    assert(impl.PlayDevice(&d, buffer, bytes) && received[959] == -321);
    finish(&impl, &d);
    puts("SDL audio: ownership, PCM delivery, backpressure, shutdown and failure retirement verified");
}
