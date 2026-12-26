// Aggregate-only path for an explicitly confirmed RC003 sound check.
// No byte buffer or individual sample can be returned to a caller.
#pragma once
#include <stddef.h>
#include "macos/m0/Signal.h"

typedef struct {
    unsigned packets;
    // Relative callback timestamps only. Zero is a real time or gap.
    // The count determines whether each observation exists.
    uint64_t first_us,last_us,max_gap_us;
} MSLevelMeter;

// Single-pass arrival bookkeeping for a decoded block. The sound check and
// ordinary take use distinct instances, deadlines and completion decisions.
static inline void ms_packet_arrived(MSLevelMeter *m,uint64_t us){
    // If an ordinary callback is out of order its summary will no longer
    // match the separately counted PCM. Nothing here controls delivery.
    if(us<m->last_us)return;
    if(!m->packets)m->first_us=us;
    else if(us-m->last_us>m->max_gap_us)m->max_gap_us=us-m->last_us;
    m->last_us=us;
    m->packets++;
}

static inline MSLevelMeter ms_packet_fixture(void){
    MSLevelMeter m={0,0,0,0};
    ms_packet_arrived(&m,0);
    ms_packet_arrived(&m,89999);
    ms_packet_arrived(&m,179999);
    return m;
}

static inline int ms_meter_packet(MSLevelMeter *m,Signal *d,const uint8_t *bytes,size_t n,uint64_t us){
    if(!m||!d||!bytes||n!=120||us>=6000000||m->packets>=400||
       d->samples!=m->packets*240||us<m->last_us)return -1;
    unsigned peak=0;
    for(size_t i=0;i<120;i++){
        unsigned a=(unsigned)abs(decodeCode(d,bytes[i]>>4));
        unsigned b=(unsigned)abs(decodeCode(d,bytes[i]&15));
        if(a>peak)peak=a;
        if(b>peak)peak=b;
    }
    ms_packet_arrived(m,us);
    return peak>=11000?100:(int)(peak/110);
}

// Check the same integer boundary before decoding and when validating
// the summary. The adapters also enforce the deadline at full precision.
static inline bool ms_meter_before_tail(uint64_t at,uint64_t held){
    return held<6000000 && at<held+80000;
}

static inline bool ms_meter_end(const MSLevelMeter *m,const Signal *d,uint64_t held_us,bool released){
    if(!released||!m||!d||held_us>=6000000||m->packets>400||d->samples!=m->packets*240||
       d->peak>32768||d->clipped>d->samples||((d->clipped>0)!=(d->peak>=32767))||
       m->last_us>=6000000||!ms_meter_before_tail(m->last_us,held_us)||m->first_us>m->last_us)return false;
    if(!m->packets)return !d->peak&&!m->first_us&&!m->last_us&&!m->max_gap_us;
    const uint64_t span=m->last_us-m->first_us;
    if(m->packets==1)return !span&&!m->max_gap_us;
    return m->max_gap_us<=span && span<=m->max_gap_us*(m->packets-1);
}

// Only the first normal release fixes the endpoint. The same report may
// be repeated while draining, but a different reason invalidates the trial.
static inline int ms_meter_release(const uint8_t *b,size_t n,bool draining,
                                   uint64_t received_us,uint64_t handled_us){
    if(!b||n!=2||b[0]!=0||b[1]!=2)return -1;
    if(draining)return 0;
    return received_us<=handled_us && handled_us<6000000?1:-1;
}

#ifdef __cplusplus
#include <atomic>
#include <chrono>
// The Windows callbacks can enter the lock in a different order from
// arrival. Reject reversal before sub-microsecond precision is lost.
static inline bool ms_meter_ordered(std::chrono::steady_clock::time_point previous,
                                     std::chrono::steady_clock::time_point received,
                                     std::chrono::steady_clock::time_point now){
    return previous<=received && received<=now;
}

// The Windows device watcher can revoke concurrently with the host
// assembly of a result. Exactly one side can claim the final transition.
struct MSCheckDecision {
    enum class Outcome { Live, Stopped, Complete };
    std::atomic<Outcome> value{Outcome::Live};
    bool stop() noexcept {
        Outcome before=Outcome::Live;
        return value.compare_exchange_strong(before,Outcome::Stopped);
    }
    bool finish() noexcept {
        Outcome before=Outcome::Live;
        return value.compare_exchange_strong(before,Outcome::Complete);
    }
};
#endif

