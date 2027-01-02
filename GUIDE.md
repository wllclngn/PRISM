# PRISM Guide

Every command by example, then the files PRISM reads and what a run leaves behind. [README.md](README.md) says what PRISM is and how it works, each command's `--help` lists every option it takes and [documents/TERMINAL_STYLE.md](documents/TERMINAL_STYLE.md) says how every line PRISM prints is laid out. PRISM calls the machine it runs on the box, here as in its help and its log.

## Command Examples

One command under a scheduler:

```
prism arm --scheduler scx_panda make -j12       # under scx_panda, and the box's own scheduler back at the end
prism arm --scheduler eevdf ./game              # under the kernel's own, with nothing loaded
prism arm --trace ./game                        # recorded once under montauk, under what the box runs now
prism arm --attach firefox --duration 30        # a program that is already running, recorded and left running
prism arm --background 'load storm --seconds 600' cargo test   # a wake storm held up for as long as the tests run
```

The queue:

```
prism queue                                     # who has the box, and who goes next and why
prism arm --job build make -j12                 # a run with a name of its own
prism arm --after build ./run_tests             # once that one has passed, and never where it failed
prism arm --after montauk:unit ./link_check     # once one step of another project's suite has passed
prism arm --later ./all_night.sh                # behind every run that does not say so
prism arm --freeze . make test                  # on this folder as it stands now, whatever is written here while the run waits
```

Benches, and two builds held against each other in rounds:

```
prism bench media                                  # the kernel's own scheduler alone
prism bench media --schedulers scx_panda,scx_lavd  # EEVDF against two others
prism bench scale --only scx_panda --cores 2,4,8   # one scheduler at three CPU counts and no other
prism bench scale --cores 2x4,2x8                  # eight and sixteen CPUs, half of each on each of two sockets
prism bench workload --cmd 'ffmpeg -y -i in.mkv out.mp4' --schedulers scx_panda
prism bench scale --rounds 6 --arm old=/usr/local/bin/scx_panda --arm new=/tmp/build/scx_panda
prism bench scale --rounds 6 --arm eevdf --arm new=/tmp/build/scx_panda                  # a build against the kernel's own scheduler
prism bench workload --rounds 6 --arm 'old=/usr/bin/ffmpeg -y -i in.mkv out.mp4' --arm 'new=./ffmpeg -y -i in.mkv out.mp4'   # two builds of any program
prism bench scale --cells ipc --plan               # that run said and not made: What it loads and runs, and how long that adds up to
```

The build before a change, kept to run the change against:

```
prism old make -- make -j12                        # this folder as git sees it, copied to /tmp/NAME-old and built there
prism arm --builds build/sched make -j12           # the change's own build, the tree it was made of set down for every run of it to name
prism bench scale --rounds 6 --arm old=/tmp/NAME-old/build/sched --arm new=build/sched
prism old test -- cargo test --test queue          # one test on that tree and on this folder: It counts where it fails there and passes here
prism old test -- prism vm run tests/guest.toml ./case.sh   # the same in a guest, a boot for each side with that side's tree
prism old make --replace --keep build/sched        # the next change's tree, the last one's program kept under its digest
prism old make --replace --commit v1.2.0 -- make -j12   # the release before, as that commit holds it, in the old tree's place
prism old show                                     # the tree that stands, and each build kept of the ones before it
```

Recorded runs compared:

```
prism compare ~/.cache/prism/prism-media-*.prom                        # every scheduler those runs fielded, cell by cell
prism compare --by version ~/.cache/prism/prism-media-*.prom           # one scheduler's versions, as its program answered in each run
prism compare --by kernel ~/.cache/prism/prism-media-*.prom            # the same runs parted by the kernel each ran on
prism compare --group before=old.prom --group after=new.prom           # two sets of runs you name
```

Guests:

```
prism vm build tests/guest.toml              # Arch's cloud image, provisioned once
prism vm run tests/guest.toml make test      # a fresh copy booted, your tree pushed in, the command run, the results brought back
prism vm drive tests/guest.toml ./drive.py   # a command on your side, beside the booted guest
prism vm shell tests/guest.toml              # a session inside it
prism vm run --montauk '--trace make' tests/guest.toml make test   # the same run, recorded in the guest
prism vm run --reach 8080 tests/guest.toml ./ask.sh   # a run that reaches port 8080 of your box, at the guest's own 127.0.0.1:8080
```

