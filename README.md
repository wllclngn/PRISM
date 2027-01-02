# PRISM

PRISM is a Linux test and benchmark platform in one Rust binary: A run queue for the whole machine, a suite runner across projects, a declarative bench engine, a QEMU guest driver and a `sched_ext` scheduler loader, built on one core that undoes every change a run makes.

The queue orders every run that needs the machine to itself, by dependency and then by arrival, with no daemon behind it. The suite runner (`prism suite`) joins each project's `tests/suite.toml` into one graph, sorts it topologically and runs it a step at a time. The bench engine (`prism bench`) reads a bench from a TOML file, its processes, phases and readings, and runs it under each scheduler of a field at each CPU count, the field's order turned every iteration where the bench's file asks for it. The guest driver (`prism vm`) provisions a cloud image once and boots a fresh overlay of it under KVM for each run, or builds kernels and schedulers from their commits and boots every pair. The loader (`prism arm`, `prism load`) swaps the scheduler of a running machine and swaps it back.

All five stand on a core of four parts: A lock on the machine, a cgroup around every process, a journal of every change and a single exit path that still runs where PRISM is killed outright. The core links nothing but the standard library.

PRISM traces nothing and computes no statistic of its own. [montauk](https://github.com/wllclngn/montauk) makes each recording and reads it back as JSON, and every quantile, effect size and p-value is taken by sublimation, montauk's in-tree sort, search and statistics core.

PRISM began as the Python harness of [PANDEMONIUM](https://github.com/wllclngn/PANDEMONIUM), a CPU scheduler by the same author, and outgrew it. Nine projects run their whole test suites through it now, a Wayland compositor, a shell, a text editor, a music player and a Windows game runtime among them.

## About

**Restoration.** A run can take CPUs offline, set the cpufreq governor, stop a systemd unit and swap the scheduler. The undo of each is journaled before the change is made, and every way out, a normal end, a panic or a signal, runs each undo once and in stages: The run's processes, then the scheduler, then the host's settings, since a scheduler's disable and CPU hotplug serialize on `cpu_hotplug_lock` and the two at once have deadlocked a kernel. SIGKILL runs nothing, so a watcher sleeps on the journal's lock from a cgroup of its own. The kernel releases that lock as PRISM dies, and the watcher does what the journal still holds. A pass on 12 CPUs, killed whole through `cgroup.kill` in the middle of a recording, had its CPUs, its governors and its scheduler back 0.19 seconds later. Where the watcher is gone too, the next run to start does the rest.

**Containment.** Every child is started by `clone3` with `CLONE_INTO_CGROUP`, so it is born in a cgroup of its own and never moved there: A double fork, a new session and a daemon are all still inside. The start returns a pidfd that is held for the child's whole life. Every wait is on that descriptor and every signal goes through it, so none can reach a process that was given the same number later. What is left in the cgroup at a stop is named in the log and killed. What a command started outside it, a unit or a container it asked a daemon for, is named as the run ends, from two of montauk's readings of what is alive, and is yours to end.

**The queue.** A place in the line is a file beside the lock. Every waiting run reads the same files and runs the same topological sort over them, so all of them reach one order and nothing has to coordinate it: Each run after what its `--after` names, `--later` behind the rest and arrival between. The run at the head sleeps on `flock(2)`, the others on an inotify watch of the folder and a pidfd of every run beside them, so one that is killed is out of the line as it dies. Who holds the machine is read from the kernel, off the holder's own open descriptors, and a `prism` started inside a held run goes under that hold. A run sent with `--freeze` tests the folder as it stood then, however long it waits: Its copy is laid over the folder in a mount namespace of the command's own, with what git ignores there, a build among it, left live. In its first night the line took 115 runs of nine projects. 64 of them waited, and started by themselves.

**The suite graph.** A suite file holds steps and no logic: A command, a time limit, what the step is after and what it needs of the machine. A step can be after a step of another project, its exit code is its whole answer and no line of its output is read. A failure stops only what descends from it, the report opens with the lowest one in the graph and a step that did not run never reads as a pass. A test can be given a home of its own, no desktop session and the project under an overlay, so nothing it writes outlives it. PRISM keeps no list of projects: Any folder with a `tests/suite.toml` is one.

**Traced dependencies.** A step that reads another's build and never says so passes on a machine that has the build and breaks on one that has not. `prism suite trace` runs the suite under montauk, which records every path a step opens, renames, removes or links, and places the relative ones by each process's own folder and descriptors. Then it names what no file says: A read of another step's output with no order between the two, a read of another project's tree that names nothing of it, and steps that write one file in no order.

**Measurement.** PRISM waits on the kernel and not on a clock, through pidfds, inotify, uevents and `/dev/kmsg`: In ten seconds of a command under a loaded scheduler it did not wake once. A bench cell is recorded in a run of its own, apart from the timed ones and with montauk on a CPU to itself, and every timed run says what else ran on the machine, by program and share of a CPU. `--rounds` runs each build once a round, back to back and in a turned order, and reads each round against itself, so a machine that warms up over an hour costs every build alike. `--maps` reads a loaded scheduler's BPF maps from outside it, by the kernel's own word on what is attached and the types the program carries, so a scheduler's source holds nothing put there to be measured.

**Guests.** A guest is one TOML file in its project's tree. Its image is checked against the published SHA-256, provisioned over two boots and kept under a digest of everything that went into it. Each run boots a fresh overlay in about ten seconds, under KVM and as the invoking user. Unless the file opens the network, a firewall inside the guest refuses whatever the guest sends, and PRISM tests that before any tree goes in. A run can be given one port of the host's to reach, and it reaches that alone. Where the file keeps a build's folder from run to run, a push sends what changed since the last one. `--montauk` records the command where it runs and brings the capture back with the results.

**Kernels by schedulers.** A ticket names kernels, schedulers and what each pair should do. PRISM builds what is named by a commit and keeps it under a key of its inputs, then boots every pair in a guest of its own: `veristat` over the exact objects the scheduler loads, the attach, a load, a CPU taken offline beside it where the ticket asks and the detach. Each pair is a MATCH or a MISMATCH with its reason, and a ticket can be held to the very kernels a CI workflow runs on. A ticket can also have the kernel end its scheduler, by its own watchdog or by SysRq-S, and say how the scheduler's program must exit. A ticket that names a bench runs its cells in every pair's guest, from the file that loads the box, and reads each kernel's schedulers as the arms of one run. PRISM knows no scheduler by name.

## Components

[GUIDE.md](GUIDE.md) takes each command by example, then the files that describe a bench, a guest, a ticket and a suite, how runs are compared and what a run leaves behind.

| Command | Role |
|---|---|
| **`prism arm`** | Runs one command, as you, under a scheduler you name or the one the machine runs now. It can record the command under montauk, hold a load up beside it, keep a folder for it as it stood when the run was sent or hand it a scratch directory that goes with the run. |
| **`prism load`**, **`prism unload`** | Leaves a scheduler loaded until you take it down, then starts the machine's own again. |
| **`prism bench`** | Runs a bench under each scheduler of a field, at each CPU count it asks for. Twelve benches come in the binary, and a bench of your own is one file. |
| **`prism vm`** | Builds, boots and reaches into a QEMU guest described in one file, or boots several kernels by several schedulers and says which pair did not do as expected. |
| **`prism compare`** | Compares recorded runs by scheduler, version, commit or any label. |
| **`prism old`** | Copies a project's folder as it stands, uncommitted work included, so a change runs against the build before it. `prism old test` runs a test on both and says whether it failed there and passes here, on the machine or in a guest. |
| **`prism suite`** | Runs a project's tests from its `tests/suite.toml`, or every project's under a folder as one graph. |
| **`prism queue`** | Shows who has the machine, and every run that waits for it in the order they go. |
| **`prism state`** | Says which scheduler the kernel runs and who holds the machine. |

Every command takes `--help`, and `--json` puts one document on stdout with the log on stderr.

## Requirements

- Linux 6.9 or later on x86_64. Loading a scheduler takes a kernel built with `CONFIG_SCHED_CLASS_EXT=y`
- Rust 1.89 or later and a C compiler that takes `-std=c23`, to build: gcc 14 or later, or clang 18 or later as `CC=clang`. A guest's programs are compiled by gcc
- montauk 9.2.0 or later and the sublimation it installs, for recordings, statistics and what a run left behind
- systemd, for a run started without root outside a desktop session
- PipeWire, for the audio beside `media` and `pcpu`
- QEMU, for guests

## Install

```
cargo build --release -p prism
sudo python3 -I prism_install.py
```

The installer copies the build to `/usr/local/bin/prism`, and only one that no other user could have written.

## Usage

```
prism arm --scheduler scx_panda make -j12   # one command under a scheduler, and the machine's own back at the end
prism bench media --schedulers scx_lavd     # a bench under the kernel's own scheduler and under another
prism suite run ~/src                       # the tests of every project in a folder, as one graph
prism arm --after build ./run_tests         # a run that waits for the one named build, and never starts where it failed
prism vm run tests/guest.toml make test     # your tree tested in a fresh guest
prism queue                                 # who has the machine, and who goes next and why
```

The rest are in [GUIDE.md](GUIDE.md).

## Testing

`prism suite run .` in PRISM's folder runs four steps: Clippy with no warning let through, the tests, the release build and a check of the installer. The tests end PRISM in every way a process can end and hold what is left on the machine to what was there before. They stand in for the scheduler class, for systemd and for QEMU, so they load nothing and need no root.

## Attribution

- The frame half of `media` is based off and adapted from work done by the developers at Igalia for scx_lavd, of [sched-ext/scx](https://github.com/sched-ext/scx): The task graph they measured on Proton games under sched_ext (LPC 2024, "Using sched_ext to improve frame rates on the SteamDeck", and LPC 2025, "Steps Towards a Gaming-Optimized Scheduler").
- `fork_thread` is Rusty Russell's hackbench as `perf bench sched messaging` runs it.
- `scx` runs `stress-ng`, by Colin Ian King, with the flags of [sched-ext/scx](https://github.com/sched-ext/scx)'s CI.
- [veristat](https://github.com/libbpf/veristat) is libbpf's, built at a pinned commit. How a preset becomes its constants follows [cargo-veristat](https://github.com/likewhatevs/cargo-veristat).

## License

GPL-2.0-only, see the [`LICENSE`](LICENSE) file. Copyright (c) 2026 Will Clingan.
