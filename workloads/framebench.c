// framebench: PRISM's side of the synthetic game, for Linux.
//
// The game is framebench_core.c. This file reads argv into a checked run,
// defines framebench.h's primitives over Linux's own calls, and holds what
// Linux alone runs:
//
//   hub      epoll server answering pipe round trips from main and workers
//   bg-spawn a thread that forks /bin/true
//
// Output: frame times in ns to --out, job wake latencies to --wake-out,
// audio lateness to --audio-out, and a key=value summary on stdout.
#define _GNU_SOURCE
#include "framebench.h"
#include <errno.h>
#include <linux/futex.h>
#include <pthread.h>
#include <sched.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/syscall.h>
#include <sys/timerfd.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#if !defined(FB_HUB) || !defined(FB_BG_SPAWN)
#error "PRISM's side builds the hub and the spawner: -DFB_HUB -DFB_BG_SPAWN"
#endif

extern char **environ;

uint64_t fb_now_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static struct timespec spec(uint64_t ns)
{
	return (struct timespec){ .tv_sec = (time_t)(ns / 1000000000ULL), .tv_nsec = (long)(ns % 1000000000ULL) };
}

void fb_sleep_until(uint64_t deadline_ns)
{
	struct timespec ts = spec(deadline_ns);
	clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &ts, NULL);
}

void fb_sleep_for(uint64_t ns)
{
	struct timespec ts = spec(ns);
	clock_nanosleep(CLOCK_MONOTONIC, 0, &ts, NULL);
}

void fb_nap(void)
{
	fb_sleep_for(1000000);
}

void fb_wait(fb_word *word, int32_t seen)
{
	syscall(SYS_futex, word, FUTEX_WAIT_PRIVATE, seen, NULL, NULL, 0);
}

void fb_wake_one(fb_word *word)
{
	syscall(SYS_futex, word, FUTEX_WAKE_PRIVATE, 1, NULL, NULL, 0);
}

void fb_wake_all(fb_word *word)
{
	syscall(SYS_futex, word, FUTEX_WAKE_PRIVATE, INT32_MAX, NULL, NULL, 0);
}

static int timer_fd = -1;

bool fb_timer_start(uint64_t period_ns)
{
	timer_fd = timerfd_create(CLOCK_MONOTONIC, 0);
	if (timer_fd < 0)
		return false;
	struct itimerspec its = { .it_interval = spec(period_ns), .it_value = spec(period_ns) };
	return timerfd_settime(timer_fd, 0, &its, NULL) == 0;
}

bool fb_timer_wait(void)
{
	uint64_t expired;
	return read(timer_fd, &expired, sizeof(expired)) == sizeof(expired);
}

static int input_efd = -1;

bool fb_signal_post(void)
{
	uint64_t one = 1;
	return write(input_efd, &one, sizeof(one)) == sizeof(one);
}

bool fb_signal_drain(void)
{
	uint64_t drained;
	return read(input_efd, &drained, sizeof(drained)) >= 0 || errno == EAGAIN;
}

void *fb_alloc_zeroed(size_t bytes)
{
	return calloc(1, bytes);
}

static void *enter(void *thread)
{
	struct fb_thread *t = thread;
	t->fn(t->arg);
	return NULL;
}

bool fb_thread_start(struct fb_thread *t)
{
	pthread_t th;
	if (pthread_create(&th, NULL, enter, t) != 0)
		return false;
	t->os = (uintptr_t)th;
	return true;
}

void fb_thread_join(struct fb_thread *t)
{
	pthread_join((pthread_t)t->os, NULL);
}

void fb_thread_name(const char *stem, int n)
{
	char name[FB_NAME_MAX + 1];
	if (n >= 0)
		snprintf(name, sizeof(name), "%s%d", stem, n);
	else
		snprintf(name, sizeof(name), "%s", stem);
	pthread_setname_np(pthread_self(), name);
}

bool fb_rt_priority(void)
{
	struct sched_param sp = { .sched_priority = 10 };
	return pthread_setschedparam(pthread_self(), SCHED_FIFO, &sp) == 0;
}

// hub
struct client { int req[2], rep[2]; };
static struct client clients[FB_MAX_WORKERS + 1];
static uint32_t hub_clients, hub_us;
static struct fb_thread hub;

static void hub_thread(void *arg)
{
	(void)arg;
	fb_thread_name("fb-hub", -1);
	int ep = epoll_create1(0);
	for (uint32_t i = 0; i < hub_clients; i++) {
		struct epoll_event ev = { .events = EPOLLIN, .data.u32 = i };
		epoll_ctl(ep, EPOLL_CTL_ADD, clients[i].req[0], &ev);
	}
	struct epoll_event evs[FB_MAX_WORKERS + 1];
	while (!fb_stopped()) {
		int n = epoll_wait(ep, evs, FB_MAX_WORKERS + 1, 100);
		for (int k = 0; k < n; k++) {
			struct client *c = &clients[evs[k].data.u32];
			char b;
			if (read(c->req[0], &b, 1) != 1)
				continue;
			fb_work_us(hub_us);
			if (write(c->rep[1], &b, 1) != 1)
				fb_stop();
		}
	}
	close(ep);
}

