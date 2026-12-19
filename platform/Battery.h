// Pure decoding shared by the two native adapters. Matching the public
// product fields is necessary but never substitutes for the live HID binding.
#ifndef MOTESHIFT_BATTERY_H
#define MOTESHIFT_BATTERY_H
#include <stddef.h>
#include <stdint.h>

static inline int ms_rc003_pnp(const uint8_t *p,size_t n){
    return p && n==7 && (p[0]==1||p[0]==2) &&
           p[1]==0x17 && p[2]==0x27 && p[3]==0xb8 && p[4]==0x32;
}
static inline int ms_battery_level(const uint8_t *p,size_t n){
    return p && n==1 && *p<=100 ? (int)*p : -1;
}

// Run by --native-test without a Bluetooth manager, radio or HID handle.
static inline int ms_battery_test(void){
    uint8_t identity[8]={1,0x17,0x27,0xb8,0x32,0,0,0};
    if(ms_rc003_pnp(NULL,7)||ms_battery_level(NULL,1)!=-1)return 0;
    for(size_t n=0;n<=8;++n){
        if(ms_rc003_pnp(identity,n)!=(n==7) ||
           ms_battery_level(identity,n)!=(n==1?1:-1))return 0;
    }
    for(size_t i=0;i<7;++i){
        identity[i]^=0xff;
        if(ms_rc003_pnp(identity,7)!=(i>=5))return 0;
        identity[i]^=0xff;
    }
    for(unsigned value=0;value<256;++value){
        identity[0]=(uint8_t)value;
        if(ms_battery_level(identity,1)!=(value<=100?(int)value:-1) ||
           ms_rc003_pnp(identity,7)!=(value==1 || value==2))return 0;
    }
    return 1;
}
#endif
