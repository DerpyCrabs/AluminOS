/* Freestanding CPL0 architectural-interface tests; no QEMU guest detection. */
typedef unsigned int u32;
typedef unsigned long long u64;
volatile u32 gp_count, interrupts, do_eoi = 1;
volatile u64 irq_tsc;
static volatile u32 *const apic = (void *)0xfee00000;
static inline void out(u32 port, u32 v) { __asm__ volatile("outl %0,%w1"::"a"(v),"d"(port)); }
static inline void outb(u32 port, u32 v) { __asm__ volatile("outb %b0,%w1"::"a"(v),"d"(port)); }
static inline u64 tsc(void) { u32 l,h; __asm__ volatile("rdtsc":"=a"(l),"=d"(h)); return ((u64)h<<32)|l; }
static inline u64 rd(u32 m) { u32 l,h; __asm__ volatile("rdmsr":"=a"(l),"=d"(h):"c"(m)); return ((u64)h<<32)|l; }
static inline void wr(u32 m,u64 v) { __asm__ volatile("wrmsr"::"c"(m),"a"((u32)v),"d"((u32)(v>>32)):"memory"); }
static void say(const char *s) { while (*s) outb(0x3f8,*s++); }
static void hex(u32 n) { for(int i=28;i>=0;i-=4) outb(0x3f8,"0123456789abcdef"[(n>>i)&15]); }
static void fail(u32 line) { say("FAIL line="); hex(line); say("\n"); out(0xf4,1); for(;;) __asm__ volatile("cli; hlt"); }
#define CHECK(c) do { if (!(c)) fail(__LINE__); } while (0)
static void lvt(u32 v) { apic[0x320/4]=v; __asm__ volatile("mfence":::"memory"); }
static void delay(u64 n) { u64 a=tsc(); while(tsc()-a<n) __asm__ volatile("pause"); }
static void await(u32 n) { u64 a=tsc(); while(interrupts<n && tsc()-a<2000000000ULL) __asm__ volatile("pause"); CHECK(interrupts==n); }
void irq(void) { irq_tsc=tsc(); interrupts++; if(do_eoi) apic[0xb0/4]=0; }
extern void irq_stub(void), gp_stub(void), fault_stub(void);
struct gate { unsigned short lo, cs; unsigned char zero, attr; unsigned short hi; } __attribute__((packed));
static struct gate idt[256];
static void gate(int i, void (*fn)(void)) { u32 p=(u32)fn; idt[i]=(struct gate){p,8,0,0x8e,p>>16}; }
static void cpuid(u32 leaf,u32 *a,u32 *b,u32 *c,u32 *d) { __asm__ volatile("cpuid":"=a"(*a),"=b"(*b),"=c"(*c),"=d"(*d):"a"(leaf),"c"(0)); }
void main(void) {
 u32 a,b,c,d,n; u64 target, before, after;
 outb(0x3fb,0x80); outb(0x3f8,1); outb(0x3f9,0); outb(0x3fb,3); outb(0x3f9,0);
 say("CPL0 deadline tests\n");
 for(int i=0;i<256;i++) gate(i,fault_stub);
 gate(13,gp_stub); gate(0x40,irq_stub);
 struct { unsigned short limit; u32 base; } __attribute__((packed)) idtr={sizeof(idt)-1,(u32)idt};
 __asm__ volatile("lidt %0"::"m"(idtr));
 outb(0x21,0xff); outb(0xa1,0xff);
#ifdef FEATURE_OFF
 cpuid(1,&a,&b,&c,&d); CHECK(!(c&(1<<24)));
 cpuid(0x80000007,&a,&b,&c,&d); CHECK(!(d&(1<<8)));
 rd(0x6e0); CHECK(gp_count==1); wr(0x6e0,1); CHECK(gp_count==2);
#else
 cpuid(1,&a,&b,&c,&d); say("CPUID1 ECX="); hex(c); say(" EDX="); hex(d); say("\n");
 CHECK(c&(1<<24)); CHECK(d&(1<<4));
 cpuid(0x80000000,&a,&b,&c,&d); say("CPUID extended max="); hex(a); say("\n"); CHECK(a>=0x80000007);
 cpuid(0x80000007,&a,&b,&c,&d); say("CPUID80000007 EDX="); hex(d); say("\n"); CHECK(d&(1<<8));

 cpuid(0,&a,&b,&c,&d); CHECK(a>=0x15);
 cpuid(0x15,&a,&b,&c,&d); CHECK(a==1 && b==1 && c==1000000000 && d==0);
#ifdef CAPABILITY_ONLY
 say("CAPABILITY CONTRACT PASS\n"); out(0xf4,0); for(;;) __asm__ volatile("cli; hlt");
#endif
 before=tsc(); target=rd(0x10); after=tsc(); CHECK(before<=target && target<=after);
 /* Independent HPET counter checks the CPUID frequency against virtual ns. */
 volatile u32 *hpet=(void *)0xfed00000;
 u32 period=hpet[1]; CHECK(period && period<=100000000);
 hpet[0x10/4]=1; u32 h0=hpet[0xf0/4]; before=tsc();
 while((u32)(hpet[0xf0/4]-h0)<2000000) CHECK(tsc()-before<2000000000);
 after=tsc(); u32 hd=hpet[0xf0/4]-h0;
 u64 measured=(after-before)*1000000, expected=(u64)hd*period;
 CHECK(measured*100>expected*90 && measured*100<expected*110);
 say("PASS CPUID-frequency/HPET/TSC coherence\n");
 wr(0x10,1000000000); target=tsc(); CHECK(target>=1000000000 && target<1010000000);
 CHECK(rd(0x6e0)==0); wr(0x6e0,1); CHECK(rd(0x6e0)==0);
 apic[0xf0/4]=0x1ff; apic[0x80/4]=0;
 lvt((1<<16)|0x40); apic[0x380/4]=123456789;
 lvt((2<<17)|0x40); CHECK(apic[0x380/4]==123456789);
#if defined(RESET_TEST) || defined(INIT_TEST)
 volatile u32 *cookie=(void *)0x3000000;
 if (*cookie==0xdead1234) {
     CHECK(rd(0x6e0)==0); __asm__ volatile("sti"); delay(20000000);
     CHECK(interrupts==0); say("RESET INIT CLEAR PASS\n"); out(0xf4,0);
 }
 extern char sipi_start[], sipi_end[];
 for(u32 i=0;i<(u32)(sipi_end-sipi_start);i++) ((volatile char *)0x8000)[i]=sipi_start[i];
 *(volatile u64 *)0x3000008=tsc();
 *cookie=0xdead1234; wr(0x6e0,tsc()+10000000000ULL); say("RESET READY\n");
#ifdef INIT_TEST
 apic[0x300/4]=0x00044500; /* Assert INIT to self via architectural ICR. */
#endif
 for(;;) __asm__ volatile("cli; hlt");
#endif
#ifdef PAUSE_TEST
 target=tsc()+1000000000; wr(0x6e0,target); say("PAUSE READY\n");
 __asm__ volatile("sti; hlt":::"memory");
 CHECK(interrupts==1 && irq_tsc>=target && irq_tsc<target+300000000);
 say("PAUSE VIRTUAL CLOCK PASS\n"); out(0xf4,0);
#endif
#ifdef RDTSCP_TEST
 u32 tl,th,aux; before=tsc();
 __asm__ volatile("rdtscp":"=a"(tl),"=d"(th),"=c"(aux));
 after=rd(0x10); CHECK(before<=(((u64)th<<32)|tl) && (((u64)th<<32)|tl)<=after);
 say("RDTSCP COHERENCE PASS\n");
#endif
 target=tsc()+30000000; wr(0x6e0,target); CHECK(rd(0x6e0)==target);
 apic[0x380/4]=1; apic[0x3e0/4]=0xb; CHECK(apic[0x390/4]==0); CHECK(apic[0x380/4]==123456789);
 __asm__ volatile("sti; hlt":::"memory"); CHECK(interrupts==1); CHECK(irq_tsc>=target); CHECK(rd(0x6e0)==0);
 delay(2000000); CHECK(interrupts==1); say("PASS future/HLT/count/divider/one-shot\n");
 n=interrupts; wr(0x6e0,tsc()+20000000); wr(0x6e0,0); delay(30000000); CHECK(interrupts==n);
 wr(0x6e0,tsc()+100000000); target=tsc()+10000000; wr(0x6e0,target); await(++n); CHECK(irq_tsc>=target);
 wr(0x6e0,tsc()+10000000); target=tsc()+40000000; wr(0x6e0,target); delay(20000000); CHECK(interrupts==n); await(++n); CHECK(irq_tsc>=target);
 wr(0x6e0,tsc()); await(++n); wr(0x6e0,1); await(++n); say("PASS cancel/rearm/equal/past\n");
 lvt((2<<17)|(1<<16)|0x40); wr(0x6e0,tsc()+5000000); delay(10000000); CHECK(rd(0x6e0)==0); CHECK(interrupts==n);
 lvt((2<<17)|0x40); delay(2000000); CHECK(interrupts==n);
 wr(0x6e0,tsc()+5000000); await(++n);
 __asm__ volatile("cli"); wr(0x6e0,tsc()+5000000); delay(10000000); CHECK(interrupts==n); CHECK(rd(0x6e0)==0);
 wr(0x6e0,0); __asm__ volatile("sti"); await(++n);
 apic[0x80/4]=0x50; wr(0x6e0,tsc()+5000000); delay(10000000); CHECK(interrupts==n); apic[0x80/4]=0; await(++n);
 do_eoi=0; wr(0x6e0,1); await(++n); wr(0x6e0,1); delay(5000000); CHECK(interrupts==n); do_eoi=1; apic[0xb0/4]=0; await(++n);
 say("PASS mask/IF/TPR/EOI/pending-cancel\n");
 wr(0x6e0,tsc()+5000000); lvt(0x40); CHECK(rd(0x6e0)==0); delay(10000000); CHECK(interrupts==n);
 wr(0x6e0,1); CHECK(rd(0x6e0)==0); lvt((2<<17)|0x40); CHECK(rd(0x6e0)==0);
 wr(0x6e0,tsc()+100000000); wr(0x10,tsc()+200000000); await(++n);
 wr(0x10,1000000000); wr(0x6e0,1100000000); wr(0x10,500000000); delay(20000000); CHECK(interrupts==n); wr(0x6e0,0);
 wr(0x6e0,~0ULL); delay(2000000); CHECK(interrupts==n); CHECK(rd(0x6e0)==~0ULL); wr(0x6e0,0);
 wr(0x10,~0ULL-100000000); target=~0ULL-50000000; wr(0x6e0,target); await(++n); CHECK(irq_tsc>=target);
 wr(0x10,1000000000); say("PASS mode/TSC-writes/u64\n");
#endif
 /* Ordinary countdown still works (also tested with the feature disabled). */
 apic[0xf0/4]=0x1ff; apic[0x80/4]=0; lvt(0x40); apic[0x3e0/4]=0xb;
 n=interrupts; apic[0x380/4]=10000000;
#ifndef FEATURE_OFF
 /* A TSC write must not cancel an ordinary countdown timer. */
 wr(0x10,tsc()+1000000000);
#endif
 __asm__ volatile("sti; hlt":::"memory"); CHECK(interrupts==n+1);
 say("PASS countdown\nALL PASS\n"); out(0xf4,0); for(;;) __asm__ volatile("cli; hlt");
}
