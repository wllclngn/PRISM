// THE BENCHES' OWN PROCESSES, ONE BINARY WITH A MODE A PROCESS. PRISM BUILDS
// IT AND CARRIES THE BINARY, AS IT DOES probe.c, SO A BENCH FILE NAMES ITS
// PROCESSES AND RUNS NO SCRIPT.
//
//   burn [--startup C] --seconds S [--count | --late]
//       CPU WORK FOR S SECONDS, A UNIT AT A TIME. --count PRINTS THE UNITS DONE
//       ONCE IT ENDS: A LONG-RUNNER'S THROUGHPUT, ZERO WHEN IT STARVED. --late
//       PRINTS HOW FAR PAST ITS DEADLINE IT FIRST SAW THE CLOCK, IN
//       MICROSECONDS: A STORM TASK'S WAIT FOR THE CPU ACROSS ITS END, AND
//       NOTHING WHEN A SIGNAL ENDED IT FIRST.
//   bytes --cpu C --count N
//       ONE BYTE READ FROM /dev/urandom AND WRITTEN TO /dev/null, N TIMES,
//       PINNED TO CPU C: dd bs=1's TWO SYSCALLS A BYTE, A TASK THAT NEVER
//       SLEEPS. IT PRINTS NOTHING, AND ITS SPAWN-TO-EXIT TIME IS ITS READING.
//   frames [--startup C] --fps F --seconds S --units U
//       A FRAME LOOP ON AN ABSOLUTE CLOCK_MONOTONIC DEADLINE EVERY 1/F SECONDS,
//       U WORK UNITS A FRAME, FOR S SECONDS. EACH FRAME'S LATENESS IN
//       MICROSECONDS, ONE LINE A FRAME, PRINTED ONCE IT ENDS.
//   launch (--count N | --seconds S) -- PROGRAM [ARG...]
//       PROGRAM SPAWNED AND WAITED FOR, ONE AFTER ANOTHER, N TIMES OR FOR S
//       SECONDS. EACH LAUNCH'S SPAWN-TO-EXIT TIME IN MICROSECONDS, ONE LINE A
//       LAUNCH.
//   ipc --primitive pipe|socket|eventfd|sem --rounds N
//       ONE PARENT AND ONE CHILD PASSING A TOKEN BACK AND FORTH OVER THE
//       PRIMITIVE, N ROUND TRIPS. EACH ROUND TRIP IN MICROSECONDS. THE PAIR
//       NAMES ITSELF prism-ipc-pipe, prism-ipc-sock, prism-ipc-evfd OR
//       prism-ipc-sem.
//   fanout --children K --rounds N
//       ONE PARENT WAKING K CHILDREN OVER A PIPE EACH AND WAITING FOR ALL K TO
//       ANSWER, N ROUNDS. EACH ROUND IN MICROSECONDS. EVERY TASK OF IT NAMES
//       ITSELF prism-ipc-fan.
//   messaging --groups G --loops L [--threads]
//       RUSTY RUSSELL'S HACKBENCH AS perf bench sched messaging RUNS IT: G
//       GROUPS OF 20 RECEIVERS, EACH ON A SOCKETPAIR OF ITS OWN, AND 20 SENDERS,
//       EACH WRITING L 100-BYTE MESSAGES TO EVERY RECEIVER OF ITS GROUP IN TURN,
//       AS PROCESSES OR, WITH --threads, THREADS OF ONE. ITS WALL TIME IN
//       MICROSECONDS, ONE LINE, FROM THE ONE WAKE THAT STARTS EVERY WORKER TO
//       THE LAST ONE REAPED.
//
// --startup C IS AN APPLICATION'S START AHEAD OF burn OR frames: WORK UNITS
// UNTIL THE PROCESS HAS RUN C SECONDS OF CPU TIME, ITS EXEC INCLUDED. THE
// MODE'S CLOCK STARTS AFTER IT AND --count LEAVES ITS UNITS OUT. C IS CPU TIME,
// NOT WALL TIME, SO UNDER CONTENTION A START TAKES AS LONG AS THE SCHEDULER
// MAKES IT.
//
// A WORK UNIT IS ONE FNV-1a PASS OVER 4 KiB. TIMINGS SIT IN MEMORY UNTIL THE
// MODE ENDS, SO NO WRITE LANDS INSIDE A TIMED STRETCH. SIGINT AND SIGTERM END
// A MODE EARLY AND IT PRINTS WHAT IT HAS, BUT messaging HAS NOTHING UNTIL ITS
// LAST WORKER ENDS, SO A SIGNAL ENDS IT AT ONCE, ITS PROCESSES WITH IT. EVERY
// PROCESS NAMES ITSELF prism-*, SO A CAPTURE TELLS THEM APART.

