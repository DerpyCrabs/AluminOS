/* SPDX-License-Identifier: MIT */
#include <errno.h>

/* Use the selected C runtime's errno ABI, never assume a TLS layout in Rust. */
int aluminos_mesa_errno(void)
{
    return errno;
}
