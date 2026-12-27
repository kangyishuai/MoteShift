// Typed command boundary for the macOS client. UI operations stay on the main thread.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Security/Security.h>
#import <IOKit/hid/IOHIDLib.h>
#import <IOKit/hidsystem/IOHIDLib.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreBluetooth/CoreBluetooth.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

typedef int32_t (*PermitCheck)(void);
typedef void (*Emitter)(const uint8_t *,size_t);
static Emitter receiver;
// C comparisons have type int, so boxing one directly serializes 1/0. The
// IPC contract distinguishes booleans from counts. Keep the type explicit.
static NSNumber *msFlag(BOOL value) {return value ? @YES : @NO;}
static NSDictionary *ok(void) {return @{@"ok":@YES};}
static NSDictionary *fail(NSString *reason) {return @{@"error":reason};}
static void emitEvent(NSDictionary *event) {
    NSData *data=[NSJSONSerialization dataWithJSONObject:event options:NSJSONWritingWithoutEscapingSlashes error:nil];
    if (data && data.length<=4194304 && receiver) receiver(data.bytes,data.length);
    else if (receiver && [event[@"type"] isEqual:@"pcm"]) {
        emitEvent(@{@"type":@"capture", @"job":event[@"job"], @"phase":@"cancelled", @"label":@"音频超过本段限制"});
    }
}

static NSSet *remotes(void) {
    IOHIDManagerRef manager=IOHIDManagerCreate(kCFAllocatorDefault,kIOHIDOptionsTypeNone);
    if (!manager) return nil;
    NSDictionary *match=@{@"VendorID":@0x2717,@"ProductID":@0x32b8,
                           @"PrimaryUsagePage":@1,@"PrimaryUsage":@6,@"Transport":@"Bluetooth Low Energy"};
    IOHIDManagerSetDeviceMatching(manager,(__bridge CFDictionaryRef)match);
    NSSet *devices=CFBridgingRelease(IOHIDManagerCopyDevices(manager));
    CFRelease(manager);
    return devices;
}

static BOOL canRead(void) {
    return IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)==kIOHIDAccessTypeGranted;
}

