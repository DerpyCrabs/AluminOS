# Native static components; no ELF interpreter or target shared libraries.
set(UNIX TRUE)
set(CMAKE_EXECUTABLE_SUFFIX "")
set_property(GLOBAL PROPERTY TARGET_SUPPORTS_SHARED_LIBS FALSE)
