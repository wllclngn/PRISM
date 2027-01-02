// What the workloads share: common.h says what each is.
#define _GNU_SOURCE
#include "common.h"
#include <linux/futex.h>
#include <sched.h>
#include <signal.h>
#include <stdlib.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>

atomic_bool running = true;

static void on_signal(int)
{
	atomic_store_explicit(&running, false, memory_order_relaxed);
}

void install_signals(void)
{
	struct sigaction sa = {0};
	sa.sa_handler = on_signal;
	sigemptyset(&sa.sa_mask);
	sigaction(SIGINT, &sa, nullptr);
	sigaction(SIGTERM, &sa, nullptr);
}

void spin_ns(uint64_t ns)
{
	uint64_t end = now_ns() + ns;
	volatile uint64_t x = 0x9e3779b97f4a7c15UL;
	while (now_ns() < end)
		x = x * 6364136223846793005UL + 1442695040888963407UL;
	(void)x;
}

unsigned long cpu_quantum(unsigned long iters)
{
	unsigned long x = 0x9e3779b97f4a7c15UL;
	for (unsigned long i = 0; i < iters; i++)
		x = x * 6364136223846793005UL + 1442695040888963407UL;
	return x;
}

bool pin_to(int cpu)
{
	cpu_set_t set;
	CPU_ZERO(&set);
	CPU_SET(cpu, &set);
	return sched_setaffinity(0, sizeof(set), &set) == 0;
}

void name_self(const char *name)
{
	prctl(PR_SET_NAME, name, 0, 0, 0);
}

int futex_op(int *uaddr, int op, int val)
{
	return (int)syscall(SYS_futex, uaddr, op, val, NULL, NULL, 0);
}

bool parse_long(const char *s, long lo, long hi, long *out)
{
	char *end = nullptr;
	errno = 0;
	long v = strtol(s, &end, 10);
	if (errno || !end || end == s || *end || v < lo || v > hi)
		return false;
	*out = v;
	return true;
}
