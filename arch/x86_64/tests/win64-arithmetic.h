#pragma once

// x87 remainder implementations can move the FPU status byte into
// arithmetic flags with POPFQ. User arithmetic must leave IF alone.
static void test_arithmetic_flags(void)
{
    unsigned long long before, after;
    double numerator = 17.0, denominator = 5.0, remainder;
    __asm__ volatile(
        "pushfq; popq %0\n\t"
        "fldl %4; fldl %3\n\t"
        "1: fprem; fnstsw %%ax; shrl $8, %%eax; andl $255, %%eax\n\t"
        "pushq %%rax; popfq; jp 1b\n\t"
        "pushfq; popq %1; fstpl %2; fstp %%st(0)"
        : "=&r"(before), "=&r"(after), "=m"(remainder)
        : "m"(numerator), "m"(denominator)
        : "rax", "cc", "memory", "st", "st(1)");
    if (remainder != 2.0 || !(before & 512) || !(after & 512))
        fail("arithmetic flags", (DWORD)after);
    Sleep(1);
    if (!(__readeflags() & 512))
        fail("resume flags", 0);
    write_str("WIN64 arithmetic_flags PASS\n");
}
