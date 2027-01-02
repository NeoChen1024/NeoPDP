/*
 * Single-translation-unit bridge to SLJIT.
 *
 * Avoids <stdlib.h>, <string.h>, <stdio.h>, <pthread.h>, and <sys/mman.h> so
 * cross-compiling with a glibc-header toolchain into a static musl binary
 * (such as armv7-unknown-linux-musleabihf) never hits libc header ABI skew.
 * All executable memory comes from the Rust CodeArena via
 * SLJIT_GENERATE_CODE_BUFFER.
 */

#include <stddef.h>

extern void *malloc(size_t size);
extern void free(void *ptr);
extern void *memcpy(void *dst, const void *src, size_t len);
extern void *memmove(void *dst, const void *src, size_t len);
extern void *memset(void *dst, int value, size_t len);

#define SLJIT_MALLOC(size, allocator_data) ((void)(allocator_data), malloc(size))
#define SLJIT_FREE(ptr, allocator_data) ((void)(allocator_data), free(ptr))
#define SLJIT_MEMCPY(dest, src, len) memcpy(dest, src, len)
#define SLJIT_MEMMOVE(dest, src, len) memmove(dest, src, len)
#define SLJIT_ZEROMEM(dest, len) memset(dest, 0, len)

#define SLJIT_MALLOC_EXEC(size, data) ((void)(size), (void)(data), (void *)0)
#define SLJIT_FREE_EXEC(ptr, data) ((void)(ptr), (void)(data))
#define SLJIT_EXEC_OFFSET(ptr) ((void)(ptr), (sljit_sw)0)

/*
 * Static musl Rust targets link with -nodefaultlibs (no libgcc), so
 * __builtin___clear_cache's external call to __clear_cache is absent on
 * ARMv7 Linux. Issue the Linux __ARM_NR_cacheflush EABI syscall directly.
 */
#if defined(__arm__) && defined(__linux__)
static inline void sljit_shim_arm_cache_flush(void *from, void *to) {
    register unsigned long r0 __asm__("r0") = (unsigned long)from;
    register unsigned long r1 __asm__("r1") = (unsigned long)to;
    register unsigned long r2 __asm__("r2") = 0;
    register unsigned long r7 __asm__("r7") = 0x0f0002;
    __asm__ __volatile__("svc #0"
                         : "+r"(r0)
                         : "r"(r1), "r"(r2), "r"(r7)
                         : "memory");
}
#define SLJIT_CACHE_FLUSH(from, to) sljit_shim_arm_cache_flush((void *)(from), (void *)(to))
#endif

#include "sljitLir.c"

/* Architecture-dependent register numbers and inline accessors. */

sljit_s32 sljit_shim_reg_s(sljit_s32 idx) {
    return SLJIT_S(idx);
}

sljit_s32 sljit_shim_reg_sp(void) {
    return SLJIT_SP;
}

sljit_s32 sljit_shim_num_regs(void) {
    return SLJIT_NUMBER_OF_REGISTERS;
}

sljit_s32 sljit_shim_num_saveds(void) {
    return SLJIT_NUMBER_OF_SAVED_REGISTERS;
}

sljit_s32 sljit_shim_num_scratches(void) {
    return SLJIT_NUMBER_OF_SCRATCH_REGISTERS;
}

sljit_s32 sljit_shim_get_error(struct sljit_compiler *compiler) {
    return sljit_get_compiler_error(compiler);
}

sljit_uw sljit_shim_get_code_size(struct sljit_compiler *compiler) {
    return sljit_get_generated_code_size(compiler);
}

sljit_uw sljit_shim_get_label_addr(struct sljit_label *label) {
    return sljit_get_label_addr(label);
}

sljit_uw sljit_shim_get_jump_addr(struct sljit_jump *jump) {
    return sljit_get_jump_addr(jump);
}
