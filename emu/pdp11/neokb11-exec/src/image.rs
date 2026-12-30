//! An executable file of 2.11BSD (`/usr/include/sys/exec.h`), and the memory of a new process.

use kb11_core_soft::Cpu;

use crate::space::{Overlays, PAGE, SPACE, Space};

const HEADER: usize = 16;
/// The bytes of the arguments and the environment have this limit (`NCARGS` in `/usr/include/sys/param.h`).
const ARGUMENTS: u32 = 5120;

pub struct Image {
    pub cpu: Cpu,
    pub space: Space,
}

/// Why a file is not a program.
#[derive(Debug, PartialEq, Eq)]
pub enum Wrong {
    Format,
    Size,
}

/// Loads a program. The stack has the arguments and the environment.
pub fn load(file: &[u8], arguments: &[Vec<u8>], environment: &[Vec<u8>]) -> Result<Image, Wrong> {
    let (header, rest) = file.split_at_checked(HEADER).ok_or(Wrong::Format)?;
    let field = |n: usize| u32::from(u16::from_le_bytes([header[2 * n], header[2 * n + 1]]));
    let (magic, mut text, mut data, bss, entry) =
        (field(0), field(1), field(2), field(3), field(5));
    let mut overlays = Overlays::default();
    let mut sizes = Vec::new();
    let mut rest = rest;
    let separate = match magic {
        0o407 => {
            (text, data) = (0, text + data);
            false
        }
        0o410 => false,
        0o411 => true,
        0o430 | 0o431 => {
            // The largest size, then the sizes of 15 overlays.
            let (header, after) = rest.split_at_checked(32).ok_or(Wrong::Format)?;
            let mut words = header
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&w| u32::from(u16::from_le_bytes(w)));
            overlays.pages = words.next().unwrap_or(0).div_ceil(PAGE);
            overlays.first_page = text.div_ceil(PAGE);
            sizes = words.take_while(|&size| size != 0).collect();
            overlays.count = sizes.len() as u16;
            rest = after;
            magic == 0o431
        }
        _ => return Err(Wrong::Format),
    };
    if overlays.first_page + overlays.pages > 8 || sizes.iter().any(|&s| s > overlays.pages * PAGE)
    {
        return Err(Wrong::Format);
    }
    let (text_bytes, mut rest) = rest.split_at_checked(text as usize).ok_or(Wrong::Format)?;
    // Without a space of its own, the text is in the first pages of the data space, and cannot change. The pages of the
    // overlays are behind it.
    let first = if separate {
        0
    } else {
        text.next_multiple_of(PAGE) + overlays.pages * PAGE
    };
    let mut space = Space::new(separate, if separate { 0 } else { text }, overlays);
    for (n, &size) in (1..).zip(&sizes) {
        let (bytes, after) = rest.split_at_checked(size as usize).ok_or(Wrong::Format)?;
        space.load_overlay(n, bytes);
        rest = after;
    }
    let data_bytes = rest.get(..data as usize).ok_or(Wrong::Format)?;

    let strings = |list: &[Vec<u8>]| list.iter().map(|s| s.len() as u32 + 1).sum::<u32>();
    let bytes = (strings(arguments) + strings(environment)).next_multiple_of(2);
    let count = (arguments.len() + environment.len()) as u32;
    if bytes >= ARGUMENTS {
        return Err(Wrong::Size);
    }
    let mut string = (SPACE - 2 - bytes) as u16;
    let sp = string - 2 * count as u16 - 6;
    space.end = first;
    if !space.grow(sp) || !space.set_end(first + data + bss) {
        return Err(Wrong::Size);
    }
    // After `set_end`, which clears the memory.
    space.load(separate, 0, text_bytes);
    space.load(false, first, data_bytes);
    let mut at = sp;
    let mut push = |space: &mut Space, word: u16| {
        space.set_word(at, word);
        at += 2;
    };
    push(&mut space, arguments.len() as u16);
    for list in [arguments, environment] {
        for text in list {
            push(&mut space, string);
            space.set_bytes(string, text);
            string += text.len() as u16 + 1;
        }
        push(&mut space, 0);
    }

    let mut cpu = Cpu::new(0);
    space.map(&mut cpu);
    Space::go(&mut cpu, entry as u16 & !1, 0);
    cpu.set_register(6, sp);
    Ok(Image { cpu, space })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb11_core_soft::State;

    fn file(magic: u16, text: &[u16], data: &[u16], bss: u16) -> Vec<u8> {
        let header = [
            magic,
            2 * text.len() as u16,
            2 * data.len() as u16,
            bss,
            0,
            0,
            0,
            1,
        ];
        let words = header.iter().chain(text).chain(data);
        words.flat_map(|w| w.to_le_bytes()).collect()
    }

    fn run(image: &mut Image) -> crate::space::Trap {
        while image.cpu.step(&mut image.space) == State::Run {}
        image.space.trap(&mut image.cpu)
    }

    // MOV @#0,R0; MOV (SP),R1; TRAP 7. The word 0 of the data is not that of the text.
    #[test]
    fn the_spaces_and_the_arguments() {
        let text = [0o013700, 0, 0o011601, 0o104407];
        let arguments = [b"a".to_vec(), b"bcd".to_vec()];
        for (magic, first) in [(0o407, 0o013700), (0o410, 0o013700), (0o411, 0o1234)] {
            let mut image = load(&file(magic, &text, &[0o1234], 0), &arguments, &[]).unwrap();
            let trap = run(&mut image);
            assert_eq!((trap.vector, trap.pc), (0o34, 0o10), "{magic:o}");
            assert_eq!(image.cpu.registers()[..2], [first, 2], "{magic:o}");
            let sp = image.cpu.all_registers()[15];
            let second = image.space.word(sp + 4);
            assert_eq!(image.space.bytes(second, 4), b"bcd\0");
            assert_eq!((image.space.word(sp + 6), image.space.word(sp + 8)), (0, 0));
        }
    }

    // CLR @#2 changes the text, and CLR @#30000 is between the data and the stack.
    #[test]
    fn a_wrong_address_is_a_trap() {
        for (magic, address, vector) in [(0o410, 2, 0o250), (0o411, 0o30000, 0o250), (0o411, 1, 4)]
        {
            let text = [0o005037, address, 0o104401];
            let mut image = load(&file(magic, &text, &[1], 0o20002), &[], &[]).unwrap();
            assert_eq!(run(&mut image).vector, vector, "{magic:o} {address:o}");
        }
    }

    // MOV #n,R0; EMT; JMP @#20000: each overlay has a TRAP with its number at 20000. The data come after them in the file.
    #[test]
    fn overlays() {
        let text = [0o012700, 0, 0o104000, 0o000137, 0o20000];
        for magic in [0o430, 0o431] {
            for n in [1, 2] {
                let mut code = text;
                code[1] = n;
                let mut bytes = file(magic, &code, &[7], 0);
                let parts: Vec<u8> = [4, 2, 4]
                    .into_iter()
                    .chain([0; 13])
                    .flat_map(u16::to_le_bytes)
                    .collect();
                bytes.splice(HEADER..HEADER, parts);
                let after = HEADER + 32 + 10;
                bytes.splice(
                    after..after,
                    [0o104401u16, 0, 0o104402]
                        .into_iter()
                        .flat_map(u16::to_le_bytes),
                );
                // The first one has one word, the second one two.
                bytes.drain(after + 2..after + 2);
                bytes[HEADER + 2] = 4;
                bytes[HEADER + 4] = 2;
                let mut image = load(&bytes, &[], &[]).unwrap();
                let trap = run(&mut image);
                assert_eq!((trap.vector, trap.pc), (0o30, 6));
                image.space.overlays.now = n;
                image.space.map(&mut image.cpu);
                Space::go(&mut image.cpu, trap.pc, trap.ps);
                let trap = run(&mut image);
                assert_eq!((trap.vector, trap.pc), (0o34, 0o20002), "{magic:o}");
                assert_eq!(image.space.instruction(0o20000), 0o104400 + n);
                assert_eq!(
                    image.space.word(if magic == 0o431 { 0 } else { 0o40000 }),
                    7
                );
            }
        }
    }

    // The bytes behind the end belong to the last block of 64 bytes, and stay when the data get longer.
    #[test]
    fn the_last_block_stays() {
        let mut image = load(&file(0o411, &[0], &[1], 0), &[], &[]).unwrap();
        image.space.set_word(0o76, 7);
        assert!(image.space.set_end(0o200));
        assert_eq!((image.space.word(0o76), image.space.word(0o100)), (7, 0));
        assert!(!image.space.set_end(0o170000));
    }

    // CLR (R0)+ at a wrong address: the program can do it again.
    #[test]
    fn a_wrong_access_changes_no_register() {
        let text = [0o012700, 0o30000, 0o005020, 0o104401];
        let mut image = load(&file(0o411, &text, &[1], 0o20002), &[], &[]).unwrap();
        assert_eq!(run(&mut image).vector, 0o250);
        let (mut cpu, mut space) = (image.cpu, image.space);
        Space::go(&mut cpu, 0, 0);
        assert_eq!((space.undo(&mut cpu), cpu.registers()[0]), (4, 0o30000));
    }

    #[test]
    fn files_that_are_no_programs() {
        assert_eq!(load(b"#!/bin/sh", &[], &[]).err(), Some(Wrong::Format));
        assert_eq!(
            load(&file(0o431, &[0], &[], 0), &[], &[]).err(),
            Some(Wrong::Format)
        );
        assert_eq!(
            load(&file(0o405, &[0], &[], 0), &[], &[]).err(),
            Some(Wrong::Format)
        );
        assert_eq!(
            load(&file(0o411, &[0], &[], 0o170000), &[], &[]).err(),
            Some(Wrong::Size)
        );
        assert_eq!(
            load(&file(0o411, &[0; 4], &[], 0)[..20], &[], &[]).err(),
            Some(Wrong::Format)
        );
    }
}
