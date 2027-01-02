// The guest's first process as a program of the box's own: The functions that
// wait on a scheduler, each over a stand-in for one. The process is taken in
// whole but for the call that powers a guest off, which is not in this program,
// and its main is never run.

#define _GNU_SOURCE
#include <errno.h>
#include <sys/reboot.h>

static int stays_on(int how) {
    (void)how;
    errno = EPERM;
    return -1;
}
#define reboot(how) stays_on(how)
#define main first_process
#include "../guest/vmm-init.c"
#undef main

#include <pthread.h>
#include <stdatomic.h>
#include <sys/prctl.h>

static atomic_long g_steps;
static atomic_int g_ended;

static int traced(void) {
    char *status = slurp("/proc/self/status", 65536, NULL);
    const char *by = status ? strstr(status, "TracerPid:\t") : NULL;
    int held = by && strtol(by + strlen("TracerPid:\t"), NULL, 10) != 0;
    free(status);
    return held;
}

// The stand-in's other thread: The longest its first thread stood still and
// the turns this one took in that time. Where `dies` is not 0 it ends the
// program once the first has been held that many ms, as a watchdog does.
static void *other(void *dies) {
    long steps = -1, since = now_ms(), stood = 0, turns = 0, most = 0;
    while (!atomic_load(&g_ended)) {
        long now = now_ms(), at = atomic_load(&g_steps);
        if (at != steps) {
            steps = at;
            since = now;
            turns = 0;
        }
        turns++;
        if (now - since > stood) {
            stood = now - since;
            most = turns;
        }
        if (*(long *)dies && now - since >= *(long *)dies && traced()) {
            prctl(PR_SET_DUMPABLE, 0);
            abort();
        }
        sleep_ms(1);
    }
    dprintf(1, "STOOD %ld\nTURNS %ld\n", stood, most);
    return NULL;
}

static void step(int times) {
    for (int i = 0; i < times; i++) {
        atomic_fetch_add(&g_steps, 1);
        sleep_ms(1);
    }
}

// A scheduler's program: Two threads, and a BPF object once it is 50 steps in,
// a file of the name a descriptor to one has. Given - it leaves without.
static int program(const char *object, long dies) {
    pthread_t thread;
    if (pthread_create(&thread, NULL, other, &dies) != 0)
        return 8;
    step(50);
    if (!strcmp(object, "-"))
        return 3;
    if (open(object, O_RDWR | O_CREAT | O_CLOEXEC, 0600) < 0)
        return 9;
    step(300);
    atomic_store(&g_ended, 1);
    pthread_join(thread, NULL);
    return 0;
}

// hold MS OBJECT DIES: The program's load held for MS, and how it ended.
static int hold(char *self, char *ms, char *object, char *dies) {
    char *argv[] = {self, "program", object, dies, NULL};
    int e;
    struct child *c = spawn(argv, 1, 2, &e);
    if (!c)
        return 1;
    g_attach_hold_ms = strtol(ms, NULL, 10);
    char why[128] = "", end[32];
    long held = hold_load(c, why, sizeof(why));
    wait_child(c, 60000);
    status_str(c, end, sizeof(end));
    dprintf(1, "HELD %ld\nWHY %s\nEND %s\n", held, why, end);
    return 0;
}

// after MS AGO LIVES: A wait until MS after an attach seen AGO ms ago, beside a
// program that ends by itself LIVES ms in: How many ms after the attach it
// ended and how often this process slept in it.
static int after(char *self, char *ms, char *ago, char *lives) {
    char *argv[] = {self, "lives", lives, NULL};
    int e;
    g_schedc = spawn(argv, 1, 2, &e);
    if (!g_schedc)
        return 1;
    g_attached_at = now_ms() - strtol(ago, NULL, 10);
    struct rusage before, then;
    getrusage(RUSAGE_SELF, &before);
    long since = wait_since_attach(strtol(ms, NULL, 10));
    getrusage(RUSAGE_SELF, &then);
    stop_child(g_schedc, SIGKILL, KILL_REAP_MS);
    dprintf(1, "SINCE %ld\nSLEPT %ld\n", since, then.ru_nvcsw - before.ru_nvcsw);
    return 0;
}

// reason FILE: Why the kernel last put a scheduler out, by the log in FILE.
static int reason(const char *file) {
    char *log = slurp(file, 65536, NULL), why[128];
    if (!log)
        return 1;
    last_reason(log, why, sizeof(why));
    dprintf(1, "REASON %s\n", why);
    free(log);
    return 0;
}

// montauk's command line as the first process reads the image's words for
// it, one word a line, and what it waits for montauk to log.
static int words(const char *file, char *pat, char *cap, int streams) {
    char *conf = slurp(file, 65536, NULL);
    char *argv[MAX_ARGS], *attached = NULL;
    int n = conf ? montauk_conf(conf, pat, cap, streams, argv, MAX_ARGS, &attached) : 0;
    dprintf(1, "WORDS %d\n", n);
    for (int i = 0; i < n; i++)
        dprintf(1, "%s\n", argv[i]);
    dprintf(1, "ATTACHED %s\n", attached ? attached : "");
    free(conf);
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 6 && !strcmp(argv[1], "words"))
        return words(argv[2], argv[3], argv[4], atoi(argv[5]));
    if (argc == 4 && !strcmp(argv[1], "program"))
        return program(argv[2], strtol(argv[3], NULL, 10));
    if (argc == 5 && !strcmp(argv[1], "hold"))
        return hold(argv[0], argv[2], argv[3], argv[4]);
    if (argc == 3 && !strcmp(argv[1], "lives")) {
        sleep_ms(strtol(argv[2], NULL, 10));
        return 0;
    }
    if (argc == 5 && !strcmp(argv[1], "after"))
        return after(argv[0], argv[2], argv[3], argv[4]);
    if (argc == 3 && !strcmp(argv[1], "reason"))
        return reason(argv[2]);
    return 2;
}
