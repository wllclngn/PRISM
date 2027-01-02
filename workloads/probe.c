// The benches' wake probe and stress worker. PRISM builds it and carries the
// binary, as it does work.c.
//
//   probe [--threads N] [--interval-us I]
//       N periodic sleepers, unpinned, at SCHED_NORMAL with 1ns timer slack, each
//       on an absolute CLOCK_MONOTONIC deadline every I microseconds. Each wake's
//       lateness is recorded in memory and printed after SIGINT, one line a
//       sample. Unset, it is one thread at 10ms, which every latency phase
//       reads.
//   stress-worker --cpu C
//       A pure compute spin pinned to CPU C until SIGINT.
//
// Threads name themselves prism-probe and prism-stress, so a capture tells them
// apart and montauk matches the names in-kernel.

#define _GNU_SOURCE
#include "common.h"
#include <pthread.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>

#define NSEC_PER_SEC 1000000000LL
// One thread's sample buffer, allocated and touched before the loop.
#define MAX_SAMPLES 16384
#define MAX_THREADS 1024

struct samples {
	int64_t *v;
	size_t n;
};

// Coordinated-omission-correct: Sleep to an absolute running deadline, not a
// relative nanosleep. When a stall makes the thread oversleep past later
// deadlines, one sample is recorded per swallowed deadline (HdrHistogram's
// recordValueWithExpectedInterval). A relative sleep records one long overshoot
// and drops the deadlines the stall ate, understating the tail. A signal ends
// the sleep early and records nothing: The loop rechecks running and sleeps
// again to the same deadline.
static void periodic(int64_t period_ns, struct samples *s)
{
	int64_t deadline = (int64_t)now_ns() + period_ns;

	while (keep_going()) {
		struct timespec dl = {
			.tv_sec = deadline / NSEC_PER_SEC,
			.tv_nsec = deadline % NSEC_PER_SEC,
		};
		if (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &dl, nullptr) == EINTR)
			continue;
		int64_t woke = (int64_t)now_ns();
		for (;;) {
			int64_t late = woke - deadline;
			s->v[s->n++] = (late > 0 ? late : 0) / 1000;
			if (s->n == MAX_SAMPLES)
				return;
			deadline += period_ns;
			if (woke < deadline)
				break;
		}
	}
}

struct worker {
	pthread_t tid;
	int64_t period_ns;
	struct samples s;
};

// The probe's timer slack is 1ns (0 would restore the 50us default). At the
// default every sample carries up to 50us of slack, and whether the CPUs' shared
// 1kHz tick falls inside that window is fixed when the probe starts, so a cell
// read ~25us or ~62us by where it began. At 1ns lateness is the scheduler's.
static void *probe_thread(void *arg)
{
	struct worker *w = arg;
	prctl(PR_SET_TIMERSLACK, 1UL, 0, 0, 0);
	name_self("prism-probe");
	periodic(w->period_ns, &w->s);
	return nullptr;
}

// The buffer is written once here so no page is first touched inside the loop.
static bool worker_alloc(struct worker *w)
{
	w->s.v = malloc(sizeof(int64_t) * MAX_SAMPLES);
	if (!w->s.v)
		return false;
	memset(w->s.v, 0, sizeof(int64_t) * MAX_SAMPLES);
	return true;
}

static int run_probe(int threads, int64_t interval_us)
{
	install_signals();
	int64_t period_ns = interval_us * 1000;
	struct worker *ws = calloc((size_t)threads, sizeof(*ws));
	if (!ws)
		return 1;
	for (int i = 0; i < threads; i++) {
		ws[i].period_ns = period_ns;
		if (!worker_alloc(&ws[i]))
			return 1;
	}

	// One thread runs on the main thread, as it always has: The process's own
	// task is the one measured.
	if (threads == 1) {
		probe_thread(&ws[0]);
	} else {
		for (int i = 0; i < threads; i++)
			if (pthread_create(&ws[i].tid, nullptr, probe_thread, &ws[i]) != 0)
				return 1;
		for (int i = 0; i < threads; i++)
			pthread_join(ws[i].tid, nullptr);
	}

	for (int i = 0; i < threads; i++)
		for (size_t k = 0; k < ws[i].s.n; k++)
			printf("%lld\n", (long long)ws[i].s.v[k]);
	return 0;
}

static int run_stress(int cpu)
{
	install_signals();
	name_self("prism-stress");
	pin_to(cpu);
	volatile uint64_t x = 1;
	while (keep_going())
		x = x * 6364136223846793005ULL + 1;
	return 0;
}

static int usage(void)
{
	fprintf(stderr,
		"usage: probe probe [--threads N] [--interval-us I]\n"
		"       probe stress-worker --cpu C\n");
	return 2;
}

int main(int argc, char **argv)
{
	if (argc < 2)
		return usage();
	if (strcmp(argv[1], "probe") == 0) {
		long threads = 1, interval_us = 10000;
		for (int i = 2; i < argc; i++) {
			if (strcmp(argv[i], "--threads") == 0 && i + 1 < argc) {
				if (!parse_long(argv[++i], 1, MAX_THREADS, &threads))
					return usage();
			} else if (strcmp(argv[i], "--interval-us") == 0 && i + 1 < argc) {
				if (!parse_long(argv[++i], 1, 10000000, &interval_us))
					return usage();
			} else {
				return usage();
			}
		}
		return run_probe((int)threads, interval_us);
	}
	if (strcmp(argv[1], "stress-worker") == 0) {
		long cpu = -1;
		if (argc == 4 && strcmp(argv[2], "--cpu") == 0 &&
		    parse_long(argv[3], 0, CPU_SETSIZE - 1, &cpu))
			return run_stress((int)cpu);
		return usage();
	}
	return usage();
}
