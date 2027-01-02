// vmm-init: PID 1 of every guest a ticket boots.
//
// Static: the guest has no shell and no loader beyond the libraries bundled for
// veristat, montauk and the scheduler. One fixed sequence per boot,
// parameterised by the vmm.* kernel cmdline keys, /etc/vmm/sched.conf and
// /etc/vmm/montauk.conf:
// verify the scheduler's BPF objects, attach it, drive the load phases under
// it, detach it, ship every result to the host and power off.
//
// Four phases more run only where vmm.phases names them, each a CPU hotplug
// beside a scheduler: narrow takes the upper half of the CPUs offline ahead
// of the attach, offline takes one down and back under load, flap takes one
// down and back over and over while the detach runs, and widen brings every
// CPU back once the detach has ended.
//
// Two more run only where vmm.phases names them, each in the detach's place:
// stall has the kernel's own watchdog put the scheduler out, and sysrq has
// SysRq-S do it, at once or vmm.sysrq_after ms after the attach.
// vmm.attach_hold holds the thread that loads the scheduler still for that
// many seconds.
//
// One more runs only where vmm.phases names it: bench, after the attach, in the
// load phases' place. PRISM's own binary in the image runs the cells of the
// bench file the image carries under whatever scheduler stands, and every file
// of the pass it kept leaves by its path under bench/.
//
// Results leave on ttyS1 (raw mode), byte exact:
//   @@KV <key>=<value>\n
//   @@FILE <name> <nbytes> <full|tail>\n<nbytes raw bytes>\n
//   @@END\n
// Each phase's records leave as it completes, so a guest that hangs later has
// already delivered everything before the hang.
//
// As PID 1 it inherits every orphan: one reaper collects all children and keeps
// the exit status of the ones being waited on. Every wait is bounded.

#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <sched.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/ptrace.h>
#include <sys/reboot.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#define RESULTS_TTY   "/dev/ttyS1"
#define RESULTS_PORT  "vmm.results"
// A virtio port write is queued, not waited on (port_fops_write forces
// nonblock), and no tty ioctl reports its queue; the host has the bytes once
// qemu services the kick, well inside this.
#define VIRTIO_SETTLE_MS    1000
#define CAPTURE_PORT  "vmm.capture"
#define SCHED_CONF    "/etc/vmm/sched.conf"
#define PRESETS       "/etc/vmm/presets"
#define MODULES_ORDER "/etc/vmm/modules.order"
#define MODULES_DIR   "/lib/modules/vmm"
#define VERISTAT      "/bin/veristat"
// montauk as the image gives it, one key and its value a line: each `word` a
// word of its command line, the program first, each `streamed` a word it takes
// only where its capture has a port to leave by, and `attached` what it logs
// once its BPF programs are loaded and attached.
#define MONTAUK_CONF  "/etc/vmm/montauk.conf"
#define SCRATCH       "/scratch"
#define WORK          "/tmp/vmm"
#define PROM_DIR      "/tmp/montauk-prom"
#define CAP_PROM       (32 * MIB)
// bench: PRISM's binary, the bench file and the words PRISM is started with
// after it, one a line, the folder its pass is kept in, and the ports its
// draws' captures leave by, the first draw's vmm.draw.0.
#define PRISM         "/bin/prism"
#define BENCH_FILE    "/etc/vmm/bench.toml"
#define BENCH_WORDS   "/etc/vmm/bench.words"
#define BENCH_DIR     WORK "/bench"
#define BENCH_TREE    "bench"
#define DRAW_PORT     "vmm.draw."
#define MAX_DRAWS     64
#define MAX_BENCH_WORDS 64
#define CAP_BENCH      (64 * MIB)
#define SCX           "/sys/kernel/sched_ext"

#define MIB (1024L * 1024L)
#define CAP_VERISTAT_V (16 * MIB)
#define CAP_SCHED_LOG  (8 * MIB)
#define CAP_PHASE_LOG  (1 * MIB)
#define CAP_KMSG       (8 * MIB)
#define CAP_OTHER      (16 * MIB)
#define KMSG_KEEP      (64 * MIB)

#define POLL_MS             100
#define ATTACH_MS           30000
#define DETACH_EXIT_MS      15000
#define DETACH_STATE_MS     10000
#define WORKLOAD_GRACE_MS   15000
#define VERISTAT_MS         600000
#define MONTAUK_READY_MS    15000
#define MONTAUK_STOP_MS     30000
#define KILL_REAP_MS        5000
#define VDA_WAIT_MS         5000
#define DRAIN_MS            30000
// The host reaps a guest that is silent on every port for stall_s (at least
// twice this), so every long wait says it is still alive on the console.
#define HEARTBEAT_MS        30000
// How long a batch of hotplug writes is waited for before the kernel is taken
// to hold its writer for good.
#define HOTPLUG_MS          60000
// offline: Into its load before the CPU goes down, the least it stays down,
// which is longer than a scheduler's 10 s watchdog waits on a task that never
// runs, how long the load goes on once it is back, and how long a scheduler
// that restarts on a hotplug has to read enabled again.
#define OFFLINE_LEAD_MS     2000
#define OFFLINE_MIN_S       12
#define OFFLINE_TAIL_MS     3000
#define OFFLINE_SETTLE_MS   10000
// flap: How long the flapper runs ahead of the detach.
#define FLAP_LEAD_MS        500
// stall: The longest the kernel is waited on. It looks for a task that does not
// run twice in a scheduler's timeout and takes no timeout past 30 s, so the
// last of them is seen by 45.
#define STALL_MS            60000
// bench: The longest a pass is waited for. The host's own bound on the cell
// ends a longer one.
#define BENCH_MS            86400000L
#define FLAP_TALLY    WORK "/flap.tally"
#define CPU_SYS       "/sys/devices/system/cpu"
#define RT_RUNTIME    "/proc/sys/kernel/sched_rt_runtime_us"
#define EXT_SERVER    "/sys/kernel/debug/sched/ext_server"
#define SYSRQ         "/proc/sysrq-trigger"
#ifndef SCHED_EXT
#define SCHED_EXT     7
#endif


#define MAX_ARGS    64
#define MAX_OBJS    32
#define MAX_PRESETS 16
#define MAX_CHILDREN 128

// In the order they run.
enum { P_VERISTAT, P_NARROW, P_ATTACH, P_BENCH, P_STRAND, P_IOFLOOD, P_IDLEPING, P_LOCKBLOCK,
       P_AFFINITY, P_MIXED, P_OFFLINE, P_STALL, P_SYSRQ, P_FLAP, P_DETACH, P_WIDEN, P_COUNT };
static const char *const PHASE[P_COUNT] = {
    "veristat", "narrow", "attach", "bench", "strand", "ioflood", "idleping", "lockblock",
    "affinity", "mixed", "offline", "stall", "sysrq", "flap", "detach", "widen"};

// The hotplug phases, those that end the scheduler in the detach's place and a
// bench's run only where they are named, and leave no record where they are
// not.
static int named_only(int p) {
    return p == P_NARROW || p == P_BENCH || p == P_OFFLINE || p == P_STALL || p == P_SYSRQ ||
           p == P_FLAP || p == P_WIDEN;
}

// One per load phase from strand to affinity; mixed runs every one at once.
#define NWORK 5
static const char *const WORKLOAD[NWORK] = {
    "/bin/pand-strand-load", "/bin/pand-io-flood", "/bin/pand-idle-ping",
    "/bin/pand-lock-block", "/bin/pand-affinity-churn"};

// The scratch disk's file system, which vmm.scratch names where it is not
// ext4, and the drivers the init needs before it can mount the disk: That
// file system's the last of them.
static char g_scratch_fs[32] = "ext4";
static const char *const SCRATCH_MODULES[] = {"virtio_pci", "virtio_blk", g_scratch_fs};

struct child {
    pid_t pid;
    int done;
    int status;
};

static struct child g_child[MAX_CHILDREN];
static int g_nchild;

static int g_res = -1;
static int g_res_virtio;
static char g_res_path[300] = RESULTS_TTY;
static int g_kmsg = -1;
static long g_kmsg_bytes;
static char g_cmdline[8192];
static char g_cell[256] = "unknown";
static char g_trace[256] = "pand-";
static long g_duration = 20;
// How long the thread that loads the scheduler is held still: 0 for not at all.
static long g_attach_hold_ms;
// How long after the attach sysrq puts the scheduler out: 0 for at once.
static long g_sysrq_after_ms;
static int g_want[P_COUNT];
// The CPUs online now, which every workload sizes itself to, and the CPUs the
// guest booted with, cpu0 to g_cpus - 1.
static int g_ncpu = 1;
static int g_cpus = 1;
// Set once a hotplug write has not returned: The kernel holds its writer, and
// every later write would wait behind it.
static int g_hotplug_stuck;

static struct {
    char kind[16];
    char label[256];
    char binary[512];
    char ops[128];
    char *argv[MAX_ARGS + 2];
    int nargs;
    char *obj[MAX_OBJS];
    int nobj;
    char *preset[MAX_PRESETS];
    int npreset;
} g_sched;

static struct child *g_schedc;
static int g_attached;
// When the attach was seen.
static long g_attached_at;
static int g_sched_finished;
static struct child *g_montauk;
static int g_montauk_tried;

static long now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1000L + ts.tv_nsec / 1000000L;
}

static void sleep_ms(long ms) {
    struct timespec ts = {ms / 1000, (ms % 1000) * 1000000L};
    while (nanosleep(&ts, &ts) != 0 && errno == EINTR)
        ;
}

static int exists(const char *path) {
    struct stat st;
    return stat(path, &st) == 0;
}

static int is_none(void) { return strcmp(g_sched.kind, "none") == 0; }

static int cpus_online(void) {
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    return n > 0 ? (int)n : 1;
}

// Short writes and EINTR loop; a descriptor that makes no progress for ~30 s
// is given up on rather than waited on forever.
static int write_all(int fd, const void *buf, size_t n) {
    const char *p = buf;
    int stalls = 0;
    while (n) {
        ssize_t w = write(fd, p, n);
        if (w > 0) {
            p += w;
            n -= (size_t)w;
            stalls = 0;
            continue;
        }
        if (w < 0 && errno == EINTR)
            continue;
        if (w < 0 && errno != EAGAIN)
            return -1;
        if (++stalls > 30)
            return -1;
        struct pollfd pf = {.fd = fd, .events = POLLOUT};
        poll(&pf, 1, 1000);
    }
    return 0;
}

__attribute__((format(printf, 1, 2)))
static void say(const char *fmt, ...) {
    char buf[1536];
    int n = snprintf(buf, sizeof(buf), "[vmm-init] ");
    va_list ap;
    va_start(ap, fmt);
    int m = vsnprintf(buf + n, sizeof(buf) - (size_t)n - 1, fmt, ap);
    va_end(ap);
    size_t len = (size_t)n + (size_t)(m > 0 ? m : 0);
    if (len > sizeof(buf) - 2)
        len = sizeof(buf) - 2;
    buf[len++] = '\n';
    write_all(1, buf, len);
}

static void res_write(const void *buf, size_t n) {
    if (g_res < 0)
        return;
    if (write_all(g_res, buf, n) != 0) {
        say("results channel %s failed (%s); later records are lost", g_res_path,
            strerror(errno));
        close(g_res);
        g_res = -1;
    }
}

__attribute__((format(printf, 2, 3)))
static void kv(const char *key, const char *fmt, ...) {
    char val[2048];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(val, sizeof(val), fmt, ap);
    va_end(ap);
    for (char *q = val; *q; q++)
        if (*q == '\n' || *q == '\r')
            *q = ' ';
    char line[2560];
    int n = snprintf(line, sizeof(line), "@@KV %s=%s\n", key, val);
    if (n < 0)
        return;
    if ((size_t)n >= sizeof(line)) {
        n = (int)sizeof(line) - 1;
        line[n - 1] = '\n';
    }
    res_write(line, (size_t)n);
}

