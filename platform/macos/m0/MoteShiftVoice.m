// Local, foreground-only BLE probe. No microphone API, recording file, system
// audio loopback, speech recognition, analytics, network client or peripheral scan.
#import <AppKit/AppKit.h>
#import <CoreBluetooth/CoreBluetooth.h>
#import <IOKit/IOKitLib.h>
#import "Signal.h"

static CBUUID *atvv(unsigned short slot) {
    return [CBUUID UUIDWithString:[NSString stringWithFormat:@"AB5E%04X-5A21-4F05-BC7D-AF01F617B664",slot]];
}

static CBUUID *uuid(NSString *s) { return [CBUUID UUIDWithString:s]; }

// The same device produced a zero codec offer once, then an explicit
// 16 kHz offer. Require a positive capability AND a matching physical start.
// Never ask the remote to open its microphone or extend the user's recording.
static bool supportedProfile(unsigned version, unsigned codecs, unsigned mode, unsigned bytes) {
    return version==0x0100 && (codecs==2 || codecs==3) && mode==3 && bytes==120;
}

static bool confirmedStart(const uint8_t *b, NSUInteger length) {
    return length>=4 && b[0]==4 && b[1]==3 && b[2]==2 && b[3]>0 && b[3]<=128;
}

static bool canDecode(double elapsed, unsigned samples, NSUInteger bytes, bool authorized) {
    return authorized && elapsed>=0 && elapsed<6.0 && bytes==120 && samples<=96000-240;
}

static bool released(const uint8_t *bytes,NSUInteger length) {
    return length==2 && bytes[0]==0 && bytes[1]==2;
}

static bool profileTest(void) {
    const uint8_t stop[]={0,2}, timeout[]={0,8};
    if (!canDecode(5.99,95760,120,true) || canDecode(2,96000,120,true) ||
        canDecode(6,0,120,true) || canDecode(0,0,120,false) ||
        !released(stop,2) || released(timeout,2) || released(stop,1)) return false;
    const uint8_t good[]={4,3,2,1}, zero[]={4,3,0,1}, wrong[]={4,3,1,1}, other[]={4,0,2,0};
    return supportedProfile(0x100,2,3,120) && !supportedProfile(0x100,0,3,120)
        && !supportedProfile(0x100,2,0,120) && !supportedProfile(0x100,2,3,121)
        && confirmedStart(good,sizeof(good)) && !confirmedStart(good,3)
        && !confirmedStart(zero,4) && !confirmedStart(wrong,4) && !confirmedStart(other,4);
}

static id property(io_service_t service, CFStringRef key) {
    return CFBridgingRelease(IORegistryEntryCreateCFProperty(service,key,kCFAllocatorDefault,0));
}

// Query only match properties. No device address, name, opaque identifier or
// serial number is emitted. Absence or ambiguity is not an identity proof.
static NSUUID *selectedHID(void) {
    io_iterator_t it=0;
    CFMutableDictionaryRef matching=IOServiceMatching("IOHIDDevice");
    if (!matching) return nil;
    NSDictionary *criteria=@{@"VendorID":@0x2717,@"ProductID":@0x32b8,@"PrimaryUsagePage":@1,
                              @"PrimaryUsage":@6,@"Transport":@"Bluetooth Low Energy"};
    CFDictionarySetValue(matching, CFSTR(kIOPropertyMatchKey), (__bridge CFDictionaryRef)criteria);
    if (IOServiceGetMatchingServices(kIOMainPortDefault,matching,&it)!=KERN_SUCCESS) return nil;
    io_service_t service;
    unsigned count=0;
    NSUUID *chosen=nil;
    while ((service=IOIteratorNext(it))!=IO_OBJECT_NULL) {
        count++;
        NSString *identity=property(service,CFSTR("PhysicalDeviceUniqueID"));
        NSString *name=property(service,CFSTR("Product"));
        if ([identity isKindOfClass:NSString.class] && [name isKindOfClass:NSString.class]
            && [name containsString:@"小米"] && [name containsString:@"遥控器"]) {
            chosen=[[NSUUID alloc] initWithUUIDString:identity];
        }
        IOObjectRelease(service);
    }
    IOObjectRelease(it);
    return count==1 ? chosen : nil;
}