static NSDictionary *deviceFlags(NSUInteger n,BOOL matched,BOOL read,BOOL ax,BOOL bluetooth,BOOL mic){
    return @{@"count":@(n),@"matched":msFlag(matched),@"read":msFlag(read),
             @"accessibility":msFlag(ax),@"bluetooth":msFlag(bluetooth),
             @"microphone":msFlag(mic),@"isolation":@NO,@"os":@"macOS"};
}
static NSString *microphoneAccess(AVAuthorizationStatus status) {
    switch(status) {
        case AVAuthorizationStatusAuthorized:return @"allowed";
        case AVAuthorizationStatusNotDetermined:return @"undecided";
        case AVAuthorizationStatusDenied:return @"denied";
        case AVAuthorizationStatusRestricted:return @"restricted";
        default:return @"unknown";
    }
}
static NSString *radioAccess(CBManagerAuthorization status) {
    switch(status) {
        case CBManagerAuthorizationAllowedAlways:return @"allowed";
        case CBManagerAuthorizationNotDetermined:return @"undecided";
        case CBManagerAuthorizationDenied:return @"denied";
        case CBManagerAuthorizationRestricted:return @"restricted";
        default:return @"unknown";
    }
}
static NSString *eventAccess(IOHIDAccessType status) {
    switch(status) {
        case kIOHIDAccessTypeGranted:return @"allowed";
        case kIOHIDAccessTypeDenied:return @"denied";
        default:return @"unknown";
    }
}
static NSDictionary *deviceSummary(void) {
    NSSet *devices=remotes();
    BOOL matched=NO;
    if (devices.count==1) {
        IOHIDDeviceRef hid=(__bridge IOHIDDeviceRef)devices.anyObject;
        NSString *product=(__bridge NSString *)IOHIDDeviceGetProperty(hid,CFSTR("Product"));
        matched=[product isKindOfClass:NSString.class] && [product containsString:@"小米"] && [product containsString:@"遥控器"];
    }
    const AVAuthorizationStatus mic=[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    const CBManagerAuthorization ble=CBManager.authorization;
    const IOHIDAccessType events=IOHIDCheckAccess(kIOHIDRequestTypeListenEvent);
    NSMutableDictionary *status=[deviceFlags(devices.count,matched,events==kIOHIDAccessTypeGranted,AXIsProcessTrusted(),
        ble==CBManagerAuthorizationAllowedAlways,mic==AVAuthorizationStatusAuthorized) mutableCopy];
    status[@"microphoneAccess"]=microphoneAccess(mic);
    status[@"radioAccess"]=radioAccess(ble);
    status[@"eventAccess"]=eventAccess(events);
    status[@"inventory_complete"]=msFlag(devices!=nil);
    return status;
}

#include "WindowLife.h"
#include "Compact.h"
#include "Practice.h"
#include "Launcher.h"
#include "Players.h"
#include "Cable.h"
#include "Voice.h"
#include "Credential.h"

static NSDictionary<NSString*,NSArray<NSString*>*> *knownApps(void) {
    return @{@"codex":@[@"com.openai.codex",@"com.openai.Codex"],
             @"claude":@[@"com.anthropic.claudefordesktop"],@"opencode":@[@"ai.opencode.desktop",@"com.opencode.desktop"],
             @"dsh":@[@"com.deepseek.dsh"],@"antigravity":@[@"com.google.antigravity",@"com.google.antigravity.ide"]};
}
static NSURL *appURL(NSString *name) {
    for (NSString *identifier in knownApps()[name]) {
        NSURL *url=[NSWorkspace.sharedWorkspace URLForApplicationWithBundleIdentifier:identifier];
        if(url) return url;
    }
    return nil;
}

static id attribute(AXUIElementRef element,CFStringRef key) {
    CFTypeRef result=NULL;
    return AXUIElementCopyAttributeValue(element,key,&result)==kAXErrorSuccess ? CFBridgingRelease(result) : nil;
}

// Opaque references last for one inventory only. Window names are display data,
// never a fallback to identify a recipient.
static NSMutableDictionary<NSString*,NSDictionary*> *targets;
static NSMutableDictionary<NSString*,NSDictionary*> *switchTargets;
static NSString *switchOwner;
static BOOL excludedApplication(NSString *bundle,NSString *name,NSString *executable,NSString *package,NSArray *blocked){
    if(!bundle.length||!executable.length||![blocked isKindOfClass:NSArray.class])return YES;
    for(NSString *raw in blocked){
        if(![raw isKindOfClass:NSString.class])return YES;
        NSString *item=[raw stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
        while(item.length&&[item hasSuffix:@"/"])item=[item substringToIndex:item.length-1];
        if(!item.length)continue;
        NSString *lower=item.lowercaseString;
        NSString *basename=lower.lastPathComponent;
        NSString *stem=[basename hasSuffix:@".app"]?basename.stringByDeletingPathExtension:basename;
        if([lower isEqual:bundle.lowercaseString]||[lower isEqual:executable.lowercaseString]||
           [lower isEqual:package.lowercaseString]||[lower isEqual:name.lowercaseString]||
           [basename isEqual:executable.lastPathComponent.lowercaseString]||
           [basename isEqual:package.lastPathComponent.lowercaseString]||
           [stem isEqual:package.lastPathComponent.stringByDeletingPathExtension.lowercaseString]||
           [stem isEqual:name.lowercaseString])return YES;
    }
    return NO;
}
static BOOL privateWindow(NSRunningApplication *app,NSArray *blocked){
    return blocked&&excludedApplication(app.bundleIdentifier,app.localizedName,
        app.executableURL.path,app.bundleURL.path,blocked);
}
static BOOL switchPrivacyTest(void){
    for(NSString *rule in @[@"Editor",@"Editor.app",@"/Applications/Editor.app/",@"org.example.editor",@"本地编辑器",@"EditorHelper",@" Another.app "]){
        BOOL blocked=excludedApplication(@"org.example.editor",@"本地编辑器",
            @"/Applications/Editor.app/Contents/MacOS/EditorHelper",@"/Applications/Editor.app",@[rule]);
        if(blocked==[rule isEqual:@" Another.app "])return NO;
    }
    return YES;
}
static NSArray *listWindows(NSArray *blocked,NSString *owner) {
    NSMutableDictionary *index=[NSMutableDictionary dictionary];
    const BOOL local=owner!=nil;
    if(local){switchTargets=index;switchOwner=[owner copy];}
    else targets=index;
    NSMutableArray *rows=[NSMutableArray array];
    NSTimeInterval until=NSProcessInfo.processInfo.systemUptime+0.45;
    for(NSRunningApplication *app in NSWorkspace.sharedWorkspace.runningApplications) {
        if(app.activationPolicy!=NSApplicationActivationPolicyRegular || app.terminated ||
           app.processIdentifier==NSProcessInfo.processInfo.processIdentifier || !app.localizedName.length) continue;
        if(blocked&&((!local&&app.hidden)||privateWindow(app,blocked)))continue;
        NSUInteger before=rows.count;
        NSMutableArray *handles=[NSMutableArray array];
        if (AXIsProcessTrusted() && NSProcessInfo.processInfo.systemUptime<until) {
            AXUIElementRef ax=AXUIElementCreateApplication(app.processIdentifier);
            AXUIElementSetMessagingTimeout(ax,0.09);
            id list=attribute(ax,kAXWindowsAttribute);
            if([list isKindOfClass:NSArray.class]&&(!blocked||[list count]<=30)) {
                for(id win in list){
                    if(CFGetTypeID((__bridge CFTypeRef)win)!=AXUIElementGetTypeID()) continue;
                    [handles addObject:win];
                    if(handles.count>=30) break;
                }
            }
            CFRelease(ax);
        }
        if(handles.count==0) [handles addObject:NSNull.null];
        for(id handle in handles){
            BOOL exact=handle!=NSNull.null;
            if(exact) AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)handle,0.035);
            id title=exact && NSProcessInfo.processInfo.systemUptime<until ? attribute((__bridge AXUIElementRef)handle,kAXTitleAttribute) : nil;
            if(![title isKindOfClass:NSString.class]) title=@"";
            if(local){
                if(!exact||![title length]||[title length]>160)continue;
                AXUIElementRef element=(__bridge AXUIElementRef)handle;
                id mini=attribute(element,kAXMinimizedAttribute);
                if(![mini isKindOfClass:NSNumber.class]||[attribute(element,kAXModalAttribute) boolValue])continue;
                NSString *token=NSUUID.UUID.UUIDString;
                index[token]=@{@"app":app,@"handle":handle};
                [rows addObject:@{@"id":token,@"app":app.localizedName,@"bundle":app.bundleIdentifier?:@"",
                    @"title":title,@"exact":@YES,@"hidden":msFlag(app.hidden),@"minimized":msFlag([mini boolValue])}];
                if(rows.count>=150)return rows;
                continue;
            }
            if(blocked&&(!exact||![title length]||[title length]>160||
               ![attribute((__bridge AXUIElementRef)handle,kAXMinimizedAttribute) isEqual:@NO]))continue;
            if([title length]>160) title=[title substringToIndex:160];
            NSString *token=NSUUID.UUID.UUIDString;
            index[token]=@{@"app":app,@"handle":handle};
            [rows addObject:@{@"id":token,@"app":app.localizedName,@"bundle":app.bundleIdentifier?:@"",
                              @"title":title,@"exact":msFlag(exact),@"hidden":msFlag(app.hidden)}];
            if(rows.count>=150) return rows;
        }
        // Application activation is a separate, explicitly labelled choice.
        // Never retry a failed exact-window operation using this path.
        if(local&&rows.count==before){
            NSString *token=NSUUID.UUID.UUIDString;
            index[token]=@{@"app":app,@"handle":NSNull.null};
            [rows addObject:@{@"id":token,@"app":app.localizedName,@"bundle":app.bundleIdentifier?:@"",
                @"title":@"",@"exact":@NO,@"hidden":msFlag(app.hidden),@"minimized":@NO}];
            if(rows.count>=150)return rows;
        }
    }
    return rows;
}