bool fb_hub_start(const struct fb_cfg *cfg)
{
	hub_clients = cfg->workers + 1;
	hub_us = cfg->hub_us;
	for (uint32_t i = 0; i < hub_clients; i++)
		if (pipe(clients[i].req) || pipe(clients[i].rep))
			return false;
	hub.fn = hub_thread;
	return fb_thread_start(&hub);
}

void fb_hub_call(uint32_t client)
{
	struct client *c = &clients[client];
	char b = 1;
	if (write(c->req[1], &b, 1) != 1 || read(c->rep[0], &b, 1) != 1)
		fb_stop();
}

void fb_hub_stop(void)
{
	for (uint32_t i = 0; i < hub_clients; i++) {
		char b = 0;
		if (write(clients[i].rep[1], &b, 1) != 1)
			break;
	}
	fb_thread_join(&hub);
}

void fb_bg_spawn(void *run)
{
	const struct fb_cfg *cfg = run;
	fb_thread_name("fb-spawn", -1);
	char *argv[] = { "/bin/true", NULL };
	while (!fb_stopped()) {
		pid_t pid;
		if (posix_spawn(&pid, argv[0], NULL, NULL, argv, environ) == 0)
			waitpid(pid, NULL, 0);
		fb_sleep_for(cfg->bg_spawn_ns);
	}
}

// Each series to the file its option names. A series that did not reach its
// file leaves no summary.
static const char *paths[3];
static bool unwritten;

void fb_samples(enum fb_stream stream, const uint64_t *ns, uint32_t count)
{
	if (!paths[stream])
		return;
	FILE *f = fopen(paths[stream], "w");
	if (!f) {
		unwritten = true;
		return;
	}
	for (uint32_t i = 0; i < count; i++)
		fprintf(f, "%lu\n", (unsigned long)ns[i]);
	if (fclose(f) != 0)
		unwritten = true;
}

void fb_summary(enum fb_key key, uint64_t value)
{
	if (unwritten)
		return;
	switch (key) {
	case FB_KEY_FRAMES:        printf("frames=%u\n", (unsigned)value); break;
	case FB_KEY_MEASURED_NS:   printf("measured_s=%.3f\n", (double)value / 1e9); break;
	case FB_KEY_STUTTERS:      printf("stutters=%u\n", (unsigned)value); break;
	case FB_KEY_STUTTER_NS:    printf("stutter_ns=%llu\n", (unsigned long long)value); break;
	case FB_KEY_JOB_WAKES:     printf("job_wakes=%u\n", (unsigned)value); break;
	case FB_KEY_AUDIO_PERIODS: printf("audio_periods=%u\n", (unsigned)value); break;
	case FB_KEY_AUDIO_RT:      printf("audio_rt=%d\n", value ? 1 : 0); break;
	}
}

static const char *const wake_mode_names[] = { "broadcast", "each", "spin", "cascade" };

static unsigned uarg(const char *v) { return (unsigned)strtoul(v, NULL, 10); }

