#pragma once
#include <LibWeb/Platform/ImageCodecPlugin.h>
namespace AluminOSBrowser {
class ImageCodec final : public Web::Platform::ImageCodecPlugin {
public:
    virtual NonnullRefPtr<Core::Promise<Web::Platform::DecodedImage>> decode_image(ReadonlyBytes,
        Function<ErrorOr<void>(Web::Platform::DecodedImage&)>, Function<void(Error&)>) override;
};
}
