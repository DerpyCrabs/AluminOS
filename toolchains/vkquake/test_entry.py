from pathlib import Path
import subprocess
import tempfile
import unittest

class GameEntry(unittest.TestCase):
    def test_bounded_launch_arguments_reach_real_entry(self):
        root=Path(__file__).resolve().parents[2];source=Path(__file__).with_name('entry.c')
        parent=root/'target/quake-entry-tests';parent.mkdir(parents=True,exist_ok=True)
        program=r'''
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static const char *input;static size_t bytes;static int calls;
static FILE *command_file(const char *path,const char *mode) {
 assert(!strcmp(path,"/native/quake-command") && !strcmp(mode,"rb"));
 if(!input)return NULL;
 FILE *f=tmpfile();assert(f);assert(fwrite(input,1,bytes,f)==bytes);rewind(f);return f;
}
#define fopen command_file
#include "ENTRY"
#undef fopen
int aluminos_vkquake_main(int argc,char **argv) {
 calls++;assert(argc==4 && !argv[argc]);
 assert(!strcmp(argv[0],"vkquake") && !strcmp(argv[1],"-basedir") && !strcmp(argv[2],"/native/quake") && !strcmp(argv[3],"-current"));
 assert(!strcmp(getenv("HOME"),"/native"));return 7;
}
int main(void) {
 static const char valid[]="vkquake\0-basedir\0/native/quake\0-current";
 input=valid;bytes=sizeof(valid);assert(aluminos_vkquake_entry_v1()==7 && calls==1);
 bytes--;assert(aluminos_vkquake_entry_v1()==253 && calls==1);
 input="";bytes=1;assert(aluminos_vkquake_entry_v1()==253 && calls==1);
 input=NULL;assert(aluminos_vkquake_entry_v1()==253 && calls==1);
 static char large[4096];memset(large,'a',sizeof(large));large[4095]=0;
 input=large;bytes=sizeof(large);assert(aluminos_vkquake_entry_v1()==253 && calls==1);
}
'''.replace('ENTRY',str(source))
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out=Path(directory);(out/'test.c').write_text(program)
            subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror',str(out/'test.c'),'-o',str(out/'test')],check=True)
            subprocess.run([str(out/'test')],check=True,timeout=5)

if __name__=='__main__':unittest.main()