int main(int argc, char **argv)
{
	static struct fb_cfg cfg = {
		.workers = 4, .jobs = 16, .job_us_min = 50, .job_us_max = 400,
		.sim_us = 1500, .render_us = 1800, .submit_us = 300,
		.inflight = 3,
		.hub_rpcs = 4, .hub_us = 20, .worker_rpc_every = 4,
		.audio_us = 250, .input_hz = 1000,
		.audio_rt = true,
	};
	double ipu = 0, duration_s = 20, warmup_s = 3;
	unsigned gpu_us = 1200, audio_period_us = 5333, cap_spin_us = 0, spin_us = 0, bg_spawn_ms = 0;

	for (int i = 1; i < argc; i++) {
		const char *a = argv[i], *v = i + 1 < argc ? argv[i + 1] : "0";
		if (!strcmp(a, "--calibrate")) {
			printf("ipu=%.3f\n", (double)fb_calibrate() / 1000.0);
			return 0;
		}
		if (!strcmp(a, "--no-audio-rt")) { cfg.audio_rt = false; continue; }
		i++;
		if      (!strcmp(a, "--ipu"))              ipu = strtod(v, NULL);
		else if (!strcmp(a, "--duration"))         duration_s = strtod(v, NULL);
		else if (!strcmp(a, "--warmup"))           warmup_s = strtod(v, NULL);
		else if (!strcmp(a, "--workers"))          cfg.workers = uarg(v);
		else if (!strcmp(a, "--jobs"))             cfg.jobs = uarg(v);
		else if (!strcmp(a, "--job-us-min"))       cfg.job_us_min = uarg(v);
		else if (!strcmp(a, "--job-us-max"))       cfg.job_us_max = uarg(v);
		else if (!strcmp(a, "--sim-us"))           cfg.sim_us = uarg(v);
		else if (!strcmp(a, "--render-us"))        cfg.render_us = uarg(v);
		else if (!strcmp(a, "--submit-us"))        cfg.submit_us = uarg(v);
		else if (!strcmp(a, "--gpu-us"))           gpu_us = uarg(v);
		else if (!strcmp(a, "--hub-rpcs"))         cfg.hub_rpcs = uarg(v);
		else if (!strcmp(a, "--hub-us"))           cfg.hub_us = uarg(v);
		else if (!strcmp(a, "--worker-rpc-every")) cfg.worker_rpc_every = uarg(v);
		else if (!strcmp(a, "--audio-period-us"))  audio_period_us = uarg(v);
		else if (!strcmp(a, "--audio-us"))         cfg.audio_us = uarg(v);
		else if (!strcmp(a, "--input-hz"))         cfg.input_hz = uarg(v);
		else if (!strcmp(a, "--cap-hz"))           cfg.cap_hz = uarg(v);
		else if (!strcmp(a, "--cap-spin-us"))      cap_spin_us = uarg(v);
		else if (!strcmp(a, "--bg-hogs"))          cfg.bg_hogs = uarg(v);
		else if (!strcmp(a, "--bg-spawn-ms"))      bg_spawn_ms = uarg(v);
		else if (!strcmp(a, "--inflight"))         cfg.inflight = uarg(v);
		else if (!strcmp(a, "--out"))              paths[FB_STREAM_FRAME] = v;
		else if (!strcmp(a, "--wake-out"))         paths[FB_STREAM_WAKE] = v;
		else if (!strcmp(a, "--audio-out"))        paths[FB_STREAM_AUDIO] = v;
		else if (!strcmp(a, "--spin-us"))          spin_us = uarg(v);
		else if (!strcmp(a, "--wake-mode")) {
			unsigned m = 0;
			for (; m < 4; m++)
				if (!strcmp(v, wake_mode_names[m]))
					break;
			if (m == 4) {
				fprintf(stderr, "framebench: --wake-mode is broadcast, each, spin or cascade\n");
				return 2;
			}
			cfg.wake_mode = m;
		}
		else {
			fprintf(stderr, "framebench: unknown option %s\n", a);
			return 2;
		}
	}
	if (cfg.wake_mode == FB_WAKE_SPIN && !spin_us)
		spin_us = 50;
	cfg.ipu_milli = ipu > 0 ? (uint64_t)(ipu * 1000.0 + 0.5) : 0;
	if (!cfg.ipu_milli || cfg.workers < 1 || cfg.workers > FB_MAX_WORKERS ||
		cfg.jobs < 1 || cfg.jobs > FB_MAX_JOBS || cfg.job_us_max < cfg.job_us_min ||
		cfg.bg_hogs > FB_MAX_WORKERS || cfg.inflight < 1) {
		fprintf(stderr, "framebench: need --ipu > 0, 1..%d workers, 1..%d jobs, "
			"at most %d bg hogs, --inflight >= 1\n", FB_MAX_WORKERS, FB_MAX_JOBS, FB_MAX_WORKERS);
		return 2;
	}
	if (cap_spin_us && !cfg.cap_hz) {
		fprintf(stderr, "framebench: --cap-spin-us paces a --cap-hz cap: give --cap-hz\n");
		return 2;
	}
	cfg.duration_ns = (uint64_t)(duration_s * 1e9);
	cfg.warmup_ns = (uint64_t)(warmup_s * 1e9);
	cfg.gpu_ns = (uint64_t)gpu_us * 1000;
	cfg.audio_period_ns = (uint64_t)audio_period_us * 1000;
	cfg.cap_spin_ns = (uint64_t)cap_spin_us * 1000;
	cfg.spin_ns = (uint64_t)spin_us * 1000;
	cfg.bg_spawn_ns = (uint64_t)bg_spawn_ms * 1000000;

	input_efd = eventfd(0, EFD_NONBLOCK);
	if (input_efd < 0 || fb_run(&cfg) != 0)
		return 1;
	if (unwritten) {
		fprintf(stderr, "framebench: could not write output\n");
		return 1;
	}
	printf("wake_mode=%u\n", cfg.wake_mode);   // index into broadcast, each, spin, cascade
	printf("spin_us=%u\n", spin_us);
	printf("cap_spin_us=%u\n", cap_spin_us);
	return 0;
}
