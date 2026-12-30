/* The port of CoreMark to 2.11BSD on a PDP-11: int has 16 bits, long 32. */
#ifndef CORE_PORTME_H
#define CORE_PORTME_H
#define HAS_FLOAT 1
#define HAS_TIME_H 0
#define USE_CLOCK 0
#define HAS_STDIO 1
#define HAS_PRINTF 1
#define HAS_C99 0
typedef long CORE_TICKS;
#ifndef COMPILER_VERSION
#ifdef __GNUC__
#define COMPILER_VERSION "GCC" __VERSION__
#else
#define COMPILER_VERSION "cc of 2.11BSD, patch level 500"
#endif
#endif
/* bench.py gives FLAGS_STR for GCC. */
#ifndef FLAGS_STR
#define FLAGS_STR "-O -i"
#endif
#ifndef COMPILER_FLAGS
#define COMPILER_FLAGS FLAGS_STR
#endif
#define MEM_LOCATION "STATIC"
typedef short ee_s16;
typedef unsigned short ee_u16;
typedef long ee_s32;
typedef double ee_f32;
typedef unsigned char ee_u8;
typedef unsigned long ee_u32;
typedef unsigned int ee_ptr_int;
typedef unsigned int ee_size_t;
#ifndef NULL
#define NULL 0
#endif
#define align_mem(x) (void *)(4 + (((ee_ptr_int)(x)-1) & ~3))
#define SEED_METHOD SEED_ARG
#define MEM_METHOD MEM_STATIC
#define MULTITHREAD 1
#define USE_PTHREAD 0
#define USE_FORK 0
#define USE_SOCKET 0
#define MAIN_HAS_NOARGC 0
#define MAIN_HAS_NORETURN 0
extern ee_u32 default_num_contexts;
typedef struct CORE_PORTABLE_S {
    ee_u8 portable_id;
} core_portable;
void portable_init(core_portable *p, int *argc, char *argv[]);
void portable_fini(core_portable *p);
#endif
