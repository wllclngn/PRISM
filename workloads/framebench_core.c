// framebench's core: a synthetic game for scheduler comparison, the part
// every side builds.
//
// It is based off and adapted from work done by the developers at Igalia for
// scx_lavd. The task graph follows what they measured on Proton games running
// under sched_ext (LPC 2024, LPC 2025): tasks of a few hundred microseconds,
// chained through waits on a word and, where a side builds one, a
// wineserver-style hub at the centre. Every unit of work is a fixed instruction
// count calibrated once, never a timed spin, so a scheduler that delays or
// splits a thread makes the frame take longer and the frame rate is the
// scheduler's result.
//
//   main     simulation, job fan-out/fan-in, hub round trips, input drain
//   job-N    worker pool woken on a word, jobs claimed by atomic index
//   render   frame N while main simulates N+1, hands to submit on a word
//   submit   short command-stream work, queues the frame to the GPU thread
//   gpu      a fixed GPU time per frame, then present (frame timestamp)
//   audio    periodic, in the side's realtime class when permitted
//   input    a periodic timer, signals main
//   bg-N     optional CPU-bound background load
//
// It parses no argv, formats nothing and calls nothing but what framebench.h
// declares, so a side reaches no libc through it. Three rules keep it so on a
// side that links none. Nothing here is an initialiser, a struct copy or a
// copy loop, which a compiler lowers to memset or memcpy. No function holds
// an array, since a frame past a page is probed through the compiler's
// runtime. No count, product or time is a long, which is 32 bits on one side
// and 64 on another.
#include "framebench.h"

#define STUTTER_WIN 20

static const struct fb_cfg *cfg;

static atomic_bool stop;
static atomic_bool measuring;
static atomic_bool audio_rt;
static fb_word worker_gen[FB_MAX_WORKERS];   // per-worker release word, modes each and cascade

static inline void cpu_relax(void)
{
#if defined(__x86_64__) || defined(__i386__)
	__builtin_ia32_pause();
#else
	__asm__ __volatile__("" ::: "memory");
#endif
}

// The unit of work: `iters` steps of one LCG. Kept out of every caller, so
// the loop calibrated is the loop every thread burns.
#ifdef __clang__
__attribute__((noinline))
#else
__attribute__((noipa))
#endif
static uint64_t quantum(uint64_t iters)
{
	uint64_t x = 0x9e3779b97f4a7c15ULL;
	for (uint64_t i = 0; i < iters; i++)
		x = x * 6364136223846793005ULL + 1442695040888963407ULL;
	return x;
}

// The sink is the caller's own stack: One shared sink would bounce a cache
// line between every core and make the work cost depend on placement.
void fb_work_us(uint32_t us)
{
	volatile uint64_t sink = quantum((uint64_t)us * cfg->ipu_milli / 1000);
	(void)sink;
}

bool fb_stopped(void)
{
	return atomic_load(&stop);
}

void fb_stop(void)
{
	atomic_store(&stop, true);
}

// splitmix64 over (frame, job): every arm runs the identical job sizes.
static uint64_t mix(uint64_t x)
{
	x += 0x9e3779b97f4a7c15ULL;
	x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ULL;
	x = (x ^ (x >> 27)) * 0x94d049bb133111ebULL;
	return x ^ (x >> 31);
}

// recorded samples
static uint64_t *frame_ns;   static atomic_uint n_frames;
static uint64_t *wake_ns;    static atomic_uint n_wakes;
static uint64_t *audio_late; static atomic_uint n_audio;
static atomic_uint stutters;
static _Atomic uint64_t stutter_ns;

static void record(uint64_t *buf, atomic_uint *n, uint32_t cap, uint64_t v)
{
	uint32_t i = atomic_fetch_add(n, 1);
	if (i < cap)
		buf[i] = v;
}

// job system
static fb_word job_gen;           // bumped once per frame to release workers
static atomic_int job_next;       // next job index to claim
static fb_word jobs_left;         // main sleeps on this until it reaches 0
static _Atomic uint64_t job_release_ns;
static uint32_t job_size_us[FB_MAX_JOBS];

// pipeline handoffs, each a frame count
static fb_word sim_done;          // main -> render
static fb_word rendered;          // render -> submit
static fb_word submitted;         // submit -> gpu
static fb_word presented;         // gpu -> main backpressure

