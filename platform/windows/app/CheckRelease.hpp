// The outcome of the trial and release of the Windows resources are
// independent. Only the worker retires a receipt. The UI never waits on it.
#pragma once
#include <atomic>
#include <string>
#include <string_view>
#include "../../VoiceFormat.h"

namespace mote_check {
enum class Release { Pending, Confirmed, Unknown };

// The last operation attempted, never a device identifier, provider error
// or acknowledgement. A stage cannot certify a release.
enum class Checkpoint { None, Group, Access, Open, Profile, Channels, Control, Format, Audio, Wait, Stream };
inline std::wstring_view name(Checkpoint point) noexcept {
    switch(point){
    case Checkpoint::Group:return L"group";
    case Checkpoint::Access:return L"access";
    case Checkpoint::Open:return L"open";
    case Checkpoint::Profile:return L"profile";
    case Checkpoint::Channels:return L"channels";
    case Checkpoint::Control:return L"control";
    case Checkpoint::Format:return L"format";
    case Checkpoint::Audio:return L"audio";
    case Checkpoint::Wait:return L"wait";
    case Checkpoint::Stream:return L"stream";
    default:return {};
    }
}

inline const char *formatIssue(Checkpoint point,MSVoiceFormat format) noexcept {
    return point==Checkpoint::Format?ms_format_issue(format):nullptr;
}

class Receipt {
    const std::wstring job;
    std::atomic<Release> result{Release::Pending};
public:
    explicit Receipt(std::wstring_view id):job(id){}
    bool owns(std::wstring_view id)const noexcept {return !job.empty() && job==id;}
    Release status()const noexcept {return result.load();}
    bool complete(bool clean)noexcept{
        auto first=Release::Pending;
        return result.compare_exchange_strong(first,clean?Release::Confirmed:Release::Unknown);
    }
    bool reusable()const noexcept {return status()==Release::Confirmed;}
};

// Cleanup is best effort for each individual resource. A failure must
// neither skip the other releases nor be overwritten by a later success.
class Cleanup {
    bool verified=true,expectChannels=false,channelsDone=false,handlesDone=false;
public:
    template<class Step> void attempt(Step step)noexcept{
        try{ if(!step())verified=false; }
        catch(...){ verified=false; }
    }
    void fail()noexcept {verified=false;}
    bool clean()const noexcept {return verified;}
    void starting()noexcept {expectChannels=true;}
    template<class Stop,class Audio,class Control>
    void channels(Stop stop,Audio audio,Control control)noexcept{
        if(channelsDone||handlesDone){fail();return;}
        attempt(stop);
        attempt(audio);
        attempt(control);
        channelsDone=true;
    }
    template<class Device,class Watch>
    void handles(Device device,Watch watch)noexcept{
        if(handlesDone){fail();return;}
        attempt(device);
        attempt(watch);
        handlesDone=true;
    }
    bool released()const noexcept {
        return clean()&&handlesDone&&(!expectChannels||channelsDone);
    }
};

inline bool releaseTest(){
    if(!name(Checkpoint::None).empty()||!name(static_cast<Checkpoint>(99)).empty())return false;
    constexpr std::wstring_view labels[]={L"group",L"access",L"open",L"profile",L"channels",L"control",L"format",L"audio",L"wait",L"stream"};
    if(formatIssue(Checkpoint::Format,MSFormatAccepted2)||
       formatIssue(Checkpoint::Wait,MSFormatTimeout)||
       !formatIssue(Checkpoint::Format,MSFormatTimeout)||
       std::string_view(formatIssue(Checkpoint::Format,MSFormatTimeout))!="formatTimeout")return false;
    unsigned point=0;
    for(const auto label:labels)if(name(static_cast<Checkpoint>(++point))!=label)return false;
    // 3^5 outcomes for the same ordered calls as the worker. A failed step
    // may return false or throw. Always attempt the following resources.
    for(unsigned run=0;run<243;++run){
        Receipt receipt(L"current");
        if(!receipt.owns(L"current")||receipt.owns(L"old")||receipt.owns(L"")||
            receipt.status()!=Release::Pending||receipt.reusable())return false;
        Cleanup cleanup;
        cleanup.starting();
        unsigned sequence=run,attempts=0;
        const auto step=[&](unsigned index){
            return [&,index](){
                if(attempts++!=index)return false;
                const auto failure=sequence%3;
                sequence/=3;
                if(failure==2)throw index;
                return failure==0;
            };
        };
        cleanup.channels(step(0),step(1),step(2));
        if(cleanup.released())return false;
        cleanup.handles(step(3),step(4));
        if(attempts!=5||sequence||cleanup.released()!=(run==0)||!receipt.complete(cleanup.released())||
           receipt.complete(!cleanup.released())||receipt.reusable()!=(run==0)||
           receipt.status()!=(run==0?Release::Confirmed:Release::Unknown))return false;
    }
    const auto ok=[](){return true;};
    Cleanup missing,early,uncertain;
    missing.starting();
    missing.handles(ok,ok);
    early.handles(ok,ok);
    uncertain.fail();
    uncertain.handles(ok,ok);
    return !missing.released()&&early.released()&&!uncertain.released();
}
}
