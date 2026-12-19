// Foreground-only RC003 observation. No global input tap, event posting or report writes.
#import <AppKit/AppKit.h>
#import <IOKit/hid/IOHIDLib.h>
#import <IOKit/hidsystem/IOHIDLib.h>
#include <stdatomic.h>

static atomic_bool exclusiveOpen;

enum { Keys = 5 };
static const uint32_t usages[Keys] = {0x52, 0x51, 0x50, 0x4f, 0x28};
static const unsigned short keyCodes[Keys] = {126, 125, 123, 124, 36};
static const char *names[Keys] = {"up", "down", "left", "right", "ok"};

typedef struct {
    unsigned down, up, pairs, repeats, orphanUp;
    bool held;
} Counter;

static void observe(Counter *c, bool down) {
    if (down) {
        if (c->held) { c->repeats++; return; }
        c->held = true;
        c->down++;
    } else if (c->held) {
        c->held = false;
        c->up++;
        c->pairs++;
    } else {
        c->orphanUp++;
    }
}

static NSSet *candidates(void) {
    IOHIDManagerRef manager = IOHIDManagerCreate(kCFAllocatorDefault, kIOHIDOptionsTypeNone);
    if (!manager) return nil;
    NSDictionary *filter = @{@"VendorID": @0x2717, @"ProductID": @0x32b8,
        @"PrimaryUsagePage": @1, @"PrimaryUsage": @6, @"Transport": @"Bluetooth Low Energy"};
    IOHIDManagerSetDeviceMatching(manager, (__bridge CFDictionaryRef)filter);
    NSSet *items = CFBridgingRelease(IOHIDManagerCopyDevices(manager));
    CFRelease(manager);
    return items;
}

static bool permitted(void) {
    return IOHIDCheckAccess(kIOHIDRequestTypeListenEvent) == kIOHIDAccessTypeGranted;
}

// A local recipient with a visible, inert draft. An Enter would increment a
// counter. It has no transport, text storage or submit endpoint.
@interface DraftWindow : NSWindow
@property NSUInteger returnCount;
@property(strong) NSTextField *caption;
@end

@implementation DraftWindow
- (instancetype)init {
    self = [super initWithContentRect:NSMakeRect(0,0,520,140)
                          styleMask:NSWindowStyleMaskTitled
                            backing:NSBackingStoreBuffered defer:NO];
    if (!self) return nil;
    self.title = @"原窗口  ·  假草稿（无发送功能）";
    self.releasedWhenClosed=NO;
    self.caption = [NSTextField labelWithString:@"这是一条未发送的测试草稿。     收到回车  0 次"];
    self.caption.frame = NSMakeRect(24,88,476,32);
    self.caption.font = [NSFont systemFontOfSize:17 weight:NSFontWeightMedium];
    [self.contentView addSubview:self.caption];
    return self;
}
- (void)sendEvent:(NSEvent *)event {
    if (event.type==NSEventTypeKeyDown && (event.keyCode==36 || event.keyCode==76)) {
        self.returnCount++;
        printf("draft_enter_observed=%lu\n",(unsigned long)self.returnCount);
        self.caption.stringValue=[NSString stringWithFormat:@"假草稿收到回车  %lu 次",(unsigned long)self.returnCount];
        return;
    }
    [super sendEvent:event];
}
@end

@interface TestWindow : NSWindow <NSWindowDelegate>
- (void)enableComparison;
- (void)enableForeground;
- (void)start;
- (void)finish:(NSString *)reason;
- (void)input:(IOHIDValueRef)value;
@end

static void received(void *ctx, IOReturn result, void *sender, IOHIDValueRef value) {
    (void)sender;
    TestWindow *window = (__bridge TestWindow *)ctx;
    if (result == kIOReturnSuccess && value) [window input:value];
    else [window finish:@"输入错误，请重新检查设备"];
}

static void removed(void *ctx, IOReturn result, void *sender) {
    (void)result;
    (void)sender;
    [(__bridge TestWindow *)ctx finish:@"连接已变化，本轮停止"];
}

@implementation TestWindow {
    Counter hid[Keys], app[Keys];
    IOHIDDeviceRef device;
    NSTextField *status, *hint, *rows[Keys];
    NSButton *button;
    NSTimer *timeout;
    bool armed;
    bool compare, attempted, exclusive;
    DraftWindow *draft;
    NSUInteger selections;
    uint64_t originalService;
    NSUInteger run, change;
    bool completed;
}

- (NSTextField *)label:(NSString *)s frame:(NSRect)frame size:(CGFloat)size weight:(CGFloat)weight {
    NSTextField *field = [NSTextField labelWithString:s];
    field.frame = frame;
    field.font = [NSFont systemFontOfSize:size weight:weight];
    [self.contentView addSubview:field];
    return field;
}

