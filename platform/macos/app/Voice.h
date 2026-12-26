// In-memory desktop capture. This header belongs to Native.m exclusively.
#import "../../RemoteAudio.h"
#import "../../SoundCheck.h"
#import "../../VoiceFormat.h"
#import "../../Battery.h"
#import <stdatomic.h>
#import <IOKit/IOKitLib.h>
#import <IOKit/IOMessage.h>
#import <CoreMedia/CoreMedia.h>

static CBUUID *voiceUUID(unsigned n) {
    return [CBUUID UUIDWithString:[NSString stringWithFormat:@"AB5E%04X-5A21-4F05-BC7D-AF01F617B664",n]];
}

static NSUUID *chosenRemote(uint64_t *entry) {
    NSSet *set=remotes();
    if (set.count!=1) return nil;
    IOHIDDeviceRef device=(__bridge IOHIDDeviceRef)set.anyObject;
    NSString *name=(__bridge NSString *)IOHIDDeviceGetProperty(device,CFSTR("Product"));
    if(![name isKindOfClass:NSString.class]||![name containsString:@"小米"]||![name containsString:@"遥控器"])return nil;
    io_service_t service=IOHIDDeviceGetService(device);
    if (!service||IORegistryEntryGetRegistryEntryID(service,entry)!=KERN_SUCCESS||!*entry)return nil;
    NSString *identifier=CFBridgingRelease(IORegistryEntryCreateCFProperty(service,CFSTR("PhysicalDeviceUniqueID"),kCFAllocatorDefault,0));
    return [identifier isKindOfClass:NSString.class]?[[NSUUID alloc] initWithUUIDString:identifier]:nil;
}

typedef NS_ENUM(NSInteger, MSStage){ Linking,Discovering,ReadingBattery,Enabling,Waiting,Streaming,Closed };
@class MSRecorder;
static MSRecorder *currentRecording;
static AVSpeechSynthesizer *speaker;
static NSMutableDictionary<NSString*,AVCaptureDevice*> *inputChoices;
static NSDictionary *inputInventory(void) {
    inputChoices=[NSMutableDictionary dictionary];
    NSMutableArray *items=[NSMutableArray array];
    AVCaptureDeviceDiscoverySession *sources=[AVCaptureDeviceDiscoverySession discoverySessionWithDeviceTypes:
        @[AVCaptureDeviceTypeMicrophone] mediaType:AVMediaTypeAudio position:AVCaptureDevicePositionUnspecified];
    for (AVCaptureDevice *candidate in sources.devices) {
        if(!candidate.connected)continue;
        NSString *token=NSUUID.UUID.UUIDString;
        inputChoices[token]=candidate;
        [items addObject:@{@"id":token,@"name":candidate.localizedName?:@"麦克风"}];
    }
    return @{@"items":items};
}


static NSDictionary *packetTimes(MSLevelMeter m,uint64_t held){
    return @{@"packets":@(m.packets),@"held_us":@(held),
             @"first_us":@(m.first_us),@"last_us":@(m.last_us),
             @"max_gap_us":m.packets>1?@(m.max_gap_us):NSNull.null};
}

@interface MSRecorder : NSObject<CBCentralManagerDelegate,CBPeripheralDelegate,AVCaptureAudioDataOutputSampleBufferDelegate>
@property(nonatomic) BOOL trackArrivals;
- (void)begin:(NSString*)source job:(NSString*)token input:(NSString*)choice feed:(BOOL)passthrough wait:(int)seconds;
- (BOOL)owns:(NSString*)token;
- (BOOL)ownsBattery:(NSString*)token;
- (BOOL)ownsCheck:(NSString*)token;
- (void)finishCheck;
- (void)discard:(NSString*)message;
- (void)finishComputer;
@end

// Keep only a monotonically increasing generation in the notification
// context. A delayed notification never dereferences a released recorder.
static uintptr_t sourceGeneration;
static void sourceRemoved(void *context,io_service_t service,natural_t kind,void *data){
    (void)service;(void)data;
    if((uintptr_t)context!=sourceGeneration)return;
    if(kind==kIOMessageServiceIsTerminated||kind==kIOMessageServiceIsSuspended||
       kind==kIOMessageServiceIsRequestingClose){
        [currentRecording discard:@"遥控器通道发生变化，请重新确认"];
    }
}
@implementation MSRecorder {
    uint64_t bindingEntry;
    IONotificationPortRef sourcePort;
    io_object_t sourceWatch;
    CFTimeInterval holdUntil,formatUntil;
    NSString *job;
    __weak NSWindow *origin;
    MSStage stage;
    int holdSeconds;
    BOOL computer,model,manufacturer,pnp,feedOnly,batteryOnly,checking,permissionOnly;
    MSLevelMeter meter;
    CBService *batteryService,*infoService;
    NSMutableDictionary<NSString*,CBCharacteristic*> *identity;
    CBCharacteristic *batteryValue;
    NSMutableData *pcm;
    unsigned pendingServices,pendingReads,streamID,frameCount;
    MSVoiceFormat formatState;
    Signal decoder;
    CFTimeInterval started,stopAt,lastSample,lastReport;
    CBCentralManager *central;
    CBPeripheral *remote;
    CBCharacteristic *tx,*ctl,*audio;
    NSUUID *binding;
    AVCaptureSession *capture;
    AVCaptureDevice *input;
    AVCaptureAudioDataOutput *output;
    dispatch_queue_t audioQueue;
    BOOL stopping,draining;
    atomic_bool revoked,expectedStop;
    unsigned queuedBytes;
}