// F5 and Return in this test window have no default action. No keyboard text is read.
@interface VoiceWindow : NSWindow
@end
@implementation VoiceWindow
- (void)sendEvent:(NSEvent *)event {
    if ((event.type==NSEventTypeKeyDown || event.type==NSEventTypeKeyUp)
        && !(event.modifierFlags & NSEventModifierFlagCommand)) return;
    [super sendEvent:event];
}
@end

typedef NS_ENUM(NSInteger, Phase) {
    Discovering, Verified, Enabling, Waiting, Streaming, Done
};

@interface Probe : NSObject<CBCentralManagerDelegate,CBPeripheralDelegate,NSWindowDelegate>
- (void)begin:(BOOL)allowVoice;
@end

@implementation Probe {
    VoiceWindow *window;
    NSTextField *status,*detail;
    NSButton *button;
    CBCentralManager *central;
    CBPeripheral *peer;
    CBCharacteristic *tx,*ctl,*audio;
    NSUUID *hid;
    Phase phase;
    BOOL voice,connected,checkedModel,checkedManufacturer,checkedPNP,verified;
    unsigned servicesLeft,readsLeft;
    unsigned packets,frameBytes,mode,streamID,syncs,partial,unframed;
    NSTimeInterval started,firstFrame;
    Signal signal;
}

- (NSTextField *)text:(NSString *)s frame:(NSRect)frame size:(CGFloat)size {
    NSTextField *field=[NSTextField wrappingLabelWithString:s];
    field.frame=frame;
    field.font=[NSFont systemFontOfSize:size];
    [window.contentView addSubview:field];
    return field;
}

- (void)begin:(BOOL)allowVoice {
    voice=allowVoice;
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(windowWillTerminate:)
        name:NSApplicationWillTerminateNotification object:nil];
    window=[[VoiceWindow alloc] initWithContentRect:NSMakeRect(0,0,572,280)
        styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable backing:NSBackingStoreBuffered defer:NO];
    window.title=@"MoteShift M0  ·  遥控器蓝牙验证";
    window.releasedWhenClosed=NO;
    window.delegate=self;
    [window center];
    status=[self text:@"等待蓝牙授权" frame:NSMakeRect(26,210,520,42) size:23];
    status.font=[NSFont systemFontOfSize:23 weight:NSFontWeightSemibold];
    detail=[self text:@"先核对唯一的已连接设备。此时请勿按语音键。"
            frame:NSMakeRect(26,116,520,84) size:16];
    [self text:@"仅限遥控器 · 不使用电脑麦克风 · 不保存、不上传声音"
        frame:NSMakeRect(26,34,386,42) size:13].textColor=NSColor.secondaryLabelColor;
    button=[NSButton buttonWithTitle:@"核对中" target:self action:@selector(click:)];
    button.frame=NSMakeRect(412,34,136,40);
    button.enabled=NO;
    [window.contentView addSubview:button];
    [window makeKeyAndOrderFront:nil];
    [NSApp activate];
    hid=selectedHID();
    if (!hid) { [self stop:@"没有唯一的 HID 候选，保持关闭" code:"ambiguous_hid"];return; }
    puts("hid_candidate_unique");
    central=[[CBCentralManager alloc] initWithDelegate:self queue:dispatch_get_main_queue()
        options:@{CBCentralManagerOptionShowPowerAlertKey:@NO}];
    [self deadline:120 for:Discovering];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 600*NSEC_PER_SEC),dispatch_get_main_queue(),^{[self->window close];});
}

- (void)deadline:(int)seconds for:(Phase)expected {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,(int64_t)seconds*NSEC_PER_SEC),dispatch_get_main_queue(),^{
        if (self->phase==expected) [self stop:@"到达时间上限，已停止" code:"timeout"];
    });
}

- (BOOL)authorized {
    return central.state==CBManagerStatePoweredOn && CBManager.authorization==CBManagerAuthorizationAllowedAlways;
}

