// SPDX-License-Identifier: MIT
// Identical workload for the host reference and the native mlibc entry.
#define _POSIX_C_SOURCE 200809L
#ifndef ALUMINOS_WORKLOAD_ROOT
#define ALUMINOS_WORKLOAD_ROOT "/native"
#endif
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <sqlite3.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/mman.h>
#include <sys/uio.h>
#include <unistd.h>

#define CHECK(expression) do { if (!(expression)) return __LINE__; } while (0)
static int sql(sqlite3 *db,const char *text)
{
    char *error=NULL;
    int rc=sqlite3_exec(db,text,NULL,NULL,&error);
    if(rc!=SQLITE_OK) fprintf(stderr,"SQLite rc=%d extended=%d: %s: %s\n",rc,sqlite3_extended_errcode(db),text,error?error:sqlite3_errmsg(db));
    sqlite3_free(error);return rc;
}
static int database_program(const char *directory,int phase)
{
    char path[4096];CHECK(snprintf(path,sizeof(path),"%s/profile.db",directory)>0);
    sqlite3 *db=NULL,*other=NULL;
    sqlite3_stmt *statement=NULL;
    if(phase<=0){
    CHECK(sqlite3_open(path,&db)==SQLITE_OK);
    CHECK(sql(db,"PRAGMA journal_mode=DELETE; PRAGMA synchronous=EXTRA; CREATE TABLE profile(origin TEXT PRIMARY KEY,value BLOB NOT NULL)")==SQLITE_OK);
    CHECK(sqlite3_prepare_v2(db,"PRAGMA journal_mode",-1,&statement,NULL)==SQLITE_OK);
    CHECK(sqlite3_step(statement)==SQLITE_ROW && strcmp((const char*)sqlite3_column_text(statement,0),"delete")==0);
    CHECK(sqlite3_finalize(statement)==SQLITE_OK);
    CHECK(sqlite3_prepare_v2(db,"PRAGMA synchronous",-1,&statement,NULL)==SQLITE_OK);
    CHECK(sqlite3_step(statement)==SQLITE_ROW && sqlite3_column_int(statement,0)==3);
    CHECK(sqlite3_finalize(statement)==SQLITE_OK);
    CHECK(sql(db,"BEGIN IMMEDIATE; INSERT INTO profile VALUES('https://a.example',x'000102ff'); COMMIT")==SQLITE_OK);
    CHECK(sqlite3_open(path,&other)==SQLITE_OK);
    CHECK(sql(other,"PRAGMA synchronous=EXTRA")==SQLITE_OK);
    CHECK(sql(db,"BEGIN IMMEDIATE; UPDATE profile SET value=x'cc'")==SQLITE_OK);
    CHECK(sqlite3_exec(other,"BEGIN IMMEDIATE",NULL,NULL,NULL)==SQLITE_BUSY);
    CHECK(sql(db,"ROLLBACK")==SQLITE_OK);
    CHECK(sql(other,"BEGIN IMMEDIATE; INSERT INTO profile VALUES('https://b.example',x'040506'); INSERT INTO profile VALUES('https://c.example',zeroblob(131089)); COMMIT")==SQLITE_OK);
    CHECK(sqlite3_close(other)==SQLITE_OK && sqlite3_close(db)==SQLITE_OK);
    }
    CHECK(sqlite3_open_v2(path,&db,SQLITE_OPEN_READWRITE,NULL)==SQLITE_OK);
    CHECK(sqlite3_prepare_v2(db,"SELECT origin,hex(value) FROM profile WHERE origin!='https://c.example' ORDER BY origin",-1,&statement,NULL)==SQLITE_OK);
    CHECK(sqlite3_step(statement)==SQLITE_ROW);
    CHECK(strcmp((const char*)sqlite3_column_text(statement,0),"https://a.example")==0);
    CHECK(strcmp((const char*)sqlite3_column_text(statement,1),"000102FF")==0);
    CHECK(sqlite3_step(statement)==SQLITE_ROW);
    CHECK(strcmp((const char*)sqlite3_column_text(statement,0),"https://b.example")==0);
    CHECK(strcmp((const char*)sqlite3_column_text(statement,1),"040506")==0);
    CHECK(sqlite3_step(statement)==SQLITE_DONE && sqlite3_finalize(statement)==SQLITE_OK);
    CHECK(sqlite3_prepare_v2(db,"SELECT value FROM profile WHERE origin='https://c.example'",-1,&statement,NULL)==SQLITE_OK);
    CHECK(sqlite3_step(statement)==SQLITE_ROW && sqlite3_column_bytes(statement,0)==131089);
    const unsigned char *blob=sqlite3_column_blob(statement,0);CHECK(blob!=NULL);
    for(unsigned i=0;i<131089;++i) CHECK(blob[i]==0);
    CHECK(sqlite3_step(statement)==SQLITE_DONE && sqlite3_finalize(statement)==SQLITE_OK);
    CHECK(sqlite3_prepare_v2(db,"PRAGMA integrity_check",-1,&statement,NULL)==SQLITE_OK);
    CHECK(sqlite3_step(statement)==SQLITE_ROW && strcmp((const char*)sqlite3_column_text(statement,0),"ok")==0);
    CHECK(sqlite3_step(statement)==SQLITE_DONE && sqlite3_finalize(statement)==SQLITE_OK);
    if(phase==1){
        // Spill uncommitted pages to the main database. Deliberately leave the
        // connection alive: component exit closes descriptors, not SQLite's
        // transaction. The next fresh guest must recover the hot journal.
        CHECK(sql(db,"PRAGMA synchronous=EXTRA; PRAGMA cache_size=1; BEGIN IMMEDIATE; UPDATE profile SET value=x'cc' WHERE origin='https://a.example'; UPDATE profile SET value=zeroblob(262177) WHERE origin='https://c.example'")==SQLITE_OK);
        CHECK(sqlite3_db_cacheflush(db)==SQLITE_OK);
        char journal[4096];CHECK(snprintf(journal,sizeof(journal),"%s-journal",path)>0);
        int fd=open(journal,O_RDONLY);unsigned char magic[8];
        static const unsigned char expected[]={0xd9,0xd5,0x05,0xf9,0x20,0xa1,0x63,0xd7};
        CHECK(fd>=0 && read(fd,magic,sizeof(magic))==sizeof(magic) && memcmp(magic,expected,sizeof(magic))==0);
        CHECK(close(fd)==0);
        return 0;
    }
    CHECK(sqlite3_close(db)==SQLITE_OK);
    if(phase!=0) CHECK(unlink(path)==0);
    return 0;
}
static int filesystem_program(const char *path)
{
    int nullfd = open("/dev/null", O_RDWR);
    CHECK(nullfd >= 0);
    char discard[4] = "abc";
    struct stat nullstat;
    CHECK(fstat(nullfd, &nullstat) == 0 && S_ISCHR(nullstat.st_mode));
    CHECK(write(nullfd, discard, 3) == 3);
    CHECK(read(nullfd, discard, 3) == 0 && memcmp(discard, "abc", 3) == 0);
    CHECK(close(nullfd) == 0);
    errno = 0;
    CHECK(open("/dev/null", O_RDWR | O_CREAT | O_EXCL, 0600) == -1 && errno == EEXIST);
    errno = 0;
    CHECK(open("/dev/null", O_RDONLY | O_DIRECTORY) == -1 && errno == ENOTDIR);
    nullfd = open("/dev/null", O_RDONLY);
    CHECK(nullfd >= 0);
    errno = 0;
    CHECK(write(nullfd, discard, 3) == -1 && errno == EBADF);
    CHECK(close(nullfd) == 0);
    // Initial open authority is independent of the stored inode mode, for
    // both exclusive and lookup-or-create paths. Reopening must enforce mode.
    for (int exclusive=0;exclusive<2;++exclusive) {
        int created=open(path,O_RDWR|O_CREAT|(exclusive?O_EXCL:0),0400);
        CHECK(created>=0);
        CHECK(write(created,"created",7)==7);
        CHECK(fstat(created,&nullstat)==0 && (nullstat.st_mode&0777)==0400);
#ifndef ALUMINOS_HOST_REFERENCE
        CHECK(nullstat.st_dev==2); // Explicit native persistent-volume mapping.
#endif
        errno=0;CHECK(open(path,O_WRONLY|O_CREAT,0600)==-1 && errno==EACCES);
        CHECK(close(created)==0);
        int reopened=open(path,O_RDONLY);
        char content[7];CHECK(reopened>=0 && read(reopened,content,7)==7 && memcmp(content,"created",7)==0);
        CHECK(close(reopened)==0 && unlink(path)==0);
    }
    mode_t previous_mask = umask(0027);
    CHECK(mkdir(path, 0777) == 0);
    CHECK(stat(path, &nullstat) == 0 && (nullstat.st_mode & 0777) == 0750);
    umask(previous_mask);
    int dir = open(path, O_RDONLY | O_DIRECTORY);
    CHECK(dir >= 0);
    char cwd[4096], moved[4096];
    CHECK(snprintf(moved, sizeof(moved), "%s-moved", path) > 0);
    CHECK(chdir(path) == 0);
    CHECK(getcwd(cwd, sizeof(cwd)) == cwd && strcmp(cwd, path) == 0);
    CHECK(rename(path, moved) == 0);
    CHECK(getcwd(cwd, sizeof(cwd)) == cwd && strcmp(cwd, moved) == 0);
    CHECK(rename(moved, path) == 0);
    CHECK(chdir("/") == 0 && fchdir(dir) == 0);
    CHECK(getcwd(cwd, sizeof(cwd)) == cwd && strcmp(cwd, path) == 0);
    CHECK(chdir("/") == 0);
    int old = openat(dir, "index", O_RDWR | O_CREAT | O_EXCL, 0600);
    CHECK(old >= 0);
    CHECK(write(old, "old", 3) == 3);
    CHECK(fsync(old) == 0);
    previous_mask = umask(0027);
    int next = openat(dir, "index.lock", O_RDWR | O_CREAT | O_EXCL, 0666);
    umask(previous_mask);
    CHECK(next >= 0);
    CHECK(fstat(next, &nullstat) == 0 && (nullstat.st_mode & 0777) == 0640);
    errno = 0;
    CHECK(openat(dir, "index.lock", O_RDWR | O_CREAT | O_EXCL, 0600) == -1 && errno == EEXIST);
    struct iovec parts[] = {{"new-", 4}, {"index", 5}};
    CHECK(writev(next, parts, 2) == 9);
    CHECK(fdatasync(next) == 0);
    CHECK(fchmod(next, 0400) == 0);
    CHECK(fstat(next, &nullstat) == 0 && (nullstat.st_mode & 0777) == 0400);
    errno = 0;
    CHECK(openat(dir, "index.lock", O_RDWR) == -1 && errno == EACCES);
    CHECK(snprintf(cwd, sizeof(cwd), "%s/index.lock", path) > 0);
    CHECK(chmod(cwd, 0600) == 0);
    CHECK(chdir(path) == 0 && chmod("index.lock", 0640) == 0 && chdir("/") == 0);
    CHECK(fstat(next, &nullstat) == 0 && (nullstat.st_mode & 0777) == 0640);
    errno = 0;
    CHECK(fchmod(-1, 0600) == -1 && errno == EBADF);
    CHECK(renameat(dir, "index.lock", dir, "index") == 0);
    CHECK(fsync(dir) == 0);
    CHECK(renameat(dir, "index", dir, "index") == 0);
    struct stat original, replacement;
    CHECK(fstat(old, &original) == 0 && original.st_nlink == 0);
    CHECK(fstat(next, &replacement) == 0 && replacement.st_nlink == 1);
    CHECK(original.st_ino != replacement.st_ino);
    char bytes[32] = {0};
    CHECK(pread(old, bytes, sizeof(bytes), 0) == 3 && memcmp(bytes, "old", 3) == 0);
    int published = openat(dir, "index", O_RDONLY);
    CHECK(published >= 0);
    struct iovec read_parts[] = {{bytes, 4}, {bytes + 4, 5}};
    CHECK(readv(published, read_parts, 2) == 9 && memcmp(bytes, "new-index", 9) == 0);
    CHECK(pread(published, bytes, sizeof(bytes), 0) == 9 && memcmp(bytes, "new-index", 9) == 0);
    struct flock lock={.l_type=F_WRLCK,.l_whence=SEEK_SET,.l_start=0,.l_len=0};
    CHECK(fcntl(next,F_SETLK,&lock)==0);
    lock.l_type=F_WRLCK;CHECK(fcntl(published,F_GETLK,&lock)==0 && lock.l_type==F_UNLCK);
    lock=(struct flock){.l_type=F_UNLCK,.l_whence=SEEK_SET,.l_start=0,.l_len=0};
    CHECK(fcntl(next,F_SETLK,&lock)==0);
    lock=(struct flock){.l_type=F_RDLCK,.l_whence=SEEK_END,.l_start=0,.l_len=-3};
    CHECK(fcntl(published,F_SETLK,&lock)==0);
    lock.l_type=F_UNLCK;CHECK(fcntl(published,F_SETLK,&lock)==0);
    CHECK(lseek(next,4,SEEK_SET)==4);
    lock=(struct flock){.l_type=F_WRLCK,.l_whence=SEEK_CUR,.l_start=-2,.l_len=2};
    CHECK(fcntl(next,F_SETLK,&lock)==0);
    lock.l_type=F_UNLCK;CHECK(fcntl(next,F_SETLK,&lock)==0);
    lock=(struct flock){.l_type=F_WRLCK,.l_whence=SEEK_SET,.l_len=1};
    errno=0;CHECK(fcntl(published,F_SETLK,&lock)==-1 && errno==EBADF);
    lock.l_start=-1;errno=0;CHECK(fcntl(next,F_SETLK,&lock)==-1 && errno==EINVAL);
    CHECK(pwrite(next, "tail", 4, 8192) == 4);
    CHECK(fsync(next) == 0);
    memset(bytes, 0xa5, sizeof(bytes));
    CHECK(pread(published, bytes, sizeof(bytes), 4096) == sizeof(bytes));
    for (unsigned i = 0; i < sizeof(bytes); ++i) CHECK(bytes[i] == 0);
    CHECK(pread(published, bytes, sizeof(bytes), 8192) == 4 && memcmp(bytes, "tail", 4) == 0);
    // Populate private pages from the persistent inode, including sparse data
    // and the zero-filled last page. Writes to the view must not write back.
    unsigned char *view=mmap(NULL,12288,PROT_READ|PROT_WRITE,MAP_PRIVATE,published,0);
    CHECK(view!=MAP_FAILED && memcmp(view,"new-index",9)==0);
    for(unsigned i=9;i<8192;++i) CHECK(view[i]==0);
    CHECK(memcmp(view+8192,"tail",4)==0);
    for(unsigned i=8196;i<12288;++i) CHECK(view[i]==0);
    view[0]='X';view[8192]='Y';
    CHECK(pread(published,bytes,9,0)==9 && memcmp(bytes,"new-index",9)==0);
    CHECK(pread(published,bytes,4,8192)==4 && memcmp(bytes,"tail",4)==0);
    CHECK(mprotect(view,12288,PROT_READ)==0);
    CHECK(munmap(view,12288)==0);
    unsigned char *tail=mmap(NULL,4096,PROT_READ,MAP_PRIVATE,published,8192);
    CHECK(tail!=MAP_FAILED && memcmp(tail,"tail",4)==0);
    CHECK(munmap(tail,4096)==0);
#ifndef ALUMINOS_HOST_REFERENCE
    CHECK(mmap(NULL,4096,PROT_READ,MAP_SHARED,published,0)==MAP_FAILED);
#endif
    CHECK(ftruncate(next, 9) == 0 && fsync(next) == 0);
    unsigned char *retained=mmap(NULL,4096,PROT_READ,MAP_PRIVATE,published,0);
    CHECK(retained!=MAP_FAILED && memcmp(retained,"new-index",9)==0);
    CHECK(unlinkat(dir, "index", 0) == 0);
    errno = 0;
    CHECK(openat(dir, "index", O_RDONLY) == -1 && errno == ENOENT);
    CHECK(pread(published, bytes, sizeof(bytes), 0) == 9 && memcmp(bytes, "new-index", 9) == 0);
    // Read-only descriptors still authorize owner chmod, including unlinked inodes.
    CHECK(fchmod(published, 0600) == 0);
    CHECK(fstat(next, &nullstat) == 0 && (nullstat.st_mode & 0777) == 0600);
    CHECK(close(published) == 0 && close(next) == 0 && close(old) == 0);
    CHECK(memcmp(retained,"new-index",9)==0);
    for(unsigned i=9;i<4096;++i) CHECK(retained[i]==0);
    CHECK(munmap(retained,4096)==0);
    CHECK(fsync(dir) == 0 && close(dir) == 0);
#ifdef ALUMINOS_HOST_REFERENCE
    int database_result=database_program(path,-1);if(database_result)return database_result;
#endif
    CHECK(rmdir(path) == 0);
    return 0;
}
#ifdef ALUMINOS_HOST_REFERENCE
int main(int argc, char **argv)
{
    if (argc != 2) return 2;
    int result = filesystem_program(argv[1]);
    if (result) fprintf(stderr, "filesystem workload failed at line %d, errno=%d\n", result, errno);
    return result ? 1 : 0;
}
#else
static int exit_file;
static void exit_finalizer(void)
{
    // Keep an unlinked file open through finalization. The terminal owner must
    // close it and drain orphan retirement before the independent allocation
    // count/e2fsck gate. Missing atexit execution leaves a visible directory.
    if (write(exit_file, "exit", 4) != 4 || rmdir(ALUMINOS_WORKLOAD_ROOT "/exit-finalizer") != 0)
        _Exit(1);
}
uint32_t aluminos_sqlite_ext4_entry_v1(void)
{
    struct stat persisted;int present=stat(ALUMINOS_WORKLOAD_ROOT "/profile.db",&persisted);
    if(present!=0 && errno!=ENOENT)return 1;
    uint32_t result=0;
    if(present!=0) result=(uint32_t)filesystem_program(ALUMINOS_WORKLOAD_ROOT "/c-program");
    int phase=0;
    if(present==0){
        int hot=stat(ALUMINOS_WORKLOAD_ROOT "/profile.db-journal",&persisted);
        if(hot!=0 && errno!=ENOENT)return 1;
        phase=hot==0?2:1;
    }
    if(!result) result=(uint32_t)database_program(ALUMINOS_WORKLOAD_ROOT,phase);
    if (result) return result;
    if (mkdir(ALUMINOS_WORKLOAD_ROOT "/exit-finalizer",0700) != 0) return 1;
    exit_file=open(ALUMINOS_WORKLOAD_ROOT "/exit-open",O_RDWR|O_CREAT|O_EXCL,0600);
    if (exit_file<0 || unlink(ALUMINOS_WORKLOAD_ROOT "/exit-open") != 0 || atexit(exit_finalizer) != 0) return 1;
    exit(0);
}
#endif