#include "Pointer.h"
#include "WindowShare.h"

static BOOL isTargetWindow(NSRunningApplication *app,AXUIElementRef element,CFStringRef attributeKey){
    AXUIElementRef root=AXUIElementCreateApplication(app.processIdentifier);
    if(!root)return NO;
    AXUIElementSetMessagingTimeout(root,0.05);
    id current=attribute(root,attributeKey);
    CFRelease(root);
    return current&&CFEqual((__bridge CFTypeRef)current,element);
}

static BOOL stillSelected(NSDictionary *r,NSRunningApplication *app,NSWindow *origin,
                          AXUIElementRef element,NSTimeInterval began,PermitCheck check){
    pid_t pid=0;
    if(!element||!AXIsProcessTrusted()||app.terminated||
       ![app isEqual:[NSRunningApplication runningApplicationWithProcessIdentifier:app.processIdentifier]]||
       privateWindow(app,r[@"private"])||AXUIElementGetPid(element,&pid)!=kAXErrorSuccess||pid!=app.processIdentifier||
       ![attribute(element,kAXMinimizedAttribute) isEqual:@NO]||
       [attribute(element,kAXModalAttribute) boolValue]||
       ![attribute(element,kAXTitleAttribute) isEqual:r[@"title"]])return NO;
    return !app.terminated&&[switchOwner isEqual:r[@"owner"]]&&
        NSApp.active&&origin==NSApp.keyWindow&&origin==NSApp.mainWindow&&
        NSProcessInfo.processInfo.systemUptime-began<=0.65&&check&&check();
}