#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <signal.h>
#include <spawn.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define NSEC_PER_SEC 1000000000LL
#define UNIT_BYTES 4096
#define MAX_ROUNDS 10000000L
#define MAX_CHILDREN 4096L
#define MSG_FDS 20
#define MSG_BYTES 100

extern char **environ;

static atomic_bool running = true;

static void on_signal(int)
{
	atomic_store_explicit(&running, false, memory_order_relaxed);
}

static void install_signals(void)
{
	// NO SA_RESTART: A SIGNAL ENDS A SLEEP SO THE LOOP SEES running AT ONCE.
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

static int64_t now_ns(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (int64_t)t.tv_sec * NSEC_PER_SEC + t.tv_nsec;
}

static int64_t cpu_ns(void)
{
	struct timespec t;
	clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t);
	return (int64_t)t.tv_sec * NSEC_PER_SEC + t.tv_nsec;
}

static void name_self(const char *name)
{
	prctl(PR_SET_NAME, name, 0, 0, 0);
}

static uint8_t unit_buf[UNIT_BYTES];
static uint64_t unit_state = 0xcbf29ce484222325ULL;

// EACH UNIT STARTS FROM THE LAST ONE'S HASH, SO NO PASS CAN BE FOLDED AWAY.
static void work_unit(void)
{
	uint64_t h = unit_state;
	for (size_t i = 0; i < UNIT_BYTES; i++) {
		h ^= unit_buf[i];
		h *= 0x100000001b3ULL;
	}
	unit_state = h;
}

static void print_values(const int64_t *v, size_t n)
{
	for (size_t i = 0; i < n; i++)
		printf("%lld\n", (long long)v[i]);
}

// THE BUFFER IS WRITTEN ONCE HERE SO NO PAGE IS FIRST TOUCHED INSIDE A TIMED
// STRETCH.
static int64_t *alloc_values(size_t n)
{
	int64_t *v = malloc(sizeof(int64_t) * (n ? n : 1));
	if (v)
		memset(v, 0, sizeof(int64_t) * (n ? n : 1));
	return v;
}

static void startup(double cpu_seconds)
{
	int64_t budget = (int64_t)(cpu_seconds * (double)NSEC_PER_SEC);
	while (keep_going() && cpu_ns() < budget)
		work_unit();
}

static int run_burn(double startup_s, double seconds, bool count, bool late)
{
	install_signals();
	name_self("prism-burn");
	startup(startup_s);
	int64_t end = now_ns() + (int64_t)(seconds * (double)NSEC_PER_SEC);
	uint64_t units = 0;
	int64_t now = now_ns();
	while (keep_going() && now < end) {
		work_unit();
		units++;
		now = now_ns();
	}
	if (count)
		printf("%llu\n", (unsigned long long)units);
	if (late && now >= end)
		printf("%lld\n", (long long)((now - end) / 1000));
	return 0;
}

static void sleep_until(int64_t deadline)
{
	struct timespec dl = {
		.tv_sec = deadline / NSEC_PER_SEC,
		.tv_nsec = deadline % NSEC_PER_SEC,
	};
	while (keep_going() && clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &dl, nullptr) == EINTR)
		;
}

