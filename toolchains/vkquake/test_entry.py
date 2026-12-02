from pathlib import Path
import subprocess
import tempfile
import unittest

class GameEntry(unittest.TestCase):
    def test_bounded_launch_arguments_reach_real_entry(self):
        root=Path(__file__).resolve().parents[2];source=Path(__file__).with_name('entry.c')
        parent=root/'target/quake-entry-tests';parent.mkdir(parents=True,exist_ok=True)
        program=r'''
#define _GNU_SOURCE
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static const char *input;static size_t bytes;static int calls;static int request_quit;
static FILE *command_file(const char *path,const char *mode) {
 assert(!strcmp(path,"/native/quake-command") && !strcmp(mode,"rb"));
 if(!input)return NULL;
 FILE *f=tmpfile();assert(f);assert(fwrite(input,1,bytes,f)==bytes);rewind(f);return f;
}
#define fopen command_file
#include "ENTRY"
#undef fopen
static bool graphics_ready=true;
static unsigned graphics_stops;
bool aluminos_desktop_sdl_start(unsigned int application,uint64_t source){return application == 3 && source == 257 && graphics_ready;}
void aluminos_desktop_sdl_stop(void){graphics_stops++;}
__asm__(".pushsection .data\n.globl __vkquake_data_start, __vkquake_data_end\n.hidden __vkquake_data_start, __vkquake_data_end\n__vkquake_data_start: .byte 51\n__vkquake_data_end:\n.popsection");
__asm__(".pushsection .bss\n.globl __vkquake_bss_start, __vkquake_bss_end\n.hidden __vkquake_bss_start, __vkquake_bss_end\n__vkquake_bss_start: .skip 1\n__vkquake_bss_end:\n.popsection");
void aluminos_vkquake_allocator_done(void) {
 assert(__vkquake_data_start[0]==52 && __vkquake_bss_start[0]==1);
}
static pthread_t initial_thread;
static pthread_barrier_t rendezvous;
static bool hold_game;
int aluminos_vkquake_main(int argc,char **argv) {
 if (!pthread_equal(pthread_self(),initial_thread)) {
  pthread_attr_t attr; size_t stack_bytes;
  assert(pthread_getattr_np(pthread_self(),&attr)==0);
  assert(pthread_attr_getstacksize(&attr,&stack_bytes)==0);
  assert(stack_bytes>=16u*1024u*1024u);
  assert(pthread_attr_destroy(&attr)==0);
 }
 assert(__vkquake_data_start[0]++==51 && __vkquake_bss_start[0]++==0);
 if (hold_game) {
  pthread_barrier_wait(&rendezvous);
  pthread_barrier_wait(&rendezvous);
 }
 calls++;assert(argc==4 && !argv[argc]);
 assert(!strcmp(argv[0],"vkquake") && !strcmp(argv[1],"-basedir") && !strcmp(argv[2],"/native/quake") && !strcmp(argv[3],"-current"));
 if(request_quit)aluminos_vkquake_exit(request_quit==2);
 return 7;
}
int main(void) {
 initial_thread=pthread_self();
 static const char valid[]="vkquake\0-basedir\0/native/quake\0-current";
 input=valid;bytes=sizeof(valid);assert(aluminos_vkquake_entry_v1()==7 && calls==1);
 bytes--;assert(aluminos_vkquake_entry_v1()==253 && calls==1);
 input="";bytes=1;assert(aluminos_vkquake_entry_v1()==253 && calls==1);
 input=NULL;assert(aluminos_vkquake_entry_v1()==253 && calls==1);
 char *argv[]={"vkquake","-basedir","/native/quake","-current",NULL};
 assert(aluminos_vkquake_run(4,argv)==7 && calls==2);
 request_quit=1;assert(aluminos_vkquake_run(4,argv)==0 && calls==3);
 request_quit=2;assert(aluminos_vkquake_run(4,argv)==1 && calls==4);
 request_quit=0;assert(aluminos_vkquake_run(4,argv)==7 && calls==5);
 assert(!aluminos_vkquake_launch("invalid",7,257));
 graphics_ready=false;
 assert(aluminos_vkquake_launch(NULL,0,257));
 aluminos_vkquake_join();assert(calls==5 && graphics_stops==0);
 graphics_ready=true;
 assert(pthread_barrier_init(&rendezvous,NULL,2)==0);
 hold_game=true;
 assert(aluminos_vkquake_launch("-current",9,257));
 pthread_barrier_wait(&rendezvous);
 assert(aluminos_vkquake_run(4,argv)==253);
 assert(__vkquake_data_start[0]==52 && __vkquake_bss_start[0]==1);
 pthread_barrier_wait(&rendezvous);
 aluminos_vkquake_join();assert(calls==6);
 hold_game=false;assert(pthread_barrier_destroy(&rendezvous)==0);
 assert(aluminos_vkquake_launch(NULL,0,257));
 aluminos_vkquake_join();assert(calls==7 && graphics_stops==2);
 static char large[4096];memset(large,'a',sizeof(large));large[4095]=0;
 input=large;bytes=sizeof(large);assert(aluminos_vkquake_entry_v1()==253 && calls==7);
}
'''.replace('ENTRY',str(source))
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out=Path(directory);(out/'test.c').write_text(program)
            subprocess.run(['cc','-pthread','-std=c11','-Wall','-Wextra','-Werror',str(out/'test.c'),'-o',str(out/'test')],check=True)
            subprocess.run([str(out/'test')],check=True,timeout=5)

if __name__=='__main__':unittest.main()
