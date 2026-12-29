// loadgen: the cold-core loads of PRISM's coldwake bench, the end-user
// profile's storm and the migration bench's walkers and their neighbours, a
// pattern a process over the primitives in loadgen_common. montauk's recording
// of a run of cold, starve or storm is the measurement, so those print
// nothing. carry, hop and pulse print what they timed or got done once they
// end, their timings in memory until then, so no write lands inside a timed
// stretch.
//
//   cold --core C --dwell-ms D --sizes N,... --mem-sizes B,... --seconds S
//       Pinned to CPU C for S seconds, in cycles: For each CPU size, D ms
//       asleep so the core goes cold, then N steps of an LCG on it cold, 50M
//       more to warm it and N again warm; for each memory size, D ms asleep,
//       then a dependent pointer chase over B bytes cold and again warm, 2M
//       steps at most. It goes by prism-cold.
//   starve --core C --seconds S
//       A task pinned to CPU C through eight phases of S/8 seconds each, at
//       a 1ms and then a 20ms period in each pair: Woken by its own timer
//       alone on the CPU, then beside a hog there that never yields; woken
//       by a futex from a waker on another CPU, alone and then beside a hog
//       that sleeps 200us between its bursts. The task and its waker go by
//       prism-starve, a hog by prism-hog.
//   storm --seconds S [--busy-per-cpu B] [--sleep-us U] [--spin-us P]
//       The cpu_release flood for S seconds: One SCHED_FIFO thread pinned to
//       each CPU of its affinity, asleep U us and spinning P us in turn, 100
//       and 10 unset, beside B threads a CPU, 4 unset, each spinning 150us
//       and asleep 200us in turn. Each wake of a FIFO thread takes its CPU
//       from sched_ext, which hands the tasks queued there back to the
//       scheduler. With no right to SCHED_FIFO the waking threads run
//       SCHED_OTHER, a weaker storm, and stderr says so. The waking threads
//       go by prism-wake, the rest by prism-storm.
//   carry --mem B --gap-us G --seconds S
//       One task that owns B bytes and is pinned nowhere, for S seconds:
//       Asleep to an absolute deadline, then one walk of its memory, every
//       64-byte line of it once in one random cycle with a word written in
//       each, then asleep again for G us spread from half of G to one and a
//       half times it. The spread is seeded by its PID, so no two copies keep
//       in step. It prints the microseconds from each deadline to the end of
//       that walk, one line a pass, and goes by prism-carry.
//   hop --to sibling|l3|far --mem B --rounds N
//       What a move costs the same walk, N rounds: Pinned to one CPU it walks
//       its B bytes until they are warm there and times one walk more, then
//       pins itself to a CPU at the named distance and times the walk there.
//       A sibling shares the first CPU's L1, an l3 its L3 and no L2, and a far
//       one lies in another L3, each as /sys/devices/system/cpu/cpu*/cache
//       names them and both among the CPUs it may run on: The first CPU that
//       has all three, else the first that has the one asked. It prints the
//       second time less the first in microseconds, one line a round, and
//       goes by prism-hop. Where no two such CPUs are, it prints nothing,
//       stderr says which distance the box lacks and it exits 0.
//   pulse --core C --on-us N --off-us M --seconds S
//       A neighbour pinned to CPU C for S seconds: Busy for N us by the clock,
//       then asleep for M us spread from half of M to one and a half times
//       it, the spread seeded by C, and never asleep with M at 0. It prints
//       the turns of its busy loop it got done, one line, and goes by
//       prism-pulse.
//
// SIGINT and SIGTERM end a pattern early, its hog and its threads with it,
// and carry, hop and pulse print what they have. A run holds ten million
// timings at most: carry refuses an S and G that could come to more passes,
// and hop more rounds.
#define _GNU_SOURCE
#include "loadgen_common.h"
#include <errno.h>
#include <linux/futex.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <unistd.h>

#define NSEC_PER_SEC 1000000000ULL
#define WARMUP_ITERS 50000000UL
#define MEM_STEP_CAP 2000000UL
#define MAX_SIZES 64
#define MAX_ITERS 10000000000UL
#define MAX_BYTES (1UL << 30)
#define LINE_BYTES 64
#define LINE_WORDS (LINE_BYTES / sizeof(size_t))
#define WARM_WALKS 3
#define MAX_TIMINGS 10000000L

