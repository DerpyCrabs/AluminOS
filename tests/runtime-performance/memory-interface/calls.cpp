#include <cstring>
extern "C" {
using Copy=void*(*)(void*,const void*,size_t);
using Fill=void*(*)(void*,int,size_t);
void *copy16(void*,const void*); void *move16(void*,const void*); void *fill16(void*);
void *copy_dynamic(void*,const void*,size_t); void *move_dynamic(void*,const void*,size_t);
void *fill_dynamic(void*,int,size_t);
Copy copy_address(); Copy move_address(); Fill fill_address();
void *copy16(void *d,const void*s) { return std::memcpy(d,s,16); }
void *move16(void *d,const void*s) { return std::memmove(d,s,16); }
void *fill16(void *d) { return std::memset(d,0x123,16); }
void *copy_dynamic(void *d,const void*s,size_t n) { return std::memcpy(d,s,n); }
void *move_dynamic(void *d,const void*s,size_t n) { return std::memmove(d,s,n); }
void *fill_dynamic(void *d,int value,size_t n) { return std::memset(d,value,n); }
Copy copy_address() { return &std::memcpy; }
Copy move_address() { return &std::memmove; }
Fill fill_address() { return &std::memset; }
}
