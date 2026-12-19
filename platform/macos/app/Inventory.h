// Observe only the arrival or removal of matching I/O Registry services.
// Never open an input device or register for its values or reports.
#import <IOKit/IOKitLib.h>
#import <IOKit/IOKitKeys.h>
static IONotificationPortRef inventoryPort;
static io_iterator_t inventoryAdded,inventoryRemoved;
static uintptr_t inventoryGeneration;
static BOOL inventoryHealthy;
static void inventoryEnd(void);

static BOOL inventoryDrain(io_iterator_t it){
    BOOL seen=NO;
    io_object_t service;
    while((service=IOIteratorNext(it))!=IO_OBJECT_NULL){
        seen=YES;
        IOObjectRelease(service);
    }
    return seen;
}

static void inventoryEvent(void *context,io_iterator_t it){
    if(!inventoryPort || (uintptr_t)context!=inventoryGeneration ||
       (it!=inventoryAdded && it!=inventoryRemoved))return;
    if(!inventoryHealthy)return;
    BOOL changed=inventoryDrain(it);
    if(!IOIteratorIsValid(it)){
        inventoryHealthy=NO;
        uintptr_t retired=inventoryGeneration;
        emitEvent(@{@"type":@"inventoryChange",@"lost":@YES});
        dispatch_async(dispatch_get_main_queue(),^{
            if(retired==inventoryGeneration)inventoryEnd();
        });
    }else if(changed)emitEvent(@{@"type":@"inventoryChange"});
}

static BOOL inventoryObserve(const io_name_t notice,io_iterator_t *it){
    CFMutableDictionaryRef query=IOServiceMatching("IOHIDDevice");
    if(!query)return NO;
    NSDictionary *fields=@{@"VendorID":@0x2717,@"ProductID":@0x32b8};
    CFDictionarySetValue(query,CFSTR(kIOPropertyMatchKey),(__bridge CFDictionaryRef)fields);
    if(IOServiceAddMatchingNotification(inventoryPort,notice,query,inventoryEvent,
        (void*)inventoryGeneration,it)!=KERN_SUCCESS || !*it)return NO;
    // The initial iterator must be emptied to arm subsequent notifications.
    // The initial set is not evidence of a change or a verified identity.
    inventoryDrain(*it);
    return IOIteratorIsValid(*it);
}

static void inventoryEnd(void){
    inventoryHealthy=NO;
    ++inventoryGeneration;
    if(inventoryAdded)IOObjectRelease(inventoryAdded);
    if(inventoryRemoved)IOObjectRelease(inventoryRemoved);
    inventoryAdded=inventoryRemoved=IO_OBJECT_NULL;
    if(inventoryPort)IONotificationPortDestroy(inventoryPort);
    inventoryPort=NULL;
}

static BOOL inventoryWatch(void){
    if(inventoryPort)return inventoryHealthy;
    inventoryPort=IONotificationPortCreate(kIOMainPortDefault);
    if(!inventoryPort)return NO;
    ++inventoryGeneration;
    IONotificationPortSetDispatchQueue(inventoryPort,dispatch_get_main_queue());
    if(inventoryObserve(kIOFirstMatchNotification,&inventoryAdded)&&
       inventoryObserve(kIOTerminatedNotification,&inventoryRemoved)){inventoryHealthy=YES;return YES;}
    inventoryEnd();
    return NO;
}