Kernels by schedulers, and a bench's cells in each pair's guest:

```
prism vm run tests/ticket.toml                                         # every kernel by every scheduler the ticket names, each pair in a guest of its own
prism vm run tests/ticket.toml --bench scale --cells ipc --smp 8       # scale's ipc cell in each of those guests, from the file that loads the box
prism vm run tests/ticket.toml --bench scale --cells ipc --smp 8 --plan   # that run said and not made: Each boot's pass beside the bound a boot is given
```

A project's whole test suite, from its folder:

```
prism suite run .
```

## Running a Command

One run has the box at a time, and the next says who it is waiting for, what they are running and since when. A run started from inside another goes under the first one's hold, so nothing waits on itself.

A run may stand in the line for an hour while you go on working. `--freeze FOLDER` takes the folder as it stands when you send the run: Every file git sees, with your work not committed. Your command finds that copy at the folder's own path, and nobody else does. What it writes to those files, or makes new, goes with the run. What git ignores there is the folder's own, so a build goes on from the last one and stays. A folder of that kind that does not stand there yet, such as a first `build/`, is made in the copy and goes with it, so the first build is made in the folder by hand. Give it once for each folder the command reads. It needs no root: The command stands in a user namespace of its own, where `sudo` and a program's file capabilities give it nothing and root's files read as `nobody`'s. What a guest is pushed is always taken so, as the run is sent.

Your command runs as you, in your own environment, with your display and your `PATH`. PRISM asks for root itself where a run changes the machine, and your command still starts as your user. PRISM's options come first, and every word from your command's name on is the command's own, flags included.

A scheduler runs as root, so PRISM loads one only from a file that no one but root or you could have changed: The file, each folder on the way to it and each link followed there has to be root's or yours and closed to its group and to others. A load refuses any other and starts nothing, and a bench refuses such an arm before its run and in its plan.

An arm ends with 0 only where your command did. A test can say two things more, and the queue listens: 77, that nothing ran, and 78, that it passed with a part it could not run. A run whose `--after` did not pass never starts, and ends with 77 too.

A recording reads how long the command's threads waited to run, what held a CPU while they waited and how their time split between running, runnable and blocked. It names your command, its threads and the programs beside them, so read it before you share it.

## Benches

| Bench | What it asks |
|---|---|
| `scale` | How long a thread waits to run, idle and under load, and how a compile, bursts, long runners, deadlines, pipes and application launches fare, from 2 CPUs up to all of them. |
| `media` | A synthetic game's frame times, 1% lows and late frames, beside a silent PipeWire stream whose missed cycles are counted. A game here is a simulation thread fanning jobs out to workers, a render and submit chain, audio and input threads. |
| `fork_thread` | 24 groups of 20 senders and 20 receivers passing messages, as threads and then as processes, with the machine's cycles, instructions, cache misses, migrations and context switches. |
| `pcpu` | Whether a task queued for one CPU can be left there: A storm of short processes, a probe beside a saturated half, waves of short tasks and two tasks that have to share one CPU, each failing past its bound. |
| `coldwake` | What it costs to wake a thread on a CPU that went idle, over sizes of work and of memory, and a task starved by its neighbour. |
| `contention` | Six kinds of changing load beside a probe that wakes every millisecond. |
| `scx` | What sched-ext/scx's own CI asks of a scheduler: 45 seconds under `stress-ng`, a clean exit at SIGTERM and nothing alarming in its output. |
| `sys` | You use the machine for the seconds you give, under each scheduler in turn. |
| `workload` | Any command of yours under each scheduler, its exit status and its seconds read as numbers, so a test that passes under one build and fails under another is a result. |
| `power` | The package's energy and temperature idle, under a message storm and under a paced game, with the energy per message and per frame, and how often and how long the CPUs of the idle box sleep. |
| `profile` | Seven recordings in one report with no process and no path of yours named in it. |
| `migration` | What a move costs a task, to an SMT sibling, within its L3 and to another L3, and whether a scheduler weighs that against making it wait: Tasks that sleep, wake and walk memory of their own beside a neighbour pinned to every CPU, busy half of the time or all of it. |

