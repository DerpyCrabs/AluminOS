#include "ffi.h"
#include <assert.h>

static unsigned deliveries;

static uint32_t park(uint64_t ctx) {
    WakeList w = alum_wake(ctx, 0, 0, false);
    assert(w.count == 1 && w.tids.data[0] == 41);
    return 5;
}

static uint32_t poll(uint64_t ctx) {
    assert(ctx == 3);
    return 258;
}

static uint32_t invoke(uint64_t ctx, uint64_t routine, uint32_t error, uint64_t bytes, uint64_t over) {
    assert(ctx == 3 && routine == 11 && error == 7 && bytes == 33 && over == 44);
    if (++deliveries == 1) {
        assert(alum_apc_queue(ctx, 1, (Apc){11, 7, 33, 44}));
        assert(alum_alertable_wait(ctx, 1, ctx, poll, invoke) == 258);
    }
    return 0;
}

int main(void) {
    Entity e = {41, 5, 6, 0, 1024, 4194304, 3000000, 1};
    assert(alum_rq_enqueue(0, e, false));
    assert(alum_rq_pick(0, false) == 41);
    Entity f = alum_rq_finish(0, 10, true);
    assert(f.runtime == 15 && f.due == 3000015);
    assert(alum_wait(2, 41, 0, alum_wait_epoch(2), false, 2, park) == 1);
    assert(alum_apc_attach(3, 1));
    assert(alum_apc_queue(3, 1, (Apc){11, 7, 33, 44}));
    assert(alum_alertable_wait(3, 1, 3, poll, invoke) == 0xc0 && deliveries == 1);
    assert(alum_alertable_wait(3, 1, 3, poll, invoke) == 0xc0 && deliveries == 2);
    assert(alum_apc_retire(3, 1));
}
