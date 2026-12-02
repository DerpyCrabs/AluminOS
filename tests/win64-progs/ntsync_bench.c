#include "common.h"

enum { workers = 4, rounds = 50000 };
static HANDLE ping, pong, mutex, semaphore, events[workers];
static SRWLOCK lock = SRWLOCK_INIT;
static unsigned counter, srw_counter;

static void wait_one(HANDLE object)
{
    if (WaitForSingleObject(object, INFINITE) != WAIT_OBJECT_0) fail("Wait failed", 2);
}

static void signal_event(HANDLE event)
{
    if (!SetEvent(event)) fail("SetEvent failed", 3);
}

static DWORD WINAPI reply(void *unused)
{
    (void)unused;
    for (unsigned i = 0; i < rounds; ++i) {
        wait_one(ping);
        signal_event(pong);
    }
    return 0;
}

static DWORD WINAPI mutex_worker(void *event)
{
    for (unsigned i = 0; i < 2500; ++i) {
        wait_one(mutex);
        ++counter;
        if (!ReleaseMutex(mutex)) fail("ReleaseMutex failed", 4);
    }
    signal_event(event);
    if (!ReleaseSemaphore(semaphore, 1, NULL)) fail("ReleaseSemaphore failed", 5);
    return 0;
}

static DWORD WINAPI srw_worker(void *unused)
{
    (void)unused;
    for (unsigned i = 0; i < 5000; ++i) {
        AcquireSRWLockExclusive(&lock);
        ++srw_counter;
        ReleaseSRWLockExclusive(&lock);
    }
    return 0;
}

static HANDLE make_event(void)
{
    HANDLE event = CreateEventA(NULL, FALSE, FALSE, NULL);
    if (!event) fail("CreateEvent failed", 6);
    return event;
}

static HANDLE start_worker(LPTHREAD_START_ROUTINE routine, void *arg)
{
    HANDLE thread = CreateThread(NULL, 0, routine, arg, 0, NULL);
    if (!thread) fail("CreateThread failed", 7);
    return thread;
}

static void wait_all(HANDLE *objects)
{
    if (WaitForMultipleObjects(workers, objects, TRUE, INFINITE) != WAIT_OBJECT_0)
        fail("WaitAll failed", 8);
}

void mainCRTStartup(void)
{
    HANDLE threads[workers];
    ping = make_event();
    pong = make_event();
    HANDLE responder = start_worker(reply, NULL);
    LONGLONG frequency = clock_frequency(), start = clock_ticks();
    for (unsigned i = 0; i < rounds; ++i) {
        signal_event(ping);
        wait_one(pong);
    }
    LONGLONG elapsed = clock_ticks() - start;
    if (elapsed <= 0) fail("Invalid duration", 9);
    wait_one(responder);
    CloseHandle(responder);
    CloseHandle(ping);
    CloseHandle(pong);

    mutex = CreateMutexA(NULL, FALSE, NULL);
    semaphore = CreateSemaphoreA(NULL, 0, workers, NULL);
    if (!mutex || !semaphore) fail("Synchronization object unavailable", 10);
    for (unsigned i = 0; i < workers; ++i) events[i] = make_event();
    signal_event(events[2]);
    if (WaitForMultipleObjects(workers, events, FALSE, 0) != WAIT_OBJECT_0 + 2 ||
        WaitForSingleObject(events[2], 0) != WAIT_TIMEOUT) fail("WaitAny mismatch", 11);
    for (unsigned i = 0; i < workers; ++i) threads[i] = start_worker(mutex_worker, events[i]);
    wait_all(events);
    for (unsigned i = 0; i < workers; ++i) wait_one(semaphore);
    wait_all(threads);
    if (counter != 10000) fail("Mutex counter mismatch", 12);
    for (unsigned i = 0; i < workers; ++i) {
        CloseHandle(events[i]);
        CloseHandle(threads[i]);
    }
    CloseHandle(mutex);
    CloseHandle(semaphore);
    for (unsigned i = 0; i < workers; ++i) threads[i] = start_worker(srw_worker, NULL);
    wait_all(threads);
    if (srw_counter != 20000) fail("SRW counter mismatch", 13);
    for (unsigned i = 0; i < workers; ++i) CloseHandle(threads[i]);
    write_str("WIN64-M1 ntsync_bench pingpong_us=");
    write_u64(elapsed * 1000000 / frequency);
    write_str(" ops_per_sec=");
    write_u64(rounds * frequency / elapsed);
    write_str("\nWIN64-M1 ntsync_bench PASS\n");
    ExitProcess(0);
}