Every timed run says what else was running on the box beside it, by program and share of a CPU, so a slow result that was a browser's fault says so. A cell that did not hold says why, and whether the scheduler lived through it is told apart from whether its reading passed.

Ahead of its timed runs a cell can run once more under montauk, with montauk on a CPU of its own. The report prints that recording apart from the timed readings: The wait to run, montauk's verdicts with the causes it ranks first, what held a CPU longest and whatever the scheduler itself published while it ran. `--probes storm,dsq` arms more of montauk's probe sets for each recording, beside those a cell's file names, and `--no-trace` leaves the recordings out.

`--maps LIST` reads a loaded scheduler's BPF maps from outside it, with nothing put into the scheduler for the reading. As root, PRISM asks the kernel which program its sched_ext link attaches, finds the maps made with that program and reads each value by the types the program was built with. A word names one number: `MAP` where a map's value is a number, `MAP.FIELD` for a field of a struct and so on down, each as the scheduler's source names it. A map's name counts as far as the 15 characters the kernel keeps of it. `--maps knobs.slice_ns,knobs.batch_ns` reads those two once a second over every timed run and every recorded draw, each entry of the map and, in a per-CPU map, the value of every CPU the kernel holds possible, one a narrower run took offline among them. A cell's file names fields of its own as `maps = ["knobs.slice_ns"]`, and the command line's are read beside them. Under each cell and each recording the report sets a row a field, what sublimation's `describe` says of its samples: How many there are, the least, the quartiles, the most, the mean and the standard deviation. Each `.prom` holds the same as `prism_BENCH_map` and `prism_BENCH_recorded_map`, and the samples stay in the run's folder as `maps/FIELD.txt`, a line a number with its second, its entry and its CPU. An array and a per-CPU array are read, and in them a whole number of 1, 2, 4 or 8 bytes. A field that cannot be read stands in the report with why and fails no run, and an arm under the kernel's own scheduler reads none.

`--plan` prints the run a command line would make and makes none of it, with no root and nothing loaded: Each cell's loads, probes and readings, then each arm at each width as its loads, its recorded draws and its timed runs with the seconds they add up to. A phase that waits for its work has no length in its file, so its seconds are two numbers, the least it lasts and the most its timeout allows. Once the cells of a plan have run on your machine it says ABOUT too, how long the run is likely to take: Each `.prom` holds the seconds every timed run and every recording took, as `prism_BENCH_took_s` and `prism_BENCH_recorded_took_s`, and a plan goes by the median of each cell's last run at the width. A plan is refused whatever its run would be.

### A Report to Send

`prism bench profile` is what to run when a machine stutters under load. It records seven loads under each scheduler and writes one report that leads with how each stands against EEVDF. Every process is named by a hash and every path is written from your home, so the report is safe to share, and the recordings stay on your machine. If montauk is missing PRISM offers to install it, for good or for the run alone.

### Two Builds, in Rounds

A machine warms up over an hour, and the build measured last pays for it. `--rounds N` runs every build once a round, back to back, turns their order each round and reads each round against itself: How many rounds one build read above the other, below it or level. Six rounds all one way is the least that says anything, and the report says that too. A pass you stop halfway is read over the rounds it finished. `--arm eevdf` is the kernel's own scheduler, which takes its turns as a build does.

The builds may be of any program. Where every cell of the run takes its command from `--cmd`, as `workload` and `scale`'s compile do, and you give none, each `--arm` is that command instead, and the scheduler your machine runs stays up for all of them. A bench file of your own does the same with `needs = "cmd"` on each cell and `{cmd}` in its words. The report names each arm's command and the SHA-256 of the program it runs first, and such a program is never asked its version, since one that takes `--version` for nothing would do its work.

### The Build Before a Change

`prism old make` copies the folder you are in to `/tmp/NAME-old`, `NAME` the folder's own name in lowercase: Every file git sees, tracked or not, with your work not committed and without what git ignores. `--with PATH` adds a file git ignores that the build needs, such as a lock file. A command after `--` runs in the copy in its turn in the queue, which is the tree's build, and a program it built is an arm by its path.

There is one old tree a project, and nobody edits it. `--replace` removes the one that stands and makes the folder's again, and refuses where a file of the tree is no longer as it was copied or where PRISM did not make the tree. `--keep PATH` holds a program the old tree built past it, in `~/.cache/prism/old/NAME` under the digest of the tree it came from. `prism old show` lists both, and `prism old drop DIGEST` removes a kept build.

