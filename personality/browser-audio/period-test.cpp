#include "period.h"
#include <stdio.h>
#define CHECK(x) do {if(!(x)){fprintf(stderr,"period ownership check failed: %s\n",#x);return 1;}}while(0)
int main(){
    StagedPeriod period;unsigned pulls=0,attempts=0;bool intact=true;
    auto fill=[&](int16_t* pcm,size_t n){++pulls;for(size_t i=0;i<n;i++)pcm[i]=int16_t(7+i%17);return true;};
    CHECK(period.prepare(fill));CHECK(pulls==1);
    for(unsigned i=0;i<1000;i++){
        CHECK(period.submit([&](int16_t const* pcm,size_t n){++attempts;intact &= n==960 && pcm[0]==7&&pcm[959]==int16_t(7+959%17);return 1u;})==1);
        CHECK(intact);CHECK(period.ready());CHECK(!period.prepare(fill));CHECK(pulls==1);
    }
    CHECK(attempts==1000);
    CHECK(period.submit([&](int16_t const* pcm,size_t){++attempts;intact &= pcm[0]==7;return 0u;})==0);
    CHECK(intact);CHECK(!period.ready());CHECK(period.prepare(fill));CHECK(pulls==2);
    CHECK(period.submit([](int16_t const*,size_t){return 2u;})==2);CHECK(period.ready());
    period.discard();CHECK(!period.ready());
    CHECK(period.submit([&](int16_t const*,size_t){++attempts;return 0u;})==3);CHECK(attempts==1001);
    CHECK(!period.prepare([](int16_t*,size_t){return false;}));CHECK(!period.ready());
    puts("PASS: one callback pull retained across1000 bounded Busy submissions; acceptance/discard/error ownership checked");
}
