#include <aluminos/runtime-v1.h>
#include <stdint.h>
#include <string.h>
#include <mlibc/debug.hpp>
#include <mlibc/stack_protector.hpp>

uintptr_t __stack_chk_guard = 0;

namespace mlibc {

void initStackGuard(void *entropy) {
	if(entropy != nullptr) {
		memcpy(&__stack_chk_guard, entropy, sizeof(__stack_chk_guard));
	} else {
		// If no entropy is available, set it to the terminator canary
		__stack_chk_guard = 0;
		__stack_chk_guard |= ('\n' << 16);
		__stack_chk_guard |= (255 << 24);
	}
}

} // namespace mlibc

extern "C" [[noreturn]] void __stack_chk_fail() {
    // Diagnostic-only derivative: no allocation, formatting library or stack scan.
    // Keep the original panic below. Return address is this function's caller.
    uintptr_t caller = reinterpret_cast<uintptr_t>(__builtin_return_address(0));
    uintptr_t guard = __stack_chk_guard;
    char message[80];
    size_t used = 0;
    auto append = [&](char const* text) {
        while (*text)
            message[used++] = *text++;
    };
    auto hex = [&](uintptr_t value) {
        constexpr char digits[] = "0123456789abcdef";
        for (unsigned shift = sizeof(uintptr_t) * 8; shift; shift -= 4)
            message[used++] = digits[(value >> (shift - 4)) & 15];
    };
    append("aluminos-stack-check caller=0x");
    hex(caller);
    append(" guard=0x");
    hex(guard);
    message[used] = 0;
    aluminos_libc_v1_LibcLog(message);
	mlibc::panicLogger() << "Stack smashing detected!" << frg::endlog;
	__builtin_unreachable();
}

extern "C" [[noreturn, gnu::visibility("hidden")]] void __stack_chk_fail_local() {
	__stack_chk_fail();
};

