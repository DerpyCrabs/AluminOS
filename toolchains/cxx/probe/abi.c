#if !defined(__aluminos__) || defined(__linux__) || defined(__gnu_linux__)
#error Incorrect OS personality
#endif
#if __STDC_HOSTED__ != 0
#error Expected freestanding compilation
#endif
_Static_assert(sizeof(void *) == 8 && sizeof(long) == 8, "LP64 required");
_Static_assert(__BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__, "little endian required");
// Inspect generated assembly: ARM must read TPIDR_EL1; x86 uses FS.
// This is compile evidence only: the kernel does not yet establish either TLS ABI.
_Thread_local unsigned long aluminos_cxx_tls_probe;
unsigned long *aluminos_cxx_tls_address(void) { return &aluminos_cxx_tls_probe; }
double aluminos_cxx_fp_abi(double a, double b) { return a + b; }
