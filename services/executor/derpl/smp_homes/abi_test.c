// Build against derp emit-h and the hosted static library.
#include "ffi.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

enum { OK, STALE, BUSY, CLOSED, FULL, RANGE, EMPTY, RETRY };
enum { CPU = 9, TIMERS = 32, TASKS = 256 };
static_assert(sizeof(HomeResult) == 48 && offsetof(HomeResult, epoch) == 24);

typedef struct { uint64_t id, due; } Timer;
static int compare(const void *lhs, const void *rhs) {
    const Timer *a = lhs, *b = rhs;
    if (a->due != b->due) return a->due < b->due ? -1 : 1;
    return (a->id > b->id) - (a->id < b->id);
}

static uint32_t random_word(void) {
    static uint32_t seed = 42;
    seed = seed * 1664525u + 1013904223u;
    return seed;
}

static void timer_model(uint64_t g) {
    Timer pending[TIMERS];
    size_t n = 0;
    uint64_t now = 0, last = 0, previous_id = 0;
    for (unsigned round = 0; round < 10000; ++round) {
        now += random_word() % 3;
        const unsigned op = random_word() >> 30;
        if (op < 2) {
            uint64_t delay = random_word() % 120;
            HomeResult r = smph_schedule(CPU, g, now, delay);
            if (n == TIMERS) {
                assert(r.status == FULL && !r.ticket);
            } else {
                assert(r.status == OK && r.deadline_ns == now + delay && r.ticket > previous_id);
                previous_id = r.ticket;
                pending[n++] = (Timer){ r.ticket, now + delay };
                qsort(pending, n, sizeof(Timer), compare);
            }
        } else if (op == 2 && n) {
            size_t i = random_word() % n;
            uint64_t id = pending[i].id;
            HomeResult r = smph_cancel(CPU, g, id);
            assert(r.status == OK && r.ticket == id && r.deadline_ns == pending[i].due);
            assert(smph_cancel(CPU, g, id).status == STALE);
            assert(smph_finish(CPU, g, id).status == OK);
            assert(smph_finish(CPU, g, id).status == STALE);
            for (++i; i < n; ++i) pending[i - 1] = pending[i];
            --n;
        } else {
            HomeResult r = smph_pop_expired(CPU, g, now);
            if (!n || pending[0].due > now) {
                assert(r.status == EMPTY && !r.ticket);
            } else {
                assert(r.status == OK && r.ticket == pending[0].id);
                assert(r.deadline_ns == pending[0].due && r.deadline_ns >= last);
                last = r.deadline_ns;
                assert(smph_cancel(CPU, g, r.ticket).status == STALE);
                assert(smph_finish(CPU, g, r.ticket).status == OK);
                for (size_t i = 1; i < n; ++i) pending[i - 1] = pending[i];
                --n;
            }
        }
        HomeResult next = smph_next_deadline(CPU, g);
        assert(next.status == (n ? OK : EMPTY));
        if (n) assert(next.ticket == pending[0].id && next.deadline_ns == pending[0].due);
    }
    for (size_t i = 0; i < n; ++i) {
        HomeResult r = smph_pop_expired(CPU, g, UINT64_MAX);
        assert(r.status == OK && r.ticket == pending[i].id);
        assert(smph_finish(CPU, g, r.ticket).status == OK);
    }
    assert(smph_next_deadline(CPU, g).status == EMPTY);
}

int main(void) {
    assert(smph_admit(64).status == STALE);
    HomeResult a = smph_admit(CPU);
    assert(a.status == OK && a.cpu == CPU && a.generation);
    uint64_t g = a.generation;
    HomeResult before = smph_observe(CPU, g);
    assert(before.status == OK && !before.epoch);
    assert(!smph_wake(CPU, g).needs_ipi);
    assert(smph_park(CPU, g, before.epoch).status == RETRY);
    assert(smph_park(CPU, g, smph_observe(CPU, g).epoch).status == OK);
    HomeResult w = smph_wake(CPU, g);
    assert(w.status == OK && w.needs_ipi && w.cpu == CPU && w.epoch == 2);
    assert(!smph_wake(CPU, g).needs_ipi);
    assert(smph_resume(CPU, g).epoch == 3);
    assert(smph_schedule(CPU, g, UINT64_MAX, 1).status == RANGE);
    timer_model(g);
    uint64_t tasks[TASKS];
    for (size_t i = 0; i < TASKS; ++i) {
        HomeResult t = smph_task_begin(CPU, g);
        assert(t.status == OK && t.ticket);
        tasks[i] = t.ticket;
    }
    assert(smph_task_begin(CPU, g).status == FULL);
    assert(smph_quiesce(CPU, g).status == OK);
    assert(smph_task_begin(CPU, g).status == CLOSED);
    for (size_t i = 0; i < TASKS; ++i) {
        assert(smph_retire(CPU, g).status == BUSY);
        assert(smph_finish(CPU, g, tasks[i]).status == OK);
        assert(smph_finish(CPU, g, tasks[i]).status == STALE);
    }
    assert(smph_retire(CPU, g).status == OK);
    uint64_t fresh = smph_admit(CPU).generation;
    assert(fresh > g && smph_wake(CPU, g).status == STALE);
    assert(smph_quiesce(CPU, fresh).status == OK);
    assert(smph_retire(CPU, fresh).status == OK);
    puts("PASS all 13 smph exports, 10000 ordered timer model steps, 256 task slots");
}
