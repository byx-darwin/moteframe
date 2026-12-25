/* Synthetic host library. The callback borrows its context for this call only. */
#include <stdint.h>
#include <stddef.h>
#include <sdk.h>

#if PROBE_RELEASE
#if !defined(NDEBUG) || !defined(__OPTIMIZE__)
#error "expected optimized C release"
#endif
#elif defined(NDEBUG) || defined(__OPTIMIZE__)
#error "expected unoptimized C debug"
#endif

_Static_assert(ABI == EXPECT, "stale ABI");
#if defined(SANITIZED)
#if !__has_feature(address_sanitizer) || !__has_feature(undefined_behavior_sanitizer)
#error "both sanitizers required"
#endif
#endif

typedef struct {
    uint8_t version;
    uint32_t tick;
} Sample;

static uint32_t reads;
uint32_t sample_reads(void) { return reads; }
uint32_t sdk_version(void) { return ABI; }
size_t sample_size(void) { return sizeof(Sample); }
size_t sample_align(void) { return _Alignof(Sample); }
size_t tick_offset(void) { return offsetof(Sample, tick); }

int32_t sample_read(Sample *out, void *context, int32_t (*notify)(void *, uint32_t)) {
    ++reads;
    if (!out || !context || !notify) {
        return -1;
    }
    out->version = ABI;
    out->tick = TICK;
    return notify(context, out->tick);
}
