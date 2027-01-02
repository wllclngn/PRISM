// What the workloads share: The flag a signal clears, the monotonic clock, a
// sleep to a deadline on it, a pin, a task's name, a number read from the
// command line and what a load pattern burns a CPU and wakes a task with.
#ifndef PRISM_WORKLOADS_COMMON_H
#define PRISM_WORKLOADS_COMMON_H

#include <errno.h>
#include <stdatomic.h>
#include <stdint.h>
#include <time.h>

// True until SIGINT or SIGTERM reaches a process that called install_signals.
extern atomic_bool running;

static inline bool keep_going(void)
{
	return atomic_load_explicit(&running, memory_order_relaxed);
}

// SIGINT and SIGTERM clear `running`, with no SA_RESTART: A signal ends a
// sleep or a futex wait, so the loop sees the flag at once.
void install_signals(void);

static inline uint64_t now_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

// Asleep to an absolute deadline, or until a signal ends the run.
static inline void sleep_until(uint64_t deadline)
{
	struct timespec dl = { (time_t)(deadline / 1000000000ULL), (long)(deadline % 1000000000ULL) };
	while (keep_going() && clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &dl, nullptr) == EINTR)
		;
}

// CPU burn. spin_ns busy-waits for ns over an LCG, and cpu_quantum runs
// `iters` steps of the same LCG and returns what it came to: Assign that to a
// volatile sink so the steps survive.
void spin_ns(uint64_t ns);
unsigned long cpu_quantum(unsigned long iters);

// Pin the calling thread to one CPU: Whether the kernel took it.
bool pin_to(int cpu);

// The calling thread's name, as a capture shows it.
void name_self(const char *name);

// A futex wait or wake on a 32-bit word.
int futex_op(int *uaddr, int op, int val);

// A whole number from `lo` to `hi` with nothing after it: An empty word is
// none.
bool parse_long(const char *s, long lo, long hi, long *out);

#endif
