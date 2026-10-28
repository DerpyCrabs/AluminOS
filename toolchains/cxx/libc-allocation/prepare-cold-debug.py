#!/usr/bin/env python3
"""Transform only accepted malloc/free debug logging; writes reviewable source."""
import hashlib, pathlib, sys
EXPECTED='a52e4382442876a60975860474abc1f81d5eb7cd3456a7dcd85fcf8f56438bff'
def transform(text):
    start=text.index('void free(void *ptr) {')
    end=text.index('\nvoid *realloc(void *ptr, size_t size) {',start)
    old=text[start:end]
    expected='''void free(void *ptr) {
	// TODO: Print PID only if POSIX option is enabled.
	if (mlibc::globalConfig().debugMalloc) {
		mlibc::infoLogger() << "mlibc (PID ?): free() on "
				<< ptr << frg::endlog;
		if((uintptr_t)ptr & 1)
			mlibc::infoLogger() << __builtin_return_address(0) << frg::endlog;
	}
	getAllocator().free(ptr);
}

void *malloc(size_t size) {
	auto nptr = getAllocator().allocate(size);
	// TODO: Print PID only if POSIX option is enabled.
	if (mlibc::globalConfig().debugMalloc)
		mlibc::infoLogger() << "mlibc (PID ?): malloc() returns "
				<< nptr << frg::endlog;
	return nptr;
}
'''
    assert old==expected,'accepted malloc/free source drift'
    new='''// Debug-only logger construction stays out of the common allocation frame.
// Capture the free caller in free(), not in this helper.
[[gnu::noinline, gnu::cold]] static void log_free_debug(void *ptr, void *caller) {
	mlibc::infoLogger() << "mlibc (PID ?): free() on " << ptr << frg::endlog;
	if ((uintptr_t)ptr & 1)
		mlibc::infoLogger() << caller << frg::endlog;
}

[[gnu::noinline, gnu::cold]] static void log_malloc_debug(void *ptr) {
	mlibc::infoLogger() << "mlibc (PID ?): malloc() returns " << ptr << frg::endlog;
}

void free(void *ptr) {
	// TODO: Print PID only if POSIX option is enabled.
	if (mlibc::globalConfig().debugMalloc)
		log_free_debug(ptr, __builtin_return_address(0));
	getAllocator().free(ptr);
}

void *malloc(size_t size) {
	auto nptr = getAllocator().allocate(size);
	// TODO: Print PID only if POSIX option is enabled.
	if (mlibc::globalConfig().debugMalloc)
		log_malloc_debug(nptr);
	return nptr;
}
'''
    return text[:start]+new+text[end:]
if __name__=='__main__':
    src=pathlib.Path(sys.argv[1]);out=pathlib.Path(sys.argv[2]);data=src.read_bytes()
    assert hashlib.sha256(data).hexdigest()==EXPECTED,'accepted stdlib hash drift'
    assert not out.exists(),'refuse overwrite'
    out.parent.mkdir(parents=True,exist_ok=True);out.write_text(transform(data.decode()))