- (instancetype)init {
    self = [super initWithContentRect:NSMakeRect(0,0,560,390)
                          styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
                            backing:NSBackingStoreBuffered defer:NO];
    if (!self) return nil;
    self.title = @"轻遥  ·  M0 只读验键";
    self.releasedWhenClosed = NO;
    self.delegate = self;
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(willTerminate:)
        name:NSApplicationWillTerminateNotification object:nil];
    [self center];
    [self label:@"遥控器方向键与确认键" frame:NSMakeRect(26,326,510,36) size:23 weight:NSFontWeightSemibold];
    hint = [self label:@"点开始后，按顺序各轻按一次并松开。只在本窗口内测试。"
                 frame:NSMakeRect(27,296,515,24) size:14 weight:NSFontWeightRegular];
    hint.textColor = NSColor.secondaryLabelColor;
    NSArray *labels = @[@"↑  上", @"↓  下", @"←  左", @"→  右", @"OK  确认"];
    [self label:@"按键" frame:NSMakeRect(28,252,120,23) size:13 weight:NSFontWeightMedium];
    [self label:@"遥控器按下 / 松开           窗口按下 / 松开" frame:NSMakeRect(177,252,360,23)
           size:13 weight:NSFontWeightMedium];
    for (unsigned i = 0; i < Keys; i++) {
        CGFloat y = 217 - 32*i;
        [self label:labels[i] frame:NSMakeRect(28,y,120,26) size:16 weight:NSFontWeightMedium];
        rows[i] = [self label:@"    —                —" frame:NSMakeRect(176,y,365,26)
                         size:15 weight:NSFontWeightRegular];
        rows[i].font = [NSFont monospacedSystemFontOfSize:15 weight:NSFontWeightMedium];
    }
    status = [self label:@"未开始 · 不录音，不改键，离开窗口即停止。"
                   frame:NSMakeRect(27,34,389,24) size:14 weight:NSFontWeightMedium];
    button = [NSButton buttonWithTitle:@"开始验键" target:self action:@selector(toggle:)];
    button.frame = NSMakeRect(414,29,122,37);
    [self.contentView addSubview:button];
    return self;
}

- (void)enableComparison {
    compare=true;
    self.title=@"轻遥  ·  M0 临时独占与恢复";
    hint.stringValue=@"第一轮只用遥控器按五键。停止后点「验证恢复」，再按相同五键。";
    button.title=@"开始独占";
    status.stringValue=@"仅限这只遥控器 · 45 秒自动释放，失焦即停";
}

- (void)enableForeground {
    draft=[[DraftWindow alloc] init];
    NSRect area=self.screen.visibleFrame;
    NSPoint origin=NSMakePoint(NSMidX(area)-280,NSMidY(area)-264);
    [self setFrameOrigin:origin];
    [draft setFrameOrigin:NSMakePoint(origin.x+20,origin.y+348)];
    [draft orderFront:nil];
    self.title=@"轻遥  ·  M0 前台面板";
    hint.stringValue=@"点「开始验证」后，仅用遥控器轻按一次 OK，松开后等待结果。";
    status.stringValue=@"只在这个前台面板确认。背后的假草稿没有网络。";
    button.title=@"开始验证";
}

- (void)toggle:(id)sender {
    (void)sender;
    if (armed) [self finish:@"已手动停止"];
    else [self start];
}

- (void)updateCounts {
    change++;
    unsigned seen = 0;
    for (unsigned i=0; i<Keys; i++) {
        seen += hid[i].pairs>0 && !hid[i].held;
        rows[i].stringValue = [NSString stringWithFormat:@"   %u / %-3u          %u / %-3u",
            hid[i].down,hid[i].up,app[i].down,app[i].up];
        rows[i].textColor = hid[i].pairs ? NSColor.systemTealColor : NSColor.labelColor;
    }
    status.stringValue = [NSString stringWithFormat:@"%@ · 已收到 %u / 5 组按下和松开",
        exclusive ? @"临时独占" : (compare ? @"验证恢复" : @"正在验键"),seen];
    if (draft) {
        status.stringValue=[NSString stringWithFormat:@"前台已就绪  ·  OK 已确认 %lu 次",(unsigned long)selections];
    }
    if (draft ? (hid[4].pairs>0 && !hid[4].held && !app[4].held) : seen == Keys) {
        NSUInteger current=run,lastChange=change;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 600*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
            if (!self->armed || self->run!=current || self->change!=lastChange) return;
            self->completed=self.isKeyWindow && NSApp.active && permitted();
            [self finish:self->completed ? @"观察结束，请核对计数。" : @"测试条件变化，本轮中止。"];
        });
    }
}

