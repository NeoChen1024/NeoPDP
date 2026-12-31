//! The calls that wait, from the depth of the stack in each function and the chain of R5.

use crate::depth::{Depth, Frame};
use crate::names::{CSV, Names, Place};
use kb11_core_soft::view::{Mode, Space, View};

/// A function that waits for its call, or the one that runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub place: Place,
    /// The arguments of the function at `place`. Their number comes from the code of the caller.
    pub arguments: Vec<u16>,
    /// SP behind the return of this function, if its return address is known.
    pub after: Option<u16>,
    /// R5 in this function, if it is known.
    pub frame: Option<u16>,
    /// `place` is behind the call that it waits for.
    pub waits: bool,
    /// Calls between this one and the next one can be missing. If it is the last one, those before it are not known.
    pub missing: bool,
}

/// `RTS PC` is the last one of a function in assembly.
const RETURN: u16 = 0o000207;
/// The network of 2.11BSD in the supervisor mode calls a function of the kernel with this return address (`mch_KScall.s`).
const NETWORK: &str = "Kretu";
/// The end of the vectors.
const VECTORS: u16 = 0o1000;
/// No stack of a program has more calls, except after an error.
const MOST: usize = 100;

impl Names {
    /// The calls of the program in the mode of the PS, the last one first.
    ///
    /// The depth of the stack at an instruction gives the return address. If it is not known, or no call is before this
    /// address, R5 gives the next one: `csv` makes the frame of a function, in which R5 points to the old R5, with the return
    /// address and the arguments above it, and the number of the overlay below it.
    pub fn calls(&self, view: &View) -> Vec<Call> {
        let mode = view.mode();
        let first = self.of(mode).and_then(|s| s.overlays);
        let data = |at: u16| view.word(Space::D(mode), at).ok();
        let code = |overlay, address: u16| Place {
            space: Space::I(mode),
            overlay: if first.is_some_and(|first| address >= first) {
                overlay
            } else {
                0
            },
            address: address.into(),
        };
        // The place behind a call whose address is in the stack.
        let behind = |overlay, at: u16| {
            let place = code(overlay, data(at)?);
            let network = || self.text(place) == NETWORK;
            (at & 1 == 0 && (self.is_call(view, place) || network())).then_some(place)
        };
        let [_, _, _, _, _, frame, sp, pc] = view.cpu.registers();
        // The overlay that the program has at this call, with SP and R5.
        let mut overlay = first.map_or(0, |first| self.overlay(view, mode, first));
        let (mut sp, mut frame) = (Some(sp), Some(frame));
        let mut place = code(overlay, pc);
        let (mut calls, mut waits) = (Vec::new(), false);
        loop {
            let name = self.function(place);
            let known = self
                .frame(view, place)
                .or_else(|| self.without_names(view, place));
            let Frame { depth, linked } = known.unwrap_or_default();
            // An interrupt or a trap puts the PS and the PC on the stack, and no instruction before this PC did a call. In
            // 2.11BSD, the handler of a device then uses `call`, which saves the overlay.
            let call = mode == Mode::Kernel && matches!(name, Some("call" | "call1"));
            let interrupt = call || mode == Mode::Kernel && self.handles(view, place);
            let below = |at: u16, n: u16| data(at.wrapping_sub(n));
            // The stack goes down, so the return address of the caller is above this one.
            let above = |&at: &u16| sp.is_none_or(|sp| at >= sp);
            let saved = |at| match depth.sp {
                Some(0..4) => Some(overlay),
                _ if call => below(at, 6),
                _ if linked => below(at, 4),
                _ => Some(overlay),
            };
            let places = [sp.zip(depth.sp), frame.zip(depth.r5)];
            let found = places.into_iter().flatten().find_map(|(from, distance)| {
                let at = Some(from.wrapping_add(distance)).filter(above)?;
                let overlay = saved(at).filter(|&n| n < 16)?;
                if interrupt {
                    return Some((at, 4, overlay, code(overlay, data(at)?)));
                }
                Some((at, 2, overlay, behind(overlay, at)?))
            });
            let mut this = Call {
                place,
                arguments: Vec::new(),
                after: None,
                frame,
                waits,
                missing: false,
            };
            let next = if let Some((at, size, overlay, caller)) = found {
                this.after = Some(at.wrapping_add(size));
                // `cret` and `csv` run for another function.
                this.missing = name.is_some_and(|n| linked && !n.starts_with('_'));
                let r5 = match depth.sp {
                    Some(0) => frame,
                    _ if linked => below(at, 2),
                    _ => frame.filter(|_| depth.kept),
                };
                Some((at, size, overlay, caller, r5))
            } else {
                // The labels in assembly without `_` are the start of a program, or the entry of a trap. But before a call from
                // the network, the kernel called the network.
                this.missing = name.is_none_or(|n| n.starts_with('_') || n == NETWORK);
                frame.and_then(|r5| {
                    let at = Some(r5.wrapping_add(2)).filter(above)?;
                    let overlay = below(at, 4)
                        .filter(|&n| n < 16 && first.is_some())
                        .unwrap_or(0);
                    let caller = behind(overlay, at)?;
                    this.missing = true;
                    Some((at, 2, overlay, caller, below(at, 2)))
                })
            };
            // An interrupt of another mode is the first call of this one, or the kernel waits for its network.
            let from = |at: u16| Mode::of(data(at.wrapping_add(2)).unwrap_or(0));
            this.missing |= next.is_some_and(|n| n.1 == 4 && from(n.0) == Mode::Super);
            let Some((at, size, before, caller, r5)) =
                next.filter(|n| n.1 != 4 || from(n.0) == mode)
            else {
                calls.push(this);
                return calls;
            };
            // The arguments are above a return address that is that of this function.
            if size == 2 && (this.after.is_some() && !this.missing || name.is_none()) {
                this.arguments = self.arguments(view, caller, at.wrapping_add(2));
            }
            calls.push(this);
            if calls.len() == MOST {
                return calls;
            }
            (place, overlay, frame) = (caller, before, r5);
            sp = Some(at.wrapping_add(size));
            waits = size == 2;
        }
    }

