/* ELF layout fixture only. Never booted or executed; no runtime stub symbols. */
_Thread_local __attribute__((aligned(64))) unsigned char initialized_tls[3] = {1, 2, 3};
_Thread_local unsigned char zero_tls[5];
unsigned char *aluminos_tls_layout_anchor(void);
unsigned char *aluminos_tls_layout_anchor(void) { return initialized_tls; }
unsigned char *aluminos_tls_layout_zero(void);
unsigned char *aluminos_tls_layout_zero(void) { return zero_tls; }
