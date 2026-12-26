// Shared RC003 dictation rules. Local sound checks retain only statistics
// and have their own shorter deadline in SoundCheck.h.
#pragma once
#include <stddef.h>
#include "macos/m0/Signal.h"

// One release fixes the endpoint. A duplicate never extends it, including
// across the 65 s deadline. A conflicting reason invalidates the whole take.
static inline int ms_remote_release(const uint8_t *b,size_t n,bool draining,
                                    uint64_t received_us,uint64_t handled_us){
    if(!b||n!=2||b[0]!=0||b[1]!=2||received_us>handled_us)return -1;
    if(draining)return 0;
    return handled_us<65000000?1:-1;
}

// Negative means discard the take, zero means stop accepting packets but
// preserve a valid release. Use monotonic time relative to the start edge.
// Callers additionally enforce callback order at the native clock precision.
static inline int ms_remote_window(bool draining,uint64_t release_us,uint64_t handled_us){
    if(!draining)return handled_us<65000000?1:-1;
    if(release_us>=65000000||handled_us<release_us)return -1;
    return handled_us<65000000 && handled_us-release_us<80000?1:0;
}

// Each accepted packet contributes exactly 240 signed mono samples. Do not
// advance decoder state or expose a partial block on invalid input.
static inline bool ms_remote_frame(Signal *s,const uint8_t *bytes,size_t n,int16_t *out){
    if(!s||!bytes||!out||n!=120||s->samples%240||s->samples>65*16000-240)return false;
    for(size_t i=0;i<120;i++){
        out[2*i]=(int16_t)decodeCode(s,bytes[i]>>4);
        out[2*i+1]=(int16_t)decodeCode(s,bytes[i]&15);
    }
    return true;
}

#ifdef __cplusplus
#include <chrono>
// Windows BLE callbacks can acquire the lock out of arrival order. A release
// cannot seal a take that already consumed a packet outside its tail.
static inline bool ms_remote_release_covers(std::chrono::steady_clock::time_point last,
                                            std::chrono::steady_clock::time_point release){
    return last<=release || last-release<std::chrono::milliseconds(80);
}
#endif

static inline bool ms_remote_audio_test(void){
#ifdef __cplusplus
    using namespace std::chrono;
    const auto edge=steady_clock::time_point{}+seconds(1);
    if(!ms_remote_release_covers(edge-milliseconds(1),edge)||
       !ms_remote_release_covers(edge+microseconds(79999),edge)||
       ms_remote_release_covers(edge+milliseconds(80),edge)||
       ms_remote_release_covers(edge+milliseconds(81),edge))return false;
#endif
    const uint8_t end[]={0,2},conflict[]={0,8};
    if(ms_remote_release(end,2,false,64950000,64950001)!=1||
       ms_remote_release(end,2,true,65000010,65000011)!=0||
       ms_remote_release(conflict,2,true,65000010,65000011)!=-1||
       ms_remote_release(end,1,true,64950002,64950003)!=-1||
       ms_remote_release(end,2,false,64999999,65000000)!=-1||
       ms_remote_release(end,2,false,100,99)!=-1||
       ms_remote_window(false,0,65000000)!=-1||
       ms_remote_window(true,64950000,64999999)!=1||
       ms_remote_window(true,64950000,65000000)!=0||
       ms_remote_window(true,64950000,65030000)!=0||
       ms_remote_window(true,100000,179999)!=1||
       ms_remote_window(true,100000,180000)!=0||
       ms_remote_window(true,100000,99999)!=-1)return false;
    Signal s={0,0,0,0,0,0};
    uint8_t bytes[120]={0};
    int16_t out[240]={0};
    bytes[0]=0x11;
    bytes[119]=0x99;
    if(ms_remote_frame(&s,bytes,119,out)||ms_remote_frame(&s,bytes,121,out)||
       s.samples||!ms_remote_frame(&s,bytes,sizeof(bytes),out)||
       s.samples!=240||out[0]!=1||out[1]!=2||out[237]!=2||out[238]!=1||out[239]!=0)return false;
    s.samples=4332*240;
    return ms_remote_frame(&s,bytes,sizeof(bytes),out)&&s.samples==4333*240&&
           !ms_remote_frame(&s,bytes,sizeof(bytes),out)&&s.samples==4333*240;
}