- (BOOL)live {
    return !atomic_load(&revoked) && currentRecording==self && stage!=Closed && NSApp.active && origin && NSApp.keyWindow==origin;
}
- (BOOL)authorized {
    return central.state==CBManagerStatePoweredOn && CBManager.authorization==CBManagerAuthorizationAllowedAlways;
}
- (BOOL)bound {
    uint64_t current=0;
    return [self authorized] && [binding isEqual:remote.identifier] && [binding isEqual:chosenRemote(&current)] &&
        current==bindingEntry;
}
- (void)state:(NSString*)phase label:(NSString*)label level:(double)level {
    if(checking){
        emitEvent(@{@"type":@"soundcheck",@"phase":phase,@"job":job,@"level":@(level)});
        return;
    }
    emitEvent(@{@"type":@"capture",@"phase":phase,@"job":job,@"label":label,@"level":@(level)});
}
- (void)expire:(MSStage)when seconds:(CFTimeInterval)seconds {
    __weak MSRecorder *weak=self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,(int64_t)(seconds*NSEC_PER_SEC)),dispatch_get_main_queue(),^{
        MSRecorder *owner=weak;
        if(owner && owner->stage==when && !(when==Streaming && owner->computer && owner->stopping) &&
           !(when==Streaming && !owner->computer && owner->draining)){
            if(when==Enabling)ms_format_expire(&owner->formatState);
            [owner discard:@"收音超时，未发送本段"];
        }
    });
}
- (BOOL)owns:(NSString*)token { return !batteryOnly && !checking && [job isEqual:token]; }
- (BOOL)ownsCheck:(NSString*)token { return checking && [job isEqual:token]; }
- (BOOL)ownsBattery:(NSString*)token { return batteryOnly && [job isEqual:token]; }
- (void)begin:(NSString*)source job:(NSString*)token input:(NSString*)choice feed:(BOOL)passthrough wait:(int)seconds {
    job=token;
    origin=NSApp.keyWindow;
    input=choice?inputChoices[choice]:nil;
    if([source isEqual:@"computer"]||[source isEqual:@"remote"])inputChoices=nil;
    computer=[source isEqual:@"computer"];
    batteryOnly=[source isEqual:@"battery"];
    permissionOnly=[source isEqual:@"soundcheck_permission"];
    checking=permissionOnly || [source isEqual:@"soundcheck"];
    feedOnly=passthrough && !computer && !batteryOnly && !checking;
    holdSeconds=!feedOnly&&!computer&&(seconds==900||seconds==3600||seconds==90000)?seconds:45;
    if(!batteryOnly&&!checking)pcm=[NSMutableData data];
    stage=Linking;
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(inactive:)
        name:NSApplicationDidResignActiveNotification object:NSApp];
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(inactive:)
        name:NSApplicationWillTerminateNotification object:NSApp];
    if(!batteryOnly&&!checking)[self state:@"connecting" label:@"正在准备收音" level:0];
    [self expire:Linking seconds:batteryOnly?10:45];
    if(computer){
        if(!input||!input.connected){[self discard:@"麦克风已变化，请重新选择"];return;}
        if(![NSBundle.mainBundle objectForInfoDictionaryKey:@"NSMicrophoneUsageDescription"]){
            [self discard:@"请在完整应用包中打开电脑麦克风"];return;
        }
        AVAuthorizationStatus auth=[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
        if(auth==AVAuthorizationStatusAuthorized) [self openComputer];
        else if(auth==AVAuthorizationStatusNotDetermined){
            [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL allowed){
                dispatch_async(dispatch_get_main_queue(),^{
                    if(allowed && [self live]) [self openComputer];else [self discard:@"授权后请回到轻遥重新开始"];
                });
            }];
        } else [self discard:@"电脑麦克风权限未开启"];
        return;
    }
    if(![NSBundle.mainBundle objectForInfoDictionaryKey:@"NSBluetoothAlwaysUsageDescription"]){
        [self discard:@"请从应用包启动蓝牙收音"];return;
    }
    binding=chosenRemote(&bindingEntry);
    if(!binding){[self discard:@"请仅连接一只可核对的遥控器"];return;}
    { // Monitor instance lifetime for every remote take, including short ones.
        holdUntil=NSProcessInfo.processInfo.systemUptime+holdSeconds;
        sourcePort=IONotificationPortCreate(kIOMainPortDefault);
        if(!sourcePort){[self discard:@"暂时无法观察遥控器断连"];return;}
        IONotificationPortSetDispatchQueue(sourcePort,dispatch_get_main_queue());
        CFMutableDictionaryRef matching=IORegistryEntryIDMatching(bindingEntry);
        io_service_t entity=matching?IOServiceGetMatchingService(kIOMainPortDefault,matching):IO_OBJECT_NULL;
        ++sourceGeneration;
        BOOL attached=entity&&IOServiceAddInterestNotification(sourcePort,entity,kIOGeneralInterest,
            sourceRemoved,(void*)sourceGeneration,&sourceWatch)==KERN_SUCCESS;
        if(entity)IOObjectRelease(entity);
        if(!attached){[self discard:@"无法确认遥控器连接代次"];return;}
    }
    central=[[CBCentralManager alloc] initWithDelegate:self queue:dispatch_get_main_queue()
        options:@{CBCentralManagerOptionShowPowerAlertKey:@NO}];
}

