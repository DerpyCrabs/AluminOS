/* Exercise the actual VHCI/usbfs isochronous path against the local fixture. */
#include <errno.h>
#include <fcntl.h>
#include <linux/usbdevice_fs.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <time.h>
#include <unistd.h>

static void require(int condition, const char *message) {
    if (!condition) { perror(message); exit(1); }
}
static long long now_ms(void) {
    struct timespec value; require(clock_gettime(CLOCK_MONOTONIC, &value)==0,"clock");
    return (long long)value.tv_sec*1000+value.tv_nsec/1000000;
}
int main(int argc, char **argv) {
    require(argc==2,"USB node argument");
    int fd=open(argv[1],O_RDWR|O_CLOEXEC); require(fd>=0,"open");
    unsigned interface=0;require(ioctl(fd,USBDEVFS_CLAIMINTERFACE,&interface)==0,"claim");
    for (int cycle=0;cycle<3;cycle++) {
        struct usbdevfs_urb *urb=calloc(1,sizeof(*urb)+2*sizeof(struct usbdevfs_iso_packet_desc));
        require(urb!=NULL,"allocate");
        unsigned char data[384];for (unsigned n=0;n<sizeof(data);n++) data[n]=(unsigned char)(n*7+cycle);
        data[0]=(unsigned char)cycle;
        urb->type=USBDEVFS_URB_TYPE_ISO;urb->endpoint=1;urb->flags=USBDEVFS_URB_ISO_ASAP;
        urb->buffer=data;urb->buffer_length=sizeof(data);urb->number_of_packets=2;
        urb->iso_frame_desc[0].length=192;urb->iso_frame_desc[1].length=192;
        require(ioctl(fd,USBDEVFS_SUBMITURB,urb)==0,"submit");
        if (cycle==2) require(ioctl(fd,USBDEVFS_DISCARDURB,urb)==0,"cancel");
        void *done=NULL;long long deadline=now_ms()+5000;
        while (ioctl(fd,USBDEVFS_REAPURBNDELAY,&done)<0) {
            require(errno==EAGAIN && now_ms()<deadline,"reap");
            struct pollfd event={.fd=fd,.events=POLLOUT};require(poll(&event,1,10)>=0,"poll");
        }
        require(done==urb,"completion identity");
        printf("cycle=%d status=%d actual=%d errors=%d packets=%u/%d,%u/%d\n",
               cycle,urb->status,urb->actual_length,urb->error_count,
               urb->iso_frame_desc[0].actual_length,(int)urb->iso_frame_desc[0].status,
               urb->iso_frame_desc[1].actual_length,(int)urb->iso_frame_desc[1].status);
        if (cycle<2) {
            require(urb->status==0,"URB status");
            require(urb->actual_length==(cycle==0?384:320),"actual length");
            require(urb->error_count==cycle,"error count");
            require(urb->iso_frame_desc[0].actual_length==192 && urb->iso_frame_desc[0].status==0,"packet zero");
            require(urb->iso_frame_desc[1].actual_length==(cycle==0?192U:128U),"packet one length");
            require((int)urb->iso_frame_desc[1].status==(cycle==0?0:-EXDEV),"packet one status");
        } else {
            /* USBDEVFS_DISCARDURB uses usb_kill_urb: userspace sees ENOENT,
             * independently of the USB/IP unlink acknowledgement. */
            require(urb->status==-ENOENT,"cancelled URB status");
            require(urb->actual_length==0,"cancelled URB length");
        }
        free(urb);
    }
    require(ioctl(fd,USBDEVFS_RELEASEINTERFACE,&interface)==0,"release");close(fd);
    puts("VHCI ISO full/short/error/unlink PASS");return 0;
}