// Ships a file, keeping its tail when it is over cap. The byte count in the
// header is the one sent: a file that shrinks underneath is zero-padded so the
// framing stays exact.
static void send_file(const char *name, const char *path, long cap) {
    if (g_res < 0)
        return;
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0)
        return;
    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        close(fd);
        return;
    }
    long long size = st.st_size, off = 0, n = size;
    const char *flag = "full";
    if (size > cap) {
        char k[192];
        snprintf(k, sizeof(k), "file.%s.size", name);
        kv(k, "%lld", size);
        off = size - cap;
        n = cap;
        flag = "tail";
    }
    char hdr[256];
    int h = snprintf(hdr, sizeof(hdr), "@@FILE %s %lld %s\n", name, n, flag);
    res_write(hdr, (size_t)h);
    static char buf[1 << 16];
    long long left = n;
    while (left > 0 && g_res >= 0) {
        size_t want = left < (long long)sizeof(buf) ? (size_t)left : sizeof(buf);
        ssize_t r = pread(fd, buf, want, off);
        if (r < 0 && errno == EINTR)
            continue;
        if (r <= 0) {
            memset(buf, 0, want);
            r = (ssize_t)want;
        }
        res_write(buf, (size_t)r);
        off += r;
        left -= r;
    }
    res_write("\n", 1);
    close(fd);
    say("sent %s (%lld bytes, %s)", name, n, flag);
}

// Waits for queued output (tty buffer and UART shift register) to leave
// before power-off cuts it, bounded.
static void drain(int fd) {
    if (fd < 0)
        return;
    long end = now_ms() + DRAIN_MS;
    while (now_ms() < end) {
        int queued = 0;
        if (ioctl(fd, TIOCOUTQ, &queued) != 0)
            return;
        unsigned int lsr = 0;
        int empty = ioctl(fd, TIOCSERGETLSR, &lsr) != 0 || (lsr & TIOCSER_TEMT);
        if (queued == 0 && empty)
            return;
        sleep_ms(10);
    }
}

static void read_line(const char *path, char *buf, size_t n, const char *dflt) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        snprintf(buf, n, "%s", dflt);
        return;
    }
    ssize_t r;
    do
        r = read(fd, buf, n - 1);
    while (r < 0 && errno == EINTR);
    close(fd);
    buf[r > 0 ? r : 0] = '\0';
    buf[strcspn(buf, "\n")] = '\0';
    size_t len = strlen(buf);
    while (len && (buf[len - 1] == ' ' || buf[len - 1] == '\t' || buf[len - 1] == '\r'))
        buf[--len] = '\0';
}

// Reads a whole small file; NULL when unreadable. Caller frees.
static char *slurp(const char *path, size_t cap, size_t *len_out) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0)
        return NULL;
    char *buf = malloc(cap + 1);
    size_t len = 0;
    while (buf && len < cap) {
        ssize_t r = read(fd, buf + len, cap - len);
        if (r < 0 && errno == EINTR)
            continue;
        if (r <= 0)
            break;
        len += (size_t)r;
    }
    close(fd);
    if (buf)
        buf[len] = '\0';
    if (len_out)
        *len_out = len;
    return buf;
}

static void write_str(const char *path, const char *s) {
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0)
        return;
    write_all(fd, s, strlen(s));
    close(fd);
}

static void sched_state(char *buf, size_t n) { read_line(SCX "/state", buf, n, "absent"); }
static void sched_ops(char *buf, size_t n) { read_line(SCX "/root/ops", buf, n, ""); }

// Bumped by the kernel on every enable; -1 on a kernel without it.
static long long sched_enable_seq(void) {
    char buf[32];
    read_line(SCX "/enable_seq", buf, sizeof(buf), "");
    return buf[0] ? strtoll(buf, NULL, 10) : -1;
}

static void reap(void) {
    int st;
    pid_t p;
    while ((p = waitpid(-1, &st, WNOHANG)) > 0) {
        // A thread that ptrace stopped has not ended.
        if (WIFSTOPPED(st))
            continue;
        for (int i = 0; i < g_nchild; i++) {
            if (g_child[i].pid == p && !g_child[i].done) {
                g_child[i].done = 1;
                g_child[i].status = st;
                break;
            }
        }
    }
}

static int wait_child(struct child *c, long ms) {
    long end = now_ms() + ms;
    for (;;) {
        reap();
        if (c->done)
            return 1;
        if (now_ms() >= end)
            return 0;
        sleep_ms(20);
    }
}

// wait_child, with a console line every HEARTBEAT_MS naming what is running.
static int wait_child_said(struct child *c, long ms, const char *what) {
    long t0 = now_ms(), end = t0 + ms;
    for (;;) {
        long left = end - now_ms();
        if (wait_child(c, left < HEARTBEAT_MS ? (left > 0 ? left : 0) : HEARTBEAT_MS))
            return 1;
        if (now_ms() >= end)
            return 0;
        say("%s still running, %ld s", what, (now_ms() - t0) / 1000);
    }
}

// A reaped pid may already belong to someone else, so the pid itself is only
// signalled while unreaped (a zombie still holds it); the group outlives its
// leader for as long as any member does.
static void kill_group(struct child *c) {
    kill(-c->pid, SIGKILL);
    if (!c->done)
        kill(c->pid, SIGKILL);
}

// Sends sig, then SIGKILL to the whole group after grace_ms. Returns 1 when the
// child left within the grace period.
static int stop_child(struct child *c, int sig, long grace_ms) {
    reap();
    if (c->done)
        return 1;
    kill(c->pid, sig);
    if (wait_child(c, grace_ms))
        return 1;
    kill_group(c);
    wait_child(c, KILL_REAP_MS);
    return 0;
}

static void status_str(const struct child *c, char *buf, size_t n) {
    if (!c->done)
        snprintf(buf, n, "running");
    else if (WIFEXITED(c->status))
        snprintf(buf, n, "%d", WEXITSTATUS(c->status));
    else if (WIFSIGNALED(c->status))
        snprintf(buf, n, "sig%d", WTERMSIG(c->status));
    else
        snprintf(buf, n, "status%d", c->status);
}

static int exited_ok(const struct child *c) {
    return c->done && WIFEXITED(c->status) && WEXITSTATUS(c->status) == 0;
}

// fork + exec in its own process group, stdin from /dev/null. A CLOEXEC pipe
// carries execv's errno back, so a missing binary is told apart from one that
// ran and exited 127. NULL on failure with *err set.
static struct child *spawn(char *const argv[], int out_fd, int err_fd, int *err) {
    *err = 0;
    if (g_nchild >= MAX_CHILDREN) {
        *err = EAGAIN;
        return NULL;
    }
    int pfd[2];
    if (pipe2(pfd, O_CLOEXEC) != 0) {
        *err = errno;
        return NULL;
    }
    pid_t pid = fork();
    if (pid < 0) {
        *err = errno;
        close(pfd[0]);
        close(pfd[1]);
        return NULL;
    }
    if (pid == 0) {
        sigset_t none;
        sigemptyset(&none);
        sigprocmask(SIG_SETMASK, &none, NULL);
        setpgid(0, 0);
        int nul = open("/dev/null", O_RDWR);
        if (nul >= 0)
            dup2(nul, 0);
        dup2(out_fd >= 0 ? out_fd : nul, 1);
        dup2(err_fd >= 0 ? err_fd : nul, 2);
        if (nul > 2)
            close(nul);
        execv(argv[0], argv);
        int e = errno;
        if (write(pfd[1], &e, sizeof(e)) < 0)
            _exit(127);
        _exit(127);
    }
    setpgid(pid, pid);
    close(pfd[1]);
    int e = 0;
    ssize_t r;
    do
        r = read(pfd[0], &e, sizeof(e));
    while (r < 0 && errno == EINTR);
    close(pfd[0]);
    struct child *c = &g_child[g_nchild++];
    c->pid = pid;
    c->done = 0;
    c->status = 0;
    if (r == (ssize_t)sizeof(e)) {
        *err = e;
        wait_child(c, KILL_REAP_MS);
        return NULL;
    }
    return c;
}

static int open_log(const char *path) {
    return open(path, O_WRONLY | O_CREAT | O_TRUNC | O_APPEND | O_CLOEXEC, 0644);
}

__attribute__((format(printf, 4, 5)))
static void phase_end(int p, const char *result, long t0, const char *fmt, ...) {
    char detail[1024];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(detail, sizeof(detail), fmt, ap);
    va_end(ap);
    long ms = now_ms() - t0;
    char k[64];
    snprintf(k, sizeof(k), "phase.%s.result", PHASE[p]);
    kv(k, "%s", result);
    snprintf(k, sizeof(k), "phase.%s.detail", PHASE[p]);
    kv(k, "%s", detail);
    snprintf(k, sizeof(k), "phase.%s.ms", PHASE[p]);
    kv(k, "%ld", ms);
    say("phase %s: %s (%s) %ld ms", PHASE[p], result, detail, ms);
}

// Every record since the last drain, dmesg style, appended to kmsg.txt. Called
// between phases so a ring that wraps during a long run still loses nothing
// the drains reached first.
static void kmsg_drain(void) {
    if (g_kmsg < 0)
        return;
    int out = open(WORK "/kmsg.txt", O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
    if (out < 0)
        return;
    static char rec[16384];
    static char line[16448];
    for (int i = 0; i < 1000000; i++) {
        ssize_t r = read(g_kmsg, rec, sizeof(rec) - 1);
        if (r < 0 && errno == EINTR)
            continue;
        if (r < 0 && errno == EPIPE) {
            static const char lost[] = "[kmsg: records overwritten before they were read]\n";
            write_all(out, lost, sizeof(lost) - 1);
            continue;
        }
        if (r <= 0)
            break;
        rec[r] = '\0';
        unsigned long long usec = 0;
        sscanf(rec, "%*u,%*u,%llu", &usec);
        char *msg = strchr(rec, ';');
        msg = msg ? msg + 1 : rec;
        msg[strcspn(msg, "\n")] = '\0';
        int n = snprintf(line, sizeof(line), "[%5llu.%06llu] %s\n", usec / 1000000ULL,
                         usec % 1000000ULL, msg);
        if (n <= 0)
            continue;
        if ((size_t)n >= sizeof(line))
            n = (int)sizeof(line) - 1;
        if (g_kmsg_bytes + n > KMSG_KEEP)
            continue;
        g_kmsg_bytes += n;
        write_all(out, line, (size_t)n);
    }
    close(out);
}

// Every readable file under dir as `path: line`, one output line per content
// line, entries in name order.
static void dump_tree(int out, const char *dir, int depth) {
    DIR *d = opendir(dir);
    if (!d)
        return;
    char *names[256];
    int n = 0;
    struct dirent *e;
    while (n < 256 && (e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, ".."))
            continue;
        names[n] = strdup(e->d_name);
        if (names[n])
            n++;
    }
    closedir(d);
    for (int i = 1; i < n; i++)
        for (int j = i; j > 0 && strcmp(names[j - 1], names[j]) > 0; j--) {
            char *t = names[j];
            names[j] = names[j - 1];
            names[j - 1] = t;
        }
    for (int i = 0; i < n; i++) {
        char path[1024];
        snprintf(path, sizeof(path), "%s/%s", dir, names[i]);
        free(names[i]);
        struct stat st;
        if (lstat(path, &st) != 0)
            continue;
        if (S_ISDIR(st.st_mode)) {
            if (depth < 6)
                dump_tree(out, path, depth + 1);
            continue;
        }
        if (!S_ISREG(st.st_mode))
            continue;
        char *body = slurp(path, 65536, NULL);
        if (!body)
            continue;
        char *save = NULL;
        char *ln = strtok_r(body, "\n", &save);
        if (!ln)
            dprintf(out, "%s: \n", path);
        for (; ln; ln = strtok_r(NULL, "\n", &save))
            dprintf(out, "%s: %s\n", path, ln);
        free(body);
    }
}