static void run_jobs(uint32_t id, uint32_t *done)
{
	(void)id;
	(void)done;
	// The release is read ahead of the clock. A worker held off between the
	// two would otherwise set its clock against the next frame's release,
	// which is later, and record a wake of 2^64 ns less the difference.
	uint64_t released = atomic_load(&job_release_ns);
	uint64_t start = fb_now_ns();
	if (atomic_load(&measuring))
		record(wake_ns, &n_wakes, FB_MAX_WAKES, start - released);
	int j;
	while ((j = atomic_fetch_add(&job_next, 1)) < (int)cfg->jobs) {
		fb_work_us(job_size_us[j]);
#ifdef FB_HUB
		if (cfg->worker_rpc_every && ++*done % cfg->worker_rpc_every == 0)
			fb_hub_call(id + 1);
#endif
		if (atomic_fetch_sub(&jobs_left, 1) == 1) {
#ifdef FB_SEMAPHORE
			if (cfg->wake_mode == FB_WAKE_SEMAPHORE)
				fb_done_set();
			else
#endif
				fb_wake_one(&jobs_left);
		}
	}
}

static void worker_thread(void *arg)
{
	uint32_t id = (uint32_t)(uintptr_t)arg;
	fb_thread_name("fb-job", (int)id);
	int32_t seen = 0;
	uint32_t done = 0;
	while (!atomic_load(&stop)) {
#ifdef FB_SEMAPHORE
		if (cfg->wake_mode == FB_WAKE_SEMAPHORE) {
			fb_sem_wait();
			if (!atomic_load(&stop))
				run_jobs(id, &done);
			continue;
		}
#endif
		int32_t g = atomic_load(&job_gen);
		if (g == seen) {
			if (cfg->wake_mode == FB_WAKE_SPIN) {
				uint64_t until = fb_now_ns() + cfg->spin_ns;
				while (atomic_load(&job_gen) == seen && !atomic_load(&stop) &&
					   fb_now_ns() < until)
					cpu_relax();
				if (atomic_load(&job_gen) != seen)
					continue;
			}
			if (cfg->wake_mode == FB_WAKE_EACH || cfg->wake_mode == FB_WAKE_CASCADE)
				fb_wait(&worker_gen[id], seen);
			else
				fb_wait(&job_gen, g);
			continue;
		}
		seen = g;
		if (cfg->wake_mode == FB_WAKE_CASCADE && id + 1 < cfg->workers) {
			atomic_store(&worker_gen[id + 1], g);
			fb_wake_one(&worker_gen[id + 1]);
		}
		run_jobs(id, &done);
	}
}

// One stage of the frame pipeline: wait for the upstream count to pass ours,
// do the stage's work, publish our count downstream.
static void stage(const char *name, fb_word *up, fb_word *down, uint32_t us)
{
	fb_thread_name(name, -1);
	int32_t f = 0;
	while (!atomic_load(&stop)) {
		int32_t u = atomic_load(up);
		if (u <= f) {
			fb_wait(up, u);
			continue;
		}
		fb_work_us(us);
		atomic_store(down, ++f);
		fb_wake_one(down);
	}
}

static void render_thread(void *arg)
{
	(void)arg;
	stage("fb-render", &sim_done, &rendered, cfg->render_us);
}

static void submit_thread(void *arg)
{
	(void)arg;
	stage("fb-submit", &rendered, &submitted, cfg->submit_us);
}

// The GPU executes a fixed time per frame. A frame time is the gap between two
// presents. A stutter follows CapFrameX: a frame longer than 2.5x the moving
// average of the preceding STUTTER_WIN frames.
static void gpu_thread(void *arg)
{
	(void)arg;
	fb_thread_name("fb-gpu", -1);
	static uint64_t ring[STUTTER_WIN];
	int32_t f = 0;
	uint64_t last = 0, rsum = 0;
	uint32_t rn = 0;
	while (!atomic_load(&stop)) {
		int32_t s = atomic_load(&submitted);
		if (s <= f) {
			fb_wait(&submitted, s);
			continue;
		}
		fb_sleep_for(cfg->gpu_ns);
		uint64_t now = fb_now_ns();
		atomic_store(&presented, ++f);
		fb_wake_one(&presented);
		if (last && atomic_load(&measuring)) {
			uint64_t ft = now - last;
			record(frame_ns, &n_frames, FB_MAX_FRAMES, ft);
			// ft > 2.5 * rsum / STUTTER_WIN
			if (rn >= STUTTER_WIN && ft * STUTTER_WIN * 2 > rsum * 5) {
				atomic_fetch_add(&stutters, 1);
				atomic_fetch_add(&stutter_ns, ft);
			}
			uint32_t slot = rn % STUTTER_WIN;
			if (rn >= STUTTER_WIN)
				rsum -= ring[slot];
			ring[slot] = ft;
			rsum += ft;
			rn++;
		}
		last = now;
	}
}

