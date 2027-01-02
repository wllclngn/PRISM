# PRISM's terminal style

The one reference for what PRISM prints to a terminal: One logger and one
shape for each kind of output, the same under every command. The logger is
`core/src/log.rs`, `core/tests/log.rs` holds its line, and the core's table
writer (`core/src/table.rs`) lays out every table.

## The line

```
[HH:MM:SS] [LEVEL]   message
```

- The clock is the box's local time.
- The levels are DEBUG, INFO, WARN and ERROR. `[INFO]` and `[WARN]` take
  three spaces after them and `[DEBUG]` and `[ERROR]` two, so a message
  starts at one column whatever its level.
- A message of several lines has every line stamped.
- INFO and up print. `-v` prints DEBUG too, and `-q` prints WARN and ERROR
  alone. The run's log keeps every line, whatever the floor.
- With `--json` the log goes to stderr, and stdout carries the command's one
  document and nothing else.

```
[07:41:47] [INFO]   scx_panda is loaded
[07:36:26] [DEBUG]  elevating: sudo /usr/local/bin/prism arm -v --attach bash --duration 5
[07:36:26] [ERROR]  sudo did not run: No such file or directory (os error 2)
```

## Flat, and no decoration

Every message starts at that one column: The logger drops a line's leading
blanks, so nothing sits under anything. Grouping is a section's line and one
blank line. The blank line is the only separator there is: No rule, banner,
box or underline, and no title wrapped in marks. A title is a message.

## The intro

A command's first line is `prism <command> v<version>`, with `[mode=<mode>]`
after it where the command names one.

```
[07:41:46] [INFO]   prism bench sys v0.3.0
```

## What a bench will run

Ahead of its first width a bench says its field, widths, cells and
iterations, the draws montauk records, and each value it was given.

```
[07:25:17] [INFO]   Schedulers: scx_panda
[07:25:17] [INFO]   Core counts: [12]
[07:25:17] [INFO]   Cells: command
[07:25:17] [INFO]   Iterations: 1
[07:25:17] [INFO]   Recorded draws: command (/usr/local/bin/montauk)
```

## Sections

One blank line, then the section's line. A width opens with `[N CORES]`, an
arm at that width with `<arm>: N CORES`, and an arm's own command with
`<arm>: RUN`.

```

[07:41:47] [INFO]   [12 CORES]
[07:41:47] [INFO]   Online: 12 CPUs

[07:41:47] [INFO]   scx_panda: 12 CORES
[07:41:47] [INFO]   starting: /usr/local/bin/scx_panda
[07:41:47] [INFO]   scx_panda is loaded
```

## A cell's lines

Each line of a cell leads with `<CELL> [<arm>] <N>C`. An iteration says it
began, then what it read, each reading as `LABEL=value`; one with no
labelled reading says it held. A recorded draw says where its load and
montauk run and what else is busy on the box, then what it read and where
the recording is.

```
[07:41:59] [INFO]   SESSION [scx_panda] 12C, iteration 1/1
[07:42:09] [INFO]   SESSION [scx_panda] 12C: held OTHER_WORK=43.2%
[07:25:20] [INFO]   COMMAND [scx_panda] 12C: recording one draw, its load on 12 CPUs, montauk on cpu11 (beside chromium 22%)
[07:25:30] [INFO]   COMMAND [scx_panda] 12C: recorded EXIT=0 SECONDS=3.049s, /tmp/prism/scx_panda/prism-arm-20261222-072517/12c/command/draw
```

## Status lines

A line that states an outcome leads with an UPPERCASE keyword and a colon.

```
[07:42:30] [INFO]   LOADED: scx_panda, pid 2736373
[07:42:30] [INFO]   SET ASIDE: scx_panda.service, which the unload starts again
[07:42:32] [INFO]   UNLOADED: scx_panda
[07:30:04] [INFO]   COMMAND: exited 3
[07:26:06] [INFO]   BOX: free
```

## The report

A bench prints its report once, at its end, as it is written to the cache:
Framed by one blank line, its lines carrying no stamp. It opens with
`PRISM <BENCH>` and one `NAME:` line for each fact of the run, the value 13
characters in. A table is a title, a row of column names and its rows, with
no rule between them. The first column is left-justified and 28 wide, or
wide enough for its longest label and a space. Every other column is
right-justified, 10 wide or as wide as the widest of its name and its cells,
one space ahead of it. A unit rides its number, and a reading that was not
taken prints `--`.

```
PRISM SYS
PRISM:       0.3.0
DATE:        2027-01-01 11:20:46 -0800
MACHINE:     Linux 7.3.11-arch1-2, 12 CPUs, 2 threads a core, 1 L3 (0-11), 1 NUMA node
CPU:         AMD Ryzen 5 5600X 6-Core Processor
ITERATIONS:  1
MAX CPUS:    12
DURATION:    10

[12 CORES]

SCHEDULER                       START C      END C
scx_panda                            52         51

SESSION
SCHEDULER                        STATUS OTHER WORK PEAK
scx_panda                            OK           43.2%
```

