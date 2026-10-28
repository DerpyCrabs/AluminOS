// Existing lazy foreground initialization can occur during startup50 environment
// import; this later constructor is idempotent, as in the accepted allocator.
extern "C" void aluminos_rpmalloc_ensure_ready() noexcept;
__attribute__((constructor(101))) static void initialize_native_allocator() {
    aluminos_rpmalloc_ensure_ready();
}