// THE FRAME LOOP'S TIMER SLACK IS 1NS, AS THE PROBE'S IS: A FRAME'S LATENESS IS
// THE SCHEDULER'S, NOT THE 50US DEFAULT SLACK'S.
static int run_frames(double startup_s, long fps, double seconds, long units)
{
	install_signals();
	name_self("prism-frame");
	prctl(PR_SET_TIMERSLACK, 1UL, 0, 0, 0);
	int64_t period = NSEC_PER_SEC / fps;
	size_t cap = (size_t)(seconds * (double)fps) + 2;
	int64_t *late = alloc_values(cap);
	if (!late)
		return 1;
	startup(startup_s);
	size_t n = 0;
	int64_t now = now_ns();
	int64_t end = now + (int64_t)(seconds * (double)NSEC_PER_SEC);
	int64_t next = now + period;
	while (keep_going() && now_ns() < end && n < cap) {
		sleep_until(next);
		if (!keep_going())
			break;
		int64_t woke = now_ns();
		late[n++] = woke > next ? (woke - next) / 1000 : 0;
		for (long u = 0; u < units; u++)
			work_unit();
		next += period;
	}
	print_values(late, n);
	return 0;
}

static int run_launch(long count, double seconds, char **argv)
{
	install_signals();
	name_self("prism-launch");
	posix_spawn_file_actions_t fa;
	posix_spawn_file_actions_init(&fa);
	posix_spawn_file_actions_addopen(&fa, STDOUT_FILENO, "/dev/null", O_WRONLY, 0);
	posix_spawn_file_actions_adddup2(&fa, STDOUT_FILENO, STDERR_FILENO);
	size_t cap = count > 0 ? (size_t)count : 4096;
	int64_t *lat = alloc_values(cap);
	if (!lat)
		return 1;
	size_t n = 0;
	int64_t end = count > 0 ? 0 : now_ns() + (int64_t)(seconds * (double)NSEC_PER_SEC);
	while (keep_going()) {
		if (count > 0 ? n >= (size_t)count : now_ns() >= end)
			break;
		if (n == cap) {
			int64_t *grown = realloc(lat, sizeof(int64_t) * cap * 2);
			if (!grown)
				break;
			lat = grown;
			cap *= 2;
		}
		int64_t t0 = now_ns();
		pid_t pid;
		int err = posix_spawn(&pid, argv[0], &fa, nullptr, argv, environ);
		if (err) {
			fprintf(stderr, "work launch: %s: %s\n", argv[0], strerror(err));
			return 1;
		}
		int status;
		while (waitpid(pid, &status, 0) < 0 && errno == EINTR)
			;
		lat[n++] = (now_ns() - t0) / 1000;
	}
	posix_spawn_file_actions_destroy(&fa);
	print_values(lat, n);
	return 0;
}

// ONE DIRECTION OF A PAIR: A WAKE SENDS ONE TOKEN AND A WAIT TAKES ONE.
enum prim { PIPE, SOCKET, EVENTFD, SEM };

struct chan {
	enum prim prim;
	int rd, wr;
	sem_t *sem;
};

static bool chan_open(struct chan *c, enum prim prim, sem_t *sem)
{
	c->prim = prim;
	c->sem = sem;
	int fds[2];
	switch (prim) {
	case PIPE:
		if (pipe(fds))
			return false;
		c->rd = fds[0];
		c->wr = fds[1];
		return true;
	case EVENTFD:
		c->rd = c->wr = eventfd(0, 0);
		return c->rd >= 0;
	case SEM:
		return sem_init(sem, 1, 0) == 0;
	case SOCKET:
		break;
	}
	return false;
}

static bool full_io(int fd, void *buf, size_t len, bool reading)
{
	for (;;) {
		ssize_t r = reading ? read(fd, buf, len) : write(fd, buf, len);
		if (r == (ssize_t)len)
			return true;
		if (r < 0 && errno == EINTR)
			continue;
		return false;
	}
}

