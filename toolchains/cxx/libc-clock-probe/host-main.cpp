#include <stdint.h>
#include <stdio.h>
extern "C" uint32_t aluminos_libc_clock_probe();
extern "C" void aluminos_libc_v1_LibcLog(const char*s){fputs(s,stdout);}
int main(){return static_cast<int>(aluminos_libc_clock_probe());}