static atomic_bool running = true;

static void on_signal(int)
{
	atomic_store_explicit(&running, false, memory_order_relaxed);
}

static void install_signals(void)
{
	// No SA_RESTART: A signal ends a sleep or a futex wait, so the loop sees
	// running at once.
	struct sigaction sa = {0};
	sa.sa_handler = on_signal;
	sigemptyset(&sa.sa_mask);
	sigaction(SIGINT, &sa, nullptr);
	sigaction(SIGTERM, &sa, nullptr);
}

static bool keep_going(void)
{
	return atomic_load_explicit(&running, memory_order_relaxed);
}

static void name_self(const char *name)
{
	prctl(PR_SET_NAME, name, 0, 0, 0);
}

// pin_to, saying whether the kernel took it.
static bool pinned_to(long cpu)
{
	cpu_set_t set;
	CPU_ZERO(&set);
	CPU_SET(cpu, &set);
	return sched_setaffinity(0, sizeof(set), &set) == 0;
}

static void dwell(long ms)
{
	struct timespec left = { ms / 1000, (ms % 1000) * 1000000L };
	while (keep_going() && clock_nanosleep(CLOCK_MONOTONIC, 0, &left, &left) == EINTR)
		;
}

static volatile unsigned long cpu_sink;
static volatile size_t mem_sink;

static size_t mem_chase(const size_t *buf, unsigned long steps)
{
	size_t idx = 0;
	for (unsigned long i = 0; i < steps; i++)
		idx = buf[idx];
	return idx;
}

// One random Hamiltonian cycle (Sattolo's) over n entries, each `stride`
// words from the last, so the chase is dependent and no prefetcher runs ahead
// of it.
static void build_cycle(size_t *buf, size_t n, size_t stride)
{
	for (size_t i = 0; i < n; i++)
		buf[i * stride] = i;
	unsigned long r = 0x243f6a8885a308d3UL;
	for (size_t i = n - 1; i > 0; i--) {
		r = r * 6364136223846793005UL + 1442695040888963407UL;
		size_t j = (size_t)((r >> 11) % i);
		size_t t = buf[i * stride];
		buf[i * stride] = buf[j * stride];
		buf[j * stride] = t;
	}
}

// A working set of `bytes` in whole 64-byte lines, each line's first word
// where the walk goes next: Every page of it written and its cycle built
// here, ahead of any clock. Null where there is no memory for it.
static size_t *working_set(unsigned long bytes, size_t *lines)
{
	*lines = bytes / LINE_BYTES;
	size_t *set = aligned_alloc(LINE_BYTES, *lines * LINE_BYTES);
	if (!set)
		return nullptr;
	memset(set, 0, *lines * LINE_BYTES);
	build_cycle(set, *lines, LINE_WORDS);
	return set;
}

// One walk of a working set: Every line of it once, read for the next and a
// word written in it, so the line is the walker's own and no other cache's
// copy of it stands.
static size_t walk(size_t *set, size_t lines)
{
	size_t at = 0;
	for (size_t i = 0; i < lines; i++) {
		size_t *line = &set[at * LINE_WORDS];
		line[1]++;
		at = line[0];
	}
	return at;
}

// Room for n timings, every page of it written here so none is first touched
// inside a timed stretch.
static int64_t *timings(size_t n)
{
	int64_t *v = malloc(n * sizeof(*v));
	if (v)
		memset(v, 0, n * sizeof(*v));
	return v;
}

// Each timing in microseconds, one a line.
static void print_us(const int64_t *ns, size_t n)
{
	for (size_t i = 0; i < n; i++)
		printf("%.3f\n", (double)ns[i] / 1000.0);
}

// Asleep to an absolute deadline, or until a signal ends the run.
static void sleep_until(uint64_t deadline)
{
	struct timespec dl = { (time_t)(deadline / NSEC_PER_SEC), (long)(deadline % NSEC_PER_SEC) };
	while (keep_going() && clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &dl, nullptr) == EINTR)
		;
}