static bool chan_wake(struct chan *c)
{
	uint64_t one = 1;
	char token = 'x';
	switch (c->prim) {
	case EVENTFD:
		return full_io(c->wr, &one, sizeof(one), false);
	case SEM:
		return sem_post(c->sem) == 0;
	case PIPE:
	case SOCKET:
		break;
	}
	return full_io(c->wr, &token, 1, false);
}

static bool chan_wait(struct chan *c)
{
	uint64_t value;
	char token;
	switch (c->prim) {
	case EVENTFD:
		return full_io(c->rd, &value, sizeof(value), true);
	case SEM:
		while (sem_wait(c->sem) != 0)
			if (errno != EINTR)
				return false;
		return true;
	case PIPE:
	case SOCKET:
		break;
	}
	return full_io(c->rd, &token, 1, true);
}

static bool parse_prim(const char *s, enum prim *out)
{
	static const char *names[] = {"pipe", "socket", "eventfd", "sem"};
	static const enum prim prims[] = {PIPE, SOCKET, EVENTFD, SEM};
	for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++)
		if (strcmp(s, names[i]) == 0) {
			*out = prims[i];
			return true;
		}
	return false;
}

// EACH PRIMITIVE'S PAIR HAS A NAME OF ITS OWN UNDER prism-ipc, IN THE 15 BYTES
// A TASK'S NAME HOLDS, SO A CAPTURE OF EVERY PAIR TELLS EACH ONE APART.
static const char *prim_comm(enum prim prim)
{
	switch (prim) {
	case PIPE:
		return "prism-ipc-pipe";
	case SOCKET:
		return "prism-ipc-sock";
	case EVENTFD:
		return "prism-ipc-evfd";
	case SEM:
		return "prism-ipc-sem";
	}
	return "prism-ipc";
}

// THE CHILD ENDS WITH ITS PARENT, SO A STOPPED PAIR LEAVES NOTHING WAITING.
static void child_of_parent(pid_t parent)
{
	prctl(PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0);
	if (getppid() != parent)
		_exit(1);
}

static int run_ipc(enum prim prim, long rounds)
{
	install_signals();
	name_self(prim_comm(prim));
	struct chan down = {0}, up = {0};
	sem_t *sems = nullptr;
	if (prim == SEM) {
		sems = mmap(nullptr, 2 * sizeof(sem_t), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
		if (sems == MAP_FAILED)
			return 1;
	}
	if (prim == SOCKET) {
		int sv[2];
		if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv))
			return 1;
		down = (struct chan){.prim = SOCKET, .rd = sv[1], .wr = sv[0]};
		up = (struct chan){.prim = SOCKET, .rd = sv[0], .wr = sv[1]};
	} else if (!chan_open(&down, prim, sems ? &sems[0] : nullptr) ||
		   !chan_open(&up, prim, sems ? &sems[1] : nullptr)) {
		return 1;
	}
	int64_t *lat = alloc_values((size_t)rounds);
	if (!lat)
		return 1;
	pid_t parent = getpid();
	pid_t pid = fork();
	if (pid < 0)
		return 1;
	if (pid == 0) {
		child_of_parent(parent);
		// THE CHILD NAMES ITSELF THE NAME IT INHERITS: montauk RECORDS EVERY
		// RENAME, SO ITS RENAMES HOLD BOTH SIDES OF THE PAIR.
		name_self(prim_comm(prim));
		for (long i = 0; i < rounds; i++)
			if (!chan_wait(&down) || !chan_wake(&up))
				_exit(1);
		_exit(0);
	}
	size_t n = 0;
	for (long i = 0; i < rounds && keep_going(); i++) {
		int64_t t0 = now_ns();
		if (!chan_wake(&down) || !chan_wait(&up))
			break;
		lat[n++] = (now_ns() - t0) / 1000;
	}
	if (n < (size_t)rounds)
		kill(pid, SIGKILL);
	int status;
	while (waitpid(pid, &status, 0) < 0 && errno == EINTR)
		;
	print_values(lat, n);
	return n == (size_t)rounds ? 0 : 1;
}