- (void)inactive:(NSNotification*)notification {
    (void)notification;
    [self discard:@"应用失焦或退出，已取消本段"];
}

- (void)openComputer {
    if(![self live] || stage!=Linking)return;

    if(!input || !input.connected){[self discard:@"未找到可用的电脑麦克风"];return;}
    AVCaptureDeviceInput *node=[AVCaptureDeviceInput deviceInputWithDevice:input error:nil];
    capture=[AVCaptureSession new];
    output=[AVCaptureAudioDataOutput new];
    if(!node || ![capture canAddInput:node] || ![capture canAddOutput:output]){
        [self discard:@"当前输入设备无法采集，请重新选择"];return;
    }
    [capture addInput:node];
    [capture addOutput:output];
    output.audioSettings=@{AVFormatIDKey:@(kAudioFormatLinearPCM),AVSampleRateKey:@16000,
        AVNumberOfChannelsKey:@1,AVLinearPCMBitDepthKey:@16,AVLinearPCMIsFloatKey:@NO,
        AVLinearPCMIsBigEndianKey:@NO,AVLinearPCMIsNonInterleaved:@NO};
    audioQueue=dispatch_queue_create("mote.capture",DISPATCH_QUEUE_SERIAL);
    [output setSampleBufferDelegate:self queue:audioQueue];
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(disconnect:)
        name:AVCaptureDeviceWasDisconnectedNotification object:input];
    for(NSNotificationName name in @[AVCaptureSessionWasInterruptedNotification,
            AVCaptureSessionRuntimeErrorNotification,AVCaptureSessionDidStopRunningNotification]){
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(disconnect:) name:name object:capture];
    }
    AVCaptureSession *s=capture;
    stage=Waiting;
    [self expire:Waiting seconds:10];
    dispatch_async(audioQueue,^{
        if(!atomic_load(&self->revoked) && self->input.connected &&
           [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]==AVAuthorizationStatusAuthorized) [s startRunning];
    });
}

- (void)disconnect:(NSNotification*)note {
    if([note.name isEqual:AVCaptureSessionDidStopRunningNotification]&&atomic_load(&expectedStop))return;
    atomic_store(&revoked,true);
    dispatch_async(dispatch_get_main_queue(),^{[self discard:@"麦克风已中断，不切换其他设备"];});
}
- (void)captureOutput:(AVCaptureOutput*)node didOutputSampleBuffer:(CMSampleBufferRef)sample fromConnection:(AVCaptureConnection*)connection {
    (void)node;(void)connection;
    if(atomic_load(&revoked))return;
    CFTimeInterval arrival=NSProcessInfo.processInfo.systemUptime;
    const AudioStreamBasicDescription *desc=CMAudioFormatDescriptionGetStreamBasicDescription(CMSampleBufferGetFormatDescription(sample));
    CMBlockBufferRef block=CMSampleBufferGetDataBuffer(sample);
    size_t n=block?CMBlockBufferGetDataLength(block):0;
    if(!desc||desc->mSampleRate!=16000||desc->mFormatID!=kAudioFormatLinearPCM||
        desc->mChannelsPerFrame!=1||desc->mBitsPerChannel!=16||!n||n%2||n>65536){
        dispatch_async(dispatch_get_main_queue(),^{[self discard:@"电脑麦克风返回的格式不支持"];});return;
    }
    @synchronized(self) {
        if(queuedBytes+n>128000){
            dispatch_async(dispatch_get_main_queue(),^{[self discard:@"收音队列已满，本段未提交"];});return;
        }
        queuedBytes+=(unsigned)n;
    }
    NSMutableData *copy=[NSMutableData dataWithLength:n];
    BOOL valid=CMBlockBufferCopyDataBytes(block,0,n,copy.mutableBytes)==kCMBlockBufferNoErr;
    dispatch_async(dispatch_get_main_queue(),^{
        @synchronized(self){self->queuedBytes-=(unsigned)n;}
        if(![self live])return;
        if(!valid || !self->input.connected ||
           [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]!=AVAuthorizationStatusAuthorized){
            [self discard:@"录音授权或设备发生变化"]; return;
        }
        if((self->lastSample>0 && (arrival<self->lastSample || arrival-self->lastSample>=3))||
            NSProcessInfo.processInfo.systemUptime-arrival>=3){
            [self discard:@"电脑麦克风音频中断，本段未提交"];return;
        }
        self->lastSample=arrival;
        if(self->stage==Waiting){
            self->started=arrival;
            self->stage=Streaming;
            [self expire:Streaming seconds:90];
        }
        [self append:copy.bytes count:n/2];
    });
}

- (void)append:(const int16_t *)samples count:(size_t)count {
    CFTimeInterval now=NSProcessInfo.processInfo.systemUptime;
    BOOL tail=computer&&stopping;
    if(![self live] || stage!=Streaming || (tail?(stopAt-started>=90 || now-stopAt>=8):now-started>=90)){
        [self discard:@"录音超时或上下文已改变"];return;
    }
    if(pcm.length+2*count>2880000){
        if(!tail||pcm.length>2880000){[self discard:@"录音长度不符合预期"];return;}
        count=(2880000-pcm.length)/2;
        if(!count)return;
    }
    if(feedOnly){
        if(count!=240||![self bound]){[self discard:@"转接设备或声音格式发生变化"];return;}
        NSData *part=[NSData dataWithBytes:samples length:count*2];
        emitEvent(@{@"type":@"audioPart",@"job":job,@"sequence":@(frameCount),@"data":[part base64EncodedStringWithOptions:0]});
    }else [pcm appendBytes:samples length:count*2];
    if(frameCount++%5==0 || (computer && now-lastReport>=0.5)) {
        lastReport=now;
        int peak=0;
        for(size_t i=0;i<count;i++)peak=MAX(peak,abs((int)samples[i]));
        [self state:@"listening" label:computer?@"正在听 · 再按一次 OK 完成":@"正在听 · 松开语音键结束"
             level:MIN(100.0,(double)peak/110.0)];
    }
}