// The next of a seeded run of stretches about `ns`, each from half of it to
// one and a half times it.
static uint64_t spread(unsigned long *r, uint64_t ns)
{
	*r = *r * 6364136223846793005UL + 1442695040888963407UL;
	return ns / 2 + (*r >> 11) % ns;
}

static int run_cold(long core, long dwell_ms, const unsigned long *sizes, int nsizes, const unsigned long *mem,
		    int nmem, long seconds)
{
	install_signals();
	name_self("prism-cold");
	if (!pinned_to(core)) {
		perror("load cold: cpu");
		return 1;
	}
	size_t *buf[MAX_SIZES] = {};
	size_t len[MAX_SIZES] = {};
	int failed = 0;
	for (int i = 0; i < nmem && !failed; i++) {
		len[i] = mem[i] / sizeof(size_t) < 2 ? 2 : mem[i] / sizeof(size_t);
		buf[i] = malloc(len[i] * sizeof(size_t));
		if (!buf[i]) {
			perror("load cold: a working set");
			failed = 1;
		} else {
			build_cycle(buf[i], len[i], 1);
		}
	}
	uint64_t end = now_ns() + (uint64_t)seconds * NSEC_PER_SEC;
	while (!failed && keep_going() && now_ns() < end) {
		for (int s = 0; s < nsizes && keep_going() && now_ns() < end; s++) {
			dwell(dwell_ms);
			cpu_sink = cpu_quantum(sizes[s]);
			cpu_sink = cpu_quantum(WARMUP_ITERS);
			cpu_sink = cpu_quantum(sizes[s]);
		}
		for (int s = 0; s < nmem && keep_going() && now_ns() < end; s++) {
			unsigned long steps = len[s] < MEM_STEP_CAP ? len[s] : MEM_STEP_CAP;
			dwell(dwell_ms);
			mem_sink = mem_chase(buf[s], steps);
			mem_sink = mem_chase(buf[s], steps);
		}
	}
	for (int i = 0; i < nmem; i++)
		free(buf[i]);
	return failed;
}

// A hog on the core, forever or in bursts with 200us asleep between them. It
// takes a signal's default, and it dies with its parent.
static pid_t start_hog(long core, bool bursts)
{
	pid_t parent = getpid();
	pid_t hog = fork();
	if (hog != 0)
		return hog;
	signal(SIGINT, SIG_DFL);
	signal(SIGTERM, SIG_DFL);
	prctl(PR_SET_PDEATHSIG, SIGKILL);
	if (getppid() != parent)
		_exit(0);
	name_self("prism-hog");
	pin_to((int)core);
	volatile unsigned long x = 1;
	struct timespec nap = { 0, 200000L };
	for (;;) {
		if (!bursts) {
			x = x * 6364136223846793005UL + 1442695040888963407UL;
			continue;
		}
		for (int i = 0; i < 50000; i++)
			x = x * 6364136223846793005UL + 1;
		nanosleep(&nap, nullptr);
	}
}

static void stop_hog(pid_t hog)
{
	if (hog <= 0)
		return;
	kill(hog, SIGKILL);
	while (waitpid(hog, nullptr, 0) < 0 && errno == EINTR)
		;
}

// Woken by its own timer every interval for the phase, each sleep to an
// absolute deadline.
static void local_phase(long interval_us, long phase_s)
{
	uint64_t end = now_ns() + (uint64_t)phase_s * NSEC_PER_SEC;
	while (keep_going()) {
		uint64_t deadline = now_ns() + (uint64_t)interval_us * 1000ULL;
		struct timespec dl = { (time_t)(deadline / NSEC_PER_SEC), (long)(deadline % NSEC_PER_SEC) };
		clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &dl, nullptr);
		if (now_ns() >= end)
			break;
	}
}

struct remote {
	long interval_us;
	uint64_t end_ns;
	atomic_int flag;
	atomic_bool stop;
};

