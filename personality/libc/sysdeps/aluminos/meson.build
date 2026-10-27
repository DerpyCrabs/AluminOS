# Native static C personality. Closest examples: sysdeps/managarm and sysdeps/keyronex.
# Reuse mlibc's LP64 POSIX layouts/constants; this does not select Linux syscalls.
sysdep_supported_options = {
    'posix': true,
    'glibc': true,
    'bsd': true,
}
libc_include_dirs += include_directories('include')
if not headers_only
    libc_sources += files('sysdeps.cpp', 'glue.cpp')
endif
if not no_headers
    install_subdir('../../abis/linux', install_dir: get_option('includedir') / 'abi-bits',
        strip_directory: true)
endif
