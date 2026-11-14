// SPDX-License-Identifier: MIT
// Only I/O and initial stream setup are simulated. Methods below are extracted
// verbatim from the authenticated source and its corrected derivative.
#include <algorithm>
#include <cassert>
#include <cerrno>
#include <cstdio>
#include <cstring>
#include <limits>
#include <vector>
#include <sys/types.h>
// mlibc exposes the C memchr signature to its implementation; glibc's C++
// overload adds const qualification. Match the implementation header contract.
static void *mlibc_memchr(const void *p,int c,size_t n){return const_cast<void *>(std::memchr(p,c,n));}
#define memchr mlibc_memchr
namespace frg { using std::min; using std::max; }
#define __ensure(x) assert(x)
constexpr unsigned __MLIBC_ERROR_BIT=1, __MLIBC_EOF_BIT=2;
constexpr bool globallyDisableBuffering=false;
constexpr size_t ungetBufferSize=8;
enum class buffer_mode { no_buffer, full_buffer, line_buffer };
enum class stream_type { file_like, pipe_like };
struct abstract_file {
    char storage[4104]{};
    char *__buffer_ptr=storage+8, *__unget_ptr=storage+8;
    size_t __buffer_size=4096, __offset=0, __io_offset=0, __valid_limit=0;
    size_t __dirty_begin=0, __dirty_end=0;
    unsigned __io_mode=0, __status_bits=0;
    stream_type _type=stream_type::file_like;
    buffer_mode _bufmode=buffer_mode::full_buffer;
    std::vector<char> data;
    std::vector<size_t> reads;
    size_t position=0, cap=65536, seeks=0, writes=0;
    int failure=0;
    size_t write_cap=65536, fail_write=0;
    std::vector<size_t> write_requests;
    explicit abstract_file(size_t size=200000):data(size) {
        for(size_t i=0;i<size;++i)data[i]=char(i%251);
    }
    int _init_bufmode(){return 0;}
    int _init_type(){return 0;}
    void _ensure_allocation(){}
    int io_read(char *out,size_t length,size_t *actual){
        reads.push_back(length);
        if(failure)return failure;
        *actual=std::min({length,cap,data.size()-position});
        memcpy(out,data.data()+position,*actual);position+=*actual;return 0;
    }
    int io_write(const char *in,size_t length,size_t *actual){
        ++writes;write_requests.push_back(length);
        if(fail_write==writes)return EIO;
        length=std::min(length,write_cap);data.resize(std::max(data.size(),position+length));
        memcpy(data.data()+position,in,length);position+=length;*actual=length;return 0;
    }
    int io_seek(off_t offset,int whence,off_t *actual){
        ++seeks;if(_type==stream_type::pipe_like)return ESPIPE;
        assert(whence==SEEK_CUR);assert(off_t(position)+offset>=0);
        position=off_t(position)+offset;*actual=position;return 0;
    }
    int read(char*,size_t,size_t*);
    int write(const char*,size_t,size_t*);
    int unget(char);
    int tell(off_t*);
    int _write_back();
    int _reset();
};
// ACTUAL_MLIBC_METHODS
static size_t read_all(abstract_file &file,char *out,size_t length){
    size_t total=0;
    while(total<length){size_t n=0;if(file.read(out+total,length-total,&n)||!n)break;total+=n;}
    return total;
}
#define CHECK(x) do { if(!(x)){fprintf(stderr,"line %d: %s\n",__LINE__,#x);return 1;} } while(0)
int main(int argc,char **argv){
    if(argc==2&&!strcmp(argv[1],"unget-eof")){
        abstract_file f(0);CHECK(f.unget('Z')=='Z');char out[2];size_t n=0;
        CHECK(read_all(f,out,2)==1&&out[0]=='Z');
        CHECK(f.__status_bits&__MLIBC_EOF_BIT);return 0;
    }
    if(argc==2&&!strcmp(argv[1],"unget-error")){
        abstract_file f;f.failure=EIO;CHECK(f.unget('Z')=='Z');char out[9000];
        CHECK(read_all(f,out,sizeof(out))==1&&out[0]=='Z');
        CHECK(f.__status_bits&__MLIBC_ERROR_BIT);return 0;
    }
    if(argc==2&&!strcmp(argv[1],"write")){
        abstract_file f(0);std::vector<char> data(9000,'W');size_t n;off_t at;
        CHECK(f.write("abc",3,&n)==0&&n==3);
        CHECK(f.write(data.data(),9000,&n)==0&&n==9000);
        CHECK(f.tell(&at)==0&&at==9003);
        CHECK(f.write_requests.size()==2&&f.write_requests[1]==9000);
        CHECK(!memcmp(f.data.data(),"abc",3));
        CHECK(std::equal(data.begin(),data.end(),f.data.begin()+3));
        abstract_file r;char c;CHECK(r.read(&c,1,&n)==0);
        CHECK(r.write(data.data(),9000,&n)==0&&n==9000);
        CHECK(r.tell(&at)==0&&at==9001);
        CHECK(std::equal(data.begin(),data.end(),r.data.begin()+1));
        abstract_file e(0);e.write_cap=5000;
        CHECK(e.write(data.data(),9000,&n)==0&&n==5000);
        e.fail_write=2;n=0;CHECK(e.write(data.data(),9000,&n)==EIO&&n==0);
        CHECK(e.__status_bits&__MLIBC_ERROR_BIT);
        CHECK(e.tell(&at)==0&&at==5000);
        abstract_file line(0);line._bufmode=buffer_mode::line_buffer;
        CHECK(line.write("abc\ndef",7,&n)==0&&n==4&&line.position==4);
        CHECK(line.write(data.data(),9000,&n)==0&&n==4092&&line.writes==1);
        return 0;
    }
    bool bulk=argc==2&&!strcmp(argv[1],"bulk");
    if(bulk){
        abstract_file f;std::vector<char> out(130000);
        CHECK(read_all(f,out.data(),out.size())==out.size());
        CHECK(std::equal(out.begin(),out.end(),f.data.begin()));
        CHECK(f.reads.size()<=3&&f.reads.front()==out.size());
        CHECK(f.seeks==0);return 0;
    }
    for(bool pipe:{false,true}){
        abstract_file f;if(pipe)f._type=stream_type::pipe_like;
        char first;size_t n;CHECK(f.read(&first,1,&n)==0&&n==1&&first==f.data[0]);
        CHECK(f.unget('Z')=='Z');
        std::vector<char> out(80000);CHECK(read_all(f,out.data(),out.size())==out.size());
        CHECK(out[0]=='Z');CHECK(std::equal(out.begin()+1,out.end(),f.data.begin()+1));
        CHECK(f.seeks==0);
        if(!pipe){off_t at;CHECK(f.tell(&at)==0&&at==80000);}
    }
    { abstract_file f(15000);f.cap=137;std::vector<char> out(20000);
      CHECK(read_all(f,out.data(),out.size())==15000);CHECK(std::equal(f.data.begin(),f.data.end(),out.begin()));
      CHECK(f.__status_bits&__MLIBC_EOF_BIT);CHECK(!(f.__status_bits&__MLIBC_ERROR_BIT));
      off_t at;CHECK(f.tell(&at)==0&&at==15000); }
    { abstract_file f;f.failure=EIO;std::vector<char> out(9000);size_t n=0;
      CHECK(f.read(out.data(),out.size(),&n)==EIO);CHECK(f.__status_bits&__MLIBC_ERROR_BIT);
      CHECK(!(f.__status_bits&__MLIBC_EOF_BIT));CHECK(f.position==0); }
    { abstract_file f;size_t n;char first;CHECK(f.read(&first,1,&n)==0);
      f.failure=EIO;std::vector<char> out(9000);
      CHECK(f.read(out.data(),out.size(),&n)==0&&n==4095);
      CHECK(f.read(out.data(),out.size(),&n)==EIO); }
    { abstract_file f;std::vector<char> written(4096,'W');size_t n;
      CHECK(f.write(written.data(),written.size(),&n)==0&&n==4096);
      std::vector<char> out(9000);CHECK(read_all(f,out.data(),out.size())==out.size());
      CHECK(f.writes==1);CHECK(std::equal(written.begin(),written.end(),f.data.begin()));
      CHECK(std::equal(out.begin(),out.end(),f.data.begin()+4096)); }
    return 0;
}