static NSDictionary *focusTarget(NSDictionary *r,PermitCheck check) {
    NSWindow *origin=NSApp.keyWindow;
    NSTimeInterval start=NSProcessInfo.processInfo.systemUptime;
    if(![switchOwner isEqual:r[@"owner"]]||!origin||!NSApp.active||origin!=NSApp.mainWindow)
        return fail(@"窗口列表已失效");
    NSDictionary *ref=switchTargets[r[@"id"]];
    NSRunningApplication *app=ref[@"app"];
    id handle=ref[@"handle"];
    if(!app||!handle||app.terminated||![app isEqual:[NSRunningApplication runningApplicationWithProcessIdentifier:app.processIdentifier]]||
        ![app.localizedName isEqual:r[@"app"]]||![app.bundleIdentifier isEqual:r[@"bundle"]]||
        ![r[@"private"] isKindOfClass:NSArray.class]||privateWindow(app,r[@"private"])||
        app.hidden!=[r[@"hidden"] boolValue]||(handle!=NSNull.null)!=[r[@"exact"] boolValue])return fail(@"应用或权限已变化");
    AXUIElementRef element=NULL;
    BOOL restore=[r[@"minimized"] boolValue];
    if(handle!=NSNull.null) {
        if(!AXIsProcessTrusted())return fail(@"权限已变化");
        element=(__bridge AXUIElementRef)handle;
        pid_t pid=0;
        if(AXUIElementGetPid(element,&pid)!=kAXErrorSuccess||pid!=app.processIdentifier||
           ![attribute(element,kAXRoleAttribute) isEqual:(__bridge NSString*)kAXWindowRole]||
           [attribute(element,kAXModalAttribute) boolValue]||
           ![attribute(element,kAXMinimizedAttribute) isEqual:msFlag(restore)]||
           ![attribute(element,kAXTitleAttribute) isEqual:r[@"title"]])return fail(@"窗口已变化");
    }else if(restore||![r[@"title"] isEqual:@""])return fail(@"应用选择无效");
    if(origin!=NSApp.keyWindow||!NSApp.active||origin!=NSApp.mainWindow||app.terminated||
       ![switchOwner isEqual:r[@"owner"]]||app.hidden!=[r[@"hidden"] boolValue]||
       NSProcessInfo.processInfo.systemUptime-start>0.30||(element&&!AXIsProcessTrusted())||
       !check||!check())return fail(@"切换操作已取消");
    if(element) {
        if(restore&&AXUIElementSetAttributeValue(element,kAXMinimizedAttribute,kCFBooleanFalse)!=kAXErrorSuccess)
            return fail(@"系统没有确认恢复窗口");
        if(restore&&!stillSelected(r,app,origin,element,start,check))return @{@"ok":@YES,@"verified":@NO};
        if(AXUIElementPerformAction(element,kAXRaiseAction)!=kAXErrorSuccess)return fail(@"窗口未接受置顶请求");
        if(!app.active&&!isTargetWindow(app,element,kAXMainWindowAttribute))
            return @{@"ok":@YES,@"verified":@NO};
        // A different window or another foreground app must not become
        // a fallback for the request while the OS processes the raise.
        if(!app.active&&!stillSelected(r,app,origin,element,start,check))
            return @{@"ok":@YES,@"verified":@NO};
    }
    if(!app.active&&![app activateWithOptions:0])return fail(@"系统没有确认切换");
    BOOL verified=[app isEqual:NSWorkspace.sharedWorkspace.frontmostApplication]&&
        (!element||(isTargetWindow(app,element,kAXFocusedWindowAttribute)&&
                    [attribute(element,kAXTitleAttribute) isEqual:r[@"title"]]));
    return @{@"ok":@YES,@"verified":msFlag(verified)};
}

static NSDictionary *saveDocument(NSDictionary *request,NSURL *url,PermitCheck check){
    NSString *body=request[@"text"];
    if(![body isKindOfClass:NSString.class]||[body lengthOfBytesUsingEncoding:NSUTF8StringEncoding]>524288)
        return fail(@"导出内容过大");
    if(!check||!check())return fail(@"导出已失效，请重新确认");
    NSData *data=[body dataUsingEncoding:NSUTF8StringEncoding];
    NSString *tmp=[@".moteshift-" stringByAppendingString:NSUUID.UUID.UUIDString];
    NSString *leaf=url.lastPathComponent;
    if(!data||!leaf.length||!url.isFileURL)return fail(@"请选择本机文件");
    int dir=open(url.URLByDeletingLastPathComponent.fileSystemRepresentation,O_DIRECTORY|O_RDONLY|O_CLOEXEC);
    if(dir<0)return fail(@"无法打开保存目录");
    int fd=openat(dir,tmp.fileSystemRepresentation,O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC|O_NOFOLLOW,0600);
    if(fd<0){close(dir);return fail(@"无法创建临时文件");}
    size_t offset=0;
    while(offset<data.length){
        ssize_t n=write(fd,(const uint8_t *)data.bytes+offset,data.length-offset);
        if(n<0&&errno==EINTR)continue;
        if(n<=0)break;
        offset+=(size_t)n;
    }
    BOOL complete=offset==data.length&&fsync(fd)==0;
    if(close(fd)!=0)complete=NO;
    BOOL saved=complete&&check()&&renameat(dir,tmp.fileSystemRepresentation,dir,leaf.fileSystemRepresentation)==0;
    if(!saved)unlinkat(dir,tmp.fileSystemRepresentation,0);
    close(dir);
    return saved?ok():fail(@"保存已取消或未完成，请核对原文件");
}

static NSDictionary *readBackup(NSURL *url){
    if(!url.isFileURL)return fail(@"请选择本机文件");
    int file=open(url.fileSystemRepresentation,O_RDONLY|O_CLOEXEC|O_NONBLOCK|O_NOFOLLOW);
    if(file<0)return fail(@"无法打开备份");
    struct stat st;
    BOOL valid=fstat(file,&st)==0&&S_ISREG(st.st_mode)&&st.st_size>0&&st.st_size<=262144;
    // Check and read the same open file. One extra byte detects growth
    // without allowing an unbounded allocation on the UI thread.
    NSMutableData *bytes=[NSMutableData dataWithLength:262145];
    size_t used=0;
    while(valid&&used<bytes.length){
        ssize_t n=read(file,(uint8_t *)bytes.mutableBytes+used,bytes.length-used);
        if(n<0&&errno==EINTR)continue;
        if(n<0)valid=NO;
        if(n<=0)break;
        used+=(size_t)n;
    }
    close(file);
    if(!valid||used!=(size_t)st.st_size||used>262144)return fail(@"请选择不超过 256 KiB 的普通 JSON 文件");
    NSString *value=[[NSString alloc] initWithBytes:bytes.bytes length:used encoding:NSUTF8StringEncoding];
    return value?@{@"text":value}:fail(@"无法读取 UTF-8 文件");
}