static void mount_fs(const char *src, const char *dst, const char *type, const char *opts) {
    mkdir(dst, 0755);
    if (mount(src, dst, type, 0, opts) != 0 && errno != EBUSY)
        say("mount %s on %s failed: %s", type, dst, strerror(errno));
}

static void setup_fs(void) {
    mount_fs("proc", "/proc", "proc", NULL);
    mount_fs("sysfs", "/sys", "sysfs", NULL);
    mount_fs("devtmpfs", "/dev", "devtmpfs", NULL);
    mount_fs("tmpfs", "/dev/shm", "tmpfs", NULL);
    mount_fs("tmpfs", "/tmp", "tmpfs", NULL);
    mount_fs("bpf", "/sys/fs/bpf", "bpf", NULL);
    // tracefs and debugfs: libbpf resolves tracepoint ids through them, and an
    // attach that cannot is misreported as a permissions error.
    mount_fs("tracefs", "/sys/kernel/tracing", "tracefs", NULL);
    mount_fs("debugfs", "/sys/kernel/debug", "debugfs", NULL);
    // cgroup2 with the memory controller: veristat measures each program's
    // verifier memory peak through it, and cgroup-aware schedulers expect it.
    mount_fs("cgroup2", "/sys/fs/cgroup", "cgroup2", NULL);
    write_str("/sys/fs/cgroup/cgroup.subtree_control", "+memory\n");
    write_str("/proc/sys/kernel/perf_event_paranoid", "-1\n");
    mkdir(WORK, 0755);
    mkdir(SCRATCH, 0755);
}

static void cmdline_get(const char *key, char *dst, size_t n) {
    char needle[64];
    int k = snprintf(needle, sizeof(needle), "vmm.%s=", key);
    const char *p = g_cmdline;
    while (*p) {
        while (*p == ' ' || *p == '\n' || *p == '\t')
            p++;
        const char *tok = p;
        while (*p && *p != ' ' && *p != '\n' && *p != '\t')
            p++;
        size_t len = (size_t)(p - tok);
        if (len >= (size_t)k && strncmp(tok, needle, (size_t)k) == 0) {
            size_t vlen = len - (size_t)k;
            if (vlen > n - 1)
                vlen = n - 1;
            memcpy(dst, tok + k, vlen);
            dst[vlen] = '\0';
        }
    }
}

static void parse_cmdline(void) {
    int fd = open("/proc/cmdline", O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        ssize_t r = read(fd, g_cmdline, sizeof(g_cmdline) - 1);
        g_cmdline[r > 0 ? r : 0] = '\0';
        close(fd);
    }
    cmdline_get("cell", g_cell, sizeof(g_cell));
    cmdline_get("trace", g_trace, sizeof(g_trace));
    cmdline_get("scratch", g_scratch_fs, sizeof(g_scratch_fs));
    char dur[32] = "";
    cmdline_get("duration", dur, sizeof(dur));
    if (dur[0]) {
        long d = strtol(dur, NULL, 10);
        if (d >= 1 && d <= 86400)
            g_duration = d;
    }
    char hold[32] = "";
    cmdline_get("attach_hold", hold, sizeof(hold));
    long held = strtol(hold, NULL, 10);
    if (held >= 1)
        g_attach_hold_ms = held * 1000L;
    char after[32] = "";
    cmdline_get("sysrq_after", after, sizeof(after));
    long ms = strtol(after, NULL, 10);
    if (ms >= 1)
        g_sysrq_after_ms = ms;
    char phases[512] = "";
    cmdline_get("phases", phases, sizeof(phases));
    if (!phases[0]) {
        for (int p = 0; p < P_COUNT; p++)
            g_want[p] = !named_only(p);
        return;
    }
    char *save = NULL;
    for (char *t = strtok_r(phases, ",", &save); t; t = strtok_r(NULL, ",", &save)) {
        int found = 0;
        for (int p = 0; p < P_COUNT; p++)
            if (!strcmp(t, PHASE[p]))
                g_want[p] = found = 1;
        if (!found)
            say("unknown phase %s in vmm.phases, ignored", t);
    }
}

static void read_sched_conf(void) {
    snprintf(g_sched.kind, sizeof(g_sched.kind), "none");
    char *body = slurp(SCHED_CONF, 65536, NULL);
    if (!body) {
        say("WARN: %s missing; running with the kernel's own scheduler", SCHED_CONF);
        return;
    }
    char *save = NULL;
    for (char *ln = strtok_r(body, "\n", &save); ln; ln = strtok_r(NULL, "\n", &save)) {
        char *eq = strchr(ln, '=');
        if (!eq)
            continue;
        *eq = '\0';
        const char *k = ln, *v = eq + 1;
        if (!strcmp(k, "kind"))
            snprintf(g_sched.kind, sizeof(g_sched.kind), "%s", v);
        else if (!strcmp(k, "label"))
            snprintf(g_sched.label, sizeof(g_sched.label), "%s", v);
        else if (!strcmp(k, "binary"))
            snprintf(g_sched.binary, sizeof(g_sched.binary), "%s", v);
        else if (!strcmp(k, "ops"))
            snprintf(g_sched.ops, sizeof(g_sched.ops), "%s", v);
        else if (!strcmp(k, "arg") && g_sched.nargs < MAX_ARGS)
            g_sched.argv[1 + g_sched.nargs++] = strdup(v);
        else if (!strcmp(k, "object") && g_sched.nobj < MAX_OBJS)
            g_sched.obj[g_sched.nobj++] = strdup(v);
        else if (!strcmp(k, "preset") && g_sched.npreset < MAX_PRESETS)
            g_sched.preset[g_sched.npreset++] = strdup(v);
    }
    free(body);
    g_sched.argv[0] = g_sched.binary;
    g_sched.argv[1 + g_sched.nargs] = NULL;
}

// One look for the virtio-serial port the host names `want`, by its sysfs
// name: 1 with its device in `path`, 0 where no port is named so, and -1 where
// the kernel shows no port at all.
static int virtio_port_now(const char *want, char *path, size_t n) {
    DIR *d = opendir("/sys/class/virtio-ports");
    if (!d)
        return -1;
    struct dirent *e;
    while ((e = readdir(d))) {
        if (e->d_name[0] == '.')
            continue;
        char p[320], name[64];
        snprintf(p, sizeof(p), "/sys/class/virtio-ports/%s/name", e->d_name);
        read_line(p, name, sizeof(name), "");
        if (strcmp(name, want))
            continue;
        snprintf(path, n, "/dev/%s", e->d_name);
        closedir(d);
        return 1;
    }
    closedir(d);
    return 0;
}

// The virtio-serial port the host names `want`: its device in `path`, or 0
// where there is none. Ports appear once the host's PORT_ADD control message
// lands, so a present virtio-ports class is waited on briefly; an absent one
// means the kernel has no virtio_console at boot.
static int virtio_port(const char *want, char *path, size_t n) {
    for (int tries = 0; tries < 30; tries++) {
        int found = virtio_port_now(want, path, n);
        if (found > 0)
            return 1;
        if (found < 0 && tries >= 2)
            return 0;
        sleep_ms(100);
    }
    return 0;
}

static int open_virtio_results(void) {
    if (!virtio_port(RESULTS_PORT, g_res_path, sizeof(g_res_path)))
        return -1;
    int fd = open(g_res_path, O_WRONLY | O_CLOEXEC);
    if (fd < 0)
        say("cannot open %s (%s); falling back to %s", g_res_path, strerror(errno), RESULTS_TTY);
    return fd;
}

