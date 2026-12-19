// Observe only the owned Cocoa window. Neither its title nor its address is
// used as identity after registration. A new window cannot inherit this mark.
@interface MSWindowLife:NSObject
@property(nonatomic,weak) NSWindow *owner;
@property(nonatomic) BOOL closed;
@end
@implementation MSWindowLife
- (void)closing:(NSNotification*)notification {
    if(notification.object==self.owner)self.closed=YES;
}
@end
static NSMutableDictionary<NSString*,MSWindowLife*> *msMarks;
static NSDictionary *windowLife(NSDictionary *r){
    NSString *token=r[@"token"],*op=r[@"op"];
    if(![token isKindOfClass:NSString.class]||token.length!=16)return fail(@"窗口标识无效");
    if(!msMarks)msMarks=[NSMutableDictionary dictionary];
    uintptr_t address=(uintptr_t)strtoull([r[@"owner"] UTF8String],NULL,10);
    MSWindowLife *marker=msMarks[token];
    if([op isEqual:@"begin"]){
        if(marker||!address||msMarks.count>=8)return fail(@"无法标记窗口");
        for(NSWindow *window in NSApp.windows){
            if((uintptr_t)(__bridge void*)window!=address)continue;
            if(window.visible)return fail(@"请在显示前核对窗口");
            marker=[MSWindowLife new];marker.owner=window;msMarks[token]=marker;
            [NSNotificationCenter.defaultCenter addObserver:marker selector:@selector(closing:)
                name:NSWindowWillCloseNotification object:window];
            break;
        }
    }else if([op isEqual:@"end"]){
        if(marker){[NSNotificationCenter.defaultCenter removeObserver:marker];[msMarks removeObjectForKey:token];}
        return ok();
    }else if(![op isEqual:@"check"])return fail(@"不支持的窗口操作");
    NSWindow *current=marker.owner;
    return @{@"live":msFlag(current&&!marker.closed&&(uintptr_t)(__bridge void*)current==address)};
}