The change's own build names its tree the same way where PRISM ran it. `prism arm --builds build/sched make -j12` reads the folder you are in as the command starts and again once it ended, and sets down under the program's digest which tree it was made of. Every run of that program then names the tree, wherever it is run from, until a boot. Where a file of the folder changed meanwhile the run fails, names the file and sets down nothing, since no one can say which of the two the program is made of. With `--freeze .` beside it the command builds the folder as you sent it, and you can go on writing.

`--commit NAME` makes the tree of a commit in the place of the folder as it stands, by a tag, a branch or a hash: The release before, where the folder's own tree is the change in hand. git writes the commit's files out and reads them back, and your repository is left as it is. A name that is no commit's, a commit the folder is no part of and a `--with` that names no file are each refused while the tree that stands still does.

### A Test of a Change

A test written for a change says something once it has failed on the code before the change and passed on the code after. `prism old test -- CMD` runs CMD on both, your folder first and then its old tree, and says which of four it is: Failed on old and passed on new, which counts, passed on both, which proves nothing, failed on both or failed on new. CMD's exit code is its answer, and `--test 'CMD'` names one of several. The run ends with 0 where every test counts, with 1 where your folder failed one and with 78 where your folder passed and a test proves nothing.

Both sides find their tree at your folder's own path, as it stood when you sent the run, so one command does for the two. The old side is the old tree with your folder's tests laid over its own: Everything under a folder called `tests`. A test your folder dropped since stays there, where the old tree's build may still name it. Neither your folder nor the old tree is written by it. What the old side builds is its own and stays from one run to the next in `/tmp/prism/old/NAME`, inside its tree or in a folder of `/tmp`, `/var/tmp` or `~/.cache` whose name starts with `NAME-build`, which it finds in the place of yours.

CMD runs as the step of your `tests/suite.toml` that opens most as it does: `python3 tests/run.py test_undo` as the one that runs `python3 tests/run.py all`, with its environment and its limit, after the steps it stands on, which build each side. `--as STEP` names the step where two open alike. A command that opens as none of them does is refused, since nothing would build either side ahead of it, and `--as none` runs one that takes none.

A build that makes your tests with the program may not get through on the old tree, where a new test calls what only your change brings. `--without tests/unit` leaves those tests off the old side, which builds as it did, so the others still run there.

Of what git ignores in your folder the old side reads only what the step's `needs` name, such as a `.venv`. A test that fails there and names, in what it prints, a file the side was not given says nothing of your change: Its reading is no answer on old, and `OLD LACKS` names the file. So it is with a test whose build failed, and with one in a guest that never came up. The run prints the last lines of each test that failed there, and a glance at them tells a fault of the old code from one of another kind.

A test in a guest is a command too. With `prism vm run` in CMD each side boots a guest of its own, which is pushed that side's tree and keeps what that side built there.

### Which Build, Which Machine

A run says which build each arm ran. Its report and each `.prom` name the SHA-256 of the program an arm's command names, and for a program out of an old tree, a kept build or a build `--builds` watched the tree's digest, the commit it stood on and whether it held work not committed. The `.prom` holds that as one `prism_arm` sample an arm, and `prism compare --by tree` or `--by version` parts runs by it. Both name the program's version too: Each arm's program is asked `--version` once ahead of the run, as the user who typed the command, and what it prints first is its version. A program that prints nothing, exits otherwise than 0 or gives no answer within 2 seconds is stopped and has no version, which the log says once, and the run goes on. A ticket's scheduler is asked on the box, of the program its image took. `--info new:version=1.2.0` gives the arm called `new` its version by hand, and `--info new:note=batched` any other label, on that arm's sample alone.

A run says when and where it ran too. Its report's head gives the date with its offset from UTC, since the stamp in a file's name is local time with no zone, the machine as its kernel shows it (the Linux release, the CPUs, the threads a core, the caches of the last level and the NUMA nodes) and the CPU's model. Each `.prom` names that release as `kernel` on its `_info`, which PRISM writes and `--info` cannot set, and `prism compare --by kernel` parts runs by it: `--by` takes a label of a series' own, one its run's `_info` holds or one its arm's `prism_arm` does.

