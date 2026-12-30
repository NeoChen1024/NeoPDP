/* The port of CoreMark to 2.11BSD on a PDP-11: the user time of times(2), 60 ticks in each second. */
#include "coremark.h"
#include <sys/types.h>
#include <sys/times.h>
#define TICKS_PER_SEC 60
static long start_value, stop_value;
ee_u32 default_num_contexts = 1;
static long user_time(void)
{
    struct tms t;
    times(&t);
    return t.tms_utime;
}
void start_time(void) { start_value = user_time(); }
void stop_time(void) { stop_value = user_time(); }
CORE_TICKS get_time(void) { return stop_value - start_value; }
secs_ret time_in_secs(CORE_TICKS ticks) { return (secs_ret)ticks / TICKS_PER_SEC; }
void portable_init(core_portable *p, int *argc, char *argv[])
{
    if (sizeof(ee_ptr_int) != sizeof(ee_u8 *) || sizeof(ee_u32) != 4 || sizeof(ee_u16) != 2)
        ee_printf("ERROR! A type has the wrong size\n");
    p->portable_id = 1;
}
void portable_fini(core_portable *p) { p->portable_id = 0; }
