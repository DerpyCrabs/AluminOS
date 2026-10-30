#pragma once
#include <stdint.h>
#include <stddef.h>
// An owned callback result stays immutable until native submission accepts it.
// Native submit copies before returning success; Busy/error never consumes it.
class StagedPeriod {
public:
    bool ready() const {return retained;}
    template<typename Fill> bool prepare(Fill&& fill) {
        if(retained)return false;
        for(auto& sample:pcm)sample=0;
        if(!fill(pcm,960))return false;
        retained=true;return true;
    }
    template<typename Submit> uint32_t submit(Submit&& submit) {
        if(!retained)return 3;
        auto result=submit(static_cast<int16_t const*>(pcm),960);
        if(result==0)retained=false;
        return result;
    }
    void discard(){retained=false;}
private:
    int16_t pcm[960] {};
    bool retained {false};
};