### A Bench Is a File

```toml
name = "wake"
title = "WAKE"
iterations = 3
widths = "max"

[[cell]]
name = "loaded"
title = "A probe beside a busy box"
background = [{ run = ["work", "burn", "--seconds", "60"], copies = { per_cpu = 1 } }]

[[cell.phase]]
name = "probe"
seconds = 10
proc = [{ run = ["probe", "probe"], stop = true, series = "latency" }]

[[cell.reading]]
name = "p99_us"
label = "P99"
of = "latency"
stat = "quantile"
q = 0.99
unit = "us"
at_most = 5000
help = "the probe's wakeup lateness at p99 (us)"
```

`prism bench ./wake.toml` runs it. A program can be your own or one of the four that come with PRISM: `probe`, `work`, `load` and `game`. A reading past its floor or its ceiling fails its iteration, and a word the file does not know is refused by name. `cpu_time = "NAME"` on a program is a series of the CPU seconds each of its copies had, whatever it started counted in, and a background program has them over the phases that are read: Where one group of threads does less work, it says whether another had its CPUs. The twelve benches in `benches/` are files like this one. A cell that differs little from another names it, `like = "loaded"`, and says only what differs: What the named cell says and it does not is its own too, each word whole. A bench that stands on another's work says whose in one sentence, `credit = "..."`: Its run says it as it starts, and its plan and its report hold it under their headings.

## Comparing Runs

Each run is a `.prom` file. montauk reads them into rows, and sublimation says how far apart two groups stand, how sure that is and which is best. A group of one run is said to be one, since a p-value says nothing of it. Two readings of recordings are held against each other only where montauk caught a like share of the events in both.

## Guests

```toml
name = "myproject"

[image]
packages = ["git", "base-devel", "clang"]

[machine]
memory = "8G"
cpus = 8

[run]
push = [".."]
pull = ["/var/tmp/results"]
```

A guest is up in about ten seconds. Its network is closed unless the file opens it, by a firewall the guest raises at boot and PRISM tests before your tree goes in. A run that fails brings the guest's journal back, and a rebuilt image says which packages moved since the last one. `--montauk` hands the guest your own montauk: It is at work before the command starts, and its capture comes back with the results. A guest can also boot a kernel as it is, or take a PCI device of the host's.

A test in a guest may need something only your side has, such as a model on your GPU. `--reach PORT` puts that port of your box at the guest's own `127.0.0.1:PORT` while the command runs. PRISM's connection to the guest carries it, so the guest's firewall stays closed to everything else. `prism arm --background` starts what serves there and ends it with the run:

```
prism arm --background 'llama-server -m model.gguf --port 8080' prism vm run --reach 8080 tests/guest.toml ./ask.sh
```

### What a Guest Keeps

```toml
[run]
push = [".."]
keep = ["/var/tmp/build"]
```

Each run boots a fresh copy, and what it built goes with it. `keep` names folders of the guest that stay: Each is empty at the first run and stands from then on as the last one left it, so a build goes on from where it was. `--keep PATH` keeps one more, for a run that borrows another project's guest.

With any folder kept, what you push is kept too, and a push sends what changed since the one before it. Your tree is in the guest what it is on your side at every run, whatever the run before wrote, changed or removed there. A file that changed is newer than everything built before it, even one you put back to an older version, so a build that goes by time makes again what it has to. A folder git ignores goes in by what changed as well, such as a build made on your side.

All of it stands on a disk PRISM makes for the guest, `~/.cache/prism/vm/disks/NAME.ext4`, which takes up what is on it alone and grows to 16 GiB at the most. Remove the file and the next run starts from nothing. What a guest wrote in its last minute may be there in part where that guest was cut short, so the next run drops it first.

### Kernels by Schedulers

```toml
[ticket]
id = "sched-ext/scx#0000"

[run]
phases = ["veristat", "attach", "strand", "detach"]

[[kernel]]
label = "mine"
kind = "running"

[[scheduler]]
label = "panda"
kind = "binary"
binary = "/usr/local/bin/scx_panda"
ops = "scx_panda"

[[expect]]
attach = "ok"
detach = "ok"
```

