// One locally initiated RC003 capability negotiation. Only an explicit
// first match can request an audio subscription. Never store a packet.
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef enum {
    MSFormatIdle=0, MSFormatWaiting, MSFormatAccepted2, MSFormatAccepted3,
    MSFormatWrite, MSFormatTimeout, MSFormatEarly, MSFormatShort,
    MSFormatVersion, MSFormatZero, MSFormatCodec, MSFormatMode, MSFormatSize,
    MSFormatConflict
} MSVoiceFormat;

typedef enum { MSFormatDeny, MSFormatEnableAudio, MSFormatDuplicate } MSFormatAction;

static inline bool ms_format_accepted(MSVoiceFormat state){
    return state==MSFormatAccepted2||state==MSFormatAccepted3;
}

static inline bool ms_format_begin(MSVoiceFormat *state,bool writable){
    if(!state||*state!=MSFormatIdle)return false;
    *state=writable?MSFormatWaiting:MSFormatWrite;
    return writable;
}

static inline MSVoiceFormat ms_format_fields(const uint8_t *b,size_t n){
    if(!b||n<9||b[0]!=11)return MSFormatShort;
    if(b[1]!=1||b[2]!=0)return MSFormatVersion;
    if(!b[3])return MSFormatZero;
    if(b[3]!=2&&b[3]!=3)return MSFormatCodec;
    if(b[4]!=3)return MSFormatMode;
    if(b[5]!=0||b[6]!=120)return MSFormatSize;
    return b[3]==2?MSFormatAccepted2:MSFormatAccepted3;
}

static inline MSFormatAction ms_format_receive(MSVoiceFormat *state,const uint8_t *b,size_t n,bool current){
    if(!state)return MSFormatDeny;
    if(ms_format_accepted(*state)){
        if(!current)*state=MSFormatEarly;
        else if(*state==ms_format_fields(b,n))return MSFormatDuplicate;
        else *state=MSFormatConflict;
    }else if(*state==MSFormatIdle){
        *state=MSFormatEarly;
    }else if(*state==MSFormatWaiting){
        *state=current?ms_format_fields(b,n):MSFormatEarly;
        if(ms_format_accepted(*state))return MSFormatEnableAudio;
    }
    return MSFormatDeny;
}

static inline void ms_format_expire(MSVoiceFormat *state){
    if(state&&*state==MSFormatWaiting)*state=MSFormatTimeout;
}

// Fixed local categories only. No raw device fields.
static inline const char *ms_format_issue(MSVoiceFormat state){
    switch(state){
        case MSFormatWrite:return "formatWrite";
        case MSFormatTimeout:return "formatTimeout";
        case MSFormatEarly:return "formatEarly";
        case MSFormatShort:return "formatShort";
        case MSFormatVersion:return "formatVersion";
        case MSFormatZero:return "formatZero";
        case MSFormatCodec:return "formatCodec";
        case MSFormatMode:return "formatMode";
        case MSFormatSize:return "formatSize";
        case MSFormatConflict:return "formatConflict";
        default:return NULL;
    }
}

static inline bool ms_format_test(void){
    const uint8_t sample[]={11,1,0,2,3,0,120,0,0};
    static const struct { MSVoiceFormat format; const char *label; } labels[]={
        {MSFormatWrite,"formatWrite"},{MSFormatTimeout,"formatTimeout"},
        {MSFormatEarly,"formatEarly"},{MSFormatShort,"formatShort"},
        {MSFormatVersion,"formatVersion"},{MSFormatZero,"formatZero"},
        {MSFormatCodec,"formatCodec"},{MSFormatMode,"formatMode"},
        {MSFormatSize,"formatSize"},{MSFormatConflict,"formatConflict"}
    };
    for(size_t i=0;i<sizeof(labels)/sizeof(labels[0]);i++){
        const char *value=ms_format_issue(labels[i].format);
        if(!value||strcmp(value,labels[i].label)!=0)return false;
    }
    MSVoiceFormat state=MSFormatIdle;
    if(ms_format_receive(&state,sample,sizeof(sample),true)!=MSFormatDeny||
       state!=MSFormatEarly||ms_format_begin(&state,true))return false;
    state=MSFormatIdle;
    if(ms_format_begin(&state,false)||state!=MSFormatWrite||ms_format_begin(&state,true))return false;
    state=MSFormatIdle;
    if(!ms_format_begin(&state,true)||ms_format_begin(&state,true)||
       ms_format_receive(&state,sample,sizeof(sample),false)!=MSFormatDeny||state!=MSFormatEarly)return false;
    state=MSFormatAccepted2;
    if(ms_format_receive(&state,sample,sizeof(sample),false)!=MSFormatDeny||state!=MSFormatEarly)return false;
    state=MSFormatIdle;
    if(!ms_format_begin(&state,true))return false;
    ms_format_expire(&state);
    if(state!=MSFormatTimeout||ms_format_receive(&state,sample,sizeof(sample),true)!=MSFormatDeny)return false;
    for(size_t n=0;n<sizeof(sample);n++){
        state=MSFormatWaiting;
        if(ms_format_receive(&state,sample,n,true)!=MSFormatDeny||state!=MSFormatShort)return false;
        state=MSFormatAccepted2;
        if(ms_format_receive(&state,sample,n,true)!=MSFormatDeny||state!=MSFormatConflict)return false;
    }
    // Independent oracle: replace one constrained octet at a time.
    const MSVoiceFormat rejected[]={MSFormatShort,MSFormatVersion,MSFormatVersion,
        MSFormatCodec,MSFormatMode,MSFormatSize,MSFormatSize};
    for(size_t field=0;field<sizeof(rejected)/sizeof(rejected[0]);field++){
        for(int value=0;value<256;value++){
            uint8_t probe[sizeof(sample)];
            memcpy(probe,sample,sizeof(sample));
            probe[field]=(uint8_t)value;
            state=MSFormatIdle;
            if(!ms_format_begin(&state,true))return false;
            const bool alternate=field==3&&value==3;
            const bool allowed=value==sample[field]||alternate;
            const MSVoiceFormat success=alternate?MSFormatAccepted3:MSFormatAccepted2;
            const MSVoiceFormat failure=field==3&&value==0?MSFormatZero:rejected[field];
            const MSFormatAction first=ms_format_receive(&state,probe,sizeof(probe),true);
            if(first!=(allowed?MSFormatEnableAudio:MSFormatDeny)||
               state!=(allowed?success:failure))return false;
            const MSVoiceFormat last=state;
            ms_format_expire(&state);
            if(ms_format_receive(&state,probe,sizeof(probe),true)!=(allowed?MSFormatDuplicate:MSFormatDeny)||
               ms_format_begin(&state,true)||state!=last||((ms_format_issue(state)==NULL)!=allowed))return false;
            if(!allowed&&ms_format_receive(&state,sample,sizeof(sample),true)!=MSFormatDeny)return false;
            // A conflicting second reply must also block the pending
            // subscription acknowledgement. Neither can rearm this job.
            state=MSFormatWaiting;
            if(ms_format_receive(&state,sample,sizeof(sample),true)!=MSFormatEnableAudio)return false;
            const bool same=value==sample[field];
            if(ms_format_receive(&state,probe,sizeof(probe),true)!=(same?MSFormatDuplicate:MSFormatDeny)||
               ms_format_accepted(state)!=same||(!same&&state!=MSFormatConflict))return false;
        }
    }
    return !ms_format_issue(MSFormatIdle)&&!ms_format_issue(MSFormatWaiting);
}
