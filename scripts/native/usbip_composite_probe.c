/* Native usbfs qualification of the composite peripheral, before QEMU use. */
#include <errno.h>
#include <fcntl.h>
#include <linux/usbdevice_fs.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <time.h>
#include <unistd.h>
static void check(int ok,const char *what) { if(!ok){perror(what);exit(1);} }
static void control(int fd,unsigned char type,unsigned char command,unsigned short value,unsigned short index,void *data,unsigned short length) {
    struct usbdevfs_ctrltransfer c={.bRequestType=type,.bRequest=command,.wValue=value,.wIndex=index,.wLength=length,.timeout=2000,.data=data};
    check(ioctl(fd,USBDEVFS_CONTROL,&c)==length,"control");
}
static void bulk(int fd,unsigned ep,void *data,unsigned length) {
    struct usbdevfs_bulktransfer b={.ep=ep,.len=length,.timeout=2000,.data=data};
    check(ioctl(fd,USBDEVFS_BULK,&b)==(int)length,"bulk");
}
static void command(int fd,int write,unsigned char *data) {
    /* One 512-byte block at LBA 7; READ/WRITE(16), matching the guest. */
    unsigned char cbw[31]={0x55,0x53,0x42,0x43,0x78,0x56,0x34,0x12,0,2,0,0,0,0,16};
    cbw[12]=write?0:0x80;cbw[15]=write?0x8a:0x88;cbw[24]=7;cbw[28]=1;
    bulk(fd,2,cbw,sizeof(cbw));bulk(fd,write?2:0x82,data,512);
    unsigned char csw[13];bulk(fd,0x82,csw,sizeof(csw));
    const unsigned char expected[13]={0x55,0x53,0x42,0x53,0x78,0x56,0x34,0x12,0,0,0,0,0};
    check(memcmp(csw,expected,13)==0,"CSW");
}
int main(int argc,char **argv) {
    check(argc==2,"node argument");int fd=open(argv[1],O_RDWR|O_CLOEXEC);check(fd>=0,"open");
    for(unsigned i=0;i<4;i++) {
        struct usbdevfs_disconnect_claim claim={.interface=i,.flags=0};
        check(ioctl(fd,USBDEVFS_DISCONNECT_CLAIM,&claim)==0,"disconnect claim");
    }
    control(fd,0x21,0xff,0,2,NULL,0);
    unsigned char led=2,mute=0;
    control(fd,0x21,9,0x200,3,&led,1);control(fd,0x21,1,0x100,0x200,&mute,1);
    struct usbdevfs_setinterface alt={.interface=1,.altsetting=1};
    check(ioctl(fd,USBDEVFS_SETINTERFACE,&alt)==0,"audio alternate");
    struct usbdevfs_urb *urb=calloc(1,sizeof(*urb)+8*sizeof(struct usbdevfs_iso_packet_desc));
    check(urb!=NULL,"allocate ISO");unsigned char audio[8*192];
    for(unsigned n=0;n<sizeof(audio);n++)audio[n]=(unsigned char)(n*13+7);
    urb->type=USBDEVFS_URB_TYPE_ISO;urb->endpoint=1;urb->flags=USBDEVFS_URB_ISO_ASAP;
    urb->buffer=audio;urb->buffer_length=sizeof(audio);urb->number_of_packets=8;
    for(unsigned n=0;n<8;n++)urb->iso_frame_desc[n].length=192;
    check(ioctl(fd,USBDEVFS_SUBMITURB,urb)==0,"ISO submit");
    unsigned char data[512],readback[512];for(unsigned n=0;n<512;n++)data[n]=(unsigned char)(n*3+11);
    command(fd,1,data);command(fd,0,readback);check(memcmp(data,readback,512)==0,"disk data");
    void *done=NULL;
    for(unsigned n=0;n<200;n++) {
        if(ioctl(fd,USBDEVFS_REAPURBNDELAY,&done)==0)break;
        check(errno==EAGAIN,"ISO reap");struct pollfd event={.fd=fd,.events=POLLOUT};
        check(poll(&event,1,10)>=0,"ISO poll");
    }
    check(done==urb && urb->status==0 && urb->actual_length==(int)sizeof(audio) && urb->error_count==0,"ISO result");
    for(unsigned n=0;n<8;n++)check(urb->iso_frame_desc[n].actual_length==192 && urb->iso_frame_desc[n].status==0,"ISO packet");
    free(urb);alt.altsetting=0;check(ioctl(fd,USBDEVFS_SETINTERFACE,&alt)==0,"audio stop");
    for(unsigned i=0;i<4;i++)check(ioctl(fd,USBDEVFS_RELEASEINTERFACE,&i)==0,"release");
    close(fd);puts("Composite usbfs disk/ISO/LED PASS");return 0;
}
