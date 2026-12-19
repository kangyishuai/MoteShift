// CPAL's CoreAudio descriptor may omit transport and manufacturer.
// Resolve the selected UID through the system rather than relying on a name.
#import <CoreAudio/CoreAudio.h>
static NSDictionary *virtualEndpoint(NSString *uid){
    if(![uid isKindOfClass:NSString.class]||![uid.lowercaseString hasPrefix:@"blackhole"])return fail(@"未知设备");
    AudioObjectPropertyAddress addr={kAudioHardwarePropertyTranslateUIDToDevice,kAudioObjectPropertyScopeGlobal,kAudioObjectPropertyElementMain};
    CFStringRef value=(__bridge CFStringRef)uid;
    AudioDeviceID device=kAudioObjectUnknown;
    UInt32 size=sizeof(device);
    if(AudioObjectGetPropertyData(kAudioObjectSystemObject,&addr,sizeof(value),&value,&size,&device)!=noErr
        ||device==kAudioObjectUnknown)return fail(@"设备已离线");
    UInt32 kind=0;size=sizeof(kind);addr.mSelector=kAudioDevicePropertyTransportType;
    if(AudioObjectGetPropertyData(device,&addr,0,NULL,&size,&kind)!=noErr||kind!=kAudioDeviceTransportTypeVirtual)
        return fail(@"不是虚拟设备");
    UInt32 alive=0;size=sizeof(alive);addr.mSelector=kAudioDevicePropertyDeviceIsAlive;
    if(AudioObjectGetPropertyData(device,&addr,0,NULL,&size,&alive)!=noErr||!alive)return fail(@"设备未就绪");
    addr.mSelector=kAudioDevicePropertyStreams;
    for(NSNumber *side in @[@(kAudioDevicePropertyScopeInput),@(kAudioDevicePropertyScopeOutput)]){
        addr.mScope=side.unsignedIntValue;
        if(AudioObjectGetPropertyDataSize(device,&addr,0,NULL,&size)!=noErr||size<sizeof(AudioStreamID))
            return fail(@"需要双向虚拟设备");
    }
    addr.mScope=kAudioObjectPropertyScopeGlobal;
    addr.mSelector=kAudioObjectPropertyManufacturer;
    CFStringRef maker=NULL;
    size=sizeof(maker);
    if(AudioObjectGetPropertyData(device,&addr,0,NULL,&size,&maker)!=noErr||!maker)return fail(@"无法核对设备厂商");
    NSString *source=CFBridgingRelease(maker);
    if(![source isKindOfClass:NSString.class]||![source.lowercaseString containsString:@"existential audio"])
        return fail(@"虚拟设备来源无法确认");
    return @{@"virtual":@YES,@"maker":source};
}