static int run_fanout(long children, long rounds)
{
	install_signals();
	name_self("prism-ipc-fan");
	int (*down)[2] = calloc((size_t)children, sizeof(*down));
	int (*up)[2] = calloc((size_t)children, sizeof(*up));
	pid_t *kids = calloc((size_t)children, sizeof(*kids));
	int64_t *lat = alloc_values((size_t)rounds);
	if (!down || !up || !kids || !lat)
		return 1;
	for (long k = 0; k < children; k++)
		if (pipe(down[k]) || pipe(up[k]))
			return 1;
	pid_t parent = getpid();
	long started = 0;
	for (; started < children; started++) {
		pid_t pid = fork();
		if (pid < 0)
			break;
		if (pid == 0) {
			child_of_parent(parent);
			name_self("prism-ipc-fan");
			long k = started;
			for (long j = 0; j < children; j++) {
				close(down[j][1]);
				close(up[j][0]);
				if (j != k) {
					close(down[j][0]);
					close(up[j][1]);
				}
			}
			char token;
			for (long i = 0; i < rounds; i++)
				if (!full_io(down[k][0], &token, 1, true) || !full_io(up[k][1], &token, 1, false))
					_exit(1);
			_exit(0);
		}
		kids[started] = pid;
	}
	for (long k = 0; k < children; k++) {
		close(down[k][0]);
		close(up[k][1]);
	}
	size_t n = 0;
	char token = 'x';
	bool whole = started == children;
	for (long i = 0; whole && i < rounds && keep_going(); i++) {
		int64_t t0 = now_ns();
		for (long k = 0; whole && k < children; k++)
			whole = full_io(down[k][1], &token, 1, false);
		for (long k = 0; whole && k < children; k++)
			whole = full_io(up[k][0], &token, 1, true);
		if (whole)
			lat[n++] = (now_ns() - t0) / 1000;
	}
	for (long k = 0; k < started; k++) {
		if (n < (size_t)rounds)
			kill(kids[k], SIGKILL);
		int status;
		while (waitpid(kids[k], &status, 0) < 0 && errno == EINTR)
			;
	}
	print_values(lat, n);
	return n == (size_t)rounds ? 0 : 1;
}

// A RECEIVER READS ITS OWN SOCKETPAIR, AND EVERY SENDER OF A GROUP HOLDS THE
// WRITE END OF EACH OF ITS GROUP'S PAIRS.
struct msg_receiver {
	int fds[2];
	long packets;
};

struct msg_sender {
	int out[MSG_FDS];
};

union msg_worker {
	pthread_t thread;
	pid_t pid;
};

static int msg_ready_out = -1, msg_wake_in = -1;
static long msg_loops;
static bool msg_threads;

[[noreturn]] static void msg_fail(const char *what)
{
	fprintf(stderr, "work messaging: %s: %s\n", what, strerror(errno));
	_exit(1);
}

// ONE MESSAGE WHOLE, OVER AS MANY CALLS AS THE SOCKET TAKES.
static void msg_move(int fd, char *data, bool reading)
{
	size_t done = 0;
	while (done < MSG_BYTES) {
		ssize_t n = reading ? read(fd, data + done, MSG_BYTES - done) : write(fd, data + done, MSG_BYTES - done);
		if (n > 0) {
			done += (size_t)n;
		} else if (n == 0) {
			fprintf(stderr, "work messaging: a receiver's socket closed mid-run\n");
			_exit(1);
		} else if (errno != EINTR) {
			msg_fail(reading ? "read" : "write");
		}
	}
}

// A WORKER SAYS IT IS READY, THEN WAITS FOR THE ONE BYTE THAT STARTS THEM ALL.
// NO ONE READS THE BYTE, SO EVERY WORKER'S POLL SEES IT.
static void msg_ready(void)
{
	char ready = 'R';
	if (!full_io(msg_ready_out, &ready, 1, false))
		msg_fail("ready");
	struct pollfd wake = {.fd = msg_wake_in, .events = POLLIN};
	while (poll(&wake, 1, -1) < 0)
		if (errno != EINTR)
			msg_fail("poll");
}