static void audio_thread(void *arg)
{
	(void)arg;
	fb_thread_name("fb-audio", -1);
	if (cfg->audio_rt && !fb_rt_priority())
		atomic_store(&audio_rt, false);
	uint64_t due = fb_now_ns();
	while (!atomic_load(&stop)) {
		due += cfg->audio_period_ns;
		fb_sleep_until(due);
		uint64_t woke = fb_now_ns();
		if (atomic_load(&measuring))
			record(audio_late, &n_audio, FB_MAX_AUDIO, woke > due ? woke - due : 0);
		fb_work_us(cfg->audio_us);
	}
}

static void input_thread(void *arg)
{
	(void)arg;
	fb_thread_name("fb-input", -1);
	if (!fb_timer_start(1000000000ULL / cfg->input_hz))
		return;
	while (!atomic_load(&stop) && fb_timer_wait()) {
		fb_work_us(5);
		if (!fb_signal_post())
			break;
	}
}

static void bg_hog(void *arg)
{
	fb_thread_name("fb-bg", (int)(uintptr_t)arg);
	while (!atomic_load(&stop))
		fb_work_us(1000);
}

static void run_frame(uint64_t frame)
{
	fb_work_us(cfg->sim_us);
	for (uint32_t j = 0; j < cfg->jobs; j++) {
		uint64_t r = mix(0x5eedULL * (frame + 1) + j);
		job_size_us[j] = cfg->job_us_min +
			(uint32_t)(r % (cfg->job_us_max - cfg->job_us_min + 1));
	}
	// jobs_left before job_next: a worker still draining the previous
	// generation claims from job_next, and must find the count already set.
	atomic_store(&jobs_left, (int32_t)cfg->jobs);
	atomic_store(&job_next, 0);
	atomic_store(&job_release_ns, fb_now_ns());
	int32_t g = atomic_fetch_add(&job_gen, 1) + 1;
	switch (cfg->wake_mode) {
	case FB_WAKE_EACH:
		for (uint32_t i = 0; i < cfg->workers; i++) {
			atomic_store(&worker_gen[i], g);
			fb_wake_one(&worker_gen[i]);
		}
		break;
	case FB_WAKE_CASCADE:
		atomic_store(&worker_gen[0], g);
		fb_wake_one(&worker_gen[0]);
		break;
#ifdef FB_SEMAPHORE
	case FB_WAKE_SEMAPHORE:
		fb_sem_release(cfg->workers);
		break;
#endif
	default:
		fb_wake_all(&job_gen);
	}
#ifdef FB_SEMAPHORE
	if (cfg->wake_mode == FB_WAKE_SEMAPHORE)
		fb_done_wait();
	else
#endif
	{
		int32_t left;
		while ((left = atomic_load(&jobs_left)) > 0)
			fb_wait(&jobs_left, left);
	}
#ifdef FB_HUB
	for (uint32_t k = 0; k < cfg->hub_rpcs; k++)
		fb_hub_call(0);
#endif
	if (!fb_signal_drain())
		atomic_store(&stop, true);
}

// Best of seven: the unperturbed instruction rate of this machine.
uint64_t fb_calibrate(void)
{
	const uint64_t iters = 20000000ULL;
	uint64_t best = 0;
	for (int t = 0; t < 7; t++) {
		uint64_t a = fb_now_ns();
		volatile uint64_t sink = quantum(iters);
		uint64_t ns = fb_now_ns() - a;
		(void)sink;
		if (!ns)
			continue;
		uint64_t per_ms = (iters * 1000000ULL + ns / 2) / ns;
		if (per_ms > best)
			best = per_ms;
	}
	return best;
}

static struct fb_thread threads[FB_MAX_WORKERS + 5];
static struct fb_thread bg[FB_MAX_WORKERS + 1];
static uint32_t n_threads, n_bg;

static bool start(struct fb_thread *pool, uint32_t *n, void (*fn)(void *), uintptr_t arg)
{
	struct fb_thread *t = &pool[*n];
	t->fn = fn;
	t->arg = (void *)arg;
	if (!fb_thread_start(t))
		return false;
	++*n;
	return true;
}

static void release(fb_word *w)
{
	atomic_fetch_add(w, 1);
	fb_wake_all(w);
}

// Every thread sees the stop, is woken where it sleeps and is joined.
static void halt(void)
{
	atomic_store(&stop, true);
	release(&job_gen);
	for (uint32_t i = 0; i < cfg->workers; i++)
		release(&worker_gen[i]);
	release(&sim_done);
	release(&rendered);
	release(&submitted);
#ifdef FB_SEMAPHORE
	if (cfg->wake_mode == FB_WAKE_SEMAPHORE)
		fb_sem_release(cfg->workers);
#endif
#ifdef FB_HUB
	fb_hub_stop();
#endif
	for (uint32_t i = 0; i < n_bg; i++)
		fb_thread_join(&bg[i]);
	for (uint32_t i = 0; i < n_threads; i++)
		fb_thread_join(&threads[i]);
}