static void open_results(void) {
    g_res = open_virtio_results();
    if (g_res >= 0) {
        g_res_virtio = 1;
        say("results over virtio port %s (%s)", RESULTS_PORT, g_res_path);
        return;
    }
    snprintf(g_res_path, sizeof(g_res_path), "%s", RESULTS_TTY);
    g_res = open(RESULTS_TTY, O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (g_res < 0) {
        say("cannot open %s (%s); results are lost", RESULTS_TTY, strerror(errno));
        return;
    }
    struct termios t;
    if (tcgetattr(g_res, &t) != 0) {
        say("tcgetattr %s: %s", RESULTS_TTY, strerror(errno));
        return;
    }
    // Raw: no CR insertion before LF, no flow-control bytes eaten from the data.
    cfmakeraw(&t);
    t.c_iflag &= ~(tcflag_t)(IXOFF | IXANY);
    t.c_cflag &= ~(tcflag_t)CRTSCTS;
    t.c_cflag |= CLOCAL | CREAD;
    cfsetispeed(&t, B115200);
    cfsetospeed(&t, B115200);
    if (tcsetattr(g_res, TCSANOW, &t) != 0)
        say("tcsetattr %s: %s", RESULTS_TTY, strerror(errno));
}

static int builtin_probe(const char *name) {
    if (!strcmp(name, g_scratch_fs)) {
        char line[48];
        snprintf(line, sizeof(line), "\t%s\n", name);
        char *fs = slurp("/proc/filesystems", 65536, NULL);
        int hit = fs && strstr(fs, line);
        free(fs);
        return hit;
    }
    if (!strcmp(name, "virtio_pci"))
        return exists("/sys/bus/pci/drivers/virtio-pci");
    if (!strcmp(name, "virtio_blk"))
        return exists("/sys/bus/virtio/drivers/virtio_blk");
    char p[256];
    snprintf(p, sizeof(p), "/sys/module/%s", name);
    return exists(p);
}

static void load_modules(void) {
    char seen[64][64];
    int nseen = 0;
    char *order = slurp(MODULES_ORDER, 65536, NULL);
    char *save = NULL;
    for (char *ln = order ? strtok_r(order, "\n", &save) : NULL; ln;
         ln = strtok_r(NULL, "\n", &save)) {
        ln[strcspn(ln, " \t\r")] = '\0';
        if (!ln[0])
            continue;
        char name[64];
        snprintf(name, sizeof(name), "%.*s", (int)strcspn(ln, "."), ln);
        char path[512], key[96];
        snprintf(path, sizeof(path), "%s/%s", MODULES_DIR, ln);
        snprintf(key, sizeof(key), "module.%s", name);
        int fd = open(path, O_RDONLY | O_CLOEXEC);
        if (fd < 0) {
            kv(key, "failed:%d", errno);
            say("module %s: open failed: %s", name, strerror(errno));
        } else {
            long rc = syscall(SYS_finit_module, fd, "", 0);
            int e = errno;
            close(fd);
            if (rc == 0 || e == EEXIST) {
                kv(key, "loaded");
                say("module %s: loaded", name);
            } else {
                kv(key, "failed:%d", e);
                say("module %s: finit_module failed: %s", name, strerror(e));
            }
        }
        if (nseen < 64)
            snprintf(seen[nseen++], sizeof(seen[0]), "%s", name);
    }
    free(order);
    for (size_t i = 0; i < sizeof(SCRATCH_MODULES) / sizeof(SCRATCH_MODULES[0]); i++) {
        const char *m = SCRATCH_MODULES[i];
        int done = 0;
        for (int j = 0; j < nseen; j++)
            done |= !strcmp(seen[j], m);
        if (done)
            continue;
        char key[96];
        snprintf(key, sizeof(key), "module.%s", m);
        kv(key, "%s", builtin_probe(m) ? "builtin" : "missing");
    }
}

static void mount_scratch(void) {
    long end = now_ms() + VDA_WAIT_MS;
    while (!exists("/dev/vda") && now_ms() < end)
        sleep_ms(POLL_MS);
    if (mount("/dev/vda", SCRATCH, g_scratch_fs, 0, NULL) == 0) {
        kv("scratch", "%s", g_scratch_fs);
        say("scratch: %s on /dev/vda", g_scratch_fs);
        return;
    }
    int e = errno;
    if (mount("tmpfs", SCRATCH, "tmpfs", 0, NULL) != 0)
        say("scratch: tmpfs mount failed too (%s); /scratch stays on rootfs", strerror(errno));
    kv("scratch", "tmpfs");
    say("scratch: tmpfs (/dev/vda as %s: %s)", g_scratch_fs, strerror(e));
}

static void say_identity(void) {
    struct utsname u;
    if (uname(&u) == 0) {
        kv("uname.release", "%s", u.release);
        kv("uname.version", "%s", u.version);
        say("kernel %s %s", u.release, u.version);
    }
    g_cpus = g_ncpu = cpus_online();
    kv("nr_cpus", "%d", g_ncpu);
    kv("btf", "%s", exists("/sys/kernel/btf/vmlinux") ? "yes" : "no");
    kv("sched_ext", "%s", exists(SCX "/state") ? "yes" : "no");
}

// Pulls every failing program out of the csv veristat wrote at `path` into a
// filter file of file/prog globs. Returns the number of rows read; 0 when the
// csv is unusable.
static int parse_veristat_csv(const char *path, int *nfail, char *names, size_t nn) {
    *nfail = 0;
    names[0] = '\0';
    char *csv = slurp(path, 8 * MIB, NULL);
    if (!csv)
        return 0;
    int col_file = -1, col_prog = -1, col_verdict = -1, rows = 0, full = 0;
    int ffd = open(WORK "/veristat.filter", O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    char *save = NULL;
    for (char *ln = strtok_r(csv, "\n", &save); ln; ln = strtok_r(NULL, "\n", &save)) {
        char *f[32];
        int nf = 0;
        for (char *p = ln; nf < 32;) {
            f[nf++] = p;
            p = strchr(p, ',');
            if (!p)
                break;
            *p++ = '\0';
        }
        if (col_verdict < 0) {
            for (int i = 0; i < nf; i++) {
                if (!strcmp(f[i], "file_name"))
                    col_file = i;
                else if (!strcmp(f[i], "prog_name"))
                    col_prog = i;
                else if (!strcmp(f[i], "verdict"))
                    col_verdict = i;
            }
            if (col_file < 0 || col_prog < 0 || col_verdict < 0)
                break;
            continue;
        }
        if (nf <= col_file || nf <= col_prog || nf <= col_verdict)
            continue;
        rows++;
        if (strcmp(f[col_verdict], "failure") != 0)
            continue;
        (*nfail)++;
        if (ffd >= 0)
            dprintf(ffd, "%s/%s\n", f[col_file], f[col_prog]);
        size_t used = strlen(names);
        if (full)
            continue;
        if (used + strlen(f[col_prog]) + 6 < nn) {
            snprintf(names + used, nn - used, "%s%s", used ? " " : "", f[col_prog]);
        } else {
            snprintf(names + used, nn - used, " ...");
            full = 1;
        }
    }
    if (ffd >= 0)
        close(ffd);
    free(csv);
    return rows;
}

static void run_bounded(char *const argv[], int out, int err, long ms, const char *what,
                        char *rc, size_t n) {
    int e;
    struct child *c = spawn(argv, out, err, &e);
    if (!c) {
        snprintf(rc, n, "exec:%d", e);
        return;
    }
    if (!wait_child_said(c, ms, what)) {
        kill_group(c);
        wait_child(c, KILL_REAP_MS);
        snprintf(rc, n, "timeout");
        return;
    }
    status_str(c, rc, n);
}

// What fits of a printed text after what `s` holds, `n` its whole room.
__attribute__((format(printf, 3, 4)))
static void adds(char *s, size_t n, const char *fmt, ...) {
    size_t used = strlen(s);
    if (used + 1 >= n)
        return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(s + used, n - used, fmt, ap);
    va_end(ap);
}

// The name of a thing of one pass: STEM.EXT bare, STEM@PRESET.EXT under a
// preset.
static const char *pass_name(char *to, size_t n, const char *stem, const char *preset, const char *ext) {
    snprintf(to, n, "%s%s%s.%s", stem, preset ? "@" : "", preset ? preset : "", ext);
    return to;
}

// veristat over the scheduler's objects, bare or with the constants a preset
// sets: A csv pass, then a verbose one over what failed. What it found is added
// to `detail`. 0 where veristat did not start.
static int veristat_pass(const char *preset, char *detail, size_t room) {
    static const char *const kind[4][2] = {{"veristat", "csv"}, {"veristat", "err"}, {"veristat-v", "log"}, {"veristat-v", "err"}};
    char name[4][320], path[4][352], globals[320], key[320], rc[32];
    for (int i = 0; i < 4; i++) {
        pass_name(name[i], sizeof(name[i]), kind[i][0], preset, kind[i][1]);
        snprintf(path[i], sizeof(path[i]), WORK "/%.319s", name[i]);
    }
    snprintf(globals, sizeof(globals), "@" PRESETS "/%s", preset ? preset : "");
    say("veristat over %d object(s)%s%s", g_sched.nobj, preset ? " under " : "", preset ? preset : "");
    char *argv[MAX_OBJS + 14];
    int a = 0;
    argv[a++] = VERISTAT;
    argv[a++] = "-o";
    argv[a++] = "csv";
    if (preset) {
        argv[a++] = "-G";
        argv[a++] = globals;
    }
    for (int i = 0; i < g_sched.nobj; i++)
        argv[a++] = g_sched.obj[i];
    argv[a] = NULL;
    int out = open_log(path[0]);
    int err = open_log(path[1]);
    run_bounded(argv, out, err, VERISTAT_MS, "veristat csv pass", rc, sizeof(rc));
    close(out);
    close(err);
    kv(pass_name(key, sizeof(key), "veristat", preset, "rc"), "%s", rc);
    if (!strncmp(rc, "exec:", 5)) {
        adds(detail, room, "exec %s: %s", VERISTAT, strerror(atoi(rc + 5)));
        return 0;
    }
    // veristat writes its csv only at the end, so a pass that timed out left
    // nothing to narrow a second one to, and a second would only time out too.
    if (!strcmp(rc, "timeout")) {
        kv(pass_name(key, sizeof(key), "veristat", preset, "verbose.rc"), "skipped");
        adds(detail, room, "csv pass timed out after %d s", VERISTAT_MS / 1000);
        send_file(name[0], path[0], CAP_OTHER);
        send_file(name[1], path[1], CAP_OTHER);
        return 1;
    }

    // Verbose pass. veristat's -v alone raises the log level to 1 for every
    // program, so: when the csv names failures, only those programs (-f file/prog
    // globs from a filter file) at level 1, each into a rotating buffer whose
    // tail keeps the final error and the "processed N insns" line; otherwise
    // level 4 (stats only) for all, which still carries any error line. The
    // buffer is always sized here: -v otherwise allocates the kernel's maximum
    // (up to 1 GiB) per program.
    int nfail = 0;
    char failing[640];
    int rows = parse_veristat_csv(path[0], &nfail, failing, sizeof(failing));
    char logsz[48];
    long per = MIB;
    a = 0;
    argv[a++] = VERISTAT;
    argv[a++] = "-v";
    if (preset) {
        argv[a++] = "-G";
        argv[a++] = globals;
    }
    if (rows && nfail) {
        per = (15 * MIB) / nfail;
        if (per < MIB)
            per = MIB;
        argv[a++] = "-l";
        argv[a++] = "1";
        argv[a++] = "-f";
        argv[a++] = "@" WORK "/veristat.filter";
    } else {
        argv[a++] = "-l";
        argv[a++] = "4";
    }
    snprintf(logsz, sizeof(logsz), "--log-size=%ld", per);
    argv[a++] = logsz;
    for (int i = 0; i < g_sched.nobj; i++)
        argv[a++] = g_sched.obj[i];
    argv[a] = NULL;
    // stderr apart: stdout is fully buffered into the file and libbpf's warnings
    // on stderr are not, so one shared file would splice them into the middle
    // of a program's log tail, where its error line sits.
    int vfd = open_log(path[2]);
    int vefd = open_log(path[3]);
    char vrc[32];
    run_bounded(argv, vfd, vefd, VERISTAT_MS, "veristat verbose pass", vrc, sizeof(vrc));
    close(vfd);
    close(vefd);
    kv(pass_name(key, sizeof(key), "veristat", preset, "verbose.rc"), "%s", vrc);
    if (rows)
        adds(detail, room, "%d programs, %d failing%s%s", rows, nfail, nfail ? ": " : "", failing);
    else
        adds(detail, room, "no csv rows (rc=%s)", rc);
    for (int i = 0; i < 4; i++)
        send_file(name[i], path[i], i == 2 ? CAP_VERISTAT_V : CAP_OTHER);
    return 1;
}

static void phase_veristat(void) {
    long t0 = now_ms();
    if (!g_want[P_VERISTAT]) {
        phase_end(P_VERISTAT, "skip", t0, "not requested");
        return;
    }
    if (is_none()) {
        phase_end(P_VERISTAT, "skip", t0, "kind none");
        return;
    }
    if (!g_sched.nobj) {
        phase_end(P_VERISTAT, "skip", t0, "no BPF objects");
        return;
    }
    char detail[1000] = "";
    int ran = veristat_pass(NULL, detail, sizeof(detail));
    for (int i = 0; ran && i < g_sched.npreset; i++) {
        adds(detail, sizeof(detail), "; under %s: ", g_sched.preset[i]);
        ran = veristat_pass(g_sched.preset[i], detail, sizeof(detail));
    }
    phase_end(P_VERISTAT, ran ? "ran" : "fail", t0, "%s", detail);
}

// Stops the scheduler if it is still running and ships its log. Once.
static void sched_finish(void) {
    if (!g_schedc || g_sched_finished)
        return;
    g_sched_finished = 1;
    stop_child(g_schedc, SIGINT, DETACH_EXIT_MS);
    char st[32];
    status_str(g_schedc, st, sizeof(st));
    kv("sched.exit", "%s", st);
    send_file("sched.log", WORK "/sched.log", CAP_SCHED_LOG);
}

// Whether the process pid has a BPF object open, by its descriptors' names.
static int has_bpf(pid_t pid) {
    char path[64];
    snprintf(path, sizeof(path), "/proc/%d/fd", (int)pid);
    DIR *d = opendir(path);
    if (!d)
        return 0;
    int found = 0;
    struct dirent *e;
    while (!found && (e = readdir(d))) {
        char to[512];
        ssize_t n = readlinkat(dirfd(d), e->d_name, to, sizeof(to) - 1);
        to[n > 0 ? n : 0] = '\0';
        found = strstr(to, "anon_inode:bpf") || strstr(to, "anon_inode:btf");
    }
    closedir(d);
    return found;
}

// Holds a scheduler's load still for g_attach_hold_ms from the moment its
// program has a BPF object: ptrace stops the program's first thread, the one
// that loads it, and every other thread runs on. A thread the stop finds in the
// verifier leaves it with EAGAIN, as by any signal, and libbpf loads the
// program again. The ms it was held, fewer where the program ended in them, or
// -1 with why where it never was.
static long hold_load(struct child *c, char *why, size_t n) {
    long end = now_ms() + ATTACH_MS;
    while (!has_bpf(c->pid)) {
        reap();
        if (c->done || now_ms() >= end) {
            snprintf(why, n, "its program had no BPF object");
            return -1;
        }
        sleep_ms(1);
    }
    if (ptrace(PTRACE_SEIZE, c->pid, NULL, NULL) != 0 ||
        ptrace(PTRACE_INTERRUPT, c->pid, NULL, NULL) != 0) {
        snprintf(why, n, "ptrace: %s", strerror(errno));
        return -1;
    }
    int st = 0;
    pid_t p;
    end = now_ms() + KILL_REAP_MS;
    while ((p = waitpid(c->pid, &st, WNOHANG)) == 0 && now_ms() < end)
        sleep_ms(1);
    if (p == c->pid && !WIFSTOPPED(st)) {
        c->done = 1;
        c->status = st;
        snprintf(why, n, "its program ended first");
        return -1;
    }
    // One that has not stopped would stop later, with nobody to let it go.
    if (p != c->pid) {
        kill_group(c);
        snprintf(why, n, "its thread did not stop in %d s", KILL_REAP_MS / 1000);
        return -1;
    }
    long t0 = now_ms();
    say("phase attach: the scheduler's load held still for %ld s", g_attach_hold_ms / 1000);
    int ended = wait_child_said(c, g_attach_hold_ms, "a scheduler held in its load");
    long held = now_ms() - t0;
    // A signal that stopped the thread ahead of the interrupt goes back to it.
    if (!ended)
        ptrace(PTRACE_DETACH, c->pid, NULL, (void *)(long)(st >> 16 ? 0 : WSTOPSIG(st)));
    return held;
}

static void phase_attach(void) {
    long t0 = now_ms();
    if (!g_want[P_ATTACH]) {
        phase_end(P_ATTACH, "skip", t0, "not requested");
        return;
    }
    if (is_none()) {
        phase_end(P_ATTACH, "skip", t0, "kind none");
        return;
    }
    char st[64], ops[128];
    if (!g_sched.binary[0]) {
        phase_end(P_ATTACH, "fail", t0, "sched.conf names no binary");
        return;
    }
    // Attached means an enable that happened after the spawn, by a scheduler
    // still running: a state that already read enabled was not this one's doing.
    sched_state(st, sizeof(st));
    long long seq0 = sched_enable_seq();
    if (!strcmp(st, "enabled")) {
        sched_ops(ops, sizeof(ops));
        say("WARN: sched_ext already enabled (ops=%s) before %s started", ops, g_sched.binary);
    }
    int lfd = open_log(WORK "/sched.log");
    int e;
    g_schedc = spawn(g_sched.argv, lfd, lfd, &e);
    if (!g_schedc) {
        if (lfd >= 0)
            dprintf(lfd, "vmm-init: exec %s: %s\n", g_sched.binary, strerror(e));
        close(lfd);
        sched_state(st, sizeof(st));
        sched_ops(ops, sizeof(ops));
        kv("attach.ms", "0");
        kv("attach.state", "%s", st);
        kv("attach.ops", "%s", ops);
        phase_end(P_ATTACH, "fail", t0, "exec %s: %s", g_sched.binary, strerror(e));
        send_file("sched.log", WORK "/sched.log", CAP_SCHED_LOG);
        return;
    }
    close(lfd);
    kv("sched.pid", "%d", (int)g_schedc->pid);
    char why[256] = "", hold[192] = "";
    long bound = ATTACH_MS + g_attach_hold_ms;
    int unheld = 0;
    if (g_attach_hold_ms) {
        char miss[128] = "";
        long ms = hold_load(g_schedc, miss, sizeof(miss));
        unheld = ms < 0;
        kv("attach.held_ms", "%ld", unheld ? 0 : ms);
        if (unheld)
            snprintf(hold, sizeof(hold), ", its load not held: %s", miss);
        else
            snprintf(hold, sizeof(hold), ", its load held %ld ms", ms);
    }
    for (;;) {
        reap();
        sched_state(st, sizeof(st));
        sched_ops(ops, sizeof(ops));
        int fresh = seq0 < 0 || sched_enable_seq() > seq0;
        if (fresh && !g_schedc->done && !strcmp(st, "enabled") &&
            (!g_sched.ops[0] || !strcmp(ops, g_sched.ops))) {
            g_attached = 1;
            g_attached_at = now_ms();
            break;
        }
        if (g_schedc->done) {
            char s[32];
            status_str(g_schedc, s, sizeof(s));
            snprintf(why, sizeof(why), "scheduler exited %s before attaching", s);
            break;
        }
        if (now_ms() - t0 >= bound) {
            snprintf(why, sizeof(why), "not attached after %ld s", bound / 1000);
            break;
        }
        // sysrq counts from the attach, which is then seen within a ms of it.
        sleep_ms(g_want[P_SYSRQ] ? 1 : POLL_MS);
    }
    kv("attach.ms", "%ld", now_ms() - t0);
    kv("attach.state", "%s", st);
    kv("attach.ops", "%s", ops);
    // A hold that was asked for and did not happen is no attach that took it.
    if (g_attached) {
        phase_end(P_ATTACH, unheld ? "fail" : "ok", t0, "state=%s ops=%s%s", st, ops, hold);
        return;
    }
    phase_end(P_ATTACH, "fail", t0, "%s%s (state=%s ops=%s want=%s)", why, hold, st, ops,
              g_sched.ops[0] ? g_sched.ops : "any");
    sched_finish();
}

// montauk's command line out of `conf`, the image's words for it, cut in
// place into `argv`: {pattern}, {log} and {capture} each stand for what this
// process knows, and a `streamed` word is taken only where the capture
// `streams`. `attached` is left at what montauk logs once its trace has
// attached. How many words, 0 where there is none or more than `max` holds.
static int montauk_conf(char *conf, char *pat, char *cap, int streams, char **argv, int max, char **attached) {
    int n = 0;
    char *save = NULL;
    for (char *ln = strtok_r(conf, "\n", &save); ln; ln = strtok_r(NULL, "\n", &save)) {
        char *eq = strchr(ln, '=');
        if (!eq)
            continue;
        *eq = '\0';
        char *v = eq + 1;
        if (!strcmp(ln, "attached"))
            *attached = v;
        else if (!strcmp(ln, "word") || (streams && !strcmp(ln, "streamed"))) {
            if (n + 1 >= max)
                return 0;
            argv[n++] = !strcmp(v, "{pattern}") ? pat : !strcmp(v, "{log}") ? PROM_DIR : !strcmp(v, "{capture}") ? cap : v;
        }
    }
    argv[n] = NULL;
    return n;
}

static void montauk_start(void) {
    if (g_montauk_tried)
        return;
    g_montauk_tried = 1;
    int lfd = open_log(WORK "/montauk.log");
    // The pattern is a comma list of name substrings: the workloads' pand-
    // prefix, plus the scheduler's own binary so its userspace side is traced.
    char pat[sizeof(g_trace) + sizeof(g_sched.binary) + 2];
    const char *base = strrchr(g_sched.binary, '/');
    base = base ? base + 1 : g_sched.binary;
    snprintf(pat, sizeof(pat), "%s%s%s", g_trace, base[0] ? "," : "", base);
    mkdir(PROM_DIR, 0755);
    // The capture leaves as montauk writes it, over a virtio port to a file on
    // the host: a busy run's capture outgrows the guest's memory inside a
    // minute, and what was written before a hang is already out. A kernel
    // without virtio_console has no such port and records the .prom alone.
    char cap[300] = "";
    int streams = virtio_port(CAPTURE_PORT, cap, sizeof(cap));
    kv("montauk.capture", "%s", streams ? CAPTURE_PORT : "none");
    char *conf = slurp(MONTAUK_CONF, 65536, NULL);
    char *argv[MAX_ARGS], *attached = NULL;
    int e = ENOENT;
    g_montauk = conf && montauk_conf(conf, pat, cap, streams, argv, MAX_ARGS, &attached) ? spawn(argv, lfd, lfd, &e) : NULL;
    close(lfd);
    if (!g_montauk) {
        free(conf);
        kv("montauk.exit", "exec:%d", e);
        say("montauk: exec failed: %s", strerror(e));
        return;
    }
    kv("montauk.pid", "%d", (int)g_montauk->pid);
    // events.bin exists before the probes load; the log line comes after.
    long end = now_ms() + MONTAUK_READY_MS;
    int ready = 0;
    while (now_ms() < end && !ready) {
        reap();
        if (g_montauk->done)
            break;
        char *text = slurp(WORK "/montauk.log", MIB, NULL);
        ready = text && attached && strstr(text, attached);
        free(text);
        if (!ready)
            sleep_ms(POLL_MS);
    }
    free(conf);
    if (g_montauk->done) {
        char s[32];
        status_str(g_montauk, s, sizeof(s));
        kv("montauk.exit", "%s", s);
        say("montauk exited %s during startup (see montauk.log)", s);
        return;
    }
    kv("montauk.ready", "%s", ready ? "yes" : "timeout");
    if (ready)
        say("montauk tracing %s, its capture %s%s", g_trace, streams ? "over " : "not kept: no port ",
            streams ? cap : CAPTURE_PORT);
    else
        say("WARN: montauk not attached after %d s; the capture may be empty (see montauk.log)",
            MONTAUK_READY_MS / 1000);
}

// Ships every file under `dir`, each named by its path beneath it after
// `prefix`: How many left.
static int send_tree(const char *dir, const char *prefix, long cap) {
    DIR *d = opendir(dir);
    if (!d)
        return 0;
    int sent = 0;
    struct dirent *e;
    while ((e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, ".."))
            continue;
        char path[768], name[200];
        int odd = 0;
        for (const char *c = e->d_name; *c; c++)
            odd |= (unsigned char)*c < 0x20;
        if (odd || snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) >= (int)sizeof(path) ||
            snprintf(name, sizeof(name), "%s/%s", prefix, e->d_name) >= (int)sizeof(name)) {
            say("not sent: a file of %s has a name no record's header carries", dir);
            continue;
        }
        struct stat st;
        if (lstat(path, &st) != 0)
            continue;
        if (S_ISDIR(st.st_mode)) {
            sent += send_tree(path, name, cap);
        } else if (S_ISREG(st.st_mode)) {
            send_file(name, path, cap);
            sent++;
        }
    }
    closedir(d);
    return sent;
}