- (BOOL)matches {
    return [self authorized] && [hid isEqual:peer.identifier] && [hid isEqual:selectedHID()];
}

- (void)centralManagerDidUpdateState:(CBCentralManager *)manager {
    if (phase==Done || (manager.state==CBManagerStateUnknown && phase==Discovering && !peer)) return;
    if (![self authorized]) {
        [self stop:@"蓝牙未就绪或没有权限，已停止" code:"bluetooth_unavailable"]; return;
    }
    if (phase!=Discovering || peer) return;
    status.stringValue=@"正在核对设备";
    NSArray *devices=[manager retrieveConnectedPeripheralsWithServices:@[atvv(1)]];
    printf("connected_voice_candidates=%lu\n",(unsigned long)devices.count);
    for (CBPeripheral *candidate in devices) {
        if ([candidate.identifier isEqual:hid]) {peer=candidate;break;}
    }
    if (!peer || devices.count!=1 || ![self matches]) {
        [self stop:@"无法把语音通路与当前遥控器唯一对应。未开启收音。" code:"identity_mismatch"];return;
    }
    puts("hid_uuid_matches_connected_voice");
    peer.delegate=self;
    [manager connectPeripheral:peer options:nil];
}

- (void)centralManager:(CBCentralManager *)manager didConnectPeripheral:(CBPeripheral *)p {
    if (manager!=central || p!=peer || phase!=Discovering || ![self matches]) {
        [manager cancelPeripheralConnection:p]; return;
    }
    connected=YES;
    [peer discoverServices:@[atvv(1),uuid(@"180A")]];
}

- (void)centralManager:(CBCentralManager *)manager didFailToConnectPeripheral:(CBPeripheral *)p error:(NSError *)err {
    (void)manager;(void)p;(void)err;
    [self stop:@"服务连接失败" code:"connect_failed"];
}

- (void)centralManager:(CBCentralManager *)manager didDisconnectPeripheral:(CBPeripheral *)p error:(NSError *)err {
    (void)manager;(void)p;(void)err;
    connected=NO;
    [self stop:@"连接已断开，需重新核验" code:"disconnected"];
}

- (void)peripheral:(CBPeripheral *)p didDiscoverServices:(NSError *)error {
    if (p!=peer || phase!=Discovering) return;
    if (error) { [self stop:@"无法读取蓝牙服务" code:"service_error"];return; }
    for (CBService *s in p.services) {
        if ([s.UUID isEqual:atvv(1)]) {
            servicesLeft++;
            [p discoverCharacteristics:@[atvv(2),atvv(3),atvv(4)] forService:s];
        } else if ([s.UUID isEqual:uuid(@"180A")]) {
            servicesLeft++;
            [p discoverCharacteristics:@[uuid(@"2A24"),uuid(@"2A29"),uuid(@"2A50"),uuid(@"2A26"),
                                         uuid(@"2A28"),uuid(@"2A27")] forService:s];
        }
    }
    if (servicesLeft!=2) [self stop:@"缺少完整的设备信息或语音服务" code:"incomplete_services"];
}

- (void)peripheral:(CBPeripheral *)p didDiscoverCharacteristicsForService:(CBService *)service error:(NSError *)error {
    if (phase!=Discovering || p!=peer) return;
    if (error || servicesLeft==0) { [self stop:@"服务特征读取失败" code:"characteristics_error"];return; }
    for (CBCharacteristic *c in service.characteristics) {
        if ([c.UUID isEqual:atvv(2)]) tx=c;
        else if ([c.UUID isEqual:atvv(3)]) audio=c;
        else if ([c.UUID isEqual:atvv(4)]) ctl=c;
        else if ([service.UUID isEqual:uuid(@"180A")] && (c.properties & CBCharacteristicPropertyRead)) {
            readsLeft++;
            [peer readValueForCharacteristic:c];
        }
    }
    servicesLeft--;
    [self ready];
}