- (void)start {
    if (armed || !self.isKeyWindow || !NSApp.isActive) {
        puts("test_window_not_active");
        return;
    }
    if (draft && (draft.isKeyWindow || !draft.isVisible || draft.returnCount)) {
        puts("draft_not_ready");
        status.stringValue=@"草稿窗口状态变化，请关闭后再测";
        return;
    }
    if (!permitted()) { puts("access_missing"); status.stringValue = @"没有输入监控权限，未开始"; return; }
    NSSet *items = candidates();
    if (items.count != 1) { puts("candidate_missing_or_ambiguous"); status.stringValue = @"请仅连接一只匹配的遥控器，再点开始"; return; }
    IOHIDDeviceRef selected = (__bridge IOHIDDeviceRef)items.anyObject;
    NSString *product=(__bridge NSString *)IOHIDDeviceGetProperty(selected,CFSTR("Product"));
    uint64_t service=0;
    if (![product isKindOfClass:NSString.class] || ![product containsString:@"小米"]
        || ![product containsString:@"遥控器"]
        || IORegistryEntryGetRegistryEntryID(IOHIDDeviceGetService(selected),&service)!=KERN_SUCCESS
        || !service || (originalService && originalService!=service)) {
        status.stringValue=@"设备身份不符或连接已变化，已停止";
        puts("identity_unverified");
        return;
    }
    originalService=service;
    exclusive=compare && !attempted;
    if (exclusive) {
        attempted=true;
        // Stop this probe if its main run loop stalls while the device is open.
        atomic_store(&exclusiveOpen,true);
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW,55*NSEC_PER_SEC),
          dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0),^{
            if (atomic_load(&exclusiveOpen)) _Exit(3);
        });
    }
    IOReturn result=IOHIDDeviceOpen(selected,exclusive ? kIOHIDOptionsTypeSeizeDevice : kIOHIDOptionsTypeNone);
    if (result != kIOReturnSuccess) {
        atomic_store(&exclusiveOpen,false);
        printf("open_failure mode=%s status=0x%x\n",exclusive ? "exclusive":"read_only",(unsigned)result);
        status.stringValue = exclusive ? @"系统拒绝独占，点右侧验证普通输入" : @"无法只读打开设备，未开始";
        if (compare) button.title=@"验证恢复";
        return;
    }
    device = (IOHIDDeviceRef)CFRetain(selected);
    NSMutableArray *filters = [NSMutableArray array];
    for (unsigned i=0; i<Keys; i++) {
        [filters addObject:@{@"UsagePage":@7, @"Usage":@(usages[i])}];
    }
    memset(hid,0,sizeof(hid));
    memset(app,0,sizeof(app));
    IOHIDDeviceSetInputValueMatchingMultiple(device, (__bridge CFArrayRef)filters);
    IOHIDDeviceRegisterInputValueCallback(device,received,(__bridge void *)self);
    IOHIDDeviceRegisterRemovalCallback(device,removed,(__bridge void *)self);
    IOHIDDeviceScheduleWithRunLoop(device,CFRunLoopGetMain(),kCFRunLoopCommonModes);
    completed=false;
    run++;
    armed = true;
    button.title = @"停止";
    hint.stringValue = draft ? @"现在只轻按一次遥控器 OK，松开后等结果。"
                             : @"只用遥控器，依次轻按 ↑、↓、←、→、OK。每次松开再按下一个。";
    [self updateCounts];
    puts(exclusive ? "armed exclusive" : (compare ? "armed recovery" : (draft ? "armed foreground" : "armed five_keys_only")));
    timeout = [NSTimer timerWithTimeInterval:exclusive ? 45 : 180 repeats:NO block:^(NSTimer *t){
        (void)t;
        [self finish:@"已超时，停止验键"];
    }];
    [[NSRunLoop mainRunLoop] addTimer:timeout forMode:NSRunLoopCommonModes];
}

- (void)input:(IOHIDValueRef)value {
    if (!armed) return;
    if (!permitted() || !self.isKeyWindow || !NSApp.isActive) {
        [self finish:@"权限或前台变化，已停止"]; return;
    }
    IOHIDElementRef element = IOHIDValueGetElement(value);
    if (IOHIDElementGetDevice(element) != device || IOHIDElementGetUsagePage(element) != 7
        || IOHIDElementGetReportID(element) != 1) return;
    for (unsigned i=0; i<Keys; i++) {
        if (IOHIDElementGetUsage(element) != usages[i]) continue;
        const bool down=IOHIDValueGetIntegerValue(value) != 0;
        if (draft && i==4 && !down && hid[i].held && !draft.isKeyWindow && draft.isVisible) {
            selections++;
        }
        observe(&hid[i], down);
        [self updateCounts];
        break;
    }
}