static void *remote_waker(void *arg)
{
	struct remote *r = arg;
	struct timespec iv = { r->interval_us / 1000000L, (r->interval_us % 1000000L) * 1000L };
	while (!atomic_load(&r->stop) && keep_going()) {
		nanosleep(&iv, nullptr);
		atomic_store(&r->flag, 1);
		futex_op((int *)&r->flag, FUTEX_WAKE, 1);
		if (now_ns() >= r->end_ns)
			atomic_store(&r->stop, true);
	}
	// One wake past the stop, so a waiter already back on the futex sees it.
	atomic_store(&r->stop, true);
	atomic_store(&r->flag, 1);
	futex_op((int *)&r->flag, FUTEX_WAKE, 1);
	return nullptr;
}

// Woken by a futex from a waker pinned to another CPU every interval for the
// phase: The only wake that can land on an idle or shallow core from across
// CPUs.
static bool remote_phase(long core, long interval_us, long phase_s)
{
	struct remote r = { .interval_us = interval_us, .end_ns = now_ns() + (uint64_t)phase_s * NSEC_PER_SEC };
	cpu_set_t waker_cpu;
	CPU_ZERO(&waker_cpu);
	CPU_SET(core == 0 ? 1 : 0, &waker_cpu);
	pthread_attr_t attr;
	pthread_attr_init(&attr);
	pthread_attr_setaffinity_np(&attr, sizeof(waker_cpu), &waker_cpu);
	pthread_t waker;
	int made = pthread_create(&waker, &attr, remote_waker, &r);
	pthread_attr_destroy(&attr);
	if (made != 0) {
		errno = made;
		perror("load starve: the waker");
		return false;
	}
	while (!atomic_load(&r.stop) && keep_going()) {
		while (atomic_load(&r.flag) == 0 && !atomic_load(&r.stop) && keep_going())
			futex_op((int *)&r.flag, FUTEX_WAIT, 0);
		atomic_store(&r.flag, 0);
	}
	pthread_join(waker, nullptr);
	return true;
}

static int run_starve(long core, long seconds)
{
	install_signals();
	name_self("prism-starve");
	if (!pinned_to(core)) {
		perror("load starve: cpu");
		return 1;
	}
	static const struct {
		bool hog, remote;
		long interval_us;
	} phases[] = {
		{ false, false, 1000 }, { false, false, 20000 }, { true, false, 1000 }, { true, false, 20000 },
		{ false, true, 1000 },	{ false, true, 20000 },	 { true, true, 1000 },	{ true, true, 20000 },
	};
	long n = (long)(sizeof(phases) / sizeof(phases[0]));
	long each = seconds / n < 1 ? 1 : seconds / n;
	for (long i = 0; i < n && keep_going(); i++) {
		pid_t hog = phases[i].hog ? start_hog(core, phases[i].remote) : 0;
		if (hog < 0) {
			perror("load starve: the hog");
			return 1;
		}
		bool ran = true;
		if (phases[i].remote)
			ran = remote_phase(core, phases[i].interval_us, each);
		else
			local_phase(phases[i].interval_us, each);
		stop_hog(hog);
		if (!ran)
			return 1;
	}
	return 0;
}

struct storm_beat {
	long sleep_us, spin_us;
};

static void *storm_waker(void *arg)
{
	const struct storm_beat *b = arg;
	name_self("prism-wake");
	struct timespec nap = { b->sleep_us / 1000000L, (b->sleep_us % 1000000L) * 1000L };
	while (keep_going()) {
		clock_nanosleep(CLOCK_MONOTONIC, 0, &nap, nullptr);
		spin_ns((uint64_t)b->spin_us * 1000ULL);
	}
	return nullptr;
}

static void *storm_busy(void *)
{
	struct timespec nap = { 0, 200000L };
	while (keep_going()) {
		spin_ns(150000ULL);
		clock_nanosleep(CLOCK_MONOTONIC, 0, &nap, nullptr);
	}
	return nullptr;
}

