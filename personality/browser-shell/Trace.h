#pragma once
#include <AK/Types.h>
// Scalar-only observation ABI. No allocation, callback, formatting or I/O.
extern "C" void aluminos_ux_trace_v1_record(u64 kind,u64 view,u64 operation,u64 detail);
namespace AluminOSShell::Trace {
enum Kind : u64 { Input=1, KeyAdopted=2, KeyCompleted=3, ViewCreate=4, BridgeReady=5,
    RequestStart=6, RequestFinish=7, PaintReady=8, Presented=9, ContentReady=10, OperationStart=11 };
inline void record(Kind kind,u64 view,u64 operation=0,u64 detail=0) {aluminos_ux_trace_v1_record(kind,view,operation,detail);}
}
