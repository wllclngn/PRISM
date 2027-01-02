mod common;

use std::fs;
use std::process::Command;

use common::fixture;
use prism_core::sha256::{self, Sha256};

/// Bytes with no period a block's length divides.
fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|i| u8::try_from(i * 31 % 251).unwrap()).collect()
}

#[test]
fn the_standards_own_vectors_hold() {
    assert_eq!(sha256::hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(sha256::hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(
        sha256::hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(sha256::hex(&vec![b'a'; 1_000_000]), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
}

#[test]
fn bytes_fed_in_pieces_hash_as_the_whole() {
    let all = bytes(1000);
    for piece in [1, 3, 55, 56, 63, 64, 65, 119, 128, 999] {
        let mut hash = Sha256::default();
        for chunk in all.chunks(piece) {
            hash.update(chunk);
        }
        assert_eq!(hash.hex(), sha256::hex(&all), "in pieces of {piece}");
    }
}

#[test]
fn a_file_of_any_length_about_a_blocks_edge_hashes_as_sha256sum_hashes_it() {
    let dir = fixture("sha256");
    // The last crosses the edge of what one read of the file takes.
    for len in [0, 1, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, (1 << 20) + 1] {
        let file = dir.join(format!("{len}.bin"));
        fs::write(&file, bytes(len)).unwrap();
        let out = Command::new("sha256sum").arg(&file).output().expect("sha256sum, of coreutils, is on PATH");
        let theirs = String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap_or_default().to_string();
        assert_eq!(sha256::hex_of_file(&file).unwrap(), theirs, "{len} bytes");
    }
    assert!(sha256::hex_of_file(&dir.join("absent")).is_err());
}
