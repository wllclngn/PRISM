mod common;

use common::{ARRAY, Built, CONST, DATASEC, ENUM, FLOAT, PTR, STRUCT, TYPEDEF, UNION, VAR, VOLATILE};
use prism_sched::btf::{Btf, Field};

/// A struct as a scheduler keeps its knobs in a map's value, and its id:
/// Its numbers behind typedefs and qualifiers, one struct inside it under a
/// name and one union under none.
fn knobs() -> (Btf, u32) {
    let mut b = Built::new();
    let wide = b.int("unsigned long long", 8, false);
    let wide = b.alias(TYPEDEF, "__u64", wide);
    let u64_ = b.alias(TYPEDEF, "u64", wide);
    let fixed = b.alias(CONST, "", u64_);
    let fixed = b.alias(VOLATILE, "", fixed);
    let u32_ = b.int("unsigned int", 4, false);
    let int = b.int("int", 4, true);
    let mode = b.kind(ENUM, "mode", false, 0, 4, &[]);
    let byte = b.int("unsigned char", 1, false);
    let short = b.int("short", 2, true);
    let span = b.composite(STRUCT, "", 8, &[("lo", u32_, 0), ("hi", u32_, 4)]);
    let either = b.composite(UNION, "", 8, &[("raw", u32_, 0), ("wide", u64_, 0)]);
    let knobs = b.composite(
        STRUCT,
        "knobs",
        48,
        &[
            ("slice_ns", u64_, 0),
            ("batch_ns", fixed, 8),
            ("flags", u32_, 16),
            ("delta", int, 20),
            ("mode", mode, 24),
            ("on", byte, 28),
            ("step", short, 30),
            ("span", span, 32),
            ("", either, 40),
        ],
    );
    (Btf::parse(&b.bytes()).unwrap(), knobs)
}

fn at(offset: usize, size: usize, signed: bool) -> Field {
    Field { offset, size, signed }
}

#[test]
fn a_field_is_found_by_its_name_under_every_typedef_and_qualifier() {
    let (btf, knobs) = knobs();
    let field = |path: &str| btf.field(knobs, path, "m");
    assert_eq!(field("slice_ns"), Ok(at(0, 8, false)));
    assert_eq!(field("batch_ns"), Ok(at(8, 8, false)), "const volatile u64 is the number under it");
    assert_eq!(field("flags"), Ok(at(16, 4, false)));
    assert_eq!(field("delta"), Ok(at(20, 4, true)));
    assert_eq!(field("mode"), Ok(at(24, 4, false)), "an enum reads as its number");
    assert_eq!(field("on"), Ok(at(28, 1, false)));
    assert_eq!(field("step"), Ok(at(30, 2, true)));
    assert_eq!(field("span.hi"), Ok(at(36, 4, false)), "a dotted name is a field of the struct before it");
    assert_eq!(field("wide"), Ok(at(40, 8, false)), "a member of a union with no name is found as the compiler finds it");
    assert_eq!(field("raw"), Ok(at(40, 4, false)));
}

#[test]
fn a_field_reads_as_the_number_its_bytes_hold() {
    let mut value = vec![0u8; 48];
    value[0..8].copy_from_slice(&4_000_000u64.to_ne_bytes());
    value[20..24].copy_from_slice(&(-7i32).to_ne_bytes());
    value[28] = 200;
    value[30..32].copy_from_slice(&(-2i16).to_ne_bytes());
    value[40..48].copy_from_slice(&u64::MAX.to_ne_bytes());
    assert_eq!(at(0, 8, false).read(&value), Some(4_000_000));
    assert_eq!(at(20, 4, true).read(&value), Some(-7));
    assert_eq!(at(20, 4, false).read(&value), Some(i128::from(u32::MAX) - 6), "the same bytes unsigned");
    assert_eq!(at(28, 1, false).read(&value), Some(200));
    assert_eq!(at(28, 1, true).read(&value), Some(-56));
    assert_eq!(at(30, 2, true).read(&value), Some(-2));
    assert_eq!(at(40, 8, false).read(&value), Some(i128::from(u64::MAX)), "a 64-bit number is read whole");
    assert_eq!(at(40, 8, true).read(&value), Some(-1));
    assert_eq!(at(44, 8, false).read(&value), None, "a value that ends short of the field holds none of it");
    assert_eq!(at(0, 3, false).read(&value), None, "three bytes are no whole number");
}

#[test]
fn a_value_that_is_one_number_is_read_with_no_field_named() {
    let mut b = Built::new();
    let wide = b.int("unsigned long long", 8, false);
    let u64_ = b.alias(TYPEDEF, "u64", wide);
    let btf = Btf::parse(&b.bytes()).unwrap();
    assert_eq!(btf.field(u64_, "", "m"), Ok(at(0, 8, false)));
    assert_eq!(btf.field(u64_, "x", "m"), Err("m is a whole number, with no field x".to_string()));
}

