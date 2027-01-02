//! The program that Cargo has built, and not the tests, which have a stack of their own.
#![cfg(windows)]

use std::{fs::File, io::Read};

/// Every command of the interface starts on the main thread.
#[test]
fn the_main_thread_has_as_much_stack_as_on_other_systems() {
    let mut header = [0; 4096];
    let mut program = File::open(env!("CARGO_BIN_EXE_colimail-desktop")).unwrap();
    program.read_exact(&mut header).unwrap();
    let start = u32::from_le_bytes(header[60..64].try_into().unwrap()) as usize;
    assert_eq!(&header[start..start + 4], b"PE\0\0");
    // `SizeOfStackReserve` of a program with 64 bits.
    let reserve = &header[start + 24 + 72..][..8];
    let reserve = u64::from_le_bytes(reserve.try_into().unwrap());
    assert!(reserve >= 8 * 1024 * 1024, "{reserve}");
}