A ticket names kernels, schedulers and what each pair should do. PRISM builds a kernel or a scheduler that is named by its commit, boots every pair in a guest of its own, runs the BPF verifier over the exact programs the scheduler carries, loads it, works it, unloads it and says MATCH or MISMATCH of each pair and why. It can take a CPU offline ahead of a load, under it or while the scheduler leaves. It can have the kernel end the scheduler, in `detach`'s place: The phase `stall` keeps a CPU from one of its tasks until the kernel's own watchdog puts it out, and `sysrq` puts it out the clean way, at once or as many milliseconds after its attach as `sysrq_after_ms` in `[run]` says. An `[[expect]]` then says how its program must end, by `exit`: `"0"`, `"nonzero"`, another status or a signal such as `"sig6"`. `attach_hold_s` in `[run]` makes a scheduler's load take that many seconds longer, by the thread that loads it held still while its others run on. `presets` verifies a scheduler again under the constants a real load sets, and `ci` holds the ticket to the kernels a project's CI runs today.

Every pair's image holds PRISM's own workloads on its PATH, `prism-probe`, `prism-work`, `prism-game` and `prism-load`: The programs a bench runs on the box, byte for byte, so a scheduler's own test in a guest can start the load a bench would.

A ticket that names a bench, by `--bench NAME` or a `[bench]` table, runs that bench's cells in every pair's guest: The file that loads the box is the load in the guest, run there by PRISM's own binary under the scheduler the pair attached. The guest runs the cells and reads nothing. What it kept comes back to the box, each recording by a port of its own, and is read here as a pass of the box's is. `--maps` and a `[bench]` table's `maps` name fields of the scheduler's maps: The guest's PRISM reads them there, and the box sums up the samples it kept. Each kernel's schedulers are the arms of one run of the bench, with the bench's own report and a `.prom` an iteration: A scheduler the ticket loads is the arm `OPS (LABEL)`, and the kernel's own is `eevdf`.

Every row of a guest's `.prom` carries the kernel's label and the guest's sockets, cores and threads, as `kernel` and `topology`, so `prism compare` sets a guest's rows beside the box's only when told `--drop-label kernel --drop-label topology`. The report's head says the machine each guest's kernel showed, and the `.prom`'s `_info` names the release that kernel showed as `kernel`, where a run of the box's own names the box's. `--sockets N` gives the guest that many sockets, and `--plan` says each boot's pass as `prism bench --plan` counts it, beside the bound `--timeout` gives a boot. A recording whose load leaves montauk a CPU needs a guest of 3 CPUs, as it does on the box. A cell's counters are not read in a guest, and a bench that calibrates, grades the loads it makes, plays a stream or installs a montauk runs on the box alone.

A kernel is built once and kept. Its build takes about 15 GiB while it runs, under `/tmp` where that has the room and under `~/.cache/prism` where it has not.

## Suites

```toml
project = "myproject"

[[step]]
name = "build"
run = ["cargo", "build", "--release"]
limit = "20m"
needs = { programs = ["cargo"] }

[[step]]
name = "tests"
run = ["cargo", "test", "--release"]
limit = "30m"
after = ["build"]
box = "hold"
```

`prism suite run` reads `tests/suite.toml` and runs the steps in their order. Handed the folder your projects sit in, it runs every one of them as one graph. A step that fails stops only what comes after it, and the report opens with the failure lowest in the graph and lists what did not run because of it. A run in which nothing ran never reads as one that passed. `prism suite check` says what is wrong with the files and what the box lacks before anything starts. `prism suite run --only tests --passed build` runs one step by itself once what it stands on has passed before, and the report says it took your word for that. The report says too what other work took the CPUs beside the steps, its share of one CPU and the programs behind it, and `prism arm` says the same as its command ends.

A suite, an arm and a bench each say what was left behind as well. montauk reads what is alive as a run's work begins and as it ends, and `LEFT BEHIND` names each process that began in between, still stands and answers to no program that started it, only to the box's first process or a systemd: A unit or a container the run asked a daemon for, or what outlived a parent outside its command's own group. Each is named with its pid, what it is doing, what it is under and for how long, and a run that left nothing says `none`. PRISM ends what a command leaves inside its group and names it as it does. It ends none of these, since nothing outside that group is the run's for certain. What a program that stood before the run started is that program's, and a unit that was stopped and started again is not named. A run that is stopped before its end asks montauk nothing on its way out, and holds no such line.