// The self-test chooses its own new temporary directory and accepts no path.
static NSDictionary *reportTest(NSDictionary *request,PermitCheck check){
    NSFileManager *files=NSFileManager.defaultManager;
    NSURL *root=[[NSURL fileURLWithPath:NSTemporaryDirectory() isDirectory:YES]
        URLByAppendingPathComponent:NSUUID.UUID.UUIDString isDirectory:YES];
    if(![files createDirectoryAtURL:root withIntermediateDirectories:NO
            attributes:@{NSFilePosixPermissions:@0700} error:nil])return fail(@"无法准备临时摘要");
    NSURL *file=[root URLByAppendingPathComponent:@"sample.json"];
    NSString *text=@"{\"schema\":2,\"test\":\"合成样例\"}";
    if([request[@"name"] isEqual:@"limit"]){
        NSString *full=[@"{\"schema\":1}" stringByPaddingToLength:262144 withString:@"\t" startingAtIndex:0];
        BOOL ready=[full writeToURL:file atomically:YES encoding:NSUTF8StringEncoding error:nil];
        NSDictionary *response=ready?readBackup(file):fail(@"无法写入容量样例");
        if(![files removeItemAtURL:root error:nil])return fail(@"无法清理容量样例");
        return response;
    }
    NSString *prior=@"{}";
    if(![prior writeToURL:file atomically:YES encoding:NSUTF8StringEncoding error:nil]){
        [files removeItemAtURL:root error:nil];return fail(@"无法准备合成文件");
    }
    NSDictionary *result=saveDocument(@{@"name":[request[@"name"] isEqual:@"backup"]?@"backup":@"report",@"text":text},file,check);
    BOOL saved=[result[@"ok"] boolValue];
    BOOL verified=[readBackup(file)[@"text"] isEqual:(saved?text:prior)]&&
        [files contentsOfDirectoryAtPath:root.path error:nil].count==1;
    if([request[@"name"] isEqual:@"backup"]){
        NSMutableData *big=[NSMutableData dataWithLength:262145];
        verified=verified&&[big writeToURL:file atomically:YES]&&readBackup(file)[@"error"]!=nil;
    }
    if(![files removeItemAtURL:root error:nil]||!verified)return fail(@"摘要自测未通过");
    return @{@"saved":msFlag(saved),@"verified":@YES};
}

static NSDictionary *fileSheet(NSDictionary *request,BOOL save,PermitCheck check){
    NSString *body=request[@"text"];
    if(save && (![body isKindOfClass:NSString.class] || [body lengthOfBytesUsingEncoding:NSUTF8StringEncoding]>524288))
        return fail(@"导出内容过大");
    NSSavePanel *sheet=save?[NSSavePanel savePanel]:[NSOpenPanel openPanel];
    sheet.allowedContentTypes=@[UTTypeJSON];
    if(save) sheet.nameFieldStringValue=[request[@"name"] isEqual:@"report"] ? @"MoteShift-Diagnostics.json" : @"MoteShift-Settings.json";
    if([sheet runModal]!=NSModalResponseOK) return @{@"cancelled":@YES};
    NSURL *url=sheet.URL;
    if(save) return saveDocument(request,url,check);
    return readBackup(url);
}

