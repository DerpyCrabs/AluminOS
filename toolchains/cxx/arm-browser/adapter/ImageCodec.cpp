#include <AluminOSBrowser/ImageCodec.h>
#include <AluminOSBrowser/OwnedTask.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/ImageFormats/ImageDecoder.h>
namespace AluminOSBrowser {
static ErrorOr<Web::Platform::DecodedImage> decode(ReadonlyBytes bytes)
{
    auto decoder = TRY(Gfx::ImageDecoder::try_create_for_raw_bytes(bytes));
    if (!decoder) return Error::from_string_literal("Unsupported image format");
    Web::Platform::DecodedImage image;
    image.is_animated = decoder->is_animated();
    image.loop_count = decoder->loop_count();
    image.color_space = TRY(decoder->color_space());
    for (size_t i = 0; i < decoder->frame_count(); ++i) {
        auto frame = TRY(decoder->frame(i));
        TRY(image.frames.try_append({ move(frame.image), static_cast<size_t>(frame.duration) }));
    }
    return image;
}
NonnullRefPtr<Core::Promise<Web::Platform::DecodedImage>> ImageCodec::decode_image(ReadonlyBytes bytes,
    Function<ErrorOr<void>(Web::Platform::DecodedImage&)> resolved, Function<void(Error&)> rejected)
{
    aluminos_browser_v1_assert_owner_thread();
    auto promise = Core::Promise<Web::Platform::DecodedImage>::construct();
    promise->on_resolution = move(resolved);
    promise->on_rejection = move(rejected);
    auto copy = ByteBuffer::copy(bytes);
    if (copy.is_error()) { promise->reject(copy.release_error()); return promise; }
    aluminos_browser_v1_enqueue(owned_task([promise, bytes = copy.release_value()] {
        auto image = decode(bytes);
        if (image.is_error()) promise->reject(image.release_error());
        else promise->resolve(image.release_value());
    }));
    return promise;
}
}