// One waking thread pinned to `cpu`, SCHED_FIFO when `fifo` holds: 0, or the
// error pthread_create gave.
static int start_waker(pthread_t *t, int cpu, bool fifo, struct storm_beat *b)
{
	cpu_set_t one;
	CPU_ZERO(&one);
	CPU_SET(cpu, &one);
	pthread_attr_t attr;
	pthread_attr_init(&attr);
	pthread_attr_setaffinity_np(&attr, sizeof(one), &one);
	if (fifo) {
		struct sched_param sp = { .sched_priority = 50 };
		pthread_attr_setinheritsched(&attr, PTHREAD_EXPLICIT_SCHED);
		pthread_attr_setschedpolicy(&attr, SCHED_FIFO);
		pthread_attr_setschedparam(&attr, &sp);
	}
	int made = pthread_create(t, &attr, storm_waker, b);
	pthread_attr_destroy(&attr);
	return made;
}

static int run_storm(long seconds, long busy_per_cpu, long sleep_us, long spin_us)
{
	install_signals();
	name_self("prism-storm");
	cpu_set_t mine;
	if (sched_getaffinity(0, sizeof(mine), &mine) != 0) {
		perror("load storm: its CPUs");
		return 1;
	}
	long ncpu = CPU_COUNT(&mine);
	long nbusy = ncpu * busy_per_cpu;
	pthread_t *threads = calloc((size_t)(ncpu + nbusy), sizeof(*threads));
	if (!threads) {
		perror("load storm: its threads");
		return 1;
	}
	struct storm_beat beat = { sleep_us, spin_us };
	long made = 0;
	int failed = 0;
	bool fifo = true;
	for (int cpu = 0; cpu < CPU_SETSIZE && !failed; cpu++) {
		if (!CPU_ISSET(cpu, &mine))
			continue;
		int e = start_waker(&threads[made], cpu, fifo, &beat);
		if (e == EPERM && fifo) {
			fprintf(stderr, "load storm: no right to SCHED_FIFO, so its waking threads run SCHED_OTHER, a weaker storm\n");
			fifo = false;
			e = start_waker(&threads[made], cpu, fifo, &beat);
		}
		if (e != 0) {
			errno = e;
			perror("load storm: a waking thread");
			failed = 1;
		} else {
			made++;
		}
	}
	for (long i = 0; i < nbusy && !failed; i++) {
		int e = pthread_create(&threads[made], nullptr, storm_busy, nullptr);
		if (e != 0) {
			errno = e;
			perror("load storm: a busy thread");
			failed = 1;
		} else {
			made++;
		}
	}
	if (!failed)
		dwell(seconds * 1000);
	atomic_store_explicit(&running, false, memory_order_relaxed);
	for (long i = 0; i < made; i++)
		pthread_join(threads[i], nullptr);
	free(threads);
	return failed;
}

// The timer slack of carry and pulse is 1ns, as the probe's and the frame
// loop's are: A sleep ends where it was asked to, not within the 50us default
// slack of it.
static int run_carry(unsigned long bytes, long gap_us, long seconds)
{
	install_signals();
	name_self("prism-carry");
	prctl(PR_SET_TIMERSLACK, 1UL, 0, 0, 0);
	uint64_t gap = (uint64_t)gap_us * 1000ULL;
	// No gap is under half of G, so no run holds more passes than these.
	size_t cap = (size_t)((uint64_t)seconds * NSEC_PER_SEC / (gap / 2)) + 2;
	size_t lines = 0;
	size_t *set = working_set(bytes, &lines);
	int64_t *took = set ? timings(cap) : nullptr;
	if (!took) {
		perror("load carry: its memory");
		free(set);
		return 1;
	}
	unsigned long r = (unsigned long)getpid();
	size_t passes = 0;
	uint64_t now = now_ns();
	uint64_t end = now + (uint64_t)seconds * NSEC_PER_SEC;
	while (keep_going() && now < end && passes < cap) {
		uint64_t deadline = now + spread(&r, gap);
		sleep_until(deadline);
		if (!keep_going())
			break;
		mem_sink = walk(set, lines);
		now = now_ns();
		took[passes++] = (int64_t)(now - deadline);
	}
	print_us(took, passes);
	free(took);
	free(set);
	return 0;
}

enum distance { SIBLING, L3, FAR, DISTANCES };

static int distance_named(const char *s)
{
	static const char *const names[DISTANCES] = { "sibling", "l3", "far" };
	for (int d = 0; d < DISTANCES; d++)
		if (strcmp(s, names[d]) == 0)
			return d;
	return -1;
}