static NSDictionary *dispatchMessage(NSDictionary *r,PermitCheck check) {
    NSString *cmd=r[@"type"];
    if([cmd isEqual:@"startupNotice"]||[cmd isEqual:@"startupNoticePreview"]){
        BOOL occupied=[r[@"issue"] isEqual:@"occupied"];
        BOOL single=[r[@"issue"] isEqual:@"single"];
        if(r.count!=2||(!single&&!occupied&&![r[@"issue"] isEqual:@"unavailable"]))return fail(@"启动提示无效");
        NSString *message=single?@"常驻菜单或工作区未能就绪。可以只在本次用单进程打开，关窗后占用可能较高。若会话保护不可用，请手动锁定。启动偏好不会改变。":occupied?
            @"工作区正被占用。请切回已有窗口，或从菜单栏选择「打开轻遥」。在「设置 → 通用」核对当前版本。\n\n如需换版本，请先保存草稿，再选「设置 → 通用 → 退出轻遥」，然后打开需要的那一份。":
            @"无法打开本机工作区。请保留原文件，检查当前账户对工作区的读写权限。不要删除数据或锁文件。";
        if((single||[cmd isEqual:@"startupNotice"])&&!check())return fail(@"启动提示已失效");
        if([cmd isEqual:@"startupNoticePreview"])return @{@"message":message};
        [NSApplication sharedApplication];
        NSAlert *alert=[NSAlert new];
        alert.alertStyle=NSAlertStyleInformational;
        alert.messageText=@"这份轻遥未能打开";
        alert.informativeText=message;
        if(single){
            [alert addButtonWithTitle:@"取消"];
            [alert addButtonWithTitle:@"本次用单进程打开"];
            return @{@"single":msFlag([alert runModal]==NSAlertSecondButtonReturn)};
        }
        [alert addButtonWithTitle:@"知道了"];
        [alert runModal];
        return ok();
    }
    if([cmd isEqual:@"ordinaryCheckHost"])return @{@"ordinary":msFlag(getuid()!=0 && geteuid()==getuid())};
    if([cmd isEqual:@"pickUpdate"]){
        NSOpenPanel *picker=[NSOpenPanel openPanel];
        picker.canChooseFiles=YES;
        picker.canChooseDirectories=NO;
        picker.allowsMultipleSelection=NO;
        picker.resolvesAliases=NO;
        picker.allowedContentTypes=@[[UTType typeWithFilenameExtension:@"dmg"],[UTType typeWithFilenameExtension:@"pkg"]];
        picker.prompt=@"选中核对";
        if([picker runModal]!=NSModalResponseOK)return @{@"cancelled":@YES};
        NSURL *item=picker.URL;
        NSNumber *local=nil,*cloud=nil,*link=nil;
        if(!item.isFileURL||!item.path||![item getResourceValue:&local forKey:NSURLVolumeIsLocalKey error:nil]||!local.boolValue)
            return fail(@"只核对本机文件");
        if(![item getResourceValue:&link forKey:NSURLIsSymbolicLinkKey error:nil]||link.boolValue||
           ![item getResourceValue:&cloud forKey:NSURLIsUbiquitousItemKey error:nil]||cloud.boolValue)
            return fail(@"请先将文件下载至本机的普通目录");
        return @{@"path":item.path};
    }
    if([cmd isEqual:@"soundcheckTest"])return @{@"ok":msFlag(ms_meter_test() && ms_remote_audio_test() && ms_format_test()),
        @"arrivals":packetTimes(ms_packet_fixture(),100000)};
    if([cmd isEqual:@"batteryTest"])return @{@"ok":msFlag(ms_battery_test())};
    if([cmd isEqual:@"reportTest"])return reportTest(r,check);
    if([cmd isEqual:@"guardTest"]){
        int first=check();int again=check();
        return @{@"accepted":msFlag(first),@"again":msFlag(again)};
    }
    if([cmd isEqual:@"windowLife"])return windowLife(r);
    if([cmd isEqual:@"measureHost"])return measureHost();
    if([cmd hasPrefix:@"compact"])return compactOperation(r);
    if([cmd isEqual:@"watchPower"])return powerOperation([r[@"on"] boolValue],[r[@"inventory"] boolValue]);
    if([cmd isEqual:@"chooseApp"]||[cmd isEqual:@"openLocalApp"]||[cmd isEqual:@"openSite"])return launchAction(r);
    if([cmd isEqual:@"playerList"]||[cmd isEqual:@"playerCommand"]||[cmd isEqual:@"playerStop"])return playerAction(r);
    if([cmd isEqual:@"cableProfile"])return outputProfile(r[@"uid"],NO);
    if([cmd isEqual:@"speakerProfile"])return outputProfile(r[@"uid"],YES);
    if([cmd isEqual:@"pointer"])return pointerAction(r);
    if([cmd isEqual:@"practiceIdentityTest"]){
        BOOL valid=practiceConfirmed(1,YES,7,7) && !practiceConfirmed(1,YES,7,8) &&
          !practiceConfirmed(2,YES,7,7) && !practiceConfirmed(0,NO,7,0) &&
          !practiceConfirmed(1,NO,7,7) && !practiceConfirmed(1,YES,0,0);
        if(![practiceName(7,0x65) isEqual:@"menu"]||![practiceName(12,0x40) isEqual:@"menu"]||
           ![practiceName(7,0xf1) isEqual:@"back"]||![practiceName(7,0x29) isEqual:@"back"]||
           ![practiceName(12,0x224) isEqual:@"back"]||practiceName(7,1)||practiceName(7,0x66)||
           practiceName(12,0xf1)||practiceName(0xff00,0xf1)||practiceName(7,0x76)||
           !practiceField(7,0xf1,kIOHIDElementTypeInput_Button,1,0,1)||
           practiceField(7,0xf1,kIOHIDElementTypeInput_Misc,1,0,1)||
           practiceField(7,0xf1,kIOHIDElementTypeInput_Button,8,0,1)||
           practiceField(7,0xf1,kIOHIDElementTypeInput_Button,1,-1,1)||
           practiceField(7,0xf1,kIOHIDElementTypeInput_Button,1,0,2))
            return fail(@"验键候选位置不符");
        NSMutableDictionary *sources=[NSMutableDictionary dictionary];
        if(!practiceUsage(sources,7,0xf1)||!practiceUsage(sources,7,0xf1)||
           practiceUsage(sources,7,0x29)||practiceUsage(sources,12,0x224)||
           !practiceUsage(sources,7,0x65)||practiceUsage(sources,12,0x40)||
           practiceUsage(sources,7,1)||!practiceUsage([NSMutableDictionary dictionary],7,0x29))
            return fail(@"不同来源的按放不能拼接");
        return valid?ok():fail(@"验键身份自测未通过");
    }
    if([cmd isEqual:@"practiceStart"])return practiceStart(r[@"epoch"]);
    if([cmd isEqual:@"practiceStop"])return practiceFinish(r[@"epoch"]);
    if([cmd isEqual:@"ping"]){
        if(!signalTest())return fail(@"解码自测未通过");
        if(!credentialWriteTest())return fail(@"保存配对不能覆盖已有记录");
        if(![microphoneAccess(AVAuthorizationStatusNotDetermined) isEqual:@"undecided"]
           ||![microphoneAccess(AVAuthorizationStatusDenied) isEqual:@"denied"]
           ||![microphoneAccess(AVAuthorizationStatusAuthorized) isEqual:@"allowed"]
           ||![radioAccess(CBManagerAuthorizationRestricted) isEqual:@"restricted"]
           ||![radioAccess(CBManagerAuthorizationAllowedAlways) isEqual:@"allowed"]
           ||![eventAccess(kIOHIDAccessTypeUnknown) isEqual:@"unknown"]
           ||![eventAccess(kIOHIDAccessTypeDenied) isEqual:@"denied"])return fail(@"权限状态映射异常");
        return @{@"ok":@YES,@"example":deviceFlags(1,1!=0,0!=0,1==1,2==3,3>2),
            @"yes":msFlag(2>1),@"no":msFlag(!1)};
    }
    if([cmd hasPrefix:@"vault"])return credential(r);
    NSDictionary *voiceReply=voiceAction(r);if(voiceReply)return voiceReply;
    if([cmd isEqual:@"invalidate"]){targets=nil;return ok();}
    if([cmd isEqual:@"switchGuardTest"]){
        unsigned mask=0;
        for(unsigned n=0;n<4;n++)if(check&&check())mask|=1u<<n;
        return @{@"mask":@(mask)};
    }
    if([cmd isEqual:@"switchPrivacyTest"])return @{@"ok":msFlag(switchPrivacyTest())};
    if([cmd isEqual:@"switchForget"]){
        if([switchOwner isEqual:r[@"owner"]]){switchOwner=nil;switchTargets=nil;}
        return ok();
    }
    if([cmd isEqual:@"switchWindows"]){
        if(![r[@"owner"] isKindOfClass:NSString.class]||![r[@"private"] isKindOfClass:NSArray.class]||
           !NSApp.active||!NSApp.keyWindow||NSApp.keyWindow!=NSApp.mainWindow)return fail(@"请回到前台");
        return @{@"items":listWindows(r[@"private"],r[@"owner"])};
    }
    if([cmd isEqual:@"keyContext"]||[cmd isEqual:@"keyStamp"]){
        NSRunningApplication *front=NSWorkspace.sharedWorkspace.frontmostApplication;
        if(!front || front.processIdentifier==NSProcessInfo.processInfo.processIdentifier ||
            front.activationPolicy!=NSApplicationActivationPolicyRegular || !front.bundleIdentifier.length)return @{};
        NSDate *started=front.launchDate;
        if(front.terminated || ![front isEqual:NSWorkspace.sharedWorkspace.frontmostApplication])return @{};
        NSString *instance=started?[NSString stringWithFormat:@"%d:%.9f",(int)front.processIdentifier,started.timeIntervalSinceReferenceDate]:@"";
        if([cmd isEqual:@"keyStamp"])return @{@"instance":instance};
        return @{@"name":front.localizedName?:front.bundleIdentifier,@"identity":front.bundleIdentifier,@"instance":instance};
    }
    if([cmd isEqual:@"audioAccess"])return @{@"microphone":microphoneAccess(
        [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio])};
    if([cmd isEqual:@"device"])return deviceSummary();
    if([cmd isEqual:@"windows"]||[cmd isEqual:@"peerWindows"])return @{@"items":listWindows(r[@"private"],nil)};
    if([cmd isEqual:@"peerPin"]||[cmd isEqual:@"peerFocus"])return sharedWindow(r,check);
    if([cmd isEqual:@"switchFocus"])return focusTarget(r,check);
    if([cmd isEqual:@"appIdentity"]||[cmd isEqual:@"openReviewedApp"]){
        NSWindow *source=NSApp.keyWindow;
        NSString *provider=r[@"app"];
        if(!practiceFocus()||![provider isKindOfClass:NSString.class]||!knownApps()[provider])
            return fail(@"请回到轻遥前台核对应用");
        NSURL *url=appURL(provider).URLByResolvingSymlinksInPath;
        NSDictionary *live=launchIdentity(url);
        NSBundle *bundle=url?[NSBundle bundleWithURL:url]:nil;
        NSString *name=[bundle objectForInfoDictionaryKey:@"CFBundleDisplayName"];
        if(![name isKindOfClass:NSString.class]||!name.length)name=url.lastPathComponent.stringByDeletingPathExtension;
        if(!live[@"stamp"]||![knownApps()[provider] containsObject:bundle.bundleIdentifier]||
           excludedApplication(bundle.bundleIdentifier,name,bundle.executableURL.path,url.path,r[@"private"])||
           !practiceFocus()||source!=NSApp.keyWindow)return fail(@"无法核对这个应用，或已列入私密清单");
        if([cmd isEqual:@"appIdentity"])return live;
        if(![r[@"path"] isEqual:live[@"path"]]||![r[@"stamp"] isEqual:live[@"stamp"]])
            return fail(@"应用已变化，请重新核对");
        NSURL *link=nil;
        if([r[@"link"] isEqual:@YES]){
            NSString *ref=r[@"reference"];
            if(![provider isEqual:@"codex"]||![ref isKindOfClass:NSString.class]||ref.length!=36||
               ![[NSUUID alloc] initWithUUIDString:ref])return fail(@"会话编号无效");
            link=[NSURL URLWithString:[@"codex://threads/" stringByAppendingString:ref]];
            if(!link)return fail(@"无法生成会话链接");
        }else if(![r[@"link"] isEqual:@NO]||r[@"reference"])return fail(@"请重新核对用途");
        NSWorkspaceOpenConfiguration *config=[NSWorkspaceOpenConfiguration configuration];
        if(!practiceFocus()||source!=NSApp.keyWindow||!check||!check())return fail(@"打开请求已失效");
        if(link){
            [NSWorkspace.sharedWorkspace openURLs:@[link] withApplicationAtURL:url configuration:config
                completionHandler:^(NSRunningApplication *app,NSError *error){
                if(error || !app)emitEvent(@{@"type":@"error",@"message":@"系统未能打开会话链接"});
            }];
        }else{
            [NSWorkspace.sharedWorkspace openApplicationAtURL:url configuration:config
                completionHandler:^(NSRunningApplication *app,NSError *error){
                if(error || !app)emitEvent(@{@"type":@"error",@"message":@"系统未能打开应用"});
            }];
        }
        return @{@"requested":@YES,@"linked":msFlag(link!=nil)};
    }
    if([cmd isEqual:@"copy"]||[cmd isEqual:@"targetCopy"]){
        NSString *body=r[@"text"];
        if(![body isKindOfClass:NSString.class]||!body.length||body.length>65536)return fail(@"没有可复制的内容");
        NSPasteboard *pb=NSPasteboard.generalPasteboard;
        if([cmd isEqual:@"targetCopy"]&&(!NSApp.active||!NSApp.keyWindow||
            NSApp.keyWindow!=NSApp.mainWindow||!check||!check()))return fail(@"复制许可已过期");
        [pb clearContents];
        return [pb setString:body forType:NSPasteboardTypeString]?ok():fail(@"剪贴板不可用");
    }
    if([cmd isEqual:@"export"]||[cmd isEqual:@"import"])return fileSheet(r,[cmd isEqual:@"export"],check);
    if([cmd isEqual:@"help"]){
        if([r[@"key"] isEqual:@"show_app"]){
            // A name or bundle ID search can select a different build.
            // Never accept a path from the page or send one back to it.
            NSBundle *identity=NSBundle.mainBundle;
            NSURL *app=identity.bundleURL;
            if(!NSApp.active||!NSApp.keyWindow||!app.isFileURL||
               ![app.pathExtension isEqual:@"app"]||
               ![identity.bundleIdentifier isEqual:@"io.github.kangyishuai.MoteShift"]||
               ![app checkResourceIsReachableAndReturnError:NULL])
                return fail(@"请从轻遥应用包启动并在前台重试");
            [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[app]];
            return ok();
        }
        if([r[@"key"] isEqual:@"pairing"]){
            NSURL *link=[NSURL URLWithString:@"x-apple.systempreferences:com.apple.BluetoothSettings"];
            return [NSWorkspace.sharedWorkspace openURL:link]?ok():fail(@"请在系统设置中手动打开蓝牙");
        }
        NSDictionary *pages=@{@"accessibility":@"Privacy_Accessibility",@"read":@"Privacy_ListenEvent",
                              @"microphone":@"Privacy_Microphone",@"bluetooth":@"Privacy_Bluetooth"};
        NSString *page=pages[r[@"key"]];
        if(!page)return fail(@"未知设置");
        NSString *address=[@"x-apple.systempreferences:com.apple.preference.security?" stringByAppendingString:page];
        return [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:address]]?ok():fail(@"请手动打开系统设置");
    }
    return fail(@"当前平台未提供这项功能");
}

