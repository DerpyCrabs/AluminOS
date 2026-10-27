#include "../../personality/libc/browser/include/aluminos/browser-v1.h"
_Static_assert(sizeof(AluminosBrowserBytes)==16, "bytes");
_Static_assert(sizeof(AluminosBrowserHeader)==32, "header");
_Static_assert(sizeof(AluminosBrowserRequest)==80, "request");
_Static_assert(offsetof(AluminosBrowserRequest, cache_mode)==72, "cache");
_Static_assert(sizeof(AluminosBrowserFrame)==56, "frame");
_Static_assert(offsetof(AluminosBrowserFrame, release_on_engine_thread)==48, "release");