// The first line of a file the kernel writes, without its newline: False
// where it cannot be read.
static bool first_line(const char *path, char *line, size_t cap)
{
	FILE *f = fopen(path, "r");
	if (!f)
		return false;
	bool got = fgets(line, (int)cap, f) != nullptr;
	fclose(f);
	if (got)
		line[strcspn(line, "\n")] = '\0';
	return got;
}

// The CPUs a list of the kernel's names, as 0-2,6-8: False for one that is no
// such list.
static bool cpu_list(const char *s, cpu_set_t *set)
{
	CPU_ZERO(set);
	while (*s) {
		char *end = nullptr;
		long lo = strtol(s, &end, 10);
		if (end == s || lo < 0 || lo >= CPU_SETSIZE)
			return false;
		long hi = lo;
		if (*end == '-') {
			s = end + 1;
			hi = strtol(s, &end, 10);
			if (end == s || hi < lo || hi >= CPU_SETSIZE)
				return false;
		}
		for (long cpu = lo; cpu <= hi; cpu++)
			CPU_SET(cpu, set);
		if (*end != ',' && *end != '\0')
			return false;
		s = *end == ',' ? end + 1 : end;
	}
	return true;
}

// The CPUs that share `cpu`'s cache of `level`, its data cache where the
// level has two, itself among them: False where the kernel names it none.
static bool shares(int cpu, int level, cpu_set_t *with)
{
	for (int index = 0;; index++) {
		char path[96], line[4096];
		snprintf(path, sizeof(path), "/sys/devices/system/cpu/cpu%d/cache/index%d/level", cpu, index);
		if (!first_line(path, line, sizeof(line)))
			return false;
		if (atoi(line) != level)
			continue;
		snprintf(path, sizeof(path), "/sys/devices/system/cpu/cpu%d/cache/index%d/type", cpu, index);
		if (!first_line(path, line, sizeof(line)) || strcmp(line, "Instruction") == 0)
			continue;
		snprintf(path, sizeof(path), "/sys/devices/system/cpu/cpu%d/cache/index%d/shared_cpu_list", cpu, index);
		return first_line(path, line, sizeof(line)) && cpu_list(line, with);
	}
}

// The first CPU of `allowed` at each distance from `home`, -1 where it has
// none: A sibling shares its L1, an l3 its L3 and no L2, and a far one lies
// in another L3.
static void reach(int home, const cpu_set_t *allowed, int away[DISTANCES])
{
	cpu_set_t l1, l2, l3;
	bool has1 = shares(home, 1, &l1), has2 = shares(home, 2, &l2), has3 = shares(home, 3, &l3);
	for (int d = 0; d < DISTANCES; d++)
		away[d] = -1;
	for (int cpu = 0; cpu < CPU_SETSIZE; cpu++) {
		if (cpu == home || !CPU_ISSET(cpu, allowed))
			continue;
		enum distance d;
		if (has1 && CPU_ISSET(cpu, &l1))
			d = SIBLING;
		else if (has2 && CPU_ISSET(cpu, &l2))
			continue;
		else if (has3 && CPU_ISSET(cpu, &l3))
			d = L3;
		else if (has3)
			d = FAR;
		else
			continue;
		if (away[d] < 0)
			away[d] = cpu;
	}
}