int fb_run(const struct fb_cfg *c)
{
	cfg = c;
	atomic_store(&audio_rt, c->audio_rt);
	frame_ns = fb_alloc_zeroed((size_t)FB_MAX_FRAMES * sizeof(uint64_t));
	wake_ns = fb_alloc_zeroed((size_t)FB_MAX_WAKES * sizeof(uint64_t));
	audio_late = fb_alloc_zeroed((size_t)FB_MAX_AUDIO * sizeof(uint64_t));
	if (!frame_ns || !wake_ns || !audio_late)
		return 1;
#ifdef FB_HUB
	if (!fb_hub_start(c))
		return 1;
#endif
	fb_thread_name("fb-main", -1);

	bool up = true;
	for (uint32_t i = 0; up && i < c->workers; i++)
		up = start(threads, &n_threads, worker_thread, i);
	up = up && start(threads, &n_threads, render_thread, 0);
	up = up && start(threads, &n_threads, submit_thread, 0);
	up = up && start(threads, &n_threads, gpu_thread, 0);
	if (up && c->audio_period_ns)
		up = start(threads, &n_threads, audio_thread, 0);
	if (up && c->input_hz)
		up = start(threads, &n_threads, input_thread, 0);
	for (uint32_t i = 0; up && i < c->bg_hogs; i++)
		up = start(bg, &n_bg, bg_hog, i);
#ifdef FB_BG_SPAWN
	if (up && c->bg_spawn_ns)
		up = start(bg, &n_bg, fb_bg_spawn, (uintptr_t)c);
#endif
	if (!up) {
		halt();
		return 1;
	}

	uint64_t t0 = fb_now_ns();
	uint64_t warm_end = t0 + c->warmup_ns;
	uint64_t end = warm_end + c->duration_ns;
	uint64_t period = c->cap_hz ? 1000000000ULL / c->cap_hz : 0;
	uint64_t next = t0, measured_from = 0;
	for (uint64_t f = 0; !atomic_load(&stop); f++) {
		uint64_t now = fb_now_ns();
		if (now >= end)
			break;
		if (!measured_from && now >= warm_end) {
			measured_from = now;
			atomic_store(&measuring, true);
		}
		if (period && c->cap_spin_ns) {
			// A game's own limiter, as Windows games pace and Proton runs
			// them: a nap while more than the margin is left, then a spin on
			// the clock to the deadline.
			next += period;
			while (fb_now_ns() + c->cap_spin_ns < next)
				fb_nap();
			while (fb_now_ns() < next)
				;
		} else if (period) {
			next += period;
			fb_sleep_until(next);
		}
		run_frame(f);
		atomic_store(&sim_done, (int32_t)(f + 1));
		fb_wake_one(&sim_done);
		// At most `inflight` frames between simulated and presented (DXGI's
		// default maximum frame latency is 3).
		int32_t p;
		while ((p = atomic_load(&presented)) + (int32_t)c->inflight <= (int32_t)(f + 1) &&
			   !atomic_load(&stop))
			fb_wait(&presented, p);
	}
	uint64_t measured_ns = fb_now_ns() - (measured_from ? measured_from : t0);
	halt();

	uint32_t nf = atomic_load(&n_frames), nw = atomic_load(&n_wakes);
	uint32_t na = atomic_load(&n_audio);
	nf = nf < FB_MAX_FRAMES ? nf : FB_MAX_FRAMES;
	nw = nw < FB_MAX_WAKES ? nw : FB_MAX_WAKES;
	na = na < FB_MAX_AUDIO ? na : FB_MAX_AUDIO;
	fb_samples(FB_STREAM_FRAME, frame_ns, nf);
	fb_samples(FB_STREAM_WAKE, wake_ns, nw);
	fb_samples(FB_STREAM_AUDIO, audio_late, na);
	fb_summary(FB_KEY_FRAMES, nf);
	fb_summary(FB_KEY_MEASURED_NS, measured_ns);
	fb_summary(FB_KEY_STUTTERS, atomic_load(&stutters));
	fb_summary(FB_KEY_STUTTER_NS, atomic_load(&stutter_ns));
	fb_summary(FB_KEY_JOB_WAKES, nw);
	fb_summary(FB_KEY_AUDIO_PERIODS, na);
	fb_summary(FB_KEY_AUDIO_RT, atomic_load(&audio_rt));
	return 0;
}