## A suite

Each step is a section of its own, `<project>:<step>: RUN`, its limit and
where it prints under it. It ends on one line that leads with its verdict:
PASS, WARN, SKIP, FAIL, ERROR or HELD, the seconds it ran and why where it is
no plain pass. A step that failed prints its last lines ahead of that one.

```

[18:43:23] [INFO]   prism:tests: RUN
[18:43:23] [INFO]   limit 30m, printed to /tmp/prism/suite/20261223-184209/prism-tests.log
[18:44:55] [INFO]   PASS: prism:tests in 91.3 s
```

The report is laid out as a bench's. SECONDS is the suite's own time and
WAITED what it stood in the line for the box, printed from one second up. What
failed comes ahead of the table, each with what did not run for it, and the
reasons of what warned, was skipped or held come after.

```
PRISM SUITE
PRISM:       0.3.0
MADE:        2026-12-23 18:45:14
PROJECTS:    prism
STEPS:       4 passed
SECONDS:     116.1
WAITED:      69.1 for the box

STEP                            VERDICT    SECONDS
prism:lint                         PASS        5.8
prism:tests                        PASS       91.3
prism:release                      PASS       19.0
prism:install                      PASS        0.1
```

## Old against new

The steps of each side print as a suite's do, `new:` and `old:` in the place
of a project. The report leads with a section for each reading, the one that
counts first, each with its tests by their commands and every end of them that
is no plain pass. The steps that are no test and did not pass follow under
FAILED, and the table is a suite's. OLD WITHOUT names the tests left off the
old side, OLD READS what it read of the folder's own, and OLD LACKS what a
step that failed there named and was not given, by which its reading is no
answer: Each only where there is something to say.

```
PRISM OLD AGAINST NEW
PRISM:       0.3.0
MADE:        2027-01-01 21:57:19
PROJECT:     prism
NEW:         ~/PRISM
OLD:         /tmp/prism-old, made 2027-01-01 21:37:59
OLD TREE:    9236f22897776998b844210fda18c041599cb4469d17190c90807fd62a712dce
OLD COMMIT:  108e63b09e19, with work not committed
SCHEDULER:   scx_panda
SECONDS:     14.1
LEFT BEHIND: none
ON DISK:     +467.5 MiB in /tmp/prism; 16.9 GiB of the quota on /tmp is left

FAILED ON OLD AND PASSED ON NEW
test 1: cargo test -p prism --test against
old:test 1 exited 101: /tmp/prism/suite/20270101-215705/old-test-1.log

STEP                            VERDICT    SECONDS
new:test 1                         PASS        0.7
old:test 1                         FAIL       13.2
```

## Where it landed

The last lines of a run, one file a line: `REPORT:`, a `METRICS:` for each
iteration's prom, `ROUNDS:` for a pass in rounds, and `LOG:`, which is every
command's last line.

```
[07:42:11] [INFO]   REPORT: ~/.cache/prism/prism-sys-20261222-074147.log
[07:42:11] [INFO]   METRICS: ~/.cache/prism/prism-sys-20261222-074147-1.prom
[07:42:11] [INFO]   LOG: /tmp/prism/prism-bench-20261222-074146.log
```

A path prints whole. A report its bench marks redacted writes each path
under the user's home from `~`.

## WARN and ERROR

The same line at another level, for a condition and never for progress. The
tag carries the level, so the text repeats none.

## An interrupt

One line, one wording, everywhere.

```
[06:42:24] [WARN]   interrupted: Cleaning up
```

## A PRISM started by a PRISM

A child prints no intro, no report and no `LOG:` line: Its parent owns
them. It keeps its parent's floor and appends to its parent's log, and its
interrupt line goes to the log alone.

## The kernel's log

What the kernel logged during a run is evidence, kept in a file of its own
and said in one line.

```
[07:42:10] [INFO]   dmesg: 3 messages (~/.cache/prism/scx_panda/dmesg/prism-sys-20261222-074147-12c.log)
[07:25:32] [INFO]   dmesg: no new kernel messages
```

## A question

`[HH:MM:SS] [INFO]   QUESTION [Y/N]: `, shown whatever the floor, the answer
read from the terminal. The log keeps the question with its answer.

## A usage error

A command line PRISM cannot run is refused before the logger starts:
`prism: <why>` on stderr and exit 2, with nothing on stdout.

## Who computes what

PRISM traces nothing and computes no statistic of its own: It lays out what
it is answered. Every statistic of a reading is sublimation's, asked of its
CLI with `--json`. Every reading of a recording is montauk's, from `montauk
--analyze`: A number through `--json`, and a draw's report as montauk
renders it.
