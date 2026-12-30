//! The calls that wait, from the chain of R5.

use crate::names::{CSV, Names, Place};
use crate::view::{Mode, Space, View};

/// A function that waits for its call, or the one that runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub place: Place,
    /// The arguments of the function at `place`. Their number comes from the code of the caller.
    pub arguments: Vec<u16>,
}

/// `RTS PC` is the last one of a function in assembly.
const RETURN: u16 = 0o000207;
/// No stack of a program has more calls, except after an error.
const MOST: usize = 100;

impl Names {
    /// The calls of the program in the mode of the PS, the last one first.
    ///
    /// `csv` makes the frame of a function: R5 points to the old R5, with the return address and the arguments above it, and
    /// the number of the overlay below it.
    pub fn calls(&self, view: &View) -> Vec<Call> {
        let mode = view.mode();
        let [_, _, _, _, _, frame, sp, pc] = view.cpu.registers();
        let data = |at: u16| view.word(Space::D(mode), at).ok();
        let code = |overlay, address: u16| Place {
            space: Space::I(mode),
            overlay,
            address: address.into(),
        };
        let here = code(self.overlay(view, mode, pc), pc);
        let mut calls = Vec::new();
        // The function has no frame before csv, and none at its end. The return address is on the stack.
        let first = self.word(view, here);
        if (first == Ok(CSV) || first == Ok(RETURN))
            && let Some(back) = data(sp)
        {
            let place = code(self.overlay(view, mode, back), back);
            let arguments = self.arguments(view, place, sp.wrapping_add(2));
            calls.push(Call {
                place: here,
                arguments,
            });
            calls.extend(self.frames(view, mode, place, frame));
        } else {
            calls.extend(self.frames(view, mode, here, frame));
        }
        calls
    }

    /// The function at `place`, whose frame is at `frame`, and those that called it.
    fn frames(&self, view: &View, mode: Mode, mut place: Place, mut frame: u16) -> Vec<Call> {
        let data = |at: u16| view.word(Space::D(mode), at).ok();
        let mut calls = Vec::new();
        while calls.len() < MOST {
            let at = frame;
            let words = [0, 2, 0o177776].map(|k: u16| data(at.wrapping_add(k)));
            let ([Some(old), Some(back), Some(overlay)], 0, true) = (words, at & 1, at != 0) else {
                calls.push(Call {
                    place,
                    arguments: Vec::new(),
                });
                break;
            };
            let first = self.of(mode).and_then(|s| s.overlays);
            let overlay = if first.is_some_and(|f| back >= f) && overlay < 16 {
                overlay
            } else {
                0
            };
            let caller = Place {
                space: Space::I(mode),
                overlay,
                address: back.into(),
            };
            calls.push(Call {
                place,
                arguments: self.arguments(view, caller, at.wrapping_add(4)),
            });
            // The stack goes down, so the frame of the caller is above this one.
            if old <= at {
                if self.is_call(view, caller) {
                    calls.push(Call {
                        place: caller,
                        arguments: Vec::new(),
                    });
                }
                break;
            }
            (place, frame) = (caller, old);
        }
        calls
    }

    /// There is a call before the return address `back`.
    fn is_call(&self, view: &View, back: Place) -> bool {
        let word = |k: u32| {
            self.word(
                view,
                Place {
                    address: back.address.wrapping_sub(k) & 0o177_777,
                    ..back
                },
            )
            .unwrap_or(0)
        };
        // JSR PC,X has two words with an index, a relative or an absolute address, and one with a register.
        word(4) & !0o77 == 0o004700 || word(2) & !0o77 == 0o004700
    }