static void *msg_receive(void *arg)
{
	struct msg_receiver *r = arg;
	if (!msg_threads)
		close(r->fds[1]);
	msg_ready();
	char data[MSG_BYTES];
	for (long i = 0; i < r->packets; i++)
		msg_move(r->fds[0], data, true);
	return nullptr;
}

static void *msg_send(void *arg)
{
	struct msg_sender *s = arg;
	msg_ready();
	char data[MSG_BYTES];
	memset(data, 'S', sizeof(data));
	for (long i = 0; i < msg_loops; i++)
		for (int j = 0; j < MSG_FDS; j++)
			msg_move(s->out[j], data, false);
	return nullptr;
}

// A THREAD TAKES THE LEAST STACK A THREAD CAN HAVE, AS perf's DO. A PROCESS
// ENDS WITH ITS PARENT, SO A STORM THAT FAILS OR IS STOPPED LEAVES NOTHING
// WAITING.
static bool msg_start(union msg_worker *w, void *(*fn)(void *), void *arg, pid_t parent)
{
	if (msg_threads) {
		pthread_attr_t attr;
		int err = pthread_attr_init(&attr);
		if (err) {
			errno = err;
			return false;
		}
		err = pthread_attr_setstacksize(&attr, (size_t)PTHREAD_STACK_MIN);
		if (!err)
			err = pthread_create(&w->thread, &attr, fn, arg);
		pthread_attr_destroy(&attr);
		errno = err;
		return err == 0;
	}
	w->pid = fork();
	if (w->pid < 0)
		return false;
	if (w->pid == 0) {
		child_of_parent(parent);
		fn(arg);
		_exit(0);
	}
	return true;
}

// ONE GROUP: ITS RECEIVERS, EACH ON A SOCKETPAIR OF ITS OWN, THEN ITS SENDERS.
// A PROCESS KEEPS ONLY THE ENDS IT USES; THREADS SHARE ONE FILE TABLE, SO THEY
// KEEP EVERY END.
static bool msg_group(union msg_worker *w, struct msg_receiver *rx, struct msg_sender *tx, pid_t parent)
{
	for (int i = 0; i < MSG_FDS; i++) {
		if (socketpair(AF_UNIX, SOCK_STREAM, 0, rx[i].fds))
			return false;
		rx[i].packets = MSG_FDS * msg_loops;
		if (!msg_start(&w[i], msg_receive, &rx[i], parent))
			return false;
		tx->out[i] = rx[i].fds[1];
		if (!msg_threads)
			close(rx[i].fds[0]);
	}
	for (int i = 0; i < MSG_FDS; i++)
		if (!msg_start(&w[MSG_FDS + i], msg_send, tx, parent))
			return false;
	if (!msg_threads)
		for (int i = 0; i < MSG_FDS; i++)
			close(tx->out[i]);
	return true;
}

// A STORM OF THREADS HOLDS EVERY SOCKET IN ONE FILE TABLE: THE SOFT LIMIT RISES
// TO WHAT IT NEEDS, AS FAR AS THE HARD ONE LETS IT.
static bool msg_files(long need)
{
	struct rlimit lim;
	if (getrlimit(RLIMIT_NOFILE, &lim))
		msg_fail("the open-file limit");
	if (lim.rlim_cur == RLIM_INFINITY || lim.rlim_cur >= (rlim_t)need)
		return true;
	if (lim.rlim_max != RLIM_INFINITY && lim.rlim_max < (rlim_t)need) {
		fprintf(stderr, "work messaging: the storm holds %ld files at once, past the hard limit of %llu\n", need,
			(unsigned long long)lim.rlim_max);
		return false;
	}
	lim.rlim_cur = (rlim_t)need;
	if (setrlimit(RLIMIT_NOFILE, &lim))
		msg_fail("the open-file limit");
	return true;
}

