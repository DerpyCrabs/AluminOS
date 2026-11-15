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
#include <sys/stat.h>
#include <fcntl.h>
#include <unistd.h>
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
    bool eligible=true;
    bool allows_seek_refill(){return eligible&&_type==stream_type::file_like;}
    int _init_bufmode(){return 0;}
    int _init_type(){return 0;}
    void _ensure_allocation(){}
    int io_read(char *out,size_t length,size_t *actual){
        reads.push_back(length);
        if(failure)return failure;
        *actual=std::min({length,cap,(position < data.size() ? data.size()-position : 0)});
        if(*actual)memcpy(out,data.data()+position,*actual);position+=*actual;return 0;
    }
    int io_write(const char *in,size_t length,size_t *actual){
        ++writes;write_requests.push_back(length);
        if(fail_write==writes)return EIO;
        length=std::min(length,write_cap);data.resize(std::max(data.size(),position+length));
        memcpy(data.data()+position,in,length);position+=length;*actual=length;return 0;
    }
    int io_seek(off_t offset,int whence,off_t *actual){
        ++seeks;if(_type==stream_type::pipe_like)return ESPIPE;
        if(whence==SEEK_SET)position=0;
        else if(whence==SEEK_END)position=data.size();
        else assert(whence==SEEK_CUR);
        if(off_t(position)+offset<0)return EINVAL;
        position=off_t(position)+offset;*actual=position;return 0;
    }
    int read(char*,size_t,size_t*);
    int write(const char*,size_t,size_t*);
    int unget(char);
    int tell(off_t*);
    int seek(off_t,int);
    void purge();
    int _write_back();
    int _reset();
};
struct fd_file {int _fd;bool allows_seek_refill();};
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
    if(argc==2&&!strcmp(argv[1],"seek")){
        abstract_file f;char c;size_t n;off_t at;
        CHECK(f.read(&c,1,&n)==0);CHECK(f.unget('Z')=='Z');
        f.__status_bits |= __MLIBC_EOF_BIT;
        CHECK(f.seek(200,SEEK_SET)==0);
        CHECK(!(f.__status_bits&__MLIBC_EOF_BIT));
        CHECK(f.tell(&at)==0&&at==200);
        CHECK(f.read(&c,1,&n)==0&&c==f.data[200]);
        CHECK(f.reads.size()==1);
        CHECK(f.seek(4096,SEEK_SET)==0&&f.tell(&at)==0&&at==4096);
        CHECK(f.seek(9001,SEEK_SET)==0&&f.tell(&at)==0&&at==9001);
        f.failure=EIO;CHECK(f.seek(16001,SEEK_SET)==0);
        CHECK(f.read(&c,1,&n)==EIO);
        abstract_file shortfile(12);CHECK(shortfile.read(&c,1,&n)==0);
        CHECK(shortfile.seek(11,SEEK_SET)==0);
        CHECK(shortfile.read(&c,1,&n)==0&&c==shortfile.data[11]);
        abstract_file pipe;pipe._type=stream_type::pipe_like;
        CHECK(pipe.read(&c,1,&n)==0);CHECK(pipe.seek(0,SEEK_SET)==ESPIPE);
        CHECK(pipe.read(&c,1,&n)==0&&c==pipe.data[1]);
        abstract_file w;CHECK(w.write("abc",3,&n)==0);
        CHECK(w.seek(0,SEEK_SET)==0&&w.writes==1);
        return 0;
    }
    if(argc==2&&!strcmp(argv[1],"seek-refill")){
        abstract_file f;char c;size_t n;off_t at;
        CHECK(f.seek(9001,SEEK_SET)==0&&f.tell(&at)==0&&at==9001);
        CHECK(f.reads.size()==1&&f.position==12288);
        CHECK(f.read(&c,1,&n)==0&&c==f.data[9001]&&f.reads.size()==1);
        abstract_file disabled;disabled.eligible=false;
        CHECK(disabled.seek(9001,SEEK_SET)==0&&disabled.reads.empty()&&disabled.position==9001);
        abstract_file unbuffered;unbuffered._bufmode=buffer_mode::no_buffer;
        CHECK(unbuffered.seek(9001,SEEK_SET)==0&&unbuffered.reads.empty());
        abstract_file shortfile(9002);shortfile.cap=2;
        CHECK(shortfile.seek(9001,SEEK_SET)==0&&shortfile.tell(&at)==0&&at==9001);
        CHECK(shortfile.read(&c,1,&n)==0&&n==1&&c==shortfile.data[9001]);
        CHECK(shortfile.seek(12000,SEEK_SET)==0&&shortfile.tell(&at)==0&&at==12000);
        CHECK(shortfile.read(&c,1,&n)==0&&n==0);
        abstract_file failed;failed.failure=EIO;
        CHECK(failed.seek(9001,SEEK_SET)==0&&failed.tell(&at)==0&&at==9001);
        CHECK(!(failed.__status_bits&__MLIBC_ERROR_BIT));
        abstract_file update;CHECK(update.write("abc",3,&n)==0);
        CHECK(update.seek(9001,SEEK_SET)==0&&update.reads.empty());
        CHECK(update.read(&c,1,&n)==0&&c==update.data[9001]);
        return 0;
    }
    if(argc==2&&!strcmp(argv[1],"seek-capability")){
        char path[]="/tmp/aluminos-stream-XXXXXX";int rw=mkstemp(path);CHECK(rw>=0);
        int ro=open(path,O_RDONLY),wo=open(path,O_WRONLY);unlink(path);CHECK(ro>=0&&wo>=0);
        errno=EDOM;CHECK(fd_file{rw}.allows_seek_refill()&&errno==EDOM);
        CHECK(fd_file{ro}.allows_seek_refill());CHECK(!fd_file{wo}.allows_seek_refill());
        int pipes[2];CHECK(pipe(pipes)==0);CHECK(!fd_file{pipes[0]}.allows_seek_refill());
        int directory=open("/tmp",O_RDONLY|O_DIRECTORY);CHECK(directory>=0&&!fd_file{directory}.allows_seek_refill());
        close(directory);close(pipes[0]);close(pipes[1]);close(ro);close(wo);close(rw);
        CHECK(!fd_file{-1}.allows_seek_refill());return 0;
    }
    bool bulk=argc==2&&!strcmp(argv[1],"bulk");
    if(bulk){
        abstract_file f;std::vector<char> out(130000);
        CHECK(read_all(f,out.data(),out.size())==out.size());
        CHECK(std::equal(out.begin(),out.end(),f.data.begin()));
        CHECK(f.reads==std::vector<size_t>({126976,61440,4096}));
        CHECK(f.__valid_limit-f.__offset==4096-(130000-126976));
        size_t calls=f.reads.size();char next[64];
        CHECK(read_all(f,next,sizeof(next))==sizeof(next));
        CHECK(std::equal(next,next+sizeof(next),f.data.begin()+out.size()));
        CHECK(f.reads.size()==calls);
        CHECK(f.seeks==0);
        off_t at;CHECK(f.tell(&at)==0&&at==130064);return 0;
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