#[test]
fn what_is_no_whole_number_is_refused_in_words_that_name_what_there_is() {
    let (btf, knobs) = knobs();
    let has = "it has slice_ns, batch_ns, flags, delta, mode, on, step, span, raw, wide";
    assert_eq!(btf.field(knobs, "", "m"), Err(format!("m is a struct knobs, and PRISM reads a field that is one whole number: {has}")));
    assert_eq!(btf.field(knobs, "slice", "m"), Err(format!("m has no field 'slice': {has}")));
    assert_eq!(btf.field(knobs, "span", "m"), Err("m.span is a struct, and PRISM reads a field that is one whole number: it has lo, hi".to_string()));
    assert_eq!(btf.field(knobs, "span..hi", "m"), Err("m.span has no field '': it has lo, hi".to_string()));
    assert_eq!(btf.field(knobs, "slice_ns.x", "m"), Err("m.slice_ns is a whole number, with no field x".to_string()));
    assert_eq!(btf.field(0, "", "m"), Err("m has no type PRISM can read".to_string()), "void");
    assert_eq!(btf.field(999, "", "m"), Err("m has no type PRISM can read".to_string()), "an id the program does not hold");

    let mut b = Built::new();
    let wide = b.int("unsigned long long", 8, false);
    let int = b.int("int", 4, true);
    let ring = b.kind(ARRAY, "", false, 0, 0, &[wide, int, 512]);
    let next = b.alias(PTR, "", wide);
    let rate = b.kind(FLOAT, "double", false, 0, 8, &[]);
    let three = b.kind(1, "int", false, 0, 4, &[(1 << 24) | 3]);
    let odd = b.composite(STRUCT, "odd", 4120, &[("ring", ring, 0), ("next", next, 4096), ("rate", rate, 4104), ("bit", three, 4112)]);
    let packed = b.packed("packed", 8, &[("whole", int, 0, 0), ("part", int, 32, 3)]);
    let first = b.alias(TYPEDEF, "first", packed + 2);
    let second = b.alias(TYPEDEF, "second", first);
    assert_eq!(second, packed + 2, "the two typedefs name each other");
    let sixteen = b.int("__int128", 16, true);
    let btf = Btf::parse(&b.bytes()).unwrap();
    let refused = |id: u32, path: &str| btf.field(id, path, "m").unwrap_err();
    let one = "and PRISM reads a field that is one whole number";
    assert_eq!(refused(odd, "ring"), format!("m.ring is an array of 512, {one}"));
    assert_eq!(refused(odd, "next"), format!("m.next is a pointer, {one}"));
    assert_eq!(refused(odd, "rate"), format!("m.rate is a floating-point number, {one}"));
    assert_eq!(refused(odd, "bit"), format!("m.bit is a bitfield, {one}"));
    assert_eq!(btf.field(packed, "whole", "m"), Ok(at(0, 4, true)), "a whole member beside a bitfield reads");
    assert_eq!(refused(packed, "part"), "m.part is a bitfield, which PRISM does not read");
    assert_eq!(refused(first, ""), "m has no type PRISM can read", "names that loop");
    assert_eq!(refused(sixteen, ""), "m is a number of 16 bytes at bit 0, and PRISM reads one of 1, 2, 4 or 8 whole bytes");
}

#[test]
fn bytes_that_are_no_whole_btf_are_refused() {
    let cut = Err("its BTF is cut short".to_string());
    assert_eq!(Btf::parse(&[]).map(drop), cut);
    assert_eq!(Btf::parse(b"not the kernel's types at all").map(drop), Err("it is no BTF".to_string()));

    let mut b = Built::new();
    b.int("int", 4, true);
    let bytes = b.bytes();
    assert!(Btf::parse(&bytes).is_ok());
    assert_eq!(Btf::parse(&bytes[..bytes.len() - 1]).map(drop), cut, "its strings end past the bytes");
    assert_eq!(Btf::parse(&bytes[..10]).map(drop), cut, "its header is cut");
    let mut swapped = bytes.clone();
    swapped.swap(0, 1);
    assert_eq!(Btf::parse(&swapped).map(drop), Err("its BTF is in the other byte order".to_string()));

    // A struct that says three members and holds none.
    let mut b = Built::new();
    b.kind(STRUCT, "s", false, 3, 0, &[]);
    assert_eq!(Btf::parse(&b.bytes()).map(drop), cut);
}

#[test]
fn a_kind_past_those_known_is_stepped_over_by_the_layout_its_btf_carries() {
    let mut b = Built::new();
    // A kind of the kernel's that PRISM does not know: Four bytes of its
    // own and eight an element, two elements.
    b.kind(40, "", false, 2, 0, &[1, 2, 3, 4, 5]);
    let int = b.int("int", 4, true);
    assert_eq!(Btf::parse(&b.bytes()).map(drop), Err("its BTF holds a type of kind 40, which PRISM does not know".to_string()));

    let mut layout = vec![(0u8, 0u8); 41];
    layout[40] = (4, 8);
    let btf = Btf::parse(&b.bytes_with_layout(&layout)).unwrap();
    assert_eq!(btf.field(int, "", "m"), Ok(at(0, 4, true)), "the type after it keeps its id");
}

#[test]
fn what_a_program_hands_the_kernel_to_run_by_is_named_with_its_struct() {
    let mut b = Built::new();
    let ops = b.composite(STRUCT, "sched_ext_ops", 8, &[]);
    let var = b.kind(VAR, "fake_ops", false, 0, ops, &[1]);
    b.kind(DATASEC, ".struct_ops.link", false, 1, 8, &[var, 0, 8]);
    // A map's own declaration is a variable of a section too.
    let def = b.composite(STRUCT, "", 8, &[]);
    let map = b.kind(VAR, "knobs_map", false, 0, def, &[1]);
    b.kind(DATASEC, ".maps", false, 1, 8, &[map, 0, 8]);
    let other = b.composite(STRUCT, "other_ops", 8, &[]);
    let other = b.alias(CONST, "", other);
    let old = b.kind(VAR, "old_ops", false, 0, other, &[1]);
    let either = b.composite(UNION, "no_ops", 8, &[]);
    let odd = b.kind(VAR, "odd_ops", false, 0, either, &[1]);
    b.kind(DATASEC, ".struct_ops", false, 2, 16, &[old, 0, 8, odd, 8, 8]);
    let btf = Btf::parse(&b.bytes()).unwrap();
    assert_eq!(btf.struct_ops(), vec![("fake_ops", "sched_ext_ops"), ("old_ops", "other_ops")]);
}