    /// The arguments that the caller put on the stack at `at`. `cc` puts the last one into a word that the stack has already,
    /// and the others before it. Behind the call, it removes only these.
    fn arguments(&self, view: &View, back: Place, at: u16) -> Vec<u16> {
        let Space::I(mode) = back.space else {
            return Vec::new();
        };
        let word = |k: i64| {
            let address = (i64::from(back.address) + k) as u32 & 0o177_777;
            self.word(view, Place { address, ..back }).unwrap_or(0)
        };
        // TST (SP)+, CMP (SP)+,(SP)+ and ADD #N,SP
        let removed = match word(0) {
            0o005726 => 1,
            0o022626 => 2,
            0o062706 => word(2) / 2,
            _ => 0,
        };
        // Without this, there is one argument if the instruction before the call writes it: MOV X,(SP) or CLR (SP), also for
        // a byte. X can have an index word or a number.
        let call = if word(-4) & !0o77 == 0o004700 { -4 } else { -2 };
        let moves = |w: u16| w & 0o070077 == 0o010016;
        let long = |w: u16| w >> 6 & 7 == 7 && w >> 9 & 7 >= 2 || w >> 9 & 7 >= 6;
        let (near, far) = (word(call - 2), word(call - 4));
        let one =
            near & !0o100000 == 0o005016 || moves(near) && !long(near) || moves(far) && long(far);
        let count = match removed {
            0 => u16::from(one),
            n => n.min(8) + 1,
        };
        (0..count)
            .map_while(|n| view.word(Space::D(mode), at.wrapping_add(2 * n)).ok())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use kb11_core_soft::{Bus, Cpu};

    use super::*;
    use crate::symbols::tests::file;

    struct Memory(Vec<u16>);

    impl Bus for Memory {
        fn read(&mut self, address: u32) -> Option<u16> {
            self.0.get(address as usize / 2).copied()
        }

        fn write(&mut self, address: u32, word: u16) -> Option<()> {
            *self.0.get_mut(address as usize / 2)? = word;
            Some(())
        }

        fn write_byte(&mut self, _: u32, _: u8) -> Option<()> {
            None
        }

        fn request(&self) -> u8 {
            0
        }

        fn acknowledge(&mut self, _: u8) -> u16 {
            0
        }

        fn reset(&mut self) {}
    }

    // The physical addresses of the code that is always there, and of the two overlays.
    const BASE: u32 = 0o200000;
    const OVERLAYS: [u32; 2] = [0o400000, 0o420000];
    // The data of the kernel.
    const OVA: u16 = 0o100;

    /// A kernel with separate spaces: its code is at BASE, and overlay 2 is in page 1.
    fn kernel() -> (Cpu, Memory, Names) {
        let mut m = Memory(vec![0; 0o1_000_000 / 2]);
        let mut cpu = Cpu::new(0o1_000_000);
        cpu.set_page(0, ((BASE / 64) as u16, 0o77402));
        cpu.set_page(1, ((OVERLAYS[1] / 64) as u16, 0o77402));
        cpu.set_page(8, (0, 0o77406));
        // MMR3: the D space of the kernel, and 22 bits. Then MMR0.
        cpu.access(&mut m, 0o17_772_516, Some(0o24)).unwrap();
        cpu.access(&mut m, 0o17_777_572, Some(1)).unwrap();
        for (n, at) in OVERLAYS.iter().enumerate() {
            m.write(u32::from(OVA) + 2 * (n as u32 + 1), (at / 64) as u16);
        }
        let mut names = Names::default();
        let all = [
            ("start", 2, 0, 0),
            ("_main", 0o42, 0, 0o1000),
            ("_first", 0o42, 1, 0o2000),
            ("~first", 2, 1, 0o20000),
            ("_second", 0o42, 2, 0o2010),
            ("~second", 2, 2, 0o20000),
            ("ova", 0o43, 0, OVA),
        ];
        let mut bytes = file(0o431, 0, &[0o100, 0o100, 0o100], &all);
        // The code of 4 bytes in the file ends below the thunks: give it another size.
        bytes[2..4].copy_from_slice(&4u16.to_le_bytes());
        // The first word of overlay 1, behind the header and the text.
        bytes[48 + 4..][..2].copy_from_slice(&CSV.to_le_bytes());
        names.load(Mode::Kernel, "unix", &bytes).unwrap();
        (cpu, m, names)
    }

    fn view<'a>(cpu: &'a Cpu, memory: &'a dyn Fn(u32) -> Option<u16>) -> View<'a> {
        View { cpu, memory }
    }

    #[test]
    fn a_page_and_its_limits() {
        let (mut cpu, m, _) = kernel();
        cpu.set_page(9, (0o1000, 0o1402));
        cpu.set_page(10, (0o1000, 0o77416));
        let memory = |a: u32| m.0.get(a as usize / 2).copied();
        let v = view(&cpu, &memory);
        let d = |a| v.physical(Space::D(Mode::Kernel), a);
        assert_eq!(
            v.physical(Space::I(Mode::Kernel), 0o1234),
            Ok(BASE + 0o1234)
        );
        assert_eq!(d(0o1234), Ok(0o1234));
        assert_eq!(d(0o20377), Ok(0o100377));
        assert!(d(0o20400).unwrap_err().contains("past the end"));
        assert!(
            d(0o40000).unwrap_err().contains("past the end"),
            "it grows down"
        );
        assert!(d(0o60000).unwrap_err().contains("no page"));
        // The user has no D space of its own, and no pages.
        assert!(!v.separate(Mode::User));
        assert!(v.physical(Space::Physical, 0).is_ok());
        assert!(v.word_at(0o17_777_560).unwrap_err().contains("register"));
    }

    #[test]
    fn calls_through_overlays() {
        let (mut cpu, mut m, names) = kernel();
        // start calls main, which calls second in overlay 2, which calls first in overlay 1.
        let call = 0o004737;
        let mut code = |at: u32, words: &[u16]| {
            for (k, &w) in words.iter().enumerate() {
                m.write(at + 2 * k as u32, w);
            }
        };
        // JSR PC,@#main
        code(BASE + 0o100, &[call, 0o1000]);
        // MOV #7,(SP); JSR PC,@#second
        code(BASE + 0o1010, &[0o012716, 7, call, 0o2010]);
        // MOV R4,(SP); MOV R3,-(SP); JSR PC,@#first; TST (SP)+
        code(
            OVERLAYS[1] + 0o20,
            &[0o010416, 0o010346, call, 0o2000, 0o005726],
        );
        code(OVERLAYS[0], &[CSV, 0o3000]);
        // The frames: the old R5, the return address, the arguments, and the overlay below.
        let mut frame = |at: u32, overlay: u16, words: &[u16]| {
            m.write(at - 2, overlay);
            for (k, &w) in words.iter().enumerate() {
                m.write(at + 2 * k as u32, w);
            }
        };
        frame(0o1700, 0, &[0, 0o104]);
        frame(0o1600, 0, &[0o1700, 0o1020, 7]);
        frame(0o1500, 2, &[0o1600, 0o20030, 0o11, 0o12]);
        // The processor is in first, and overlay 1 is in the page.
        cpu.set_page(1, ((OVERLAYS[0] / 64) as u16, 0o77402));
        cpu.set_register(5, 0o1500);
        cpu.set_register(6, 0o1400);
        cpu.set_register(7, 0o20010);
        let memory = |a: u32| m.0.get(a as usize / 2).copied();
        let v = view(&cpu, &memory);
        let text = |calls: Vec<Call>| -> Vec<String> {
            let one = |c: &Call| {
                format!(
                    "{} {:?} {}",
                    names.text(c.place),
                    c.arguments,
                    c.place.overlay
                )
            };
            calls.iter().map(one).collect()
        };
        assert_eq!(
            text(names.calls(&v)),
            [
                "_first+10 [9, 10] 1",
                "_second+30 [7] 2",
                "_main+20 [] 0",
                "start+104 [] 0"
            ]
        );
        // The code of an overlay that is not in its page.
        let place = names.parse(&v, "second+20", Mode::Kernel, false).unwrap();
        assert_eq!((place.overlay, place.address), (2, 0o20020));
        // The start of a function of C is behind its call of csv.
        let first = names.parse(&v, "first", Mode::Kernel, false).unwrap();
        assert_eq!(names.text(names.after_csv(first)), "_first+4");
        assert_eq!(names.after_csv(place), place);
        let second = names.parse(&v, "second", Mode::Kernel, false).unwrap();
        assert_eq!(names.after_csv(second), second);
        // A call of an overlay goes to a thunk.
        let call = names.parse(&v, "main+14", Mode::Kernel, false).unwrap();
        assert_eq!(names.instruction(&v, call).unwrap().0, "JSR PC,@#_second");
        assert_eq!(
            names.instruction(&v, place).unwrap(),
            ("MOV R4,(SP)".into(), 2)
        );

        // Before csv, the function has no frame.
        cpu.set_register(7, 0o20000);
        cpu.set_register(6, 0o1502);
        cpu.set_register(5, 0o1600);
        cpu.set_page(1, ((OVERLAYS[0] / 64) as u16, 0o77402));
        let v = view(&cpu, &memory);
        assert_eq!(names.calls(&v).len(), 4, "{:?}", text(names.calls(&v)));
        assert_eq!(names.text(names.calls(&v)[0].place), "_first");
    }

    #[test]
    fn places() {
        let (cpu, m, names) = kernel();
        let memory = |a: u32| m.0.get(a as usize / 2).copied();
        let v = view(&cpu, &memory);
        let parse = |text: &str, data| {
            let p = names.parse(&v, text, Mode::Kernel, data)?;
            Ok::<_, String>(format!("{}:{:o} {}", p.space, p.address, p.overlay))
        };
        for (text, data, place) in [
            ("1000", false, "kernel-i:1000 0"),
            ("1000", true, "kernel-d:1000 0"),
            ("20000", false, "kernel-i:20000 2"),
            ("main+12", false, "kernel-i:1012 0"),
            ("main", true, "kernel-i:1000 0"),
            ("ova", false, "kernel-d:100 0"),
            ("first", false, "kernel-i:20000 1"),
            ("ud:0", false, "user-d:0 0"),
            ("user:0", true, "user-d:0 0"),
            ("s-i:10", true, "super-i:10 0"),
            ("p:17777560", true, "phys:17777560 0"),
        ] {
            assert_eq!(parse(text, data).as_deref(), Ok(place), "{text}");
        }
        for text in ["200000", "main+9", "nobody", "x:0", "p:main", "u:main", "8"] {
            assert!(parse(text, false).is_err(), "{text}");
        }
    }
}
