### vm-matrix: [sched-ext/scx#3966](https://github.com/sched-ext/scx/issues/3966)

scx_pandemonium: BPF verifier error on the bpf-next tree

**Result:** 1 of 4 cells MATCH the ticket's expectations; 1 MISMATCH, 1 INCOMPLETE and 1 NOT RUN.

#### Kernels

| label | release | commit | source | note |
|---|---|---|---|---|
| bpf-next | 7.4.0-rc1-gd346f5906967 | d346f5906967 | https://git.kernel.org/pub/scm/linux/kernel/git/bpf/bpf-next.git (master) | the failing tree |
| stock | 7.3.9-arch1-1 | image sha256 c6e0c01b48a5 | tests/fixtures/vmlinuz, modules tests/fixtures |   |

#### Schedulers

| label | kind | source | build identity | ops | note |
|---|---|---|---|---|---|
| baseline | cargo | /srv/personal@44e2d858abc3:PANDEMONIUM | binary_sha256=cdcdcdcdcdcd binary_size=5242880 key=89abcdef01234567 provenance=/srv/personal at 44e2d858abc3, PANDEMONIUM source=commit tree_unchanged=true | pandemonium | the tree before the fix |
| eevdf | none | kernel default | provenance=none: the kernel's own scheduler source=none | any |   |

#### Matrix

| kernel | scheduler | verdict | veristat | attach | phases | detach | notes |
|---|---|---|---|---|---|---|---|
| bpf-next | baseline | **MATCH** | failure (pandemonium_enqueue, pandemonium_select_cpu) | fail | skip | skip |   |
| bpf-next | eevdf | **NOT RUN** | - | - | - | - | 1 run of another revision not counted, newest 20261220-090000Z-rep0: kernel sha 111111111111 |
| stock | baseline | **MISMATCH** | success | ok | fail: strand=fail | ok | phases: expected ok, got fail (strand=fail); splats: WARNING 2, lockdep 1 |
| stock | eevdf | **INCOMPLETE** | absent | skip | fail: strand=absent, ioflood=absent, idleping=absent, lockblock=absent, affinity=absent, mixed=absent | absent | no @@END, stream ended mid-record; reaped stall; kernel panic on the console; splats: BUG 1, Oops 1, Kernel panic 1 |

#### Failing programs

```
bpf-next / baseline / pandemonium_enqueue
  no verifier log: the program failed before the kernel verified it
bpf-next / baseline / pandemonium_select_cpu
  The sequence of 8193 jumps is too complex.
  processed 131072 insns (limit 1000000) max_states_per_insn 12 total_states 8193 peak_states 512 mark_read 3
```