#include <sys/stat.h>
int32_t ms_window_owner(void) {
    struct stat input={0},output={0},caller={0},host={0};
    if(fstat(STDIN_FILENO,&input)||fstat(STDOUT_FILENO,&output)||
       !S_ISFIFO(input.st_mode)||!S_ISFIFO(output.st_mode))return 0;
    char file[PROC_PIDPATHINFO_MAXSIZE]={0},parentFile[PROC_PIDPATHINFO_MAXSIZE]={0};
    const pid_t parent=getppid();
    if(parent<=1||proc_pidpath(getpid(),file,sizeof(file))<=0||
       proc_pidpath(parent,parentFile,sizeof(parentFile))<=0||parent!=getppid())return 0;
    return !stat(file,&caller)&&!stat(parentFile,&host)&&caller.st_dev==host.st_dev&&caller.st_ino==host.st_ino;
}

size_t ms_dispatch(const uint8_t *input,size_t length,uint8_t *output,size_t capacity,Emitter emit,PermitCheck check) {
    @autoreleasepool {
        if(!input || !length || length>4194304 || !output || !NSThread.isMainThread)return 0;
        if(!receiver)receiver=emit;
        @try {
            id msg=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:input length:length] options:0 error:nil];
            if(![msg isKindOfClass:NSDictionary.class])return 0;
            NSDictionary *response=dispatchMessage(msg,check);
            NSData *payload=[NSJSONSerialization dataWithJSONObject:response options:0 error:nil];
            if(payload.length>capacity || !payload.length)return 0;
            memcpy(output,payload.bytes,payload.length);
            return payload.length;
        } @catch(NSException *exception){(void)exception;return 0;}
    }
}
