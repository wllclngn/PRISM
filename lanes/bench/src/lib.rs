//! The bench lane: A bench file read into its cells, each cell run as the
//! file spells it, its readings taken by sublimation, and the run written as
//! one report and one prom an iteration.
#![forbid(unsafe_code)]

pub mod engine;
pub mod output;
pub mod plan;
pub mod report;
pub mod results;
pub mod rounds;
pub mod sampled;
pub mod spec;
pub mod stats;
pub mod thermal;
pub mod unread;

pub use engine::{Context, Holds, Run, rest, run_cell};
pub use plan::{Plan, Span, plan};
pub use report::{BUILD, Info, Meta, PairCount, captured, info_label, kept_families, labels_on, paired_table, prom, text, took_families};
pub use results::{
    ArmResult, Build, CellResult, Counted, Draw, Held, Iteration, Load, Mapped, Offender, Outside, Readings, Served, Spread, Taken, Tree, Turn, Verdict, busiest, label,
    most_disturbed, pool, pool_counted, pool_mapped, risen, still, take_readings,
};
pub use sampled::{Sample, Sampled, Sampler, Source, VALUE};
pub use spec::{
    Arm, Bench, Better, Calibrate, Cell, Columns, Comparison, Copies, Counter, DrawReading, DrawVerdict, Number, Order, Phase, Pool, Proc,
    Reading, Scan, Seconds, Stat, StopSignal, Stream, Trace, Widths, map_words, parse,
};
pub use output::{excerpt, scan};
pub use stats::{Described, Hist, Value, described};
pub use unread::{Kept, KeptMap, Machine, PASS, Unread, UnreadCell, UnreadDraw};