- (void)finishComputer {
    if(!computer || stopping || stage==Closed)return;
    if(stage!=Streaming){[self discard:@"没有有效声音"];return;}
    stopAt=NSProcessInfo.processInfo.systemUptime;
    if(![self live]||stopAt-started>=90||lastSample<=0||stopAt-lastSample>=3||!capture.isRunning){
        [self discard:@"电脑麦克风已超时或中断，本段未提交"];return;
    }
    stopping=YES;
    atomic_store(&expectedStop,true);
    __weak MSRecorder *weak=self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,8*NSEC_PER_SEC),dispatch_get_main_queue(),^{
        MSRecorder *owner=weak;
        if(owner && owner->stage==Streaming && owner->stopping)[owner discard:@"收尾超时，本段未提交"];
    });
    AVCaptureSession *s=capture;
    dispatch_async(audioQueue,^{
        [s stopRunning];
        dispatch_async(dispatch_get_main_queue(),^{
            if([self live] && self->input.connected &&
               [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]==AVAuthorizationStatusAuthorized){
                [self deliver];
            } else [self discard:@"已取消本段"];
        });
    });
}

- (void)centralManagerDidUpdateState:(CBCentralManager*)manager {
    if(stage==Closed || (stage==Linking && manager.state==CBManagerStateUnknown))return;
    if(![self live] || ![self authorized]){[self discard:@"蓝牙不可用。授权后请重新开始"];return;}
    // First-time system consent is never consent to start the trial.
    // Retire this request even if authorization changes without a blur.
    if(permissionOnly){[self discard:@"请重新确认蓝牙和试音"];return;}
    if(stage!=Linking)return;
    if(batteryOnly){
        // Other paired peripherals may also expose Battery Service. Select
        // only the one already matched to the current RC003 HID instance.
        for(CBPeripheral *candidate in [manager retrieveConnectedPeripheralsWithServices:@[[CBUUID UUIDWithString:@"180F"]]]){
            if(![candidate.identifier isEqual:binding])continue;
            if(remote){[self discard:@"电量来源不唯一"];return;}
            remote=candidate;
        }
    }else{
        NSArray *devices=[manager retrieveConnectedPeripheralsWithServices:@[voiceUUID(1)]];
        if(devices.count!=1){[self discard:@"未找到唯一的遥控器音频服务"];return;}
        remote=devices.firstObject;
    }
    if(![self bound]){[self discard:@"按键与声音的来源无法对应"];return;}
    remote.delegate=self;
    stage=Discovering;
    [self expire:Discovering seconds:15];
    [manager connectPeripheral:remote options:nil];
}
- (void)centralManager:(CBCentralManager*)m didConnectPeripheral:(CBPeripheral*)p {
    if(p!=remote || stage!=Discovering || ![self bound] || ![self live]){
        [m cancelPeripheralConnection:p];[self discard:@"连接已变化"];return;
    }
    if(batteryOnly)[p discoverServices:@[[CBUUID UUIDWithString:@"180A"],[CBUUID UUIDWithString:@"180F"]]];
    else [p discoverServices:@[voiceUUID(1),[CBUUID UUIDWithString:@"180A"],[CBUUID UUIDWithString:@"180F"]]];
}
- (void)centralManager:(CBCentralManager*)m didFailToConnectPeripheral:(CBPeripheral*)p error:(NSError*)error {
    (void)m;(void)p;(void)error;
    [self discard:@"遥控器连接失败"];
}
- (void)centralManager:(CBCentralManager*)m didDisconnectPeripheral:(CBPeripheral*)p error:(NSError*)error {
    (void)m;(void)p;(void)error;
    [self discard:@"蓝牙连接中断，本段已作废"];
}
- (void)peripheral:(CBPeripheral*)p didDiscoverServices:(NSError*)err {
    if(stage!=Discovering||p!=remote)return;
    if(err || ![self live] || ![self bound]){[self discard:@"无法读取设备服务"];return;}
    unsigned infoCount=0,voiceCount=0,powerCount=0;
    for(CBService *service in p.services){
        if(!batteryOnly && [service.UUID isEqual:voiceUUID(1)]) {
            ++voiceCount;
            pendingServices++;
            [p discoverCharacteristics:@[voiceUUID(2),voiceUUID(3),voiceUUID(4)] forService:service];
        }else if([service.UUID.UUIDString isEqual:@"180A"]){
            ++infoCount;pendingServices++;infoService=service;
            [p discoverCharacteristics:@[[CBUUID UUIDWithString:@"2A24"],[CBUUID UUIDWithString:@"2A29"],[CBUUID UUIDWithString:@"2A50"]] forService:service];
        }else if([service.UUID.UUIDString isEqual:@"180F"]){
            ++powerCount;batteryService=service;
        }
    }
    if(powerCount!=1)batteryService=nil;
    if(infoCount!=1||(!batteryOnly&&voiceCount!=1)||(batteryOnly&&!batteryService))
        [self discard:@"设备身份或所需服务不完整"];
}
- (void)peripheral:(CBPeripheral*)p didDiscoverCharacteristicsForService:(CBService*)s error:(NSError*)err {
    if(stage==Closed||p!=remote)return;
    if([s.UUID.UUIDString isEqual:@"180F"]){
        if(!err && [self live] && [self bound] && model && manufacturer && pnp &&
           s==batteryService && (!batteryOnly||stage==ReadingBattery)){
            unsigned found=0;
            for(CBCharacteristic *c in s.characteristics){
                if([c.UUID.UUIDString isEqual:@"2A19"]){batteryValue=c;++found;}
            }
            if(found==1 && (batteryValue.properties&CBCharacteristicPropertyRead)){
                [p readValueForCharacteristic:batteryValue];return;
            }
        }
        if(batteryOnly)[self discard:@"电量不可读"];
        return;
    }
    if(err || !pendingServices || ![self live] || ![self bound]){[self discard:@"未确认蓝牙特征"];return;}
    if(s==infoService){
        if(identity){[self discard:@"设备信息重复"];return;}
        identity=[NSMutableDictionary dictionary];
        for(CBCharacteristic *c in s.characteristics){
            NSString *key=c.UUID.UUIDString;
            if(![@[@"2A24",@"2A29",@"2A50"] containsObject:key])continue;
            if(identity[key] || !(c.properties&CBCharacteristicPropertyRead)){
                [self discard:@"设备身份特征不唯一或不可读"];return;
            }
            identity[key]=c;
        }
        if(identity.count!=3){[self discard:@"设备身份不完整"];return;}
        pendingReads=3;
        for(NSString *key in @[@"2A24",@"2A29",@"2A50"]){
            if(![self live]||![self bound]){[self discard:@"设备或权限已变化"];return;}
            [p readValueForCharacteristic:identity[key]];
        }
    }else if(!batteryOnly && [s.UUID isEqual:voiceUUID(1)]){
        for(CBCharacteristic *c in s.characteristics){
            if([c.UUID isEqual:voiceUUID(2)]&&!tx)tx=c;
            else if([c.UUID isEqual:voiceUUID(3)]&&!audio)audio=c;
            else if([c.UUID isEqual:voiceUUID(4)]&&!ctl)ctl=c;
            else if([c.UUID isEqual:voiceUUID(2)]||[c.UUID isEqual:voiceUUID(3)]||[c.UUID isEqual:voiceUUID(4)]){
                [self discard:@"语音特征不唯一"];return;
            }
        }
    }else{[self discard:@"返回了其他设备服务"];return;}
    pendingServices--;
    [self verify];
}
- (void)verify {
    if(stage!=Discovering||pendingServices||pendingReads)return;
    if(![self bound] || ![self live] || !model || !manufacturer || !pnp){
        [self discard:@"未确认遥控器身份"];return;
    }
    if(batteryOnly){
        if(!batteryService){[self discard:@"未发现电量服务"];return;}
        stage=ReadingBattery;
        [self expire:ReadingBattery seconds:5];
    }else if(!(tx.properties&CBCharacteristicPropertyWriteWithoutResponse) ||
       !(ctl.properties&CBCharacteristicPropertyNotify) || !(audio.properties&CBCharacteristicPropertyNotify)){
        [self discard:@"当前设备身份或语音特征不匹配"];return;
    }
    if(batteryService&&!checking)[remote discoverCharacteristics:@[[CBUUID UUIDWithString:@"2A19"]] forService:batteryService];
    if(batteryOnly)return;
    stage=Enabling;
    formatUntil=NSProcessInfo.processInfo.systemUptime+10;
    [self expire:Enabling seconds:10];
    [remote setNotifyValue:YES forCharacteristic:ctl];
}
- (BOOL)formatWindowOpen {
    if(NSProcessInfo.processInfo.systemUptime<formatUntil)return YES;
    ms_format_expire(&formatState);
    [self discard:@"语音准备已超时"];
    return NO;
}
- (void)peripheral:(CBPeripheral*)p didUpdateNotificationStateForCharacteristic:(CBCharacteristic*)c error:(NSError*)err {
    if(stage==Closed||p!=remote)return;
    if(err||![self live]||![self bound]||!c.isNotifying){
        [self discard:@"无法确认语音通知"];return;
    }
    if(stage!=Enabling){
        if((stage==Waiting||stage==Streaming)&&(c==ctl||c==audio)&&ms_format_accepted(formatState))return;
        [self discard:@"语音通知顺序异常"];return;
    }
    if(![self formatWindowOpen])return;
    if(c==ctl) {
        // A repeated notification-state callback cannot send a second
        // query or replace a decision already made for this connection.
        if(formatState!=MSFormatIdle)return;
        if(!ms_format_begin(&formatState,remote.canSendWriteWithoutResponse)){
            [self discard:@"蓝牙设备正忙"];return;
        }
        const uint8_t caps[]={10,1,0,0,3,3};
        [remote writeValue:[NSData dataWithBytes:caps length:sizeof(caps)] forCharacteristic:tx
                     type:CBCharacteristicWriteWithoutResponse];
    }else if(c==audio && ctl.isNotifying && ms_format_accepted(formatState)){
        stage=Waiting;
        if(holdSeconds==45)holdUntil=NSProcessInfo.processInfo.systemUptime+45;
        if(NSProcessInfo.processInfo.systemUptime>=holdUntil){[self discard:@"本次等待已到期"];return;}
        [self state:@"ready" label:@"请按住遥控器语音键，说完松开" level:0];
        [self expire:Waiting seconds:holdSeconds];
    }
}
- (void)peripheral:(CBPeripheral*)p didUpdateValueForCharacteristic:(CBCharacteristic*)c error:(NSError*)err {
    // Timestamp receipt before identity checks or reading characteristic data.
    CFTimeInterval received=NSProcessInfo.processInfo.systemUptime;
    if(stage==Closed || p!=remote)return;
    if(![self live] || ![self authorized] || ![binding isEqual:p.identifier]) {
        [self discard:@"身份、权限或窗口变化，本段已作废"];return;
    }
    NSData *data=c.value;
    const uint8_t *b=data.bytes;
    NSUInteger n=data.length;
    if([c.UUID.UUIDString isEqual:@"2A19"]){
        BOOL valid=!err && c==batteryValue && c.service==batteryService && model && manufacturer && pnp &&
                   ms_battery_level(b,n)>=0 && [self bound] && remote.state==CBPeripheralStateConnected;
        if(batteryOnly){
            if(!valid||stage!=ReadingBattery){[self discard:@"未收到可用电量"];return;}
            NSDictionary *reply=@{@"type":@"battery_result",@"job":job,@"value":@(b[0])};
            [self close];emitEvent(reply);
        }else if(valid&&!checking)emitEvent(@{@"type":@"battery",@"job":job,@"value":@(b[0])});
        return;
    }
    if(err || !n){[self discard:@"蓝牙数据不完整"];return;}
    if(stage==Discovering && c.service==infoService){
        if(!pendingReads||identity[c.UUID.UUIDString]!=c||![self bound]){
            [self discard:@"设备身份回执不匹配"];return;
        }
        [identity removeObjectForKey:c.UUID.UUIDString];
        NSString *value=[[[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding]
                        stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
        if([c.UUID.UUIDString isEqual:@"2A24"])model=[@[@"RC003",@"RC003-MS"] containsObject:value.uppercaseString?:@""];
        if([c.UUID.UUIDString isEqual:@"2A29"])manufacturer=[value.uppercaseString isEqual:@"MIOM"]||[value.uppercaseString containsString:@"XIAOMI"];
        if([c.UUID.UUIDString isEqual:@"2A50"])pnp=ms_rc003_pnp(b,n);
        pendingReads--;
        [self verify];return;
    }
    if(batteryOnly){[self discard:@"电量核对意外中断"];return;}
    if(c==ctl){
        if(b[0]==11 && stage==Enabling){
            if(![self bound]){[self discard:@"设备身份已变化"];return;}
            if(![self formatWindowOpen])return;
            MSFormatAction action=ms_format_receive(&formatState,b,n,true);
            if(action==MSFormatDuplicate)return;
            if(action!=MSFormatEnableAudio){
                [self discard:@"遥控器未确认按住模式和 16 kHz 编码，请重新准备"];return;
            }
            [p setNotifyValue:YES forCharacteristic:audio];
        }else if(b[0]==4){
            if(stage!=Waiting||NSProcessInfo.processInfo.systemUptime>=holdUntil||n<4||b[1]!=3||b[2]!=2||!b[3]||b[3]>128||![self bound]){
                [self discard:@"起流信息异常，本段已停止"];return;
            }
            streamID=b[3];stage=Streaming;
            started=received;
            CFTimeInterval remaining=(checking?6:65)-(NSProcessInfo.processInfo.systemUptime-started);
            if(remaining<=0){[self discard:@"收音已超时"];return;}
            [self expire:Streaming seconds:remaining];
            [self state:@"starting" label:@"按键已收到，等待首帧" level:0];
        }else if(b[0]==10 && stage==Streaming){
            if(n<7||b[1]!=2||(b[2]*256u+b[3])!=frameCount||!syncSignal(&decoder,(int16_t)(b[4]*256+b[5]),b[6]))
                [self discard:@"蓝牙音频不同步，请重说"];
        }else if(b[0]==0 && stage==Streaming){
            if(![self bound]){[self discard:@"设备已变化"];return;}
            CFTimeInterval now=NSProcessInfo.processInfo.systemUptime;
            if(received<started||now<received){[self discard:@"松键时间无效"];return;}
            uint64_t at=(uint64_t)((received-started)*1000000.0);
            uint64_t handled=(uint64_t)((now-started)*1000000.0);
            int edge=checking?ms_meter_release(b,n,draining,at,handled)
                             :ms_remote_release(b,n,draining,at,handled);
            if(edge<0){[self discard:@"未确认正常松键"];return;}
            if(!edge)return;
            streamID=0;
            draining=YES;
            stopAt=received;
            // Briefly drain only the same live connection. Cancel always wins.
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW,80*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
                if(self->stage!=Streaming || !self->draining)return;
                if(![self bound] || ![self live] || (!self->checking&&!self->decoder.peak)){
                    [self discard:@"未收到可确认的同段声音"]; return;
                }
                if(self->checking){[self finishCheck];return;}
                [self deliver];
            });
        }else if(b[0]==12)[self discard:@"设备未能启动声音"];
        return;
    }
    if(c!=audio||stage!=Streaming)return;
    if(draining && NSProcessInfo.processInfo.systemUptime-stopAt>=0.080)return;
    if(checking){
        CFTimeInterval elapsed=received-started;
        CFTimeInterval handled=NSProcessInfo.processInfo.systemUptime-started;
        if(draining&&handled>=6)return;
        if(!(elapsed>=0&&elapsed<=handled&&handled<6)){[self discard:@"超时或数据无效"];return;}
        uint64_t at=(uint64_t)(elapsed*1000000.0);
        if(draining&&!ms_meter_before_tail(at,(uint64_t)((stopAt-started)*1000000.0)))return;
        int level=ms_meter_packet(&meter,&decoder,b,n,at);
        if(level<0){[self discard:@"超时或数据无效"];return;}
        frameCount=meter.packets;
        if(frameCount%6==1)[self state:@"listening" label:@"" level:level];
        return;
    }
    CFTimeInterval now=NSProcessInfo.processInfo.systemUptime;
    if(received<started||now<received){[self discard:@"音频时间无效"];return;}
    int window=ms_remote_window(draining,draining?(uint64_t)((stopAt-started)*1000000.0):0,
                                (uint64_t)((now-started)*1000000.0));
    if(!window)return;
    int16_t decoded[240];
    if(window<0 || !ms_remote_frame(&decoder,b,n,decoded)){
        [self discard:@"音频超时或包长变化，本段已停止"];return;
    }
    if(self.trackArrivals)ms_packet_arrived(&meter,(uint64_t)((received-started)*1000000.0));
    [self append:decoded count:240];
}
- (void)finishCheck {
    CFTimeInterval held=stopAt-started;
    uint64_t us=held>=0&&held<6?(uint64_t)(held*1000000.0):6000000;
    if(!checking||!draining||!ms_meter_end(&meter,&decoder,us,streamID==0)||
       ![self live]||![self bound]||remote.state!=CBPeripheralStateConnected){
        [self discard:@"未确认试音结束"];return;
    }
    NSDictionary *result=@{@"type":@"soundcheck",@"phase":@"end",@"job":job,
        @"packets":@(meter.packets),@"samples":@(decoder.samples),@"peak":@(decoder.peak),
        @"clipped":@(decoder.clipped),@"first_us":meter.packets?@(meter.first_us):NSNull.null,
        @"last_us":meter.packets?@(meter.last_us):NSNull.null,
        @"max_gap_us":meter.packets>1?@(meter.max_gap_us):NSNull.null,
        @"held_us":@(us),@"released":@YES};
    [self close];
    emitEvent(result);
}
- (void)deliver {
    if(checking){[self discard:@"试音不交付声音"];return;}
    CFTimeInterval now=NSProcessInfo.processInfo.systemUptime;
    if(![self live] || stage!=Streaming || (!feedOnly&&!pcm.length) ||
        (computer?(!stopping||stopAt-started>=90||now-stopAt>=8):now-started>=90)){
        [self discard:@"没有收到有效声音"];return;
    }
    NSDictionary *reply;
    if(feedOnly)reply=@{@"type":@"feedFinish",@"job":job,@"sequence":@(frameCount)};
    else {
        NSMutableDictionary *message=[@{@"type":@"pcm",@"job":job,@"data":[pcm base64EncodedStringWithOptions:0]} mutableCopy];
        if(self.trackArrivals&&!computer&&draining&&!streamID&&stopAt>=started&&meter.packets==frameCount)
            message[@"arrivals"]=packetTimes(meter,(uint64_t)((stopAt-started)*1000000.0));
        reply=message;
    }
    [self close];
    emitEvent(reply);
}
- (void)discard:(NSString*)message {
    if(stage==Closed)return;
    if(checking){
        NSMutableDictionary *result=[@{@"type":@"soundcheck",@"phase":@"cancelled",
            @"job":job,@"level":@0} mutableCopy];
        const char *issue=ms_format_issue(formatState);
        if(issue&&stage==Enabling&&!permissionOnly)result[@"checkpoint"]=[NSString stringWithUTF8String:issue];
        [self close];emitEvent(result);return;
    }
    if(batteryOnly){
        NSDictionary *result=@{@"type":@"battery_result",@"job":job};
        [self close];emitEvent(result);return;
    }
    if(feedOnly)emitEvent(@{@"type":@"feedAbort",@"job":job});
    NSDictionary *reply=@{@"type":@"capture",@"phase":@"cancelled",@"label":message,@"job":job,@"level":@0};
    [self close];
    emitEvent(reply);
}
- (void)close {
    atomic_store(&revoked,true);
    stage=Closed;
    if(sourcePort){
        ++sourceGeneration;
        if(sourceWatch){IOObjectRelease(sourceWatch);sourceWatch=IO_OBJECT_NULL;}
        IONotificationPortDestroy(sourcePort);sourcePort=NULL;
    }
    [NSNotificationCenter.defaultCenter removeObserver:self];
    if(capture&&audioQueue){
        atomic_store(&expectedStop,true);
        [output setSampleBufferDelegate:nil queue:NULL];
        AVCaptureSession *s=capture;
        dispatch_async(audioQueue,^{[s stopRunning];});
    }
    if(!batteryOnly && [self authorized] && remote.state==CBPeripheralStateConnected){
        if(streamID && [self bound] && remote.canSendWriteWithoutResponse){
            const uint8_t stop[]={13,(uint8_t)streamID};
            [remote writeValue:[NSData dataWithBytes:stop length:2] forCharacteristic:tx type:CBCharacteristicWriteWithoutResponse];
        }
        if(ctl.isNotifying)[remote setNotifyValue:NO forCharacteristic:ctl];
        if(audio.isNotifying)[remote setNotifyValue:NO forCharacteristic:audio];
    }
    if(central && remote)[central cancelPeripheralConnection:remote];
    decoder=(Signal){0};meter=(MSLevelMeter){0};pcm=nil;
    if(currentRecording==self)currentRecording=nil;
}
@end