// bench: PRISM's own binary runs the cells of the bench file the image
// carries, under whatever scheduler stands, with the words the host wrote for
// it. Each draw it records streams its capture to a port of its own, and
// every other file of the pass it kept leaves here by its path.
static void phase_bench(void) {
    long t0 = now_ms();
    if (!g_want[P_BENCH])
        return;
    if (!is_none() && !g_attached) {
        phase_end(P_BENCH, "skip", t0, "scheduler not attached");
        return;
    }
    char *words = slurp(BENCH_WORDS, 65536, NULL);
    if (!exists(BENCH_FILE) || !words) {
        free(words);
        phase_end(P_BENCH, "fail", t0, "the image carries no bench: %s and %s", BENCH_FILE, BENCH_WORDS);
        return;
    }
    static char ports[MAX_DRAWS][64];
    char pid[32], want[32];
    char *argv[8 + MAX_BENCH_WORDS + 4 + 2 * MAX_DRAWS + 1];
    int n = 0;
    argv[n++] = PRISM;
    argv[n++] = "vm";
    argv[n++] = "inside";
    argv[n++] = BENCH_FILE;
    argv[n++] = "--into";
    argv[n++] = BENCH_DIR;
    char *save = NULL;
    int given = 0;
    for (char *w = strtok_r(words, "\n", &save); w; w = strtok_r(NULL, "\n", &save)) {
        if (given++ < MAX_BENCH_WORDS)
            argv[n++] = w;
    }
    if (given > MAX_BENCH_WORDS) {
        phase_end(P_BENCH, "fail", t0, "%s holds %d words, past the %d PRISM is started with", BENCH_WORDS,
                  given, MAX_BENCH_WORDS);
        free(words);
        return;
    }
    if (g_sched.label[0]) {
        argv[n++] = "--label";
        argv[n++] = g_sched.label;
    }
    reap();
    if (!is_none() && g_schedc && !g_schedc->done) {
        snprintf(pid, sizeof(pid), "%d", (int)g_schedc->pid);
        argv[n++] = "--scheduler-pid";
        argv[n++] = pid;
    }
    int draws = 0;
    for (; draws < MAX_DRAWS; draws++) {
        snprintf(want, sizeof(want), DRAW_PORT "%d", draws);
        if (virtio_port_now(want, ports[draws], sizeof(ports[draws])) <= 0)
            break;
        argv[n++] = "--draw-port";
        argv[n++] = ports[draws];
    }
    argv[n] = NULL;
    kv("bench.draw_ports", "%d", draws);
    const char *logp = WORK "/phase-bench.log";
    int lfd = open_log(logp);
    int e;
    struct child *c = spawn(argv, lfd, lfd, &e);
    close(lfd);
    if (!c) {
        phase_end(P_BENCH, "fail", t0, "exec %s: %s", PRISM, strerror(e));
        free(words);
        return;
    }
    say("bench: %s runs its cells, %d ports for its draws", PRISM, draws);
    int ended = wait_child_said(c, BENCH_MS, "bench");
    if (!ended)
        stop_child(c, SIGTERM, WORKLOAD_GRACE_MS);
    char rc[32];
    status_str(c, rc, sizeof(rc));
    free(words);
    int files = send_tree(BENCH_DIR, BENCH_TREE, CAP_BENCH);
    kv("bench.files", "%d", files);

    char st[64], ops[128], detail[512];
    sched_state(st, sizeof(st));
    sched_ops(ops, sizeof(ops));
    kv("health.bench.state", "%s", st);
    kv("health.bench.ops", "%s", ops);
    int used = snprintf(detail, sizeof(detail), "prism rc=%s%s, %d files", rc, ended ? "" : " (stopped)", files);
    int healthy = 1;
    if (!is_none()) {
        reap();
        int alive = !g_schedc->done;
        kv("health.bench.alive", "%s", alive ? "yes" : "no");
        healthy = alive && !strcmp(st, "enabled") && (!g_sched.ops[0] || !strcmp(ops, g_sched.ops));
        snprintf(detail + used, sizeof(detail) - (size_t)used, "; health %s (state=%s ops=%s alive=%s)",
                 healthy ? "ok" : "bad", st, ops, alive ? "yes" : "no");
    }
    phase_end(P_BENCH, ended && exited_ok(c) && healthy ? "ok" : "fail", t0, "%s", detail);
    send_file("phase-bench.log", logp, CAP_PHASE_LOG);
}

