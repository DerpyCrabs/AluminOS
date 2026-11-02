#include "src/base/SkUtils.h"
using Pixels = unsigned __attribute__((ext_vector_type(4)));
using Floats = float __attribute__((ext_vector_type(4)));
extern "C" void raster_copy(unsigned char* destination, unsigned char const* source)
{
    auto pixels = sk_unaligned_load<Pixels>(source);
    // The raster pipeline carries integer masks through floating vector types.
    auto carrier = sk_bit_cast<Floats>(pixels);
    sk_unaligned_store(destination, sk_bit_cast<Pixels>(carrier));
}