static BOOL stopReading(void){
    if(!speaker)return YES;
    BOOL busy=speaker.isSpeaking||speaker.isPaused;
    BOOL accepted=[speaker stopSpeakingAtBoundary:AVSpeechBoundaryImmediate];
    return (!busy||accepted)&&!speaker.isSpeaking&&!speaker.isPaused;
}

static NSDictionary *voiceAction(NSDictionary *r) {
    NSString *cmd=r[@"type"];
    if([cmd isEqual:@"foreground"])return @{@"active":msFlag(NSApp.active && NSApp.keyWindow && NSApp.keyWindow==NSApp.mainWindow)};
    if([cmd isEqual:@"inputs"])return inputInventory();
    if([cmd isEqual:@"inputs_clear"]){inputChoices=nil;return ok();}
    if([cmd isEqual:@"invalidate"])inputChoices=nil;
    if([cmd isEqual:@"speech_stop"]){
        return stopReading()?ok():fail(@"未确认停读");
    }
    if([cmd isEqual:@"voice_cancel"]){
        if(r[@"job"] && ![currentRecording owns:r[@"job"]])return ok();
        [currentRecording discard:@"本地已取消，已交付内容无法召回"];
        return stopReading()?ok():fail(@"未确认停读");
    }
    if([cmd isEqual:@"voice_finish"]){
        if([currentRecording owns:r[@"job"]])[currentRecording finishComputer];return ok();
    }
    if([cmd isEqual:@"speak"]){
        if(currentRecording)return fail(@"正在收音");
        NSString *text=r[@"text"];
        if(![text isKindOfClass:NSString.class]||text.length==0||text.length>4096)return fail(@"请先选择一段短文本");
        if(!speaker)speaker=[AVSpeechSynthesizer new];
        if(!stopReading())return fail(@"请确认系统已停读");
        AVSpeechUtterance *speech=[AVSpeechUtterance speechUtteranceWithString:text];
        speech.voice=[AVSpeechSynthesisVoice voiceWithLanguage:@"zh-CN"];
        [speaker speakUtterance:speech];return ok();
    }
    if([cmd isEqual:@"soundcheck_stop"]){
        NSString *job=r[@"job"];
        if(![job isKindOfClass:NSString.class]||!job.length||
           (currentRecording&&![currentRecording ownsCheck:job]))return fail(@"试音轮次不符");
        if(currentRecording)[currentRecording discard:@"取消试音"];
        if(currentRecording)return fail(@"未确认本机停止");
        return @{@"ok":@YES,@"job":job,@"pending":@NO};
    }
    if([cmd isEqual:@"soundcheck_start"]){
        if(currentRecording||!NSApp.active||!NSApp.keyWindow||speaker.isSpeaking||speaker.isPaused)
            return fail(@"请回到前台并结束其他声音操作");
        BOOL request=[r[@"permission"] isEqual:@YES];
        if(CBManager.authorization!=(request?CBManagerAuthorizationNotDetermined:CBManagerAuthorizationAllowedAlways))
            return fail(@"需要重新核对蓝牙权限");
        currentRecording=[MSRecorder new];
        [currentRecording begin:request?@"soundcheck_permission":@"soundcheck" job:r[@"job"] input:nil feed:NO wait:0];
        return ok();
    }
    if([cmd isEqual:@"battery_stop"]){
        if([currentRecording ownsBattery:r[@"job"]])[currentRecording discard:@"已取消电量核对"];
        return ok();
    }
    if([cmd isEqual:@"battery_start"]){
        if(currentRecording||!NSApp.active||!NSApp.keyWindow||speaker.isSpeaking||speaker.isPaused)return fail(@"请先回到轻遥并结束其他操作");
        if(CBManager.authorization!=CBManagerAuthorizationAllowedAlways)return fail(@"蓝牙未授权");
        currentRecording=[MSRecorder new];
        [currentRecording begin:@"battery" job:r[@"job"] input:nil feed:NO wait:0];
        return ok();
    }
    if([cmd isEqual:@"voice_start"]){
        if(![r[@"source"] isEqual:@"remote"]&&![r[@"source"] isEqual:@"computer"])return fail(@"请选择收音设备");
        if(currentRecording||!NSApp.active||!NSApp.keyWindow)return fail(@"请先回到轻遥并结束上一段");
        if(!stopReading())return fail(@"请确认系统已停读");
        currentRecording=[MSRecorder new];
        currentRecording.trackArrivals=[r[@"source"] isEqual:@"remote"]&&[r[@"trackArrivals"] isEqual:@YES]&&
            ![r[@"feed"] boolValue]&&!r[@"wait"];
        [currentRecording begin:r[@"source"] job:r[@"job"] input:r[@"input"] feed:[r[@"feed"] boolValue] wait:[r[@"wait"] intValue]];
        return ok();
    }
    return nil;
}