static int run_bytes(long cpu, long count)
{
	install_signals();
	name_self("prism-bytes");
	cpu_set_t set;
	CPU_ZERO(&set);
	CPU_SET((int)cpu, &set);
	if (sched_setaffinity(0, sizeof(set), &set)) {
		perror("work bytes: cpu");
		return 1;
	}
	int in = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
	int out = open("/dev/null", O_WRONLY | O_CLOEXEC);
	if (in < 0 || out < 0) {
		perror("work bytes: open");
		return 1;
	}
	unsigned char byte;
	for (long i = 0; i < count && keep_going(); i++)
		if (!full_io(in, &byte, 1, true) || !full_io(out, &byte, 1, false)) {
			perror("work bytes");
			return 1;
		}
	return 0;
}

static int run_messaging(long groups, long loops, bool threads)
{
	name_self("prism-messaging");
	msg_loops = loops;
	msg_threads = threads;
	long workers = groups * 2 * MSG_FDS;
	if (threads && !msg_files(workers + 16))
		return 1;
	union msg_worker *w = calloc((size_t)workers, sizeof(*w));
	struct msg_receiver *rx = calloc((size_t)(groups * MSG_FDS), sizeof(*rx));
	struct msg_sender *tx = calloc((size_t)groups, sizeof(*tx));
	int ready[2], wake[2];
	if (!w || !rx || !tx || socketpair(AF_UNIX, SOCK_STREAM, 0, ready) || socketpair(AF_UNIX, SOCK_STREAM, 0, wake))
		msg_fail("the storm's setup");
	msg_ready_out = ready[1];
	msg_wake_in = wake[0];
	pid_t parent = getpid();
	for (long g = 0; g < groups; g++)
		if (!msg_group(&w[g * 2 * MSG_FDS], &rx[g * MSG_FDS], &tx[g], parent))
			msg_fail("a group's workers");
	char said[256];
	for (long got = 0; got < workers;) {
		size_t want = (size_t)(workers - got) < sizeof(said) ? (size_t)(workers - got) : sizeof(said);
		ssize_t n = read(ready[0], said, want);
		if (n > 0)
			got += n;
		else if (n == 0 || errno != EINTR)
			msg_fail("the workers' ready");
	}
	// THE CLOCK RUNS FROM THE WAKE TO THE LAST WORKER REAPED, AS perf's DOES,
	// ON CLOCK_MONOTONIC IN PLACE OF ITS WALL CLOCK.
	int64_t start = now_ns();
	char go = 'G';
	if (!full_io(wake[1], &go, 1, false))
		msg_fail("the wake");
	for (long i = 0; i < workers; i++) {
		if (threads) {
			pthread_join(w[i].thread, nullptr);
			continue;
		}
		int status;
		pid_t pid;
		while ((pid = wait(&status)) < 0 && errno == EINTR)
			;
		if (pid < 0)
			msg_fail("a worker's end");
		if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
			fprintf(stderr, "work messaging: a worker failed, so the storm ends here\n");
			return 1;
		}
	}
	int64_t elapsed = now_ns() - start;
	printf("%lld\n", (long long)(elapsed / 1000));
	return 0;
}

static int usage(void)
{
	fprintf(stderr,
		"usage: work burn [--startup C] --seconds S [--count | --late]\n"
		"       work bytes --cpu C --count N\n"
		"       work frames [--startup C] --fps F --seconds S --units U\n"
		"       work launch (--count N | --seconds S) -- PROGRAM [ARG...]\n"
		"       work ipc --primitive pipe|socket|eventfd|sem --rounds N\n"
		"       work fanout --children K --rounds N\n"
		"       work messaging --groups G --loops L [--threads]\n");
	return 2;
}

static bool parse_long(const char *s, long lo, long hi, long *out)
{
	char *end = nullptr;
	errno = 0;
	long v = strtol(s, &end, 10);
	if (errno || !end || *end || v < lo || v > hi)
		return false;
	*out = v;
	return true;
}

static bool parse_seconds(const char *s, double *out)
{
	char *end = nullptr;
	errno = 0;
	double v = strtod(s, &end);
	if (errno || !end || *end || !(v > 0.0) || v > 86400.0)
		return false;
	*out = v;
	return true;
}

