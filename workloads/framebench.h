// framebench.h: what framebench's core asks of the side that builds it, and
// what it hands back.
//
// The core, framebench_core.c, is the synthetic game: its threads, its frame
// and its measures. A side compiles the core beside a file of its own that
// defines every function under THE SIDE DEFINES, checks a run and calls
// fb_calibrate() and fb_run(). PRISM's side is framebench.c, for Linux.
//
// A piece one side alone runs sits behind a gate that side's compiler line
// sets, for the core and its own file alike: FB_HUB and FB_BG_SPAWN are
// PRISM's, FB_SEMAPHORE is a Win32 side's.
#ifndef FRAMEBENCH_H
#define FRAMEBENCH_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define FB_MAX_WORKERS 128
#define FB_MAX_JOBS    1024
#define FB_MAX_FRAMES  (1u << 20)
#define FB_MAX_WAKES   (1u << 22)
#define FB_MAX_AUDIO   (1u << 18)
#define FB_NAME_MAX    15   // a thread's name, without its NUL

// How main releases the workers each frame. The scheduler pays one wake per
// woken thread whatever the primitive, so the modes differ in how many wakes
// the frame asks for and who issues them, which is what a game's job system
// decides: broadcast is one wake of every worker on one word (fsync's shape);
// each wakes every worker on its own word, one call per worker (a semaphore
// per worker); spin has the workers poll for spin_ns before they block, so a
// release that lands inside the window wakes nobody (what most engines do);
// cascade wakes worker 0 alone and each worker wakes the next, so the wakes
// spread across CPUs instead of queuing on main.
enum fb_wake {
	FB_WAKE_BROADCAST,
	FB_WAKE_EACH,
	FB_WAKE_SPIN,
	FB_WAKE_CASCADE,
#ifdef FB_SEMAPHORE
	FB_WAKE_SEMAPHORE,   // the pool released by a counted semaphore and joined by an event
#endif
};

// A run, checked by the side before the core sees it. What the calibrated
// loop burns is in microseconds of work, and what a clock measures is in ns.
struct fb_cfg {
	uint64_t ipu_milli;                // quantum iterations a millisecond of work: fb_calibrate()'s answer
	uint64_t duration_ns, warmup_ns;
	uint32_t workers, jobs;            // 1..FB_MAX_WORKERS, 1..FB_MAX_JOBS
	uint32_t job_us_min, job_us_max;   // min <= max
	uint32_t sim_us, render_us, submit_us;
	uint64_t gpu_ns;
	uint32_t inflight;                 // >= 1
	uint32_t audio_us;
	uint64_t audio_period_ns;          // 0: no audio thread
	bool     audio_rt;
	uint32_t input_hz;                 // 0: no input thread
	uint32_t cap_hz;                   // 0: uncapped
	uint64_t cap_spin_ns;              // > 0 only with cap_hz: fb_nap() while more than this is left, then a spin on the clock
	uint32_t wake_mode;                // an fb_wake
	uint64_t spin_ns;                  // > 0 where wake_mode is FB_WAKE_SPIN
	uint32_t bg_hogs;                  // 0..FB_MAX_WORKERS
#ifdef FB_HUB
	uint32_t hub_rpcs, hub_us, worker_rpc_every;
#endif
#ifdef FB_BG_SPAWN
	uint64_t bg_spawn_ns;              // 0: no spawner
#endif
};

enum fb_stream { FB_STREAM_FRAME, FB_STREAM_WAKE, FB_STREAM_AUDIO };
enum fb_key {
	FB_KEY_FRAMES,
	FB_KEY_MEASURED_NS,
	FB_KEY_STUTTERS,
	FB_KEY_STUTTER_NS,
	FB_KEY_JOB_WAKES,
	FB_KEY_AUDIO_PERIODS,
	FB_KEY_AUDIO_RT,
};

// THE CORE DEFINES

uint64_t fb_calibrate(void);                // the best of seven: quantum iterations a millisecond on this machine
int      fb_run(const struct fb_cfg *cfg);  // one run a process: 0, or 1 where a buffer or a thread could not be had; cfg outlives the call
void     fb_work_us(uint32_t us);           // the calibrated burn, for a side's own gated thread
bool     fb_stopped(void);                  // a side's gated thread ends its loop on this
void     fb_stop(void);                     // a side's gated piece that fails ends the run

// THE SIDE DEFINES

// Each stream once, an empty one too, in the order recorded and after every
// thread has joined; then each key once.
void fb_samples(enum fb_stream stream, const uint64_t *ns, uint32_t count);
void fb_summary(enum fb_key key, uint64_t value);

uint64_t fb_now_ns(void);                   // monotonic
void fb_sleep_until(uint64_t deadline_ns);  // on fb_now_ns()'s clock; returns at once when the deadline is past
void fb_sleep_for(uint64_t ns);
void fb_nap(void);                          // the short sleep a game's limiter calls: a 1 ms nanosleep, Sleep(1)

typedef _Atomic int32_t fb_word;
void fb_wait(fb_word *word, int32_t seen);  // sleeps while *word == seen; may return early, and the core checks again
void fb_wake_one(fb_word *word);
void fb_wake_all(fb_word *word);

bool fb_timer_start(uint64_t period_ns);    // the input thread's one periodic timer
bool fb_timer_wait(void);                   // to the next expiry; false ends the input thread
bool fb_signal_post(void);                  // input to main; false ends the input thread
bool fb_signal_drain(void);                 // main takes what was posted and never sleeps; false ends the run

void *fb_alloc_zeroed(size_t bytes);        // NULL where it cannot; never freed

struct fb_thread {
	void (*fn)(void *);   // the core fills fn and arg
	void *arg;
	uintptr_t os;         // the side's own
};
bool fb_thread_start(struct fb_thread *t);  // runs t->fn(t->arg) on a new thread; t outlives it
void fb_thread_join(struct fb_thread *t);
void fb_thread_name(const char *stem, int n);  // names the calling thread: stem, or stem then n in decimal where n >= 0
bool fb_rt_priority(void);                  // the calling thread to the side's realtime class; false where refused

#ifdef FB_HUB
// A wineserver-style hub: round trips from main and the workers to one server.
bool fb_hub_start(const struct fb_cfg *cfg);  // clients 0..workers: main is 0, worker i is i + 1
void fb_hub_call(uint32_t client);
void fb_hub_stop(void);                     // frees every caller blocked in fb_hub_call, then joins the hub
#endif

#ifdef FB_BG_SPAWN
void fb_bg_spawn(void *cfg);                // a thread's fn, which the core starts and joins: a process forked and reaped every bg_spawn_ns
#endif

#ifdef FB_SEMAPHORE
void fb_sem_release(uint32_t n);            // adds n permits
void fb_sem_wait(void);                     // takes one permit, sleeping while there is none
void fb_done_set(void);                     // a signal that stays set: One set ahead of the wait is not lost
void fb_done_wait(void);                    // one set releases one wait
#endif

#endif // FRAMEBENCH_H