    /// The function at this place is that of a vector.
    fn handles(&self, view: &View, place: Place) -> bool {
        let start = self
            .of(Mode::Kernel)
            .and_then(|s| s.function(place.overlay, place.address as u16));
        let vector = |at| view.word(Space::D(Mode::Kernel), at).ok();
        start.is_some_and(|((_, start), _)| {
            start != 0 && { (4..VECTORS).step_by(4).any(|at| vector(at) == Some(start)) }
        })
    }

    /// The stack at the start and at the end of a function, if the program has no names.
    fn without_names(&self, view: &View, place: Place) -> Option<Frame> {
        let first = self.word(view, place).ok()?;
        let depth = Depth::from_sp((first == CSV || first == RETURN).then_some(0));
        Some(Frame {
            depth,
            linked: false,
        })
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

    /// The arguments that the caller put on the stack at `at`. After `csv`, the stack has a word for the last one, and the
    /// caller puts only the others before it. Behind the call, it removes what it put there.
    fn arguments(&self, view: &View, back: Place, at: u16) -> Vec<u16> {
        let Space::I(mode) = back.space else {
            return Vec::new();
        };
        let word = |k: i64| {
            let address = (i64::from(back.address) + k) as u32 & 0o177_777;
            self.word(view, Place { address, ..back }).unwrap_or(0)
        };
        // Without names, the caller is a function of C.
        let start = self
            .of(mode)
            .and_then(|s| s.function(back.overlay, back.address as u16));
        let first = |((overlay, start), _)| {
            let address = u32::from(start);
            self.word(
                view,
                Place {
                    overlay,
                    address,
                    ..back
                },
            ) == Ok(CSV)
        };
        let spare = start.is_none_or(first);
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
            n => n.min(8) + u16::from(spare),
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
        code(OVERLAYS[0], &[CSV, 0o3000, 0, 0, call, 0o20000]);
        // The other functions of C start in the same way.
        code(OVERLAYS[1], &[CSV, 0o3000]);
        code(BASE + 0o1000, &[CSV, 0o3000]);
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

        // Before csv, the function has no frame. Only a call from the same overlay does this instruction.
        m.write(0o1502, 0o20014);
        let memory = |a: u32| m.0.get(a as usize / 2).copied();
        cpu.set_register(7, 0o20000);
        cpu.set_register(6, 0o1502);
        cpu.set_register(5, 0o1600);
        cpu.set_page(1, ((OVERLAYS[0] / 64) as u16, 0o77402));
        let v = view(&cpu, &memory);
        assert_eq!(names.calls(&v).len(), 4, "{:?}", text(names.calls(&v)));
        assert_eq!(names.text(names.calls(&v)[0].place), "_first");
    }

    /// The calls with the code at an address, and a stack from 1400 on.
    fn calls_of(
        names: &[(&str, u8, u8, u16)],
        code: &[(u16, &[u16])],
        stack: &[u16],
        registers: [u16; 2],
    ) -> Vec<String> {
        let mut m = Memory(vec![0; 0o1_000_000 / 2]);
        for &(at, words) in code {
            for (at, &w) in (at..).step_by(2).zip(words) {
                m.write(at.into(), w);
            }
        }
        for (at, &w) in (0o1400..).step_by(2).zip(stack) {
            m.write(at, w);
        }
        let mut cpu = Cpu::new(0o1_000_000);
        cpu.set_register(6, 0o1400);
        cpu.set_register(5, registers[0]);
        cpu.set_register(7, registers[1]);
        let mut all = Names::default();
        let bytes = file(0o407, 0, &[], names);
        all.load(Mode::Kernel, "unix", &bytes).unwrap();
        let memory = |a: u32| m.0.get(a as usize / 2).copied();
        let calls = all.calls(&view(&cpu, &memory));
        let one = |c: &Call| {
            let after = c.after.map_or("-".into(), |a| format!("{a:o}"));
            let missing = if c.missing { " missing" } else { "" };
            format!("{} {:?} {after}{missing}", all.text(c.place), c.arguments)
        };
        calls.iter().map(one).collect()
    }

    // Below 1000 are the vectors.
    const NAMES: [(&str, u8, u8, u16); 5] = [
        ("start", 2, 0, 0o2000),
        ("_leaf", 0o42, 0, 0o2100),
        ("_middle", 0o42, 0, 0o2200),
        ("call", 2, 0, 0o2300),
        ("_odd", 0o42, 0, 0o2400),
    ];
    /// `JSR PC,@#N`
    const JSR: u16 = 0o004737;

    // _leaf: MOV R4,-(SP); SUB #4,SP; TST R0; BEQ .+6; CLR -(SP); TST (SP)+; ADD #4,SP; MOV (SP)+,R4; RTS PC
    const LEAF: &[u16] = &[
        0o010446, 0o162706, 4, 0o005700, 0o001402, 0o005046, 0o005726, 0o062706, 4, 0o012604,
        0o000207,
    ];
    // _middle: MOV R5,-(SP); MOV #1,-(SP); MOV #2,-(SP); JSR PC,@#_leaf; CMP (SP)+,(SP)+; MOV (SP)+,R5; RTS PC
    const MIDDLE: &[u16] = &[
        0o010546, 0o012746, 1, 0o012746, 2, JSR, 0o2100, 0o022626, 0o012605, 0o000207,
    ];
    // start: JSR PC,@#_middle; HALT
    const START: &[u16] = &[JSR, 0o2200, 0];

    #[test]
    fn functions_without_a_frame() {
        let code = [(0o2000, START), (0o2100, LEAF), (0o2200, MIDDLE)];
        // The return addresses are 2216 in _middle and 2004 in start. R5 has any value.
        let rest = [0o2216, 2, 1, 7, 0o2004];
        for (pc, pushed) in [
            (0o2100, 0),
            (0o2102, 1),
            (0o2106, 3),
            (0o2114, 4),
            (0o2116, 3),
            (0o2122, 1),
            (0o2124, 0),
        ] {
            let stack: Vec<u16> = std::iter::repeat_n(0, pushed).chain(rest).collect();
            let after = |n: usize| 0o1400 + 2 * (pushed + n);
            let name = |pc| match pc - 0o2100 {
                0 => "_leaf".into(),
                n => format!("_leaf+{n:o}"),
            };
            assert_eq!(
                calls_of(&NAMES, &code, &stack, [0o1402, pc]),
                [
                    format!("{} [2, 1] {:o}", name(pc), after(1)),
                    format!("_middle+16 [] {:o}", after(5)),
                    "start+4 [] -".into()
                ],
                "{pc:o}"
            );
        }
    }

    #[test]
    fn an_interrupt_of_a_function() {
        // The interrupt stops _leaf+6. `call` saves the PS, the overlay, R1, SP and the code, and calls `_odd`.
        // call: MOV @#177776,-(SP); MOV @#600,-(SP); MOV R1,-(SP); MFPD SP; MOV 6(SP),-(SP); JSR PC,(R0); TST (SP)+
        let call: &[u16] = &[
            0o013746, 0o177776, 0o013746, 0o600, 0o010146, 0o106506, 0o016646, 6, 0o004710,
            0o005726,
        ];
        let code = [
            (0o2000, START),
            (0o2100, LEAF),
            (0o2200, MIDDLE),
            (0o2300, call),
            (0o2400, &[0o000207]),
        ];
        // The code, SP, R1, the overlay, the PS, R0, the PC and the PS, then the stack of _leaf.
        let interrupted = |ps| {
            [
                0o2322, 0, 0, 0, 0, 0, 0, 0o2106, ps, 0, 0, 0, 0o2216, 2, 1, 7, 0o2004,
            ]
        };
        assert_eq!(
            calls_of(&NAMES, &code, &interrupted(0), [0, 0o2400]),
            [
                "_odd [0] 1402",
                "call+22 [] 1422",
                "_leaf+6 [2, 1] 1432",
                "_middle+16 [] 1442",
                "start+4 [] -"
            ]
        );
        // An interrupt of the user mode is the first call of the kernel.
        assert_eq!(
            calls_of(&NAMES, &code, &interrupted(0o140000), [0, 0o2400]),
            ["_odd [0] 1402", "call+22 [] 1422"]
        );
        // The function of a vector: the PC of the user mode is no return address, also if it looks like one.
        let code = [
            (4, &[0o2400][..]),
            (0o2000, START),
            (0o2100, LEAF),
            (0o2200, MIDDLE),
            (0o2400, &[0o000002]),
        ];
        assert_eq!(
            calls_of(&NAMES, &code, &[0o2216, 0o140000], [0, 0o2400]),
            ["_odd [] 1404"]
        );
        let stack = [0o2122, 0, 0, 0o2216, 2, 1, 7, 0o2004];
        assert_eq!(
            calls_of(&NAMES, &code, &stack, [0, 0o2400]),
            [
                "_odd [] 1404",
                "_leaf+22 [2, 1] 1410",
                "_middle+16 [] 1420",
                "start+4 [] -"
            ]
        );
    }

    #[test]
    fn a_depth_that_is_not_known() {
        // _odd: MOV R1,SP; TST R0; RTS PC. The frame at 1410 is that of a function which called _middle+16.
        let code = [
            (0o2000, START),
            (0o2200, MIDDLE),
            (0o2400, &[0o010106, 0o005700, 0o000207][..]),
        ];
        let stack = [0o2216, 0, 0, 0, 0, 0o2216, 2, 1, 7, 0o2004];
        assert_eq!(
            calls_of(&NAMES, &code, &stack, [0o1410, 0o2402]),
            ["_odd+2 [] - missing", "_middle+16 [] 1424", "start+4 [] -"]
        );
        // Without a frame, the calls before it are not known.
        assert_eq!(
            calls_of(&NAMES, &code, &stack, [0, 0o2402]),
            ["_odd+2 [] - missing"]
        );
        // MOV (SP)+,R0; MOV R2,-(SP); MOV R0,-(SP); RTS PC: R2 is where the return address was, and looks like one.
        let code = [
            (0o2000, START),
            (0o2200, MIDDLE),
            (0o2400, &[0o012600, 0o010246, 0o010046, 0o000207][..]),
        ];
        for (pc, stack) in [
            (0o2404, &[0o2216, 0o2004][..]),
            (0o2406, &[0o2216, 0o2216, 0o2004]),
        ] {
            assert_eq!(
                calls_of(&NAMES, &code, stack, [0, pc])[1..],
                [""; 0],
                "{pc:o}"
            );
        }
        // A depth is not enough: the word there is no return address.
        assert_eq!(
            calls_of(&NAMES, &code, &[0o2204], [0, 0o2400]),
            ["_odd [] - missing"]
        );
    }

    #[test]
    fn a_table_of_a_switch() {
        // _odd: CLR -(SP); JMP @3000(R0); the cases 2410: TST (SP)+; RTS PC, and 2414: CLR -(SP); 2416: CMP (SP)+,(SP)+; RTS PC
        let odd: &[u16] = &[
            0o005046, 0o000170, 0o3000, 0, 0o005726, 0o000207, 0o005046, 0o022626, 0o000207,
        ];
        let code = [
            (0o2000, &[JSR, 0o2400, 0][..]),
            (0o2400, odd),
            (0o3000, &[0o2410, 0o2414, 0o2100, 0o2410]),
        ];
        for (pc, stack) in [
            (0o2410, [0, 0o2004, 0]),
            (0o2416, [0, 0, 0o2004]),
            (0o2420, [0o2004, 0, 0]),
        ] {
            let calls = calls_of(&NAMES, &code, &stack, [0, pc]);
            assert_eq!(calls.len(), 2, "{pc:o}: {calls:?}");
            assert_eq!(calls[1], "start+4 [] -");
        }
    }

    #[test]
    fn overlays_of_a_program() {
        // start calls first in overlay 1, which calls own, a function there without a frame. This one calls base, which calls
        // second in overlay 2. Only overlay 2 is in the memory.
        let names = [
            ("start", 2, 0, 0),
            ("_base", 0o42, 0, 0o100),
            ("_first", 0o42, 1, 0o2000),
            ("~first", 2, 1, 0o20000),
            ("~own", 2, 1, 0o20040),
            ("_second", 0o42, 2, 0o2010),
            ("~second", 2, 2, 0o20000),
            ("__ovno", 0o43, 0, 0o1200),
        ];
        let mut bytes = file(0o431, 0, &[0o100, 0o100, 0o100], &names);
        // JSR R5,csv; JSR PC,@#own, and MOV R4,-(SP); JSR PC,@#base. Overlay 1 is behind the header and 4 bytes of text.
        for (at, words) in [
            (0, [CSV, 0, JSR, 0o20040]),
            (0o40, [0o010446, JSR, 0o100, 0]),
        ] {
            for (n, w) in words.iter().enumerate() {
                bytes[52 + at + 2 * n..][..2].copy_from_slice(&w.to_le_bytes());
            }
        }
        let mut all = Names::default();
        all.load(Mode::User, "program", &bytes).unwrap();
        let mut m = Memory(vec![0; 0o200_000 / 2]);
        let frame = |overlay, r5| [0, 0, 0, 0, overlay, r5];
        let stack = [
            &frame(1, 0o1440)[..],
            &[0o104, 0o20046, 0, 0o20010],
            &frame(0, 0),
            &[4],
        ];
        for (at, words) in [
            (0, &[JSR, 0o2000][..]),
            (0o100, &[JSR, 0o2010]),
            (0o1200, &[2]),
            (0o1400, &stack.concat()),
            (0o20000, &[CSV, 0]),
        ] {
            for (at, &w) in (at..).step_by(2).zip(words) {
                m.write(at, w);
            }
        }
        let mut cpu = Cpu::new(0o200_000);
        cpu.access(&mut m, 0o17_777_776, Some(0o170_000)).unwrap();
        for (r, value) in [(5, 0o1412), (6, 0o1400), (7, 0o20004)] {
            cpu.set_register(r, value);
        }
        let memory = |a: u32| m.0.get(a as usize / 2).copied();
        let calls = all.calls(&view(&cpu, &memory));
        let text: Vec<_> = calls
            .iter()
            .map(|c| (all.text(c.place), c.place.overlay, c.missing))
            .collect();
        let expected = [
            ("_second+4", 2),
            ("_base+4", 0),
            ("_own+6", 1),
            ("_first+10", 1),
            ("start+4", 0),
        ];
        assert_eq!(
            text,
            expected.map(|(name, overlay)| (name.into(), overlay, false))
        );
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