- (void)ready {
    if (phase!=Discovering || readsLeft || servicesLeft) return;
    BOOL supports=(tx.properties & CBCharacteristicPropertyWriteWithoutResponse)
        && (audio.properties & CBCharacteristicPropertyNotify) && (ctl.properties & CBCharacteristicPropertyNotify);
    printf("model_ok=%d manufacturer_ok=%d pnp_ok=%d voice_characteristics=%d\n",
           checkedModel,checkedManufacturer,checkedPNP,supports);
    if (!supports || !checkedModel || !checkedManufacturer || !checkedPNP || ![self matches]) {
        [self stop:@"设备信息或语音服务不符，未收音" code:"profile_not_verified"];return;
    }
    verified=YES;
    if (!voice) {[self stop:@"蓝牙身份和服务已核对，没有订阅音频" code:"inventory_only"];return;}
    phase=Verified;
    status.stringValue=@"遥控器身份已核对";
    detail.stringValue=@"请点「准备短测」。等出现“现在请按住语音键”后再说话。测试只保留数量和电平，不保存声音。";
    button.title=@"准备短测";
    button.enabled=YES;
    puts("waiting_explicit_voice_start");
}
- (void)click:(id)sender {
    (void)sender;
    if (phase==Done) { [window close];return; }
    if (phase!=Verified) { [self stop:@"已取消，不保留声音" code:"cancelled"];return; }
    if (!voice || !verified || !window.isKeyWindow || !NSApp.active || ![self matches]) {
        [self stop:@"身份或焦点变化，未开始" code:"context_change"];return;
    }
    phase=Enabling;
    button.title=@"取消短测";
    status.stringValue=@"正在准备蓝牙通知";
    detail.stringValue=@"请等待下一步提示，暂时不要按语音键。";
    [peer setNotifyValue:YES forCharacteristic:ctl];
    [self deadline:12 for:Enabling];
}

- (BOOL)write:(const uint8_t *)bytes count:(NSUInteger)n {
    if (!connected || !peer.canSendWriteWithoutResponse || !tx || ![self matches]) return NO;
    [peer writeValue:[NSData dataWithBytes:bytes length:n] forCharacteristic:tx
                type:CBCharacteristicWriteWithoutResponse];
    return YES;
}

- (void)peripheral:(CBPeripheral *)p didUpdateNotificationStateForCharacteristic:(CBCharacteristic *)c error:(NSError *)err {
    if (p!=peer || phase==Done) return;
    if (err || !c.isNotifying || phase!=Enabling || ![self matches] || !window.isKeyWindow) {
        [self stop:@"蓝牙通知状态异常，已停止" code:"notification_failed"]; return;
    }
    if (c==ctl) {
        const uint8_t caps[]={0x0a,1,0,0,3,3};
        if (![self write:caps count:sizeof(caps)]) [self stop:@"无法确认协议能力" code:"caps_send_failed"];
    } else if (c==audio && ctl.isNotifying && frameBytes) {
        phase=Waiting;
        status.stringValue=@"现在请按住语音键";
        detail.stringValue=@"说一句“今天阳光很好”，约 3 秒后松开。请保持窗口在前台。最长 6 秒，可随时点取消。";
        puts("ready_for_physical_voice_key");
        [self deadline:60 for:Waiting];
    }
}

