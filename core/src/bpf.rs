//! The kernel's BPF objects as it tells of them from outside the programs
//! that made them: The ids it holds, a link's map, a program's types and a
//! map's entries. Every call is a read, and each is root's to make.

pub use crate::sys::{
    BPF_MAP_TYPE_ARRAY as ARRAY, BPF_MAP_TYPE_PERCPU_ARRAY as PERCPU_ARRAY, BpfIds as Ids, BpfMap as Map, bpf_btf as btf, bpf_link_map as link_map,
    bpf_next as next,
};
