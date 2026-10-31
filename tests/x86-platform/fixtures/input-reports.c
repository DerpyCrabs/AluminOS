#include <assert.h>
#include <stdio.h>
#include "input-reports.h"
struct Entry { uint8_t event[8]; void *transport; };
static struct Entry queue[INPUT_PENDING_LIMIT];
static size_t count;
static void event(uint16_t type,uint16_t code,uint32_t value) {
    assert(count<INPUT_PENDING_LIMIT);
    queue[count++]=(struct Entry){{type,type>>8,code,code>>8,value,value>>8,value>>16,value>>24},NULL};
}
static void sync_report(void) {event(0,0,0);count=input_report_compact(queue,sizeof(queue[0]),count);}
static void motion(unsigned value) {event(3,0,value);event(3,1,value+1);sync_report();}
static void pop(size_t expected) {
    size_t actual=input_report_front(queue,sizeof(queue[0]),count);assert(actual==expected);
    count-=actual;memmove(queue,queue+actual,count*sizeof(queue[0]));
}
int main(void) {
    assert(input_report_room(INPUT_PENDING_LIMIT-1));
    assert(!input_report_room(INPUT_PENDING_LIMIT));assert(!input_report_room(SIZE_MAX));
    for(unsigned i=0;i<10000;i++){motion(i);assert(count==3);}
    assert(queue[0].event[4]==(9999&255));assert(queue[1].event[4]==(10000&255));
    event(1,272,1);sync_report();motion(42);event(1,272,0);sync_report();
    assert(count==10);pop(3);assert(queue[0].event[4]==1);pop(2);
    assert(queue[0].event[4]==42);pop(3);assert(queue[0].event[4]==0);pop(2);assert(!count);
    event(3,0,1);event(3,1,2);assert(input_report_front(queue,sizeof(queue[0]),count)==0);
    sync_report();pop(3);
    /* A larger report ending in X/Y/SYN must not be truncated to three events. */
    event(3,2,10);motion(20);motion(30);assert(count==7);pop(4);pop(3);
    /* Neither keyboard/wheel reports nor two separate sync boundaries vanish. */
    event(1,30,1);sync_report();event(2,8,1);sync_report();motion(9);
    assert(count==7);pop(2);pop(2);pop(3);
    for(unsigned i=0;i<INPUT_PENDING_LIMIT/2;i++){event(1,30,i&1);sync_report();}
    assert(count==INPUT_PENDING_LIMIT);
    for(unsigned i=0;i<INPUT_PENDING_LIMIT/2;i++){assert(queue[0].event[4]==(i&1));pop(2);}
    assert(!count);
    puts("PASS bounded pending motion, edge order, complete reports and boundaries");
}