// Only key codes for the five controls in this window are counted. Never read characters.
- (void)sendEvent:(NSEvent *)event {
    if (event.type == NSEventTypeKeyDown || event.type == NSEventTypeKeyUp) {
        if (event.modifierFlags & NSEventModifierFlagCommand) {
            [super sendEvent:event];
            return;
        }
        if (armed && self.isKeyWindow && NSApp.isActive) {
            for (unsigned i=0; i<Keys; i++) {
                if (keyCodes[i] == event.keyCode) {
                    observe(&app[i],event.type == NSEventTypeKeyDown);
                    [self updateCounts];
                    break;
                }
            }
        }
        return; // No text field, default button or submit action in this window.
    }
    [super sendEvent:event];
}

- (void)finish:(NSString *)reason {
    if (!armed) return;
    armed = false;
    [timeout invalidate];
    timeout = nil;
    IOHIDDeviceUnscheduleFromRunLoop(device,CFRunLoopGetMain(),kCFRunLoopCommonModes);
    IOReturn closed=IOHIDDeviceClose(device,kIOHIDOptionsTypeNone);
    CFRelease(device);
    device = NULL;
    if (closed!=kIOReturnSuccess) {
        printf("close_failure status=0x%x\n",(unsigned)closed);
        [NSApp terminate:nil];
        return;
    }
    atomic_store(&exclusiveOpen,false);
    for (unsigned i=0;i<Keys;i++) {
        printf("%s hid=%u/%u repeat=%u unmatched=%u window=%u/%u repeat=%u unmatched=%u\n",
            names[i], hid[i].down, hid[i].up,hid[i].repeats,hid[i].orphanUp,
            app[i].down, app[i].up, app[i].repeats,app[i].orphanUp);
    }
    puts(completed ? "stopped complete" : "stopped aborted");
    status.stringValue = reason;
    hint.stringValue = @"窗口计数包含原生通路。可观察不代表可独占。";
    button.title = compare ? @"验证恢复" : @"重新验键";
    if (exclusive) {
        status.stringValue=@"已释放遥控器 · 请点右侧验证恢复";
        hint.stringValue=@"第二轮只读。点「验证恢复」后，再次轻按 ↑、↓、←、→、OK。";
    }
    if (draft) {
        printf("foreground selections=%lu draft_enter=%lu key_window=%d\n",
            (unsigned long)selections,(unsigned long)draft.returnCount,self.isKeyWindow && NSApp.active);
        if (completed) status.stringValue=[NSString stringWithFormat:@"面板确认 %lu 次 · 假草稿收到回车 %lu 次",
                           (unsigned long)selections,(unsigned long)draft.returnCount];
        hint.stringValue=@"已停止。关闭这个测试窗口即可退出。";
        button.enabled=NO;
        button.title=@"已停止";
    }
}

- (void)windowDidResignKey:(NSNotification *)notification {
    (void)notification;
    [self finish:@"窗口失焦，已停止"];
}

- (void)willTerminate:(NSNotification *)notification {
    (void)notification;
    [self finish:@"程序退出"];
}
- (void)windowWillClose:(NSNotification *)notification {
    (void)notification;
    [self finish:@"已关闭"];
    if (draft) printf("final_draft_enter=%lu observation_complete=%d\n",
                      (unsigned long)draft.returnCount,completed);
    puts("window_closed");
    [NSApp terminate:nil];
}
@end

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        setbuf(stdout,NULL);
        if (argc == 2 && strcmp(argv[1],"--inventory") == 0) {
            printf("RC003_candidate_count=%lu listen_access=%s\n",(unsigned long)candidates().count,
                permitted() ? "granted" : "unavailable");
            return 0;
        }
        if (argc == 2 && strcmp(argv[1],"--self-test") == 0) {
            Counter sample = {0};
            observe(&sample,false);
            observe(&sample,true);
            observe(&sample,true);
            observe(&sample,false);
            if (sample.pairs!=1 || sample.repeats!=1 || sample.orphanUp!=1 || sample.held) return 1;
            puts("OK synthetic counters only");
            return 0;
        }
        if (argc != 2 || (strcmp(argv[1],"--window") && strcmp(argv[1],"--isolation") && strcmp(argv[1],"--foreground"))) {
            fprintf(stderr,"Choose --self-test, --inventory, --window, --foreground or --isolation\n");
            return 2;
        }
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        __attribute__((objc_precise_lifetime)) TestWindow *window = [[TestWindow alloc] init];
        if (strcmp(argv[1],"--isolation")==0) [window enableComparison];
        if (strcmp(argv[1],"--foreground")==0) [window enableForeground];
        [window makeKeyAndOrderFront:nil];
        [NSApp activate];
        [NSTimer scheduledTimerWithTimeInterval:900 repeats:NO block:^(NSTimer *t) {
            (void)t;
            [window close];
        }];
        puts("waiting for explicit Start");
        [NSApp run];
    }
    return 0;
}