static void montauk_stop(void) {
    if (!g_montauk)
        return;
    struct child *c = g_montauk;
    g_montauk = NULL;
    stop_child(c, SIGTERM, MONTAUK_STOP_MS);
    char s[32];
    status_str(c, s, sizeof(s));
    kv("montauk.exit", "%s", s);
    say("montauk stopped (%s)", s);
}

// fork with no exec: The child in a group of its own with no signal blocked,
// and known to reap() in the parent. The child's pid in the parent with *c
// set, 0 in the child, -1 with errno where there is no child.
static pid_t fork_child(struct child **c) {
    if (g_nchild >= MAX_CHILDREN) {
        errno = EAGAIN;
        return -1;
    }
    pid_t pid = fork();
    if (pid < 0)
        return -1;
    if (pid == 0) {
        sigset_t none;
        sigemptyset(&none);
        sigprocmask(SIG_SETMASK, &none, NULL);
        setpgid(0, 0);
        return 0;
    }
    setpgid(pid, pid);
    *c = &g_child[g_nchild++];
    (*c)->pid = pid;
    (*c)->done = 0;
    (*c)->status = 0;
    return pid;
}

// 1 online, 0 offline, -1 for a CPU with no switch, as cpu0 has none on x86.
static int cpu_online(int cpu) {
    char path[96], buf[8];
    snprintf(path, sizeof(path), CPU_SYS "/cpu%d/online", cpu);
    read_line(path, buf, sizeof(buf), "");
    return buf[0] ? buf[0] == '1' : -1;
}

// The highest CPU that is online and can go offline, or -1.
static int last_online(void) {
    for (int cpu = g_cpus - 1; cpu >= 1; cpu--)
        if (cpu_online(cpu) == 1)
            return cpu;
    return -1;
}

// One write to a CPU's online file: 0 or its errno. It returns when the
// kernel's hotplug of the CPU has ended, however long that is.
static int online_write(int cpu, int on) {
    char path[96];
    snprintf(path, sizeof(path), CPU_SYS "/cpu%d/online", cpu);
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0)
        return errno;
    ssize_t r;
    do
        r = write(fd, on ? "1" : "0", 1);
    while (r < 0 && errno == EINTR);
    int e = r == 1 ? 0 : r < 0 ? errno : EIO;
    close(fd);
    return e;
}

// CPUs lo to hi set online or offline, the highest first, by a child of the
// init's own: A kernel that deadlocks in a hotplug holds whoever wrote, and
// the init goes on to send what it has. 0, the errno of the first write that
// failed, or ETIMEDOUT with g_hotplug_stuck set where the child had not
// returned after HOTPLUG_MS.
static int cpus_set(int lo, int hi, int on) {
    if (g_hotplug_stuck)
        return ETIMEDOUT;
    struct child *c = NULL;
    pid_t pid = fork_child(&c);
    if (pid < 0)
        return errno;
    if (pid == 0) {
        int first = 0;
        for (int cpu = hi; cpu >= lo; cpu--) {
            int e = online_write(cpu, on);
            if (e && !first)
                first = e;
        }
        _exit(first > 0 && first < 126 ? first : first ? 125 : 0);
    }
    if (!wait_child(c, HOTPLUG_MS)) {
        g_hotplug_stuck = 1;
        kill_group(c);
        return ETIMEDOUT;
    }
    g_ncpu = cpus_online();
    return WIFEXITED(c->status) ? WEXITSTATUS(c->status) : EINTR;
}

static const char *hotplug_error(int e) {
    return e == ETIMEDOUT ? "a hotplug write has not returned" : strerror(e);
}

// narrow: The upper half of the guest's CPUs goes offline ahead of the attach,
// as a bench's narrow width takes them, so the scheduler loads, runs and
// unloads on the narrowed guest. They stay down until widen or the power-off.
static void phase_narrow(void) {
    if (!g_want[P_NARROW])
        return;
    long t0 = now_ms();
    int keep = (g_cpus + 1) / 2;
    if (g_cpus < 2) {
        phase_end(P_NARROW, "fail", t0, "the guest has one CPU");
        return;
    }
    say("phase narrow: cpu%d to cpu%d going offline", keep, g_cpus - 1);
    int e = cpus_set(keep, g_cpus - 1, 0);
    kv("narrow.online", "%d", g_ncpu);
    if (e || g_ncpu != keep)
        phase_end(P_NARROW, "fail", t0, "%d of %d CPUs online, wanted %d%s%s", g_ncpu, g_cpus, keep,
                  e ? ": " : "", e ? hotplug_error(e) : "");
    else
        phase_end(P_NARROW, "ok", t0, "%d of %d CPUs online", g_ncpu, g_cpus);
}

// widen: Every CPU comes back, after the detach: The order PRISM keeps on a
// host, where no CPU comes back while a scheduler is loaded or its disable
// runs.
static void phase_widen(void) {
    if (!g_want[P_WIDEN])
        return;
    long t0 = now_ms();
    int was = g_ncpu = cpus_online();
    if (was == g_cpus) {
        phase_end(P_WIDEN, "skip", t0, "every CPU is online");
        return;
    }
    say("phase widen: %d CPUs coming back", g_cpus - was);
    int e = cpus_set(1, g_cpus - 1, 1);
    char st[64];
    sched_state(st, sizeof(st));
    kv("widen.online", "%d", g_ncpu);
    if (e || g_ncpu != g_cpus)
        phase_end(P_WIDEN, "fail", t0, "%d of %d CPUs online%s%s", g_ncpu, g_cpus, e ? ": " : "",
                  e ? hotplug_error(e) : "");
    else
        phase_end(P_WIDEN, "ok", t0, "%d of %d CPUs online, state=%s", g_ncpu, g_cpus, st);
}

// offline's disturbance of its load: The guest's last online CPU goes down
// OFFLINE_LEAD_MS into the load, stays down for the cell's duration and no
// less than OFFLINE_MIN_S, and comes back OFFLINE_TAIL_MS ahead of the load's
// end.
static struct {
    int cpu;
    long hold_ms, down_at, up_at;
    int down_err, up_err;
    long long seq0;
} g_off;

static long offline_hold_s(void) { return g_duration > OFFLINE_MIN_S ? g_duration : OFFLINE_MIN_S; }

static void offline_tick(long t0) {
    long now = now_ms();
    if (!g_off.down_at && now - t0 >= OFFLINE_LEAD_MS) {
        say("phase offline: cpu%d going offline for %ld s", g_off.cpu, g_off.hold_ms / 1000);
        g_off.down_err = cpus_set(g_off.cpu, g_off.cpu, 0);
        g_off.down_at = now_ms();
        // A CPU that never went down has nothing to wait out.
        if (g_off.down_err)
            g_off.up_at = g_off.down_at;
    } else if (g_off.down_at && !g_off.up_at && now - g_off.down_at >= g_off.hold_ms) {
        g_off.up_err = cpus_set(g_off.cpu, g_off.cpu, 1);
        g_off.up_at = now_ms();
        say("phase offline: cpu%d back", g_off.cpu);
    }
}

// The disturbance's end: The CPU back where the load ended ahead of it, and
// what it did written into detail. 1 where the CPU went down, stayed down as
// long as asked and is online again.
static int offline_close(char *detail, size_t n) {
    if (g_off.down_at && !g_off.up_at) {
        g_off.up_err = cpus_set(g_off.cpu, g_off.cpu, 1);
        g_off.up_at = now_ms();
    }
    long down_ms = g_off.down_err ? 0 : g_off.up_at - g_off.down_at;
    long long seq = sched_enable_seq();
    int back = cpu_online(g_off.cpu) == 1;
    kv("offline.cpu", "%d", g_off.cpu);
    kv("offline.down_ms", "%ld", down_ms);
    if (g_off.seq0 >= 0 && seq >= 0)
        kv("offline.enables", "%lld", seq - g_off.seq0);
    if (!g_off.down_at)
        snprintf(detail, n, "; cpu%d never went down, the load ending first", g_off.cpu);
    else if (g_off.down_err)
        snprintf(detail, n, "; cpu%d did not go down: %s", g_off.cpu, hotplug_error(g_off.down_err));
    else if (g_off.up_err || !back)
        snprintf(detail, n, "; cpu%d down %ld ms and not back%s%s", g_off.cpu, down_ms,
                 g_off.up_err ? ": " : "", g_off.up_err ? hotplug_error(g_off.up_err) : "");
    else if (down_ms < g_off.hold_ms)
        snprintf(detail, n, "; cpu%d down %ld ms of %ld, the load ending first", g_off.cpu, down_ms,
                 g_off.hold_ms);
    else if (g_off.seq0 >= 0 && seq >= 0)
        snprintf(detail, n, "; cpu%d down %ld ms, %lld enables since", g_off.cpu, down_ms,
                 seq - g_off.seq0);
    else
        snprintf(detail, n, "; cpu%d down %ld ms", g_off.cpu, down_ms);
    return g_off.down_at && !g_off.down_err && !g_off.up_err && back && down_ms >= g_off.hold_ms;
}

// The flapper: One CPU offline and back, over and over, until SIGTERM, then
// the CPU back and its writes counted into FLAP_TALLY: Those that went
// through, those that failed and the first errno.
static volatile sig_atomic_t g_flap_stop;

static void flap_stop(int sig) {
    (void)sig;
    g_flap_stop = 1;
}