int main(int argc, char **argv)
{
	if (argc < 2)
		return usage();
	memset(unit_buf, 'x', sizeof(unit_buf));
	const char *mode = argv[1];
	long count = 0, fps = 0, units = -1, rounds = 0, children = 0, groups = 0, loops = 0, cpu = -1;
	double seconds = 0.0, startup_s = 0.0;
	bool counting = false, late = false, threads = false;
	enum prim prim = PIPE;
	bool have_prim = false;
	char **program = nullptr;
	for (int i = 2; i < argc; i++) {
		const char *a = argv[i];
		bool more = i + 1 < argc;
		if (strcmp(a, "--") == 0) {
			program = &argv[i + 1];
			break;
		} else if (strcmp(a, "--seconds") == 0 && more) {
			if (!parse_seconds(argv[++i], &seconds))
				return usage();
		} else if (strcmp(a, "--startup") == 0 && more) {
			if (!parse_seconds(argv[++i], &startup_s))
				return usage();
		} else if (strcmp(a, "--count") == 0 && strcmp(mode, "burn") == 0) {
			counting = true;
		} else if (strcmp(a, "--late") == 0 && strcmp(mode, "burn") == 0) {
			late = true;
		} else if (strcmp(a, "--cpu") == 0 && more && strcmp(mode, "bytes") == 0) {
			if (!parse_long(argv[++i], 0, CPU_SETSIZE - 1, &cpu))
				return usage();
		} else if (strcmp(a, "--count") == 0 && more) {
			if (!parse_long(argv[++i], 1, MAX_ROUNDS, &count))
				return usage();
		} else if (strcmp(a, "--fps") == 0 && more) {
			if (!parse_long(argv[++i], 1, 10000, &fps))
				return usage();
		} else if (strcmp(a, "--units") == 0 && more) {
			if (!parse_long(argv[++i], 0, 1000000, &units))
				return usage();
		} else if (strcmp(a, "--rounds") == 0 && more) {
			if (!parse_long(argv[++i], 1, MAX_ROUNDS, &rounds))
				return usage();
		} else if (strcmp(a, "--children") == 0 && more) {
			if (!parse_long(argv[++i], 1, MAX_CHILDREN, &children))
				return usage();
		} else if (strcmp(a, "--primitive") == 0 && more) {
			if (!parse_prim(argv[++i], &prim))
				return usage();
			have_prim = true;
		} else if (strcmp(a, "--groups") == 0 && more) {
			if (!parse_long(argv[++i], 1, MAX_CHILDREN / (2 * MSG_FDS), &groups))
				return usage();
		} else if (strcmp(a, "--loops") == 0 && more) {
			if (!parse_long(argv[++i], 1, MAX_ROUNDS, &loops))
				return usage();
		} else if (strcmp(a, "--threads") == 0) {
			threads = true;
		} else {
			return usage();
		}
	}
	if (strcmp(mode, "burn") == 0 && seconds > 0.0 && !(counting && late) && !program)
		return run_burn(startup_s, seconds, counting, late);
	if (strcmp(mode, "frames") == 0 && fps > 0 && seconds > 0.0 && units >= 0 && !program)
		return run_frames(startup_s, fps, seconds, units);
	if (startup_s > 0.0)
		return usage();
	if (strcmp(mode, "launch") == 0 && (count > 0) != (seconds > 0.0) && program && program[0])
		return run_launch(count, seconds, program);
	if (strcmp(mode, "ipc") == 0 && have_prim && rounds > 0 && !program)
		return run_ipc(prim, rounds);
	if (strcmp(mode, "fanout") == 0 && children > 0 && rounds > 0 && !program)
		return run_fanout(children, rounds);
	if (strcmp(mode, "messaging") == 0 && groups > 0 && loops > 0 && !program)
		return run_messaging(groups, loops, threads);
	if (strcmp(mode, "bytes") == 0 && cpu >= 0 && count > 0 && !program)
		return run_bytes(cpu, count);
	return usage();
}
