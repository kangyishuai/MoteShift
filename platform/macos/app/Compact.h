// Native controls are attached only to the window the UI thread just created.
// The platform handle is compared against NSApp's own windows, never dereferenced.
#import <libproc.h>
#import <sys/resource.h>
#import <unistd.h>
static NSDictionary *measureHost(void){
    struct rusage_info_v2 info={0};
    struct rusage cpu={0};
    if(proc_pid_rusage(getpid(),RUSAGE_INFO_V2,(rusage_info_t*)&info)!=0||getrusage(RUSAGE_SELF,&cpu)!=0)
        return fail(@"进程用量不可用");
    uint64_t used=((uint64_t)cpu.ru_utime.tv_sec+cpu.ru_stime.tv_sec)*1000000ull+cpu.ru_utime.tv_usec+cpu.ru_stime.tv_usec;
    return @{@"cpu_us":@(used),@"resident_bytes":@(info.ri_resident_size),
        @"private_bytes":@(info.ri_phys_footprint),@"metric":@"physical-footprint"};
}
@interface MSCompact : NSObject
@property(nonatomic,weak) NSWindow *owner;
@property(nonatomic) BOOL interrupted;
@property(nonatomic,copy) NSString *token;
@property(nonatomic,strong) NSTextField *headline;
@property(nonatomic,strong) NSTextField *hint;
@property(nonatomic,strong) NSMutableArray<NSButton *> *buttons;
@end
@implementation MSCompact
- (void)left:(NSNotification*)note {(void)note; self.interrupted=YES;}
- (void)pressed:(NSButton *)sender {
    if(!NSApp.active||self.owner!=NSApp.keyWindow||![self.buttons containsObject:sender]||!sender.enabled)return;
    emitEvent(@{@"type":@"compactPick",@"token":self.token,@"index":@(sender.tag)});
}
@end
static MSCompact *msPanel;
static NSDictionary *compactOperation(NSDictionary *r) {
    NSString *cmd=r[@"type"],*token=r[@"token"];
    if(![token isKindOfClass:NSString.class]||token.length!=16)return fail(@"面板已过期");
    if([cmd isEqual:@"compactBuild"]){
        if(msPanel.owner||[r[@"labels"] count]!=5)return fail(@"一次只打开一个面板");
        uint64_t addr=strtoull([r[@"owner"] UTF8String],NULL,10);
        NSWindow *window=nil;
        for(NSWindow *item in NSApp.windows){
            if((uintptr_t)(__bridge void*)item==addr){window=item;break;}
        }
        if(!window || window.visible || !window.contentView)return fail(@"窗口已变化");
        msPanel=[MSCompact new];msPanel.owner=window;msPanel.token=token;
        [NSNotificationCenter.defaultCenter addObserver:msPanel selector:@selector(left:) name:NSApplicationDidResignActiveNotification object:NSApp];
        msPanel.headline=[NSTextField labelWithString:@""];
        msPanel.hint=[NSTextField labelWithString:@""];
        msPanel.hint.textColor=NSColor.secondaryLabelColor;
        [window.contentView addSubview:msPanel.headline];
        [window.contentView addSubview:msPanel.hint];
        msPanel.buttons=[NSMutableArray array];
        for(NSString *label in r[@"labels"]){
            NSButton *b=[NSButton buttonWithTitle:label target:msPanel action:@selector(pressed:)];
            b.bezelStyle=NSBezelStyleFlexiblePush;
            b.refusesFirstResponder=YES;
            b.tag=(NSInteger)msPanel.buttons.count;
            b.accessibilityLabel=label;
            [msPanel.buttons addObject:b];[window.contentView addSubview:b];
        }
        return @{@"count":@(msPanel.buttons.count)};
    }
    if(![msPanel.token isEqual:token])return fail(@"面板已关闭");
    if([cmd isEqual:@"compactEnd"]){
        [NSNotificationCenter.defaultCenter removeObserver:msPanel];
        for(NSButton *b in msPanel.buttons){b.target=nil;[b removeFromSuperview];}
        [msPanel.headline removeFromSuperview];[msPanel.hint removeFromSuperview];msPanel=nil;
        return ok();
    }
    NSWindow *owner=msPanel.owner;
    if(!owner)return fail(@"面板不可用");
    BOOL front=NSApp.active&&owner.keyWindow&&owner.visible&&!owner.miniaturized;
    if([cmd isEqual:@"compactState"]){
        if([r[@"claim"] boolValue]&&front)msPanel.interrupted=NO;
        NSWindow *current=NSApp.keyWindow;
        BOOL moved=NO;
        if(r[@"into"]&&current){
            uint64_t into=strtoull([r[@"into"] UTF8String],NULL,10);
            moved=NSApp.active&&current!=owner&&current.visible&&!current.miniaturized&&
                !msPanel.interrupted&&(uintptr_t)(__bridge void*)current==into;
        }
        return @{@"front":msFlag(front),@"interrupted":msFlag(msPanel.interrupted),@"moved":msFlag(moved)};
    }
    if(![cmd isEqual:@"compactPaint"])return fail(@"不支持该面板操作");
    NSRect bounds=owner.contentView.bounds;
    CGFloat z=MIN(bounds.size.width/472.0,bounds.size.height/156.0);
    NSInteger selected=[r[@"selected"] integerValue];
    msPanel.headline.stringValue=r[@"title"];
    msPanel.headline.font=[NSFont systemFontOfSize:16*z weight:NSFontWeightSemibold];
    msPanel.headline.frame=NSMakeRect(20*z,111*z,432*z,26*z);
    msPanel.hint.font=[NSFont systemFontOfSize:12*z];
    msPanel.hint.frame=NSMakeRect(20*z,14*z,432*z,22*z);
    msPanel.hint.stringValue=r[@"hint"];
    NSString *action=r[@"action"];
    BOOL one=[action isKindOfClass:NSString.class]&&action.length>0;
    for(NSButton *b in msPanel.buttons){
        b.hidden=one&&b.tag!=1&&b.tag!=selected;
        if(one&&!b.hidden){
            NSString *label=b.tag==1?@"取消并收起":action;
            b.title=label;b.accessibilityLabel=label;
        }
        b.frame=one?NSMakeRect((b.tag==1?300:18)*z,52*z,(b.tag==1?154:272)*z,47*z)
                   :NSMakeRect((18+89*b.tag)*z,52*z,80*z,47*z);
        b.font=[NSFont systemFontOfSize:14*z weight:NSFontWeightMedium];
        b.enabled=!b.hidden&&[r[@"enabled"] boolValue]&&front;
        BOOL focus=selected==b.tag;
        b.bezelColor=focus?[NSColor colorWithSRGBRed:0.0 green:0.45 blue:0.39 alpha:1]:nil;
        b.contentTintColor=focus?NSColor.whiteColor:nil;
        b.accessibilitySelected=focus;
    }
    return @{@"selected":@(selected)};
}

#import "Inventory.h"
static NSMutableArray *powerObservers;
static NSDictionary *powerOperation(BOOL start,BOOL inventory){
    NSNotificationCenter *center=NSWorkspace.sharedWorkspace.notificationCenter;
    if(!start){
        inventoryEnd();
        for(id token in powerObservers)[center removeObserver:token];
        powerObservers=nil;
    }else if(!powerObservers){
        powerObservers=[NSMutableArray array];
        for(NSNotificationName name in @[NSWorkspaceWillSleepNotification,NSWorkspaceDidWakeNotification,
              NSWorkspaceScreensDidSleepNotification,NSWorkspaceSessionDidResignActiveNotification]){
            id observer=[center addObserverForName:name object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *n){
                (void)n;
                emitEvent(@{@"type":@"powerPause"});
            }];
            if(observer)[powerObservers addObject:observer];
        }
    }
    return @{@"ok":msFlag(!start||powerObservers.count==4),@"inventory":msFlag(start&&inventory&&inventoryWatch())};
}