static int run_hop(enum distance to, unsigned long bytes, long rounds)
{
	static const char *const lacks[DISTANCES] = {
		"are SMT siblings, so --to sibling",
		"share an L3 and nothing nearer, so --to l3",
		"lie in different L3s, so --to far",
	};
	install_signals();
	name_self("prism-hop");
	cpu_set_t mine;
	if (sched_getaffinity(0, sizeof(mine), &mine) != 0) {
		perror("load hop: its CPUs");
		return 1;
	}
	// The first CPU with every distance, so each --to sets out from the same
	// one, else the first with the one asked.
	int home = -1, away = -1;
	for (int every = 1; every >= 0 && home < 0; every--)
		for (int cpu = 0; cpu < CPU_SETSIZE && home < 0; cpu++) {
			int at[DISTANCES];
			if (!CPU_ISSET(cpu, &mine))
				continue;
			reach(cpu, &mine, at);
			if (at[to] >= 0 && (!every || (at[SIBLING] >= 0 && at[L3] >= 0 && at[FAR] >= 0))) {
				home = cpu;
				away = at[to];
			}
		}
	if (home < 0) {
		fprintf(stderr, "load hop: no two CPUs it may run on %s reads nothing here\n", lacks[to]);
		return 0;
	}
	size_t lines = 0;
	size_t *set = working_set(bytes, &lines);
	int64_t *cost = set ? timings((size_t)rounds) : nullptr;
	if (!cost) {
		perror("load hop: its memory");
		free(set);
		return 1;
	}
	size_t done = 0;
	bool moved = true;
	for (long i = 0; i < rounds && keep_going(); i++) {
		moved = pinned_to(home);
		if (!moved)
			break;
		for (int w = 0; w < WARM_WALKS; w++)
			mem_sink = walk(set, lines);
		uint64_t t0 = now_ns();
		mem_sink = walk(set, lines);
		uint64_t here = now_ns() - t0;
		moved = pinned_to(away);
		if (!moved)
			break;
		t0 = now_ns();
		mem_sink = walk(set, lines);
		cost[done++] = (int64_t)(now_ns() - t0) - (int64_t)here;
	}
	if (!moved)
		perror("load hop: cpu");
	print_us(cost, done);
	free(cost);
	free(set);
	return moved ? 0 : 1;
}

static int run_pulse(long core, long on_us, long off_us, long seconds)
{
	install_signals();
	name_self("prism-pulse");
	prctl(PR_SET_TIMERSLACK, 1UL, 0, 0, 0);
	if (!pinned_to(core)) {
		perror("load pulse: cpu");
		return 1;
	}
	uint64_t on = (uint64_t)on_us * 1000ULL, off = (uint64_t)off_us * 1000ULL;
	unsigned long r = (unsigned long)core;
	volatile unsigned long x = 0x9e3779b97f4a7c15UL;
	unsigned long long turns = 0;
	uint64_t now = now_ns();
	uint64_t end = now + (uint64_t)seconds * NSEC_PER_SEC;
	while (keep_going() && now < end) {
		uint64_t until = now + on < end ? now + on : end;
		while (keep_going() && now < until) {
			x = x * 6364136223846793005UL + 1442695040888963407UL;
			turns++;
			now = now_ns();
		}
		if (off && now < end) {
			uint64_t wake = now + spread(&r, off);
			sleep_until(wake < end ? wake : end);
			now = now_ns();
		}
	}
	printf("%llu\n", turns);
	return 0;
}

static int usage(void)
{
	fprintf(stderr, "usage: load cold --core C --dwell-ms D --sizes N,... --mem-sizes B,... --seconds S\n"
			"       load starve --core C --seconds S\n"
			"       load storm --seconds S [--busy-per-cpu B] [--sleep-us U] [--spin-us P]\n"
			"       load carry --mem B --gap-us G --seconds S\n"
			"       load hop --to sibling|l3|far --mem B --rounds N\n"
			"       load pulse --core C --on-us N --off-us M --seconds S\n");
	return 2;
}

static bool parse_long(const char *s, long lo, long hi, long *out)
{
	char *end = nullptr;
	errno = 0;
	long v = strtol(s, &end, 10);
	if (errno || !end || end == s || *end || v < lo || v > hi)
		return false;
	*out = v;
	return true;
}

// Comma-separated whole numbers, each from 1 to `hi`, at most MAX_SIZES.
static bool parse_sizes(const char *s, unsigned long hi, unsigned long *out, int *n)
{
	*n = 0;
	while (*s) {
		if (*n == MAX_SIZES || *s < '0' || *s > '9')
			return false;
		char *end = nullptr;
		errno = 0;
		unsigned long v = strtoul(s, &end, 10);
		if (errno || v == 0 || v > hi || (*end != ',' && *end != '\0'))
			return false;
		out[(*n)++] = v;
		s = *end == ',' ? end + 1 : end;
		if (*end == ',' && !*s)
			return false;
	}
	return *n > 0;
}

