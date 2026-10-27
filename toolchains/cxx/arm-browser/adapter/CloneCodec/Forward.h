#pragma once
#include <AK/Error.h>
#include <AK/Vector.h>
namespace CloneCodec {
class Encoder; class Decoder; class MessageBuffer;
template<typename T> ErrorOr<void> encode(Encoder&, T const&);
template<typename T> ErrorOr<T> decode(Decoder&);
using MessageDataType = Vector<u8, 1024>;
}
