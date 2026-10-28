#include <stdint.h>
#include <stdio.h>
extern "C" uint32_t aluminos_libc_memory_latency_probe();
extern "C" void aluminos_libc_v1_LibcLog(const char* s){fputs(s,stdout);}
int main(){return aluminos_libc_memory_latency_probe()?1:0;}
