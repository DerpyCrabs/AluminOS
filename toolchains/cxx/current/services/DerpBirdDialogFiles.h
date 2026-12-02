// SPDX-License-Identifier: MIT
#pragma once

#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/ScopeGuard.h>
#include <LibCore/Directory.h>
#include <LibCore/MimeData.h>
#include <LibCore/StandardPaths.h>
#include <LibWebCommon/HTML/SelectedFile.h>
#include <dirent.h>
#include <fcntl.h>
#include <unistd.h>

namespace AluminOS {

// The chooser exposes a user-visible mount independent of the profile root.
// Walk from its directory descriptor for each request, including final selection.
class DerpBirdDialogFiles {
public:
    static constexpr auto root = "/Downloads"sv;

    static ErrorOr<JsonValue> list(JsonObject const& request, StringView filter)
    {
        if (request.get_bool("places"sv).value_or(false)) {
            JsonObject place;
            place.set("uri"sv, root);
            place.set("label"sv, "Downloads"sv);
            JsonArray places;
            TRY(places.append(move(place)));
            return JsonValue(move(places));
        }
        auto folder = request.get_string("folder"sv);
        if (!folder.has_value()) return Error::from_errno(EINVAL);
        auto path = folder->bytes_as_string_view();
        auto directory = TRY(open_folder(path));
        if (auto name = request.get_string("mkdir"sv); name.has_value()) {
            if (!valid_name(name->bytes_as_string_view())) return Error::from_errno(EINVAL);
            if (mkdirat(directory->fd(), name->to_byte_string().characters(), 0700) < 0)
                return Error::from_syscall("mkdirat"sv, -errno);
            return JsonValue(TRY(String::formatted("{}/{}", path, *name)));
        }
        auto offset = request.get_integer<size_t>("offset"sv).value_or(0);
        auto hidden = request.get_bool("hidden"sv).value_or(false);
        auto search = request.get_string("search"sv).value_or(String {});
        auto* stream = fdopendir(directory->fd());
        if (!stream) return Error::from_syscall("fdopendir"sv, -errno);
        directory->leak_fd();
        ScopeGuard close_stream = [&] { closedir(stream); };
        JsonArray entries;
        JsonValue next;
        size_t matched = 0;
        for (;;) {
            errno = 0;
            auto* entry = readdir(stream);
            if (!entry) {
                if (errno) return Error::from_syscall("readdir"sv, -errno);
                break;
            }
            StringView name(entry->d_name, strlen(entry->d_name));
            if (!valid_name(name) || (!hidden && name.starts_with('.'))
                || (!search.is_empty() && !name.contains(search.bytes_as_string_view(), CaseSensitivity::CaseInsensitive)))
                continue;
            struct stat state {};
            if (fstatat(dirfd(stream), entry->d_name, &state, AT_SYMLINK_NOFOLLOW) < 0) {
                if (errno == ENOENT) continue;
                return Error::from_syscall("fstatat"sv, -errno);
            }
            if (!S_ISDIR(state.st_mode) && !S_ISREG(state.st_mode)) continue;
            if (S_ISREG(state.st_mode) && !filter.is_empty()) {
                auto mime = Core::guess_mime_type_based_on_filename(name);
                bool matches = filter.starts_with('.') ? name.ends_with(filter, CaseSensitivity::CaseInsensitive)
                    : filter.ends_with("/*"sv) ? mime.starts_with(filter.substring_view(0, filter.length() - 1))
                    : mime.equals_ignoring_ascii_case(filter);
                if (!matches) continue;
            }
            auto label = String::from_utf8(name);
            if (label.is_error()) continue;
            if (matched++ < offset) continue;
            if (entries.size() == 128) {
                next = matched - 1;
                break;
            }
            JsonObject row;
            row.set("label"sv, label.release_value());
            row.set("uri"sv, TRY(String::formatted("{}/{}", path, name)));
            row.set("directory"sv, S_ISDIR(state.st_mode));
            TRY(entries.append(move(row)));
        }
        JsonObject result;
        result.set("folder"sv, *folder);
        result.set("path"sv, *folder);
        result.set("parent"sv, path == root ? JsonValue {} : JsonValue(path.substring_view(0, path.find_last('/').value())));
        result.set("entries"sv, move(entries));
        result.set("next"sv, move(next));
        return JsonValue(move(result));
    }

    static ErrorOr<IPC::File> open_file(StringView path)
    {
        auto separator = path.find_last('/');
        if (!separator.has_value()) return Error::from_errno(EINVAL);
        auto name = path.substring_view(*separator + 1);
        if (!valid_name(name)) return Error::from_errno(EINVAL);
        auto parent = TRY(open_folder(path.substring_view(0, *separator)));
        auto fd = openat(parent->fd(), ByteString(name).characters(), O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) return Error::from_syscall("openat"sv, -errno);
        auto file = IPC::File::adopt_fd(fd);
        struct stat state {};
        if (fstat(fd, &state) < 0) return Error::from_syscall("fstat"sv, -errno);
        if (!S_ISREG(state.st_mode)) return Error::from_errno(EINVAL);
        return file;
    }

    static ErrorOr<Web::HTML::SelectedFile> select(StringView path)
    {
        auto file = TRY(open_file(path));
        auto name = path.substring_view(path.find_last('/').value() + 1);
        return Web::HTML::SelectedFile { Utf16String::from_utf8(name), move(file) };
    }

private:
    static ErrorOr<NonnullOwnPtr<Core::File>> own_directory(int fd)
    {
        auto file = Core::File::adopt_fd(fd, Core::File::OpenMode::Read);
        if (file.is_error()) close(fd);
        return file;
    }

    static bool valid_name(StringView name)
    {
        return !name.is_empty() && name != "."sv && name != ".."sv && !name.contains('/') && !name.contains('\0');
    }

    static ErrorOr<NonnullOwnPtr<Core::File>> open_folder(StringView path)
    {
        if (path != root && !path.starts_with("/Downloads/"sv)) return Error::from_errno(EACCES);
        if (path.length() > 4096 || path.ends_with('/') || path.contains("//"sv)) return Error::from_errno(EINVAL);
        auto native = Core::StandardPaths::downloads_directory();
        TRY(Core::Directory::create(native, Core::Directory::CreateDirectories::Yes, 0700));
        constexpr int flags = O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_DIRECTORY;
        int fd = open(native.characters(), flags);
        if (fd < 0) return Error::from_syscall("open"sv, -errno);
        auto current = TRY(own_directory(fd));
        for (auto component : path.substring_view(root.length()).split_view('/')) {
            if (!valid_name(component)) return Error::from_errno(EACCES);
            fd = openat(current->fd(), ByteString(component).characters(), flags);
            if (fd < 0) return Error::from_syscall("openat"sv, -errno);
            current = TRY(own_directory(fd));
        }
        return current;
    }
};
}