static void flap_run(int cpu) {
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = flap_stop;
    sigaction(SIGTERM, &sa, NULL);
    long writes = 0, failed = 0;
    int first = 0;
    while (!g_flap_stop) {
        for (int on = 0; on <= 1; on++) {
            int e = online_write(cpu, on);
            if (!e) {
                writes++;
                continue;
            }
            failed++;
            if (!first)
                first = e;
        }
        if (!writes)
            sleep_ms(10);
    }
    online_write(cpu, 1);
    int fd = open(FLAP_TALLY, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    if (fd >= 0) {
        dprintf(fd, "%ld %ld %d\n", writes, failed, first);
        close(fd);
    }
    _exit(0);
}

static struct child *g_flap;
static long g_flap_t0;
static int g_flap_cpu = -1;

// flap: From here until the detach has ended a child takes the guest's last
// online CPU offline and back, over and over: A scheduler's disable racing
// hotplug writes, the two that serialize on cpu_hotplug_lock and deadlocked
// 7.1.1 and later. flap_end writes its record.
static void phase_flap(void) {
    if (!g_want[P_FLAP])
        return;
    g_flap_t0 = now_ms();
    if (!is_none() && !g_attached) {
        phase_end(P_FLAP, "skip", g_flap_t0, "scheduler not attached");
        return;
    }
    g_flap_cpu = last_online();
    if (g_flap_cpu < 0) {
        phase_end(P_FLAP, "fail", g_flap_t0, "no CPU beside cpu0 is online");
        return;
    }
    if (g_hotplug_stuck) {
        phase_end(P_FLAP, "fail", g_flap_t0, "cpu%d: %s", g_flap_cpu, hotplug_error(ETIMEDOUT));
        return;
    }
    unlink(FLAP_TALLY);
    pid_t pid = fork_child(&g_flap);
    if (pid < 0) {
        phase_end(P_FLAP, "fail", g_flap_t0, "fork: %s", strerror(errno));
        return;
    }
    if (pid == 0)
        flap_run(g_flap_cpu);
    say("phase flap: cpu%d going offline and back until the detach has ended", g_flap_cpu);
    sleep_ms(FLAP_LEAD_MS);
}

static void flap_end(void) {
    if (!g_flap)
        return;
    kill(g_flap->pid, SIGTERM);
    int left = wait_child(g_flap, HOTPLUG_MS);
    if (!left) {
        g_hotplug_stuck = 1;
        kill_group(g_flap);
    }
    char tally[64];
    read_line(FLAP_TALLY, tally, sizeof(tally), "");
    long writes = 0, failed = 0;
    int first = 0;
    sscanf(tally, "%ld %ld %d", &writes, &failed, &first);
    g_ncpu = cpus_online();
    kv("flap.cpu", "%d", g_flap_cpu);
    kv("flap.writes", "%ld", writes);
    kv("flap.failed", "%ld", failed);
    if (!left)
        phase_end(P_FLAP, "fail", g_flap_t0, "cpu%d: %s after %d s", g_flap_cpu,
                  hotplug_error(ETIMEDOUT), HOTPLUG_MS / 1000);
    else if (!writes)
        phase_end(P_FLAP, "fail", g_flap_t0, "cpu%d: no write went through%s%s", g_flap_cpu,
                  first ? ": " : "", first ? strerror(first) : "");
    else if (cpu_online(g_flap_cpu) != 1)
        phase_end(P_FLAP, "fail", g_flap_t0, "cpu%d is offline after %ld writes", g_flap_cpu, writes);
    else
        phase_end(P_FLAP, "ok", g_flap_t0, "cpu%d: %ld writes, %ld failed", g_flap_cpu, writes,
                  failed);
    g_flap = NULL;
}

static uint32_t fnv1a(const char *s) {
    uint32_t h = 2166136261u;
    for (; *s; s++)
        h = (h ^ (uint8_t)*s) * 16777619u;
    return h;
}

static int clampi(int v, int lo, int hi) { return v < lo ? lo : v > hi ? hi : v; }

static void workload_argv(int w, long d, char *argv[], char store[][32]) {
    int n = g_ncpu, k = 0;
    argv[k++] = (char *)WORKLOAD[w];
#define ARG(...) (snprintf(store[k], 32, __VA_ARGS__), argv[k] = store[k], k++)
    switch (w) {
    case 0: // held: pinned hogs on all but one CPU against continuous fsync writers
        ARG("held");
        ARG("%d", n > 1 ? n - 1 : 1);
        ARG("%d", clampi(n / 2, 1, 4));
        ARG("%ld", d);
        ARG("150");
        ARG("%s", SCRATCH);
        break;
    case 1:
        ARG("all");
        ARG("%d", n * 4);
        ARG("%ld", d);
        ARG("4");
        ARG("%s", SCRATCH);
        break;
    case 2:
        ARG("%ld", d);
        ARG("%d", clampi(n / 2, 1, 16));
        ARG("0");
        break;
    case 3:
        ARG("%ld", d);
        ARG("%d", n > 2 ? n : 2);
        ARG("4");
        ARG("%s", SCRATCH);
        break;
    case 4:
        ARG("%ld", d);
        ARG("%d", n * 2);
        ARG("%u", fnv1a(g_cell));
        break;
    }
#undef ARG
    argv[k] = NULL;
}

static void load_phase(int p) {
    long t0 = now_ms();
    if (!g_want[p]) {
        phase_end(p, "skip", t0, "not requested");
        return;
    }
    if (!is_none() && !g_attached) {
        phase_end(p, "skip", t0, "scheduler not attached");
        return;
    }
    // How long the workloads run: The cell's duration, and for offline its
    // lead, its hold and its tail.
    long d = g_duration;
    if (p == P_OFFLINE) {
        memset(&g_off, 0, sizeof(g_off));
        g_off.cpu = last_online();
        if (g_off.cpu < 0) {
            phase_end(p, "fail", t0, "no CPU beside cpu0 is online");
            return;
        }
        g_off.hold_ms = offline_hold_s() * 1000L;
        g_off.seq0 = sched_enable_seq();
        d = (OFFLINE_LEAD_MS + OFFLINE_TAIL_MS) / 1000 + offline_hold_s();
    }
    montauk_start();
    t0 = now_ms();
    char logp[128];
    snprintf(logp, sizeof(logp), WORK "/phase-%s.log", PHASE[p]);
    int lfd = open_log(logp);
    int ws[NWORK], nw = 0;
    if (p == P_MIXED || p == P_OFFLINE)
        for (int w = 0; w < NWORK; w++)
            ws[nw++] = w;
    else
        ws[nw++] = p - P_STRAND;
    struct child *c[NWORK];
    int eno[NWORK];
    for (int i = 0; i < nw; i++) {
        char *argv[16];
        char store[16][32];
        workload_argv(ws[i], d, argv, store);
        c[i] = spawn(argv, lfd, lfd, &eno[i]);
        if (!c[i] && lfd >= 0)
            dprintf(lfd, "vmm-init: exec %s: %s\n", WORKLOAD[ws[i]], strerror(eno[i]));
    }
    long end = t0 + d * 1000L + WORKLOAD_GRACE_MS;
    long beat = t0 + HEARTBEAT_MS;
    int timed_out = 0;
    for (;;) {
        reap();
        int running = 0;
        for (int i = 0; i < nw; i++)
            running |= c[i] && !c[i]->done;
        if (!running)
            break;
        if (now_ms() >= end) {
            timed_out = 1;
            break;
        }
        if (now_ms() >= beat) {
            say("phase %s still running, %ld s", PHASE[p], (now_ms() - t0) / 1000);
            beat += HEARTBEAT_MS;
        }
        if (p == P_OFFLINE)
            offline_tick(t0);
        sleep_ms(POLL_MS);
    }
    // A workload whose main process left can still have children in its group.
    for (int i = 0; i < nw; i++) {
        if (!c[i])
            continue;
        kill_group(c[i]);
        wait_child(c[i], KILL_REAP_MS);
    }
    reap();
    if (lfd >= 0)
        close(lfd);

    int work_ok = 1;
    char detail[768] = "";
    size_t used = 0;
    for (int i = 0; i < nw; i++) {
        const char *name = WORKLOAD[ws[i]] + 5;
        char s[48];
        if (!c[i])
            snprintf(s, sizeof(s), "exec:%d", eno[i]);
        else if (timed_out && WIFSIGNALED(c[i]->status) && WTERMSIG(c[i]->status) == SIGKILL)
            snprintf(s, sizeof(s), "killed at %lds", d + WORKLOAD_GRACE_MS / 1000);
        else
            status_str(c[i], s, sizeof(s));
        if (!c[i] || !exited_ok(c[i]))
            work_ok = 0;
        int w = snprintf(detail + used, sizeof(detail) - used, "%s%s rc=%s", used ? ", " : "",
                         name, s);
        if (w > 0 && used + (size_t)w < sizeof(detail))
            used += (size_t)w;
    }

    char st[64], ops[128], k[64];
    if (p == P_OFFLINE) {
        if (!offline_close(detail + used, sizeof(detail) - used))
            work_ok = 0;
        used = strlen(detail);
        // A scheduler that restarts on a hotplug is between two enables for
        // a moment.
        long settled = now_ms() + OFFLINE_SETTLE_MS;
        for (;;) {
            reap();
            sched_state(st, sizeof(st));
            if (is_none() || g_schedc->done || !strcmp(st, "enabled") || now_ms() >= settled)
                break;
            sleep_ms(POLL_MS);
        }
    }
    sched_state(st, sizeof(st));
    sched_ops(ops, sizeof(ops));
    snprintf(k, sizeof(k), "health.%s.state", PHASE[p]);
    kv(k, "%s", st);
    snprintf(k, sizeof(k), "health.%s.ops", PHASE[p]);
    kv(k, "%s", ops);
    int healthy = 1;
    if (!is_none()) {
        reap();
        int alive = !g_schedc->done;
        snprintf(k, sizeof(k), "health.%s.alive", PHASE[p]);
        kv(k, "%s", alive ? "yes" : "no");
        healthy = alive && !strcmp(st, "enabled") &&
                  (!g_sched.ops[0] || !strcmp(ops, g_sched.ops));
        snprintf(detail + used, sizeof(detail) - used, "; health %s (state=%s ops=%s alive=%s)",
                 healthy ? "ok" : "bad", st, ops, alive ? "yes" : "no");
    }
    phase_end(p, work_ok && healthy ? "ok" : "fail", t0, "%s", detail);
    char name[64];
    snprintf(name, sizeof(name), "phase-%s.log", PHASE[p]);
    send_file(name, logp, CAP_PHASE_LOG);
}

// The reason the kernel gives in its log for the scheduler it last put out, in
// its own words: "runnable task stall", "disabled by sysrq-S". Empty where the
// log has none.
static void last_reason(const char *log, char *why, size_t n) {
    static const char before[] = "\" disabled (";
    why[0] = '\0';
    for (const char *p = log; (p = strstr(p, "sched_ext: BPF scheduler \"")); p++) {
        const char *end = p + strcspn(p, "\n"), *at = strstr(p, before);
        if (!at || at >= end)
            continue;
        at += sizeof(before) - 1;
        while (end > at && end[-1] != ')')
            end--;
        if (end > at)
            snprintf(why, n, "%.*s", (int)(end - 1 - at), at);
    }
}

// Whether phase p has no scheduler to end, its record written where so.
static int none_to_end(int p, long t0) {
    if (!is_none() && g_attached)
        return 0;
    phase_end(p, "skip", t0, "%s", is_none() ? "kind none" : "scheduler not attached");
    return 1;
}

// The end of a phase that had the kernel put the scheduler out: ok where the
// kernel says it was for `want` and the scheduler's program then left by
// itself. How it exited is the ticket's to judge.
static void put_out(int p, long t0, const char *want, const char *did) {
    char st[64], s[32], why[128];
    long end = now_ms() + DETACH_STATE_MS;
    for (;;) {
        sched_state(st, sizeof(st));
        if (!strcmp(st, "disabled") || now_ms() >= end)
            break;
        sleep_ms(POLL_MS);
    }
    int left = wait_child(g_schedc, DETACH_EXIT_MS);
    status_str(g_schedc, s, sizeof(s));
    kmsg_drain();
    struct stat kept;
    char *log = stat(WORK "/kmsg.txt", &kept) == 0 ? slurp(WORK "/kmsg.txt", (size_t)kept.st_size, NULL) : NULL;
    last_reason(log ? log : "", why, sizeof(why));
    free(log);
    int ok = left && !strcmp(st, "disabled") && !strcmp(why, want);
    phase_end(p, ok ? "ok" : "fail", t0, "%s: state=%s, the kernel's reason: %s, exit=%s%s", did, st,
              why[0] ? why : "none", s, left ? "" : " after 15 s");
    if (left)
        sched_finish();
}

// A child of the init's own that stays on cpu and never sleeps: A real-time
// thread where `over`, of the lowest priority, so the kernel's own still run
// there; else a task of the scheduler's, by its policy where the scheduler took
// only the tasks that ask for it. It exits with the errno of what it was
// refused.
static struct child *spin_on(int cpu, int over) {
    struct child *c = NULL;
    pid_t pid = fork_child(&c);
    if (pid != 0)
        return pid < 0 ? NULL : c;
    char all[8];
    read_line(SCX "/switch_all", all, sizeof(all), "1");
    int policy = over ? SCHED_FIFO : strcmp(all, "0") ? SCHED_OTHER : SCHED_EXT;
    struct sched_param prio = {.sched_priority = over ? 1 : 0};
    cpu_set_t one;
    CPU_ZERO(&one);
    CPU_SET(cpu, &one);
    if (sched_setaffinity(0, sizeof(one), &one) != 0 || sched_setscheduler(0, policy, &prio) != 0)
        _exit(errno);
    for (;;)
        ;
}

// Keeps the init off cpu, or lets it run on every CPU again where that is -1.
static void stay_off(int cpu) {
    cpu_set_t on;
    CPU_ZERO(&on);
    for (int i = 0; i < g_cpus; i++)
        if (i != cpu)
            CPU_SET(i, &on);
    sched_setaffinity(0, sizeof(on), &on);
}

// stall: A real-time thread holds the guest's last online CPU over a task of
// the scheduler's that may run nowhere else, until the kernel's own watchdog
// puts the scheduler out for the task that does not run. What would let the
// task run is off first: A limit on real-time tasks, and the deadline server
// that a 7.x kernel gives sched_ext's tasks a share of each CPU by. The init
// stays off the CPU, where a scheduler may seat a task it wakes, and lets it go
// as soon as the kernel has begun, which may need it to finish.
static void phase_stall(void) {
    if (!g_want[P_STALL])
        return;
    long t0 = now_ms();
    if (none_to_end(P_STALL, t0))
        return;
    int cpu = last_online();
    if (cpu < 0) {
        phase_end(P_STALL, "fail", t0, "no CPU beside cpu0 is online");
        return;
    }
    char server[96], share[32], st[64], did[96];
    snprintf(server, sizeof(server), EXT_SERVER "/cpu%d/runtime", cpu);
    write_str(RT_RUNTIME, "-1");
    write_str(server, "0");
    read_line(server, share, sizeof(share), "none");
    kv("stall.cpu", "%d", cpu);
    kv("stall.server", "%s", share);
    say("phase stall: cpu%d held until the kernel puts the scheduler out", cpu);
    stay_off(cpu);
    struct child *spin[2];
    int refused = 0;
    for (int i = 0; i < 2; i++)
        if (!(spin[i] = spin_on(cpu, i)))
            refused = errno;
    long said = t0;
    for (;;) {
        reap();
        for (int i = 0; i < 2 && !refused; i++)
            if (spin[i]->done)
                refused = WIFEXITED(spin[i]->status) ? WEXITSTATUS(spin[i]->status) : EINTR;
        sched_state(st, sizeof(st));
        if (refused || strcmp(st, "enabled") || now_ms() - t0 >= STALL_MS)
            break;
        if (now_ms() - said >= HEARTBEAT_MS) {
            said = now_ms();
            say("cpu%d still held, %ld s", cpu, (said - t0) / 1000);
        }
        sleep_ms(POLL_MS);
    }
    long held = now_ms() - t0;
    for (int i = 1; i >= 0; i--) {
        if (!spin[i])
            continue;
        kill_group(spin[i]);
        wait_child(spin[i], KILL_REAP_MS);
    }
    stay_off(-1);
    kv("stall.held_ms", "%ld", held);
    if (refused) {
        phase_end(P_STALL, "fail", t0, "cpu%d not held: %s", cpu, strerror(refused));
        return;
    }
    snprintf(did, sizeof(did), "cpu%d held %ld ms", cpu, held);
    if (!strcmp(st, "enabled")) {
        phase_end(P_STALL, "fail", t0, "%s and the scheduler is still enabled, its deadline server's runtime %s",
                  did, share);
        return;
    }
    put_out(P_STALL, t0, "runnable task stall", did);
}

// Waits until it is `after` ms since the attach, in one wait on the end of the
// scheduler's program: But for a console line every HEARTBEAT_MS, nothing of
// this process's wakes beside the scheduler. How many ms after the attach it
// is then: More where the phases ahead took longer, and fewer where the program
// ended first.
static long wait_since_attach(long after) {
    reap();
    struct pollfd end = {.fd = g_schedc->done ? -1 : (int)syscall(SYS_pidfd_open, g_schedc->pid, 0), .events = POLLIN};
    for (;;) {
        long ms = now_ms() - g_attached_at, left = after - ms;
        if (left <= 0 || g_schedc->done || end.revents) {
            if (end.fd >= 0)
                close(end.fd);
            return ms;
        }
        if (poll(&end, 1, left < HEARTBEAT_MS ? (int)left : HEARTBEAT_MS) == 0 && left > HEARTBEAT_MS)
            say("SysRq-S in %ld s", (left - HEARTBEAT_MS) / 1000);
    }
}

// sysrq: SysRq-S, the kernel's own way to put out a scheduler that has done
// nothing wrong, g_sysrq_after_ms after its attach.
static void phase_sysrq(void) {
    if (!g_want[P_SYSRQ])
        return;
    long t0 = now_ms();
    if (none_to_end(P_SYSRQ, t0))
        return;
    long ms = wait_since_attach(g_sysrq_after_ms);
    int fd = open(SYSRQ, O_WRONLY | O_CLOEXEC);
    ssize_t w = fd < 0 ? -1 : write(fd, "S", 1);
    int e = w == 1 ? 0 : w < 0 ? errno : EIO;
    if (fd >= 0)
        close(fd);
    if (e) {
        phase_end(P_SYSRQ, "fail", t0, "%s: %s", SYSRQ, strerror(e));
        return;
    }
    char did[64];
    snprintf(did, sizeof(did), "SysRq-S %ld ms after the attach", ms);
    kv("sysrq.after_ms", "%ld", ms);
    put_out(P_SYSRQ, t0, "disabled by sysrq-S", did);
}

static void phase_detach(void) {
    long t0 = now_ms();
    if (!g_want[P_DETACH]) {
        phase_end(P_DETACH, "skip", t0, "not requested");
        return;
    }
    if (is_none()) {
        phase_end(P_DETACH, "skip", t0, "kind none");
        return;
    }
    if (!g_attached) {
        phase_end(P_DETACH, "skip", t0, "scheduler not attached");
        return;
    }
    char st[64], s[32];
    reap();
    if (g_schedc->done) {
        status_str(g_schedc, s, sizeof(s));
        sched_state(st, sizeof(st));
        kv("detach.state", "%s", st);
        kv("detach.ms", "0");
        phase_end(P_DETACH, "fail", t0, "scheduler exited %s before detach (state=%s)", s, st);
        sched_finish();
        return;
    }
    // A scheduler the kernel threw out while its process ran on reads
    // disabled already, and its exit and the state after would pass it.
    char before[64], was[96] = "";
    sched_state(before, sizeof(before));
    int was_enabled = !strcmp(before, "enabled");
    if (!was_enabled)
        snprintf(was, sizeof(was), ", %s as detach began", before);
    kill(g_schedc->pid, SIGINT);
    int killed = !wait_child(g_schedc, DETACH_EXIT_MS);
    if (killed) {
        kill_group(g_schedc);
        wait_child(g_schedc, KILL_REAP_MS);
    }
    long end = now_ms() + DETACH_STATE_MS;
    for (;;) {
        sched_state(st, sizeof(st));
        if (!strcmp(st, "disabled") || now_ms() >= end)
            break;
        sleep_ms(POLL_MS);
    }
    kv("detach.state", "%s", st);
    kv("detach.ms", "%ld", now_ms() - t0);
    status_str(g_schedc, s, sizeof(s));
    int ok = was_enabled && !killed && exited_ok(g_schedc) && !strcmp(st, "disabled");
    phase_end(P_DETACH, ok ? "ok" : "fail", t0, "exit=%s state=%s%s%s", s, st,
              killed ? " (SIGKILL after 15 s)" : "", was);
    sched_finish();
}

static void finish(void) {
    sched_finish();
    montauk_stop();
    kmsg_drain();
    send_file("kmsg.txt", WORK "/kmsg.txt", CAP_KMSG);
    int out = open_log(WORK "/sched_ext.txt");
    if (out >= 0) {
        dump_tree(out, SCX, 0);
        close(out);
        send_file("sched_ext.txt", WORK "/sched_ext.txt", CAP_OTHER);
    }
    send_file("montauk.log", WORK "/montauk.log", CAP_PHASE_LOG);
    // A .prom file is a run of whole scrapes; a tail cut would start mid-scrape,
    // so one over the cap is named and skipped rather than sent cut.
    DIR *pd = opendir(PROM_DIR);
    if (pd) {
        struct dirent *e;
        while ((e = readdir(pd))) {
            size_t nl = strlen(e->d_name);
            if (nl < 6 || strcmp(e->d_name + nl - 5, ".prom"))
                continue;
            char path[600];
            snprintf(path, sizeof(path), "%s/%s", PROM_DIR, e->d_name);
            struct stat ps;
            if (stat(path, &ps) != 0)
                continue;
            if (ps.st_size > CAP_PROM)
                kv("file.prom.skipped", "%s %lld", e->d_name, (long long)ps.st_size);
            else
                send_file(e->d_name, path, CAP_PROM);
        }
        closedir(pd);
    }
    kv("done", "1");
    res_write("@@END\n", 6);
    if (g_res_virtio)
        sleep_ms(VIRTIO_SETTLE_MS);
    else
        drain(g_res);
    sync();
    umount2(SCRATCH, MNT_DETACH);
    say("results complete, powering off");
    drain(1);
    reboot(RB_POWER_OFF);
    say("reboot(RB_POWER_OFF) failed: %s", strerror(errno));
    for (;;) {
        reap();
        sleep_ms(1000);
    }
}

int main(void) {
    setup_fs();
    if (fcntl(1, F_GETFD) < 0) {
        int con = open("/dev/console", O_RDWR | O_NOCTTY);
        if (con >= 0) {
            dup2(con, 0);
            dup2(con, 1);
            dup2(con, 2);
            if (con > 2)
                close(con);
        }
    }
    setenv("PATH", "/bin:/usr/bin", 1);
    setenv("HOME", "/tmp", 1);
    struct rlimit unlimited = {RLIM_INFINITY, RLIM_INFINITY};
    setrlimit(RLIMIT_MEMLOCK, &unlimited);

    parse_cmdline();
    say("PRISM guest init, cell %s, duration %ld s", g_cell, g_duration);
    open_results();
    g_kmsg = open("/dev/kmsg", O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    kv("cell", "%s", g_cell);
    say_identity();
    load_modules();
    mount_scratch();
    read_sched_conf();
    kv("sched.kind", "%s", g_sched.kind);
    kv("sched.label", "%s", g_sched.label);
    say("scheduler %s (%s) binary=%s ops=%s objects=%d", g_sched.label, g_sched.kind,
        g_sched.binary[0] ? g_sched.binary : "-", g_sched.ops[0] ? g_sched.ops : "any",
        g_sched.nobj);
    kmsg_drain();

    phase_veristat();
    kmsg_drain();
    phase_narrow();
    phase_attach();
    kmsg_drain();
    phase_bench();
    kmsg_drain();
    for (int p = P_STRAND; p <= P_MIXED; p++) {
        load_phase(p);
        kmsg_drain();
    }
    if (g_want[P_OFFLINE]) {
        load_phase(P_OFFLINE);
        kmsg_drain();
    }
    montauk_stop();
    phase_stall();
    phase_sysrq();
    phase_flap();
    phase_detach();
    flap_end();
    phase_widen();
    finish();
    return 0;
}
