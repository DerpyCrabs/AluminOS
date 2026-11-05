// SPDX-License-Identifier: MIT
#include <LibWebView/Profile.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <stdint.h>
#include <sys/stat.h>
#include <unistd.h>

uint32_t current_filesystem_probe()
{
    auto previous = umask(0);
    if (mkdir("/native-profile-unsupported", 0777) != -1 || errno != ENOTSUP) return 151;
    if (mkdir("/native-profile", 0700) != 0) return 152;
    if (mkdir("/native-profile", 0700) != -1 || errno != EEXIST) return 153;
    if (chdir("/native-profile") != 0 || mkdir("cache", 0700) != 0) return 154;
    auto fd = open("cache/state", O_CREAT | O_WRONLY | O_EXCL, 0600);
    if (fd < 0 || write(fd, "owned", 5) != 5 || close(fd) != 0) return 155;
    struct stat state {};
    if (stat("cache/state", &state) != 0 || state.st_size != 5 || !S_ISREG(state.st_mode)) return 156;
    if (mkdir("cache/state/child", 0700) != -1 || errno != ENOTDIR) return 157;
    if (mkdir("absent/child", 0700) != -1 || errno != ENOENT) return 158;
    if (mkdir("readonly", 0500) != 0 || mkdir("readonly/child", 0700) != -1 || errno != EACCES) return 159;
    umask(0077);
    if (mkdir("private", 0777) != 0 || stat("private", &state) != 0 || (state.st_mode & 0777) != 0700) return 160;
    umask(previous);
    if (chdir("/") != 0) return 161;
    WebView::ProfileSelection selection { .path = "/native-profile/browser" };
    WebView::ProfileRoots roots { "/", "/", "/", "/", "/" };
    auto profile = WebView::Profile::create(selection, roots);
    if (profile.is_error()) { fprintf(stderr, "current-profile: error=%s\n", profile.error().is_errno() ? strerror(profile.error().code()) : "profile failure"); return 162; }
    for (auto const& path : { profile.value().paths().config, profile.value().paths().data, profile.value().paths().cache, profile.value().paths().runtime })
        if (stat(path.characters(), &state) != 0 || !S_ISDIR(state.st_mode) || (state.st_mode & 0777) != 0700) return 163;
    if (profile.value().paths().identity != "/native-profile/browser"sv || profile.value().is_temporary()) return 164;
    if (WebView::Profile::create(selection, roots).is_error()) return 165;
    fprintf(stderr, "current-filesystem: profile-dirs=created cwd-capability=verified relative-file=verified umask=applied unsupported-grants=rejected parent-authority=enforced upstream-profile=created profile-reopen=verified\n");
    return 0;
}
