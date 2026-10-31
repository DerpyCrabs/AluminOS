// Execute the actual RustHost capacity-negotiation helper, without a guest.
#include <cassert>
#include <cstdint>
#include <iostream>
#include <string>
#include <utility>
#include <vector>
using u32=uint32_t;
struct Error {};
template<class T>struct ErrorOr {bool bad=false;T value{};ErrorOr(T value):value(std::move(value)){}ErrorOr(Error):bad(true){}bool is_error()const{return bad;}Error release_error(){return {};}T release_value(){return std::move(value);}};
template<>struct ErrorOr<void>{bool bad=false;ErrorOr()=default;ErrorOr(Error):bad(true){}bool is_error()const{return bad;}Error release_error(){return {};}void release_value(){}};
#define TRY(expr) ({auto result=(expr);if(result.is_error())return result.release_error();result.release_value();})
struct ByteBuffer {std::vector<uint8_t> bytes;uint8_t* data(){return bytes.data();}size_t size()const{return bytes.size();}ErrorOr<void> try_resize(size_t size){try{bytes.resize(size);return {};}catch(...){return Error{};}}};
struct TargetOutput {uint8_t* path;size_t capacity,size;uint32_t kind,reader;};
Error failed(){return {};}
#include "native-output.inc"
int main(){
    std::string expected(65536,'x');unsigned calls=0,consumed=0;TargetOutput output{};
    auto result=output_bytes([&](TargetOutput& out){calls++;out.size=expected.size();if(out.capacity<out.size)return 1u;for(size_t i=0;i<out.size;i++)out.path[i]=expected[i];out.kind=1;consumed++;return 0u;},output);
    assert(!result.is_error()&&calls==2&&consumed==1&&output.kind==1);
    auto buffer=result.release_value();assert(std::string(buffer.bytes.begin(),buffer.bytes.end())==expected);
    calls=0;auto rejected=output_bytes([&](TargetOutput&){calls++;return 1u;},output);
    assert(rejected.is_error()&&calls==1);
    calls=0;auto empty=output_bytes([&](TargetOutput& out){calls++;out.size=0;return 0u;},output);
    assert(!empty.is_error()&&calls==1&&empty.release_value().size()==0);
    std::cout<<"PASS actual native output: exact demand, one ready consumption, no fixed buffer\n";
}
