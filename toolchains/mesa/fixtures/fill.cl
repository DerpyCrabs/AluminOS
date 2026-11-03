// Original compiler-generator fixture; no GPU execution is claimed here.
void nvk_port_fill(__global unsigned *dst, unsigned index, unsigned value)
{
    dst[index] = value;
}
