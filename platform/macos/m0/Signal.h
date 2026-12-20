// IMA ADPCM, high nibble first per Voice over BLE 1.0 section 4.2.
// The decoder retains only the prediction state and aggregate counters.
#pragma once
#include <stdint.h>
#include <stdbool.h>
#include <stdlib.h>

typedef struct {
    int predictor, index;
    unsigned samples, peak, clipped;
    uint64_t squares;
} Signal;

static int decodeCode(Signal *s, unsigned code) {
    // Standard IMA step sizes and adaptation magnitudes.
    static const int steps[] = {
        7,8,9,10,11,12,13,14,16,17,19,21,23,25,28,31,34,37,41,45,50,55,60,
        66,73,80,88,97,107,118,130,143,157,173,190,209,230,253,279,307,337,
        371,408,449,494,544,598,658,724,796,876,963,1060,1166,1282,1411,1552,
        1707,1878,2066,2272,2499,2749,3024,3327,3660,4026,4428,4871,5358,5894,
        6484,7132,7845,8630,9493,10442,11487,12635,13899,15289,16818,18500,
        20350,22385,24623,27086,29794,32767
    };
    static const int adapt[] = {-1,-1,-1,-1,2,4,6,8};
    int step=steps[s->index];
    int delta=step>>3;
    if (code&4) delta+=step;
    if (code&2) delta+=step>>1;
    if (code&1) delta+=step>>2;
    int value=s->predictor+((code&8) ? -delta : delta);
    s->predictor=value>32767 ? 32767 : (value < -32768 ? -32768 : value);
    int next=s->index+adapt[code&7];
    s->index=next<0 ? 0 : (next>88 ? 88 : next);
    unsigned amplitude=(unsigned)abs(s->predictor);
    if (amplitude>s->peak) s->peak=amplitude;
    if (amplitude>=32767) s->clipped++;
    s->samples++;
    s->squares+=(uint64_t)amplitude*amplitude;
    return s->predictor;
}

static bool syncSignal(Signal *s,int16_t predicted,unsigned index) {
    if (index>88) return false;
    s->predictor=predicted;
    s->index=(int)index;
    return true;
}

static bool signalTest(void) {
    const uint8_t packet[]={0x11,0x92,0x77,0x00,0x08,0x88,0xad,0xf0};
    const int decoded[]={1,2,1,4,15,45,49,52,55,52,50,48,37,14,-32,-26};
    Signal s={0,0,0,0,0,0};
    for (unsigned i=0; i<sizeof(packet); i++) {
        if (decodeCode(&s,packet[i]>>4)!=decoded[2*i]) return false;
        if (decodeCode(&s,packet[i]&15)!=decoded[2*i+1]) return false;
    }
    if (s.samples!=16 || s.peak!=55 || s.index!=20 || syncSignal(&s,0,89)) return false;
    return syncSignal(&s,32767,88) && decodeCode(&s,7)==32767 && s.clipped==1;
}
