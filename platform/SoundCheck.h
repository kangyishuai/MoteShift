// Aggregate-only path for an explicitly confirmed RC003 sound check.
// No byte buffer or individual sample can be returned to a caller.
#pragma once
#include <stddef.h>
#include "macos/m0/Signal.h"

typedef struct {
    unsigned packets;
    uint64_t first_us,last_us;
} MSLevelMeter;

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
    if(!m->packets)m->first_us=us;
    m->last_us=us;
    m->packets++;
    return peak>=11000?100:(int)(peak/110);
}

static inline bool ms_meter_end(const MSLevelMeter *m,const Signal *d,uint64_t held_us,bool released){
    return released && held_us<6000000 && m->packets<=400 && d->samples==m->packets*240 &&
        m->last_us<6000000 && m->last_us<held_us+80000 && m->first_us<=m->last_us;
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
    MSCheckDecision revoked,completed;
    if(!revoked.stop()||revoked.finish()||!completed.finish()||completed.stop()||completed.finish())return false;
#endif
    const uint8_t end[]={0,2},conflict[]={0,8};
    if(ms_meter_release(end,2,false,5980000,5980005)!=1||
       ms_meter_release(end,2,true,6010000,6010010)!=0||
       ms_meter_release(conflict,2,true,6010000,6010010)!=-1||
       ms_meter_release(end,2,false,5999999,6000000)!=-1||
       ms_meter_release(end,2,false,501,500)!=-1)return false;
    MSLevelMeter m={0,0,0};
    Signal d={0,0,0,0,0,0};
    uint8_t body[120]={0};
    if(!ms_meter_end(&m,&d,50,true)||ms_meter_end(&m,&d,50,false))return false;
    if(ms_meter_packet(&m,&d,body,119,12345)!=-1||
       ms_meter_packet(&m,&d,body,sizeof(body),12345)!=0||m.first_us!=12345||
       d.samples!=240||d.peak||d.clipped||ms_meter_packet(&m,&d,body,sizeof(body),12344)!=-1)return false;
    for(size_t i=0;i<sizeof(body);i++)body[i]=0x77;
    if(ms_meter_packet(&m,&d,body,sizeof(body),100000)!=100||!d.clipped||d.peak!=32767||
       ms_meter_end(&m,&d,20000,true)||!ms_meter_end(&m,&d,20001,true))return false;
    if(ms_meter_packet(&m,&d,body,sizeof(body),6000000)!=-1)return false;
    for(unsigned i=2;i<400;i++){
        if(ms_meter_packet(&m,&d,body,sizeof(body),100000+i)<0)return false;
    }
    return m.packets==400 && d.samples==96000 && m.first_us==12345 &&
           ms_meter_packet(&m,&d,body,sizeof(body),5999999)==-1&&
           ms_meter_end(&m,&d,5999999,true)&&!ms_meter_end(&m,&d,6000000,true);
}
