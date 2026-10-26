/* Minimal static Linux init, compiled on Spark2. Linux supplies all timer code. */
typedef unsigned long u64;
static long call(long n,long a,long b,long c,long d,long e) {
 register long r10 __asm__("r10")=d; register long r8 __asm__("r8")=e;
 long r; __asm__ volatile("syscall":"=a"(r):"a"(n),"D"(a),"S"(b),"d"(c),"r"(r10),"r"(r8):"rcx","r11","memory"); return r;
}
static long len(const char *s) { long n=0; while(s[n]) n++; return n; }
static void say(const char *s) { call(1,1,(long)s,len(s),0,0); }
static char buf[16384];
static long dump(const char *p) {
 long f=call(2,(long)p,0,0,0,0); if(f<0) return f;
 long n=call(0,f,(long)buf,sizeof(buf)-1,0,0); if(n>0) { buf[n]=0; say(p); say("\n"); say(buf); }
 call(3,f,0,0,0,0); return n;
}
static int contains(const char *s,const char *t) { for(;*s;s++) { int i=0; while(t[i] && t[i]==s[i]) i++; if(!t[i]) return 1; } return 0; }
void _start(void) {
 call(165,(long)"proc",(long)"/proc",(long)"proc",0,0);
 call(165,(long)"sysfs",(long)"/sys",(long)"sysfs",0,0);
 int ok=dump("/sys/devices/system/clockevents/clockevent0/current_device")>0 && contains(buf,"lapic-deadline");
 dump("/proc/interrupts");
 for(int i=0;i<20;i++) { long ts[2]={0,10000000}; if(call(35,(long)ts,0,0,0,0)) ok=0; }
 dump("/proc/interrupts");
 say(ok?"LINUX LAPIC-DEADLINE SLEEP PASS\n":"LINUX LAPIC-DEADLINE FAIL\n");
 call(169,0xfee1dead,672274793,0x4321fedc,0,0);
 for(;;) call(34,0,0,0,0,0);
}
