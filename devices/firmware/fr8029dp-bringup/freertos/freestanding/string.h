#ifndef FR29DP_FREESTANDING_STRING_H
#define FR29DP_FREESTANDING_STRING_H
#include <stddef.h>
/* Rust compiler_builtins supplies this freestanding function. */
void *memset(void *destination, int value, size_t count);
#endif