int main(int argc, char **argv)
{
	if (argc < 2)
		return usage();
	bool cold = strcmp(argv[1], "cold") == 0;
	bool starve = strcmp(argv[1], "starve") == 0;
	bool storm = strcmp(argv[1], "storm") == 0;
	bool carry = strcmp(argv[1], "carry") == 0;
	bool hop = strcmp(argv[1], "hop") == 0;
	bool pulse = strcmp(argv[1], "pulse") == 0;
	if (!cold && !starve && !storm && !carry && !hop && !pulse)
		return usage();
	long core = -1, dwell_ms = 0, seconds = 0, busy = 4, sleep_us = 100, spin_us = 10;
	long bytes = 0, gap_us = 0, rounds = 0, on_us = 0, off_us = -1;
	int to = -1;
	unsigned long sizes[MAX_SIZES], mem[MAX_SIZES];
	int nsizes = 0, nmem = 0;
	for (int i = 2; i < argc; i += 2) {
		const char *a = argv[i];
		if (i + 1 >= argc)
			return usage();
		const char *v = argv[i + 1];
		bool ok;
		if ((cold || starve || pulse) && strcmp(a, "--core") == 0)
			ok = parse_long(v, 0, CPU_SETSIZE - 1, &core);
		else if (!hop && strcmp(a, "--seconds") == 0)
			ok = parse_long(v, 1, 86400, &seconds);
		else if (cold && strcmp(a, "--dwell-ms") == 0)
			ok = parse_long(v, 1, 60000, &dwell_ms);
		else if (cold && strcmp(a, "--sizes") == 0)
			ok = parse_sizes(v, MAX_ITERS, sizes, &nsizes);
		else if (cold && strcmp(a, "--mem-sizes") == 0)
			ok = parse_sizes(v, MAX_BYTES, mem, &nmem);
		else if (storm && strcmp(a, "--busy-per-cpu") == 0)
			ok = parse_long(v, 1, 64, &busy);
		else if (storm && strcmp(a, "--sleep-us") == 0)
			ok = parse_long(v, 1, 1000000, &sleep_us);
		else if (storm && strcmp(a, "--spin-us") == 0)
			ok = parse_long(v, 0, 1000000, &spin_us);
		else if ((carry || hop) && strcmp(a, "--mem") == 0)
			ok = parse_long(v, 2 * LINE_BYTES, MAX_BYTES, &bytes);
		else if (carry && strcmp(a, "--gap-us") == 0)
			ok = parse_long(v, 1, 1000000, &gap_us);
		else if (hop && strcmp(a, "--to") == 0)
			ok = (to = distance_named(v)) >= 0;
		else if (hop && strcmp(a, "--rounds") == 0)
			ok = parse_long(v, 1, MAX_TIMINGS, &rounds);
		else if (pulse && strcmp(a, "--on-us") == 0)
			ok = parse_long(v, 1, 1000000, &on_us);
		else if (pulse && strcmp(a, "--off-us") == 0)
			ok = parse_long(v, 0, 1000000, &off_us);
		else
			ok = false;
		if (!ok)
			return usage();
	}
	if (hop)
		return to < 0 || bytes == 0 || rounds == 0 ? usage() : run_hop((enum distance)to, (unsigned long)bytes, rounds);
	if (seconds == 0)
		return usage();
	if (storm)
		return run_storm(seconds, busy, sleep_us, spin_us);
	// A gap is half of G at least, so these are the most passes S holds.
	if (carry)
		return bytes == 0 || gap_us == 0 || seconds * 2000000L / gap_us > MAX_TIMINGS ? usage() : run_carry((unsigned long)bytes, gap_us, seconds);
	if (core < 0)
		return usage();
	if (pulse)
		return on_us == 0 || off_us < 0 ? usage() : run_pulse(core, on_us, off_us, seconds);
	if (starve)
		return run_starve(core, seconds);
	if (dwell_ms == 0 || nsizes == 0 || nmem == 0)
		return usage();
	return run_cold(core, dwell_ms, sizes, nsizes, mem, nmem, seconds);
}
