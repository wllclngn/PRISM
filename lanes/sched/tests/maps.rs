mod common;

use common::{Built, STRUCT, TYPEDEF};
use prism_sched::btf::{Btf, Field};
use prism_sched::maps::{self, Shape};

/// The kernel's numbers for the kinds of map a case holds.
const HASH: u32 = 1;
const ARRAY: u32 = 2;
const PERCPU_ARRAY: u32 = 6;

/// A program's types, with the ids of a struct of two 64-bit knobs and of a
/// 32-bit number.
fn program() -> (Btf, u32, u32) {
    let mut b = Built::new();
    let wide = b.int("unsigned long long", 8, false);
    let u64_ = b.alias(TYPEDEF, "u64", wide);
    let u32_ = b.int("unsigned int", 4, false);
    let knobs = b.composite(STRUCT, "knobs", 16, &[("slice_ns", u64_, 0), ("batch_ns", u64_, 8)]);
    (Btf::parse(&b.bytes()).unwrap(), knobs, u32_)
}

fn map(name: &str, kind: u32, value_size: u32, value_type: u32) -> Shape {
    Shape { name: name.to_string(), kind, value_size, value_type }
}

#[test]
fn a_word_finds_its_map_by_as_much_of_its_name_as_the_kernel_keeps() {
    let (btf, knobs, number) = program();
    // The kernel keeps 15 characters: knobs_of_the_scheduler stands there
    // as knobs_of_the_sc.
    let maps = [map("knobs_of_the_sc", PERCPU_ARRAY, 16, knobs), map("domain_of", ARRAY, 4, number)];
    assert_eq!(maps::field_named("knobs_of_the_scheduler.batch_ns", &maps, &btf), Ok((0, Field { offset: 8, size: 8, signed: false })));
    assert_eq!(maps::field_named("knobs_of_the_sc.slice_ns", &maps, &btf), Ok((0, Field { offset: 0, size: 8, signed: false })));
    assert_eq!(maps::field_named("domain_of", &maps, &btf), Ok((1, Field { offset: 0, size: 4, signed: false })), "a value that is one number, with no field named");
}

#[test]
fn a_word_that_names_nothing_to_read_is_refused_in_words() {
    let (btf, knobs, number) = program();
    let maps = [
        map("knobs_of_the_sc", PERCPU_ARRAY, 16, knobs),
        map("tasks", HASH, 16, knobs),
        map("untyped", ARRAY, 8, 0),
        map("short", ARRAY, 8, knobs),
        map("a_very_long_nam", ARRAY, 4, number),
        map("a_very_long_nam", ARRAY, 4, number),
    ];
    let refused = |word: &str| maps::field_named(word, &maps, &btf).unwrap_err();
    assert_eq!(refused("nothing.x"), "the loaded scheduler has no map nothing: it has a_very_long_nam, knobs_of_the_sc, short, tasks, untyped");
    assert_eq!(
        refused("a_very_long_namesake"),
        "two of the loaded scheduler's maps read as a_very_long_nam in the kernel, which keeps 15 characters of a name"
    );
    assert_eq!(refused("tasks.slice_ns"), "tasks is a hash map, and PRISM reads an array and a per-CPU array");
    assert_eq!(refused("untyped"), "untyped carries no type for its value");
    assert_eq!(refused("short.batch_ns"), "short.batch_ns lies past the 8 bytes of short's value");
    assert_eq!(refused("knobs_of_the_scheduler.nope"), "knobs_of_the_scheduler has no field 'nope': it has slice_ns, batch_ns");
    assert_eq!(maps::field_named("m", &[], &btf).unwrap_err(), "the loaded scheduler holds no map that carries its types");
}

#[test]
fn the_kernels_maps_are_roots_to_read() {
    // The suite runs as the user, whom the kernel tells of no BPF object.
    let refused = maps::open(&["m".to_string()], &[0]).err();
    assert_eq!(refused.as_deref(), Some("the kernel's BPF links are root's to read"));
}