// The desktop native smoke check exercises the actual packet decoder with
// an empty stream, silence, clipping, clock rollback, tail and time limits.
static inline bool ms_meter_test(void){
#ifdef __cplusplus
    using MeterClock=std::chrono::steady_clock;
    const auto origin=MeterClock::time_point{}+std::chrono::seconds(1);
    const auto tick=MeterClock::duration(1);
    if(!ms_meter_ordered(origin,origin,origin)||
       ms_meter_ordered(origin,origin-tick,origin)||
       ms_meter_ordered(origin,origin+tick,origin))return false;
    MSCheckDecision revoked,completed;
    if(!revoked.stop()||revoked.finish()||!completed.finish()||completed.stop()||completed.finish())return false;
#endif
    const uint8_t end[]={0,2},conflict[]={0,8};
    if(ms_meter_release(end,2,false,5980000,5980005)!=1||
       ms_meter_release(end,2,true,6010000,6010010)!=0||
       ms_meter_release(conflict,2,true,6010000,6010010)!=-1||
       ms_meter_release(end,2,false,5999999,6000000)!=-1||
       ms_meter_release(end,2,false,501,500)!=-1)return false;
    MSLevelMeter m={0,0,0,0};
    Signal d={0,0,0,0,0,0};
    uint8_t body[120]={0};
    if(!ms_meter_end(&m,&d,50,true)||ms_meter_end(&m,&d,50,false)||
       ms_meter_end(NULL,&d,50,true)||ms_meter_end(&m,NULL,50,true))return false;
    d.peak=1;
    if(ms_meter_end(&m,&d,50,true))return false;
    d.peak=0;
    if(ms_meter_before_tail(120000,40000)||!ms_meter_before_tail(119999,40000)||
       ms_meter_before_tail(119999,UINT64_MAX))return false;
    MSLevelMeter sample=ms_packet_fixture();
    ms_packet_arrived(&sample,179998);
    if(sample.packets!=3||sample.first_us||sample.last_us!=179999||sample.max_gap_us!=90000)return false;
    // A zero timestamp, a single packet and tied callbacks are all valid.
    MSLevelMeter burst={0,0,0,0};
    Signal silence={0,0,0,0,0,0};
    if(ms_meter_packet(&burst,&silence,body,sizeof(body),0)!=0||
       !ms_meter_end(&burst,&silence,0,true)||burst.max_gap_us||
       ms_meter_packet(&burst,&silence,body,sizeof(body),0)!=0||
       !ms_meter_end(&burst,&silence,0,true)||burst.max_gap_us||
       ms_meter_packet(&burst,&silence,body,sizeof(body),40000)!=0||
       ms_meter_packet(&burst,&silence,body,sizeof(body),50000)!=0||
       !ms_meter_end(&burst,&silence,48000,true)||burst.max_gap_us!=40000||
       burst.first_us||burst.last_us!=50000)return false;
    Signal broken=silence;
    broken.peak=32767;
    if(ms_meter_end(&burst,&broken,48000,true))return false;
    broken.clipped=broken.samples+1;
    if(ms_meter_end(&burst,&broken,48000,true))return false;
    broken.clipped=1;broken.peak=32769;
    if(ms_meter_end(&burst,&broken,48000,true))return false;
    burst.max_gap_us=16000;
    if(ms_meter_end(&burst,&silence,48000,true))return false;
    burst.max_gap_us=50001;
    if(ms_meter_end(&burst,&silence,48000,true))return false;
    if(ms_meter_packet(&m,&d,body,119,12345)!=-1||
       ms_meter_packet(&m,&d,body,sizeof(body),12345)!=0||m.first_us!=12345||
       d.samples!=240||d.peak||d.clipped||ms_meter_packet(&m,&d,body,sizeof(body),12344)!=-1||
       m.packets!=1||m.last_us!=12345||m.max_gap_us||!ms_meter_end(&m,&d,12345,true))return false;
    for(size_t i=0;i<sizeof(body);i++)body[i]=0x77;
    if(ms_meter_packet(&m,&d,body,sizeof(body),100000)!=100||!d.clipped||d.peak!=32767||
       ms_meter_end(&m,&d,20000,true)||!ms_meter_end(&m,&d,20001,true))return false;
    if(ms_meter_packet(&m,&d,body,sizeof(body),6000000)!=-1)return false;
    for(unsigned i=2;i<400;i++){
        if(ms_meter_packet(&m,&d,body,sizeof(body),100000+i)<0)return false;
    }
    return m.packets==400 && d.samples==96000 && m.first_us==12345 &&
           m.last_us==100399 && m.max_gap_us==87655 &&
           ms_meter_packet(&m,&d,body,sizeof(body),5999999)==-1&&
           ms_meter_end(&m,&d,5999999,true)&&!ms_meter_end(&m,&d,6000000,true);
}