- (void)deviceInfo:(CBCharacteristic *)c {
    NSData *data=c.value;
    if ([c.UUID isEqual:uuid(@"2A50")]) {
        const uint8_t *b=data.bytes;
        checkedPNP=data.length==7 && (b[0]==1 || b[0]==2) && b[1]==0x17 && b[2]==0x27
                   && b[3]==0xb8 && b[4]==0x32;
        printf("pnp_read=%d\n",data.length==7);
    } else {
        NSString *value=[[[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding]
            stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
        if ([c.UUID isEqual:uuid(@"2A24")]) {
            checkedModel=[value.uppercaseString isEqual:@"RC003"] || [value.uppercaseString isEqual:@"RC003-MS"];
            printf("rc003_model=%d\n",checkedModel);
        } else if ([c.UUID isEqual:uuid(@"2A29")]) {
            checkedManufacturer=[value.uppercaseString isEqual:@"MIOM"] || [value.uppercaseString containsString:@"XIAOMI"];
        } else if (value.length>0 && value.length<=16 &&
                   [value rangeOfCharacterFromSet:[[NSCharacterSet characterSetWithCharactersInString:
                     @"0123456789.AvV-"] invertedSet]].location==NSNotFound) {
            printf("revision_%s=%s\n",c.UUID.UUIDString.UTF8String,value.UTF8String);
        }
    }
    if (readsLeft) readsLeft--;
    [self ready];
}

- (void)control:(NSData *)data {
    if (data.length<1) return;
    const uint8_t *b=data.bytes;
    unsigned code=b[0];
    if (code==0x0b && phase==Enabling) {
        if (data.length<9) { [self stop:@"无法验证语音协议" code:"short_caps"];return; }
        unsigned version=b[1]*256+b[2];
        mode=b[4];
        frameBytes=b[5]*256+b[6];
        printf("caps version=%04x codecs=%u mode=%u bytes=%u\n",version,b[3],mode,frameBytes);
        if (!supportedProfile(version,b[3],mode,frameBytes)) {
            [self stop:@"当前协议配置未验证，未开始收音" code:"unsupported_profile"];return;
        }
        [peer setNotifyValue:YES forCharacteristic:audio];
    } else if (code==4) {
        printf("start_length=%lu reason=%d codec=%d valid_stream_id=%d\n",
               (unsigned long)data.length,data.length>=2 ? (int)b[1] : -1,
               data.length>=3 ? (int)b[2] : -1,data.length>=4 && b[3]>0 && b[3]<=128);
        if (phase!=Waiting || !confirmedStart(b,data.length)) {
            [self stop:@"起流类型不符，立即停止" code:"invalid_stream_start"];return;
        }
        streamID=b[3];
        started=NSProcessInfo.processInfo.systemUptime;
        phase=Streaming;
        status.stringValue=@"已收到起流通知，等待首帧";
        detail.stringValue=@"请在说完短句后松开语音键。此窗口只统计数据，不保存录音。";
        puts("physical_stream_started");
        [self deadline:6 for:Streaming];
    } else if (code==0 && phase==Streaming) {
        printf("stream_stop_reason=%d\n",data.length>=2 ? (int)b[1] : -1);
        if (!released(b,data.length)) { [self stop:@"未确认正常松键" code:"unconfirmed_stop"]; return; }
        streamID=0;
        BOOL usable=packets>0 && signal.peak>0;
        [self stop:usable ? @"已结束，未保存声音" : @"没有收到非静音样本"
               code:usable ? "remote_stop" : "no_signal"];
    } else if (code==10 && phase==Streaming) {
        if (data.length<7 || b[1]!=2 || !syncSignal(&signal,(int16_t)(b[4]*256+b[5]),b[6])) {
            [self stop:@"同步信息无法识别，已停止" code:"invalid_sync"];return;
        }
        syncs++;
    } else if (code==12) {
        [self stop:@"遥控器报告无法启动语音" code:"host_refused"];
    }
}

- (void)peripheral:(CBPeripheral *)p didUpdateValueForCharacteristic:(CBCharacteristic *)c error:(NSError *)err {
    if (phase==Done || p!=peer) return;
    if (err || !c.value) { [self stop:@"无法读取服务数据，已停止" code:"value_failed"];return; }
    if (phase==Discovering && [c.service.UUID isEqual:uuid(@"180A")]) {
        [self deviceInfo:c]; return;
    }
    if (!voice || !verified || !NSApp.active || !window.isKeyWindow || ![self matches]) {
        [self stop:@"测试条件已变化，已停止" code:"binding_lost"];return;
    }
    if (phase==Streaming && NSProcessInfo.processInfo.systemUptime-started>=6.0) {
        [self stop:@"超过收音时限" code:"timeout"];return;
    }
    if (c==ctl) { [self control:c.value]; return; }
    if (c!=audio) return;
    if (phase!=Streaming) {unframed++;return;}
    NSData *data=c.value;
    if (!canDecode(NSProcessInfo.processInfo.systemUptime-started,signal.samples,data.length,[self authorized])
        || data.length!=frameBytes) {
        if (data.length!=frameBytes) partial++;
        printf("rejected_packet_length=%lu\n",(unsigned long)data.length);
        [self stop:@"音频包超限，已停止" code:"oversized_packet"];return;
    }
    if (!packets) {
        firstFrame=NSProcessInfo.processInfo.systemUptime;
        status.stringValue=@"正在接收遥控器音频";
    }
    packets++;
    const uint8_t *b=data.bytes;
    for (NSUInteger i=0;i<data.length;i++) {
        decodeCode(&signal,b[i]>>4);
        decodeCode(&signal,b[i]&15);
    }
    if (packets%10==0) {
        detail.stringValue=[NSString stringWithFormat:@"已收到 %u 个通知。解码时长约 %.2f 秒。说完松开。",packets,signal.samples/16000.0];
    }
}
- (void)stop:(NSString *)message code:(const char *)code {
    if (phase==Done) return;
    phase=Done;
    printf("remote_stop=%s\n",streamID ? "unknown" : (started>0 ? "confirmed" : "not_started"));
    if (connected && streamID) {
        const uint8_t close[]={0x0d,(uint8_t)streamID};
        printf("close_requested=%d\n",[self write:close count:sizeof(close)]);
    }
    if ([self authorized] && connected && audio.isNotifying) [peer setNotifyValue:NO forCharacteristic:audio];
    if ([self authorized] && connected && ctl.isNotifying) [peer setNotifyValue:NO forCharacteristic:ctl];
    if (central && peer) [central cancelPeripheralConnection:peer];
    const double rms=signal.samples ? sqrt((double)signal.squares/signal.samples) : 0;
    printf("result=%s notifications=%u samples=%u peak=%u rms=%.1f clipped=%u syncs=%u mismatched_lengths=%u outside_stream=%u\n",
        code,packets,signal.samples,signal.peak,rms,signal.clipped,syncs,partial,unframed);
    if (packets) {
        printf("start_to_first_ms=%.1f elapsed_ms=%.1f decoded_ms=%.1f\n",
           (firstFrame-started)*1000,(NSProcessInfo.processInfo.systemUptime-started)*1000,signal.samples/16.0);
    }
    status.stringValue=streamID ? @"本地已停止，遥控器停录状态未知" : message;
    detail.stringValue=packets ? [NSString stringWithFormat:@"收到 %u 个音频通知，解码约 %.2f 秒。未识别文字，未上传。可关闭窗口。",
        packets,signal.samples/16000.0] : @"没有保留录音或设备标识。可关闭窗口。";
    signal=(Signal){0};
    button.title=@"关闭";
    button.enabled=YES;
}

- (void)windowDidResignKey:(NSNotification *)note {
    (void)note;
    if (phase==Enabling || phase==Waiting || phase==Streaming)
        [self stop:@"离开测试窗口，已停止" code:"lost_focus"];
}
- (void)windowWillTerminate:(NSNotification *)note {
    (void)note;
    [self stop:@"终止应用" code:"terminated"];
}
- (void)windowWillClose:(NSNotification *)note {
    (void)note;
    [self stop:@"已关闭" code:"closed"];
    [NSApp terminate:nil];
}
@end

int main(int argc,const char *argv[]) {
    @autoreleasepool {
        setbuf(stdout,NULL);
        if (argc==2 && !strcmp(argv[1],"--self-test")) {
            if (!signalTest() || !profileTest()) return 1;
            puts("OK: synthetic IMA ADPCM vector. No Bluetooth access.");
            return 0;
        }
        if (argc==2 && !strcmp(argv[1],"--identity")) {
            printf("unique_hid_uuid=%d\n",selectedHID()!=nil);
            return 0;
        }
        if (argc!=2 || (strcmp(argv[1],"--services") && strcmp(argv[1],"--voice"))) return 2;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        __attribute__((objc_precise_lifetime)) Probe *app=[[Probe alloc] init];
        [app begin:!strcmp(argv[1],"--voice")];
        [NSApp run];
    }
    return 0;
}
