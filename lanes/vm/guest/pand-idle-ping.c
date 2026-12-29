// pand-idle-ping: Wakes aimed at a CPU as it goes idle, for the race between
// can_skip_idle_kick() and a CPU on its way there (kernel/sched/ext/ext.c).
//
// The race takes a target CPU in balance_one()'s fast return, which found
// nothing and clears SCX_RQ_IN_BALANCE, at the instant another CPU's wakeup
// lands and asks can_skip_idle_kick() of it. A CPU a hog keeps busy never takes
// that path, so each target goes idle and runs again as fast as a pinger on
// another CPU can wake it. The timing is not userspace's to set, and the number
// of tries a second is.
//
// usage: pand-idle-ping DURATION_S NUM_PAIRS FIRST_CPU
//   NUM_PAIRS pairs of threads. Pair i's target is pinned to FIRST_CPU + 2*i and
//   its pinger to FIRST_CPU + 2*i + 1. Each target waits on a futex of its own,
//   and each pinger wakes it in a loop with no pause.

#define _GNU_SOURCE
#include <linux/futex.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

#define MAX_PAIRS 16

static long g_deadline_ms;
static atomic_int g_word[MAX_PAIRS];

static long now_ms(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1000L + ts.tv_nsec / 1000000L;
}

static long futex(atomic_int *uaddr, int op, int val)
{
    return syscall(SYS_futex, uaddr, op, val, NULL, NULL, 0);
}

static void pin_self(int cpu)
{
    cpu_set_t cpus;
    CPU_ZERO(&cpus);
    CPU_SET(cpu, &cpus);
    pthread_setaffinity_np(pthread_self(), sizeof(cpus), &cpus);
}

struct pair_arg {
    int cpu;
    int idx;
};

static void *target_fn(void *p)
{
    struct pair_arg *a = p;
    pin_self(a->cpu);
    prctl(PR_SET_NAME, "pand-ping-tgt", 0, 0, 0);
    while (now_ms() < g_deadline_ms) {
        futex(&g_word[a->idx], FUTEX_WAIT, 0);
        atomic_store(&g_word[a->idx], 0);
    }
    return NULL;
}

static void *pinger_fn(void *p)
{
    struct pair_arg *a = p;
    pin_self(a->cpu);
    prctl(PR_SET_NAME, "pand-ping-src", 0, 0, 0);
    while (now_ms() < g_deadline_ms) {
        atomic_store(&g_word[a->idx], 1);
        futex(&g_word[a->idx], FUTEX_WAKE, 1);
    }
    return NULL;
}

int main(int argc, char **argv)
{
    if (argc < 4) {
        fprintf(stderr, "usage: %s DURATION_S NUM_PAIRS FIRST_CPU\n", argv[0]);
        return 1;
    }
    int duration_s = atoi(argv[1]);
    int num_pairs = atoi(argv[2]);
    int first_cpu = atoi(argv[3]);
    if (num_pairs > MAX_PAIRS)
        num_pairs = MAX_PAIRS;

    prctl(PR_SET_NAME, "pand-idleping", 0, 0, 0);
    g_deadline_ms = now_ms() + duration_s * 1000L;

    pthread_t targets[MAX_PAIRS], pingers[MAX_PAIRS];
    struct pair_arg args[MAX_PAIRS];
    for (int i = 0; i < num_pairs; i++) {
        atomic_store(&g_word[i], 0);
        args[i].idx = i;
        args[i].cpu = first_cpu + 2 * i;
        pthread_create(&targets[i], NULL, target_fn, &args[i]);
    }
    // Pingers start after every target is already blocked in FUTEX_WAIT, so
    // the very first wake is a real cross-thread race, not a freebie against
    // a target that hasn't reached the syscall yet.
    usleep(50000);
    for (int i = 0; i < num_pairs; i++) {
        struct pair_arg *pa = malloc(sizeof(*pa));
        pa->idx = i;
        pa->cpu = first_cpu + 2 * i + 1;
        pthread_create(&pingers[i], NULL, pinger_fn, pa);
    }

    for (int i = 0; i < num_pairs; i++) {
        pthread_join(pingers[i], NULL);
        atomic_store(&g_word[i], 1);
        futex(&g_word[i], FUTEX_WAKE, 1);  // unblock target if still waiting
        pthread_join(targets[i], NULL);
    }
    return 0;
}