`ON DISK` says what the run added: What each path your project declares under `writes`, and PRISM's own folders, gained or lost from the run's start to its end, and what is left of your quota on `/tmp`. It is counted in those paths alone, so what another program writes meanwhile is no part of it. An arm or a bench reads the declaration of the project whose folder you start it in.

A program that crashes in a run leaves its record in the journal, which signal and when, and no core file, and the run names it as it ends: `CRASHED: 1: node (pid 4242) by SIGSEGV`. `prism arm --core-files` lets what it starts leave one, a whole suite by `prism arm --core-files prism suite run`.

`freeze = ["."]` at the head of a suite's file has each of its steps find the project as it stood when the run was sent, as `prism arm --freeze` does, and the list may name other folders the steps read. The steps share one copy, so each finds what the one before it wrote.

`scratch = true` gives a step a `TMPDIR` of its own, which goes with it. `scratch = "all"` is for a test that reaches nothing of yours and leaves nothing behind. It starts in a fresh home with a fresh runtime folder, reads your own home and writes nothing there, and has none of your desktop session: Of your environment it keeps where programs are, who you are, your terminal, your time zone and your language, and the file's `env` gives it any more it needs. It finds the project's folder whole, with the build git ignores, and what it writes, changes or removes there is gone with it. What it writes elsewhere, in `/tmp` say, it writes as any step does. A step that builds wants none of this, and one that takes the box itself, runs a guest or plays through PipeWire cannot have it: `prism suite check` refuses the file.

`writes` at the head of the file says what the project writes outside its own tree and which step makes it again, or `false` where none does:

```toml
writes = { "/tmp/myproject-build" = "build", "~/.cache/myproject/notes-*" = false }
```

A path that ends with `*` is every one that opens so. Only what lies under `/tmp`, `/var/tmp` or `~/.cache` can be declared: What a project installs and your own settings are made again by no step. `prism suite list` shows what is declared, and each run counts there what it added.

`prism suite trace` runs the same steps with montauk recording which files each of them opens, and names what no file says: A step that reads what another step writes with no order between the two, a step that reads another project's files and never mentions that project, steps that write one file in no order, and a step that leaves files outside its project's tree that `writes` does not name. It changes nothing: The missing word is yours to write.

## What a Run Leaves

| Where | What |
|---|---|
| `~/.cache/prism/` | Each run's report, a `.prom` file an iteration and the output of each scheduler PRISM loaded, under the scheduler's name. The box's lock and the line for it stand here too. |
| `~/.cache/prism/old/` | The programs `--keep` held of old trees, each under its project and its tree's digest. |
| `~/.cache/prism/vm/` | What a guest takes long to make: Its image, what was provisioned into it and the disk its runs keep things on, a ticket's kernels, schedulers and image parts, and each ticket's runs and reports. |
| `/tmp/prism/` | Each run's log, what a suite's steps printed, the samples a run took of a scheduler's maps and montauk's recordings, which can run to gigabytes. A run's copies of the folders it was sent with stand here until it ends, and what `prism old test` built of an old tree until the next one takes its place. What `--builds` set down stands here too. A boot clears it. |
| `/tmp/prism/vm/` | Each boot's folder of logs and results, and what a ticket's builds work in, with their logs. |
| `/tmp/NAME-old/` | A project's old tree and what was built in it, where `prism old make` made one. A boot clears it. |
| `/run/prism/` | Root's, and a boot clears it: The scheduler `prism load` left running with its lock, and the journal and the workloads of a run that is root's. |
| `/run/user/UID/prism/` | Yours, and gone with your last session: The journal and the workloads of a run that is yours, and the environment handed to a run under sudo. |
| `/usr/local/bin/prism` | PRISM itself, owned by root. |

Nothing else stays on the box. The last lines of a run name every file it wrote.

Anyone on the box may make a folder in `/tmp`, so PRISM takes one of its own there only as a real folder that is root's or yours and that no one else can write to. Where `/tmp/prism` is another account's, a link or open to others, a run ends before it starts and names the folder and what is wrong with it. So it is with `/tmp/prism-UID`, where PRISM keeps a run's journal and its workloads in a session that names no runtime directory. An old tree whose folder is not yours alone is shown as one PRISM did not make, and no `make` takes its place. What PRISM makes in `/tmp` is closed to everyone else under any umask.
