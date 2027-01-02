//! Random programs. They have loops, calls and stores near the loads, so that the
//! instructions depend on each other. A program that goes wrong comes back through a trap.

/// xorshift64.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        // splitmix64: near seeds give different numbers.
        let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        Self((z ^ z >> 31) | 1)
    }

    pub fn number(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: u64) -> u64 {
        (self.number() >> 8) % n
    }

    pub fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize]
    }
}

/// The first address of the code. In the second place, it is in two pages.
const CODE: [u16; 2] = [0o2000, 0o17400];
const CODE_BYTES: u16 = 0o4000;
/// The program is below this address.
pub const PROGRAM: u16 = 0o40000;
/// The handlers of the vectors.
const HANDLERS: u16 = 0o1000;
pub const STACK: u16 = 0o7600;
const DATA: u16 = 0o10000;
const DATA_BYTES: u64 = 0o1000;
/// The floating point numbers, of 8 bytes each.
const NUMBERS: u16 = 0o12000;
const NUMBERS_COUNT: u64 = 64;

/// Routines of two instructions for `numbers`. They have the same place in the small caches.
const ROUTINES: u16 = 0o14000;
const ROUTINES_COUNT: u16 = 6;
const ROUTINE_BYTES: u16 = 128;

/// The bases of the pages 0 and 1 of the program, for [`COPIES`] copies of it: the first ones are
/// those of page 0.
pub const BASES: u16 = 0o11700;
pub const COPIES: u16 = 4;

/// What a program has in large numbers.
#[derive(Clone, Copy)]
pub struct Mix {
    /// Instructions that the core does not have.
    pub other: bool,
    /// Writes into the code.
    pub code: bool,
    /// Traps go to all modes.
    pub modes: bool,
    /// Accesses to the registers of the I/O page.
    pub registers: bool,
    /// Many stores one after the other.
    pub stores: bool,
    /// The floating point.
    pub floating: bool,
    /// What a system does with the PS and the memory management.
    pub system: bool,
    /// The pointers of `system` come from the memory, so that a store has its address late. Some
    /// addresses are relative to the PC.
    pub late: bool,
    /// Instructions that write the number in their last word, and writes to routines whose lines go
    /// away from the small caches while the core has the old instructions.
    pub numbers: bool,
}

struct Writer<'a> {
    rng: &'a mut Random,
    first: u16,
    words: Vec<u16>,
    /// The addresses of the instructions.
    starts: Vec<u16>,
    /// The places of the branches and the jumps, whose targets come last.
    branches: Vec<usize>,
    jumps: Vec<usize>,
    /// The places of the distances for ADD x,PC, and the address after this instruction.
    distances: Vec<(usize, u16)>,
    mix: Mix,
}

impl Writer<'_> {
    fn pc(&self) -> u16 {
        self.first + 2 * self.words.len() as u16
    }

    fn data(&mut self) -> u16 {
        // Half of the addresses are in 32 bytes, so that the stores and loads meet.
        let bytes = if self.rng.one_in(2) { 32 } else { DATA_BYTES };
        DATA + (self.rng.below(bytes) as u16 & !1)
    }

    fn number(&mut self) -> u16 {
        match self.rng.below(6) {
            0 => self
                .rng
                .pick(&[0, 1, 2, 0o177777, 0o100000, 0o77777, 0o200, 0o177]),
            1 | 2 => self.data(),
            3 => self.rng.below(16) as u16,
            _ => self.rng.number() as u16,
        }
    }

    /// An operand of 6 bits, and its word in `extra`.
    fn operand(&mut self, extra: &mut Vec<u16>, first: u16, write: bool) -> u16 {
        let r = self.rng.below(6) as u16;
        match self.rng.below(16) {
            0..=4 => r,
            5 | 6 => 0o10 | r,
            7 | 8 => 0o20 | r,
            9 => 0o40 | r,
            10 | 11 => {
                extra.push(self.rng.below(40) as u16 & !1);
                0o60 | r
            }
            12 => {
                extra.push(self.data());
                0o37
            }
            13 => {
                // Relative: the address of the word is after the words before it.
                let after = first + 2 * extra.len() as u16 + 2;
                extra.push(self.data().wrapping_sub(after));
                if self.rng.one_in(8) { 0o77 } else { 0o67 }
            }
            14 => {
                let mode = self
                    .rng
                    .pick(&[0o30, 0o50, 0o70, 0o06, 0o16, 0o26, 0o46, 0o66]);
                if mode == 0o70 || mode == 0o66 {
                    extra.push(self.rng.below(16) as u16 & !1);
                }
                if mode & 7 == 6 { mode } else { mode | r }
            }
            _ if write && !self.mix.numbers => 0o10 | r,
            _ => {
                extra.push(self.number());
                0o27
            }
        }
    }

    /// The address of a register, and a word for it.
    fn register(&mut self) -> (u16, u16) {
        let any = self.rng.number() as u16;
        match self.rng.below(16) {
            // The PS.
            0..=4 => {
                let modes = [0, 0, 0o30000, 0o140000, 0o170000, 0o50000, 0o20000];
                let mode = if self.mix.modes {
                    self.rng.pick(&modes)
                } else {
                    0
                };
                (0o177776, any & 0o4357 | mode)
            }
            // The registers of the pages 2 to 6.
            5..=9 => {
                let first = self.rng.pick(&[0o172300, 0o172200, 0o177600]);
                let page = 2 * (2 + self.rng.below(5) as u16 + 8 * self.rng.below(2) as u16);
                if self.rng.one_in(2) {
                    let access = self.rng.pick(&[6, 6, 6, 2, 0, 5, 0o16]);
                    (first + page, any & 0o77400 | access)
                } else {
                    (first + 0o40 + page, any & 0o7777)
                }
            }
            // The device.
            10..=12 => (0o164000 + 2 * (any >> 4 & 0o17), any),
            // MMR3, MMR0 and the stack limit.
            13 => (0o172516, any & 0o27),
            14 => (0o177572, any & 1),
            _ => (0o177774, any & 0o3400),
        }
    }

    /// The operand of a floating point instruction.
    fn floating_operand(&mut self, extra: &mut Vec<u16>, write: bool) -> u16 {
        let number = if self.rng.one_in(8) {
            // The operand goes over the end of a page of 130 blocks.
            0o13100 - 2 * (1 + self.rng.below(3) as u16)
        } else {
            NUMBERS + 8 * self.rng.below(NUMBERS_COUNT) as u16
        };
        let r = self.rng.below(6) as u16;
        match self.rng.below(16) {
            0..=5 => r,
            6 => 6 + u16::from(self.rng.one_in(4)),
            7..=9 => {
                extra.push(number);
                0o37
            }
            10..=13 => {
                self.put(0o012700 | r, &[number]);
                let mode = self.rng.pick(&[0o10, 0o20, 0o20, 0o20, 0o40, 0o60]);
                if mode == 0o60 {
                    extra.push(self.rng.below(16) as u16 & !1);
                }
                mode | r
            }
            // Also through the stack.
            14 => self.rng.pick(&[0o46, 0o26, 0o16, 0o46]),
            _ => {
                let first = self.pc() + 2;
                self.operand(extra, first, write)
            }
        }
    }

    fn floating(&mut self) {
        let mut extra = Vec::new();
        let ac = (self.rng.below(4) as u16) << 6;
        let (op, write) = match self.rng.below(40) {
            0..=5 => (0o172400 | ac, false),
            6..=9 => (0o174000 | ac, true),
            10..=13 => (0o172000 | ac, false),
            14..=17 => (0o173000 | ac, false),
            18..=20 => (0o171000 | ac, false),
            21 => (0o174400 | ac, false),
            22 | 23 => (0o171400 | ac, false),
            24 | 25 => (0o173400 | ac, false),
            26 => (0o177400 | ac, false),
            27 => (0o176000 | ac, true),
            28 => (0o170400 + 0o100 * self.rng.below(4) as u16, true),
            29 => (0o175000 | ac, true),
            30 => (0o176400 | ac, false),
            31 => (0o177000 | ac, false),
            32 => (0o175400 | ac, true),
            33 => (0o170200, true),
            34 => {
                // The traps are not on in most programs.
                let traps = if self.rng.one_in(4) { 0o7400 } else { 0 };
                let bits = self.rng.number() as u16;
                self.put(0o170127, &[bits & (traps | 0o360)]);
                return;
            }
            35 | 36 => {
                let word = self
                    .rng
                    .pick(&[0o170001, 0o170002, 0o170011, 0o170011, 0o170012]);
                self.put(word, &[]);
                return;
            }
            // The flags of the last instruction, and a branch with them.
            37 | 38 => {
                self.put(0o170000, &[]);
                let word = self
                    .rng
                    .pick(&[0o001000, 0o001400, 0o100000, 0o102000, 0o002000]);
                self.branches.push(self.words.len());
                self.put(word, &[]);
                return;
            }
            // An instruction with a register of the processor and an exponent that is near.
            _ => {
                let exponent = self.rng.below(300) as u16;
                self.put(0o176427 | ac, &[exponent.wrapping_sub(150)]);
                return;
            }
        };
        // A new number in the accumulator: the results alone are soon all alike.
        if (0o171000..0o174000).contains(&op) && self.rng.one_in(2) {
            let number = NUMBERS + 8 * self.rng.below(NUMBERS_COUNT) as u16;
            self.put(0o172437 | ac, &[number]);
        }
        let d = self.floating_operand(&mut extra, write);
        self.put(op | d, &extra);
    }

    /// A word for the PS.
    fn status(&mut self) -> u16 {
        let mode = match self.mix.modes && self.rng.one_in(3) {
            true => self
                .rng
                .pick(&[0o10000, 0o30000, 0o140000, 0o170000, 0o4000]),
            false => 0,
        };
        self.rng.number() as u16 & 0o357 | mode
    }

    /// A write of the PS, of MMR0 or of a register of a page, and then an instruction that uses what
    /// the write can change.
    fn system(&mut self) {
        const PS: u16 = 0o177776;
        let r = self.rng.below(6) as u16;
        let page_registers = self.rng.pick(&[0o172300, 0o172300, 0o172200, 0o177600]);
        let space = 0o20 * self.rng.below(2) as u16;
        match self.rng.below(13) {
            0..=3 => {
                let w = self.status();
                match self.rng.below(9) {
                    // The address of the PS is relative to the PC.
                    0 | 1 if self.mix.late && self.rng.one_in(2) => {
                        let after = self.pc() + 6;
                        self.put(0o012767, &[w, PS.wrapping_sub(after)]);
                    }
                    0 | 1 => self.put(0o012737, &[w, PS]),
                    2 => self.put(0o112737, &[w, PS]),
                    3 => self.put(0o110037 | r << 6, &[PS]),
                    4 => self.put(0o052737, &[w, PS]),
                    5 => self.put(0o142737, &[w, PS]),
                    6 => self.put(0o105037, &[PS]),
                    7 => {
                        self.put(0o012746, &[w]);
                        self.put(0o012637, &[PS]);
                    }
                    _ => {
                        self.put(0o012700 | r, &[PS]);
                        let word = self.rng.pick(&[0o012710, 0o052710, 0o112710]);
                        self.put(word | r, &[w]);
                    }
                }
                // A MOV keeps C, and a DEC too.
                if self.rng.one_in(3) {
                    let word = self.rng.pick(&[0o010000, 0o005300]);
                    self.put(word | r, &[]);
                }
                match self.rng.below(6) {
                    // A branch over an INC.
                    0 | 1 => {
                        let code = self.rng.pick(&[
                            0o001001, 0o001401, 0o002001, 0o003001, 0o100001, 0o100401, 0o101001,
                            0o102001, 0o103001, 0o103401,
                        ]);
                        self.put(code, &[]);
                        self.put(0o005200 | r, &[]);
                    }
                    2 => {
                        let word = self.rng.pick(&[0o005500, 0o006100, 0o006700, 0o005600]);
                        self.put(word | r, &[]);
                    }
                    3 => {
                        let op = self.rng.pick(&[0o006506, 0o106506, 0o006606, 0o006500]);
                        self.put(op, &[]);
                    }
                    4 => self.put(0o013700 | r, &[PS]),
                    _ => {}
                }
            }
            // The code comes from another copy, or its page has new rights.
            4 | 5 => {
                let page = self.rng.below(2) as u16;
                let copy = self.rng.below(COPIES.into()) as u16;
                let base = BASES + 2 * (copy + COPIES * page);
                self.put(0o013737, &[base, page_registers + 0o40 + space + 2 * page]);
            }
            6 => {
                let page = self.rng.below(2) as u16;
                let word = self.rng.pick(&[0o77406, 0o77406, 0o54006, 0o77402]);
                self.put(0o012737, &[word, page_registers + space + 2 * page]);
            }
            7 | 8 => {
                let at = 0o177572 + 2 * self.rng.below(3) as u16;
                match self.rng.below(6) {
                    0 | 1 => self.put(0o013700 | r, &[at]),
                    2 => {
                        let after = self.pc() + 4;
                        self.put(0o016700 | r, &[at.wrapping_sub(after)]);
                    }
                    3 => {
                        let data = self.data();
                        self.put(0o013737, &[at, data]);
                    }
                    4 => self.put(0o023700 | r, &[at]),
                    _ => {
                        self.put(0o012700 | r, &[at]);
                        self.put(0o012001 | r << 6, &[]);
                    }
                }
            }
            9 => {
                let word = self.rng.pick(&[1, 1, 0o1001, 0o1001, 0o1001, 0, 0o401]);
                self.put(0o012737, &[word, 0o177572]);
            }
            // A pointer from a register of the device, about as many instructions as the core holds, an
            // access through the pointer, and again as many: the pointer is as old as it can be.
            12 => {
                const DEVICE: u16 = 0o164010;
                // The instructions go into the core in pairs. An ADD in the memory is not one of a pair,
                // so that all numbers of places come.
                let other = |w: &mut Self, n: u16| match w.rng.one_in(12) {
                    true => {
                        let (from, to) = (w.data(), w.data());
                        w.put(0o063737, &[from, to]);
                    }
                    false => w.put(0o005200 | ((r + 1 + n % 5) % 6), &[]),
                };
                self.put(0o012737, &[DEVICE + 2, DEVICE]);
                self.put(0o013700 | r, &[DEVICE]);
                for n in 0..26 + self.rng.below(8) as u16 {
                    other(self, n);
                }
                self.put(0o011000 | r << 6 | ((r + 1) % 6), &[]);
                for n in 0..34 {
                    other(self, n);
                }
            }
            // The registers of some pages through a pointer, and an access to one of the pages.
            _ => {
                let page = 2 + self.rng.below(4) as u16;
                let count = 1 + self.rng.below(2) as u16;
                let pointer = page_registers + 0o40 + space + 2 * page;
                if self.mix.late && self.rng.one_in(2) {
                    let cell = self.data();
                    self.put(0o012737, &[pointer, cell]);
                    self.put(0o013700 | r, &[cell]);
                } else {
                    self.put(0o012700 | r, &[pointer]);
                }
                for _ in 0..count {
                    let base = self.rng.below(0o1000) as u16;
                    self.put(0o012720 | r, &[base]);
                }
                let at = page << 13 | self.rng.below(32) as u16 & !1;
                let word = self.rng.pick(&[0o013701, 0o010137, 0o005237]);
                self.put(word, &[at]);
            }
        }
    }

    fn routine(&mut self) -> u16 {
        ROUTINES + ROUTINE_BYTES * self.rng.below(ROUTINES_COUNT.into()) as u16
    }

    /// A write to the first instruction of a routine, whose address comes late, and then calls of this
    /// routine and of others.
    fn routines(&mut self) {
        let changed = self.routine();
        self.put(0o012705, &[changed]);
        // MUL #1,R5 keeps the address, and takes some clocks.
        for _ in 0..self.rng.below(5) {
            self.put(0o070527, &[1]);
        }
        let word = self.rng.pick(&[0o005200, 0o005300, 0o005100]) | self.rng.below(5) as u16;
        self.put(0o012715, &[word]);
        for n in 0..1 + self.rng.below(5) {
            let called = if n == 0 { changed } else { self.routine() };
            self.put(0o004737, &[called]);
        }
    }

    /// ADD x,PC with a distance in a register, in the memory or behind a pointer.
    fn jump_to_a_sum(&mut self) {
        let r = self.rng.below(5) as u16;
        let at = self.words.len() + 1;
        let cell = self.data();
        match self.rng.below(5) {
            0 => {
                self.put(0o012700 | r, &[0]);
                self.put(0o060007 | r << 6, &[]);
            }
            1 => {
                self.put(0o012737, &[0, cell]);
                self.put(0o063707, &[cell]);
            }
            2 => {
                self.put(0o012737, &[0, cell]);
                self.put(0o012700 | r, &[cell]);
                let word = self.rng.pick(&[0o061007, 0o062007]);
                self.put(word | r << 6, &[]);
            }
            3 => {
                self.put(0o012737, &[0, cell]);
                self.put(0o012746, &[cell]);
                self.put(0o063607, &[]);
            }
            _ => {
                self.put(0o012746, &[0]);
                self.put(0o062607, &[]);
            }
        }
        self.distances.push((at, self.pc()));
    }

    fn put(&mut self, word: u16, extra: &[u16]) {
        self.starts.push(self.pc());
        self.words.push(word);
        self.words.extend(extra);
    }

    fn instruction(&mut self) {
        if self.mix.floating && !self.rng.one_in(3) {
            self.floating();
            return;
        }
        if self.mix.system && self.rng.one_in(4) {
            self.system();
            return;
        }
        if self.mix.numbers {
            match self.rng.below(24) {
                0 | 1 => return self.routines(),
                2 | 3 => return self.jump_to_a_sum(),
                _ => (),
            }
        }
        let mut extra = Vec::new();
        let first = self.pc() + 2;
        let r = self.rng.below(6) as u16;
        match self.rng.below(if self.mix.registers { 54 } else { 48 }) {
            0..=13 => {
                let op = self
                    .rng
                    .pick(&[1, 1, 1, 2, 2, 3, 4, 5, 6, 6, 9, 9, 10, 11, 12, 13, 14, 14]);
                let writes = !matches!(op & 7, 2 | 3);
                let s = self.operand(&mut extra, first, false);
                let d = self.operand(&mut extra, first, writes);
                self.put(op << 12 | s << 6 | d, &extra);
            }
            14..=20 => {
                let op = self.rng.pick(&[
                    0o0050, 0o0051, 0o0052, 0o0053, 0o0054, 0o0055, 0o0056, 0o0057, 0o0060, 0o0061,
                    0o0062, 0o0063, 0o1050, 0o1051, 0o1052, 0o1053, 0o1054, 0o1055, 0o1056, 0o1057,
                    0o1060, 0o1061, 0o1062, 0o1063, 0o0003, 0o0067, 0o0740, 0o0052, 0o0053, 0o0057,
                ]);
                let op = if op == 0o0740 { op | r } else { op };
                let d = self.operand(&mut extra, first, !matches!(op, 0o0057 | 0o1057));
                self.put(op << 6 | d, &extra);
            }
            // A pointer into the data.
            21..=25 => {
                let word = 0o012700 | r;
                let data = self.data();
                self.put(word, &[data]);
            }
            26..=32 => {
                let code = self.rng.pick(&[
                    0o000400, 0o001000, 0o001400, 0o002000, 0o002400, 0o003000, 0o003400, 0o100000,
                    0o100400, 0o101000, 0o101400, 0o102000, 0o102400, 0o103000, 0o103400,
                ]);
                self.branches.push(self.words.len());
                self.put(code, &[]);
            }
            // A loop with few passes.
            33 => {
                let count = 1 + self.rng.below(12) as u16;
                self.put(0o012700 | r, &[count]);
                let top = self.pc();
                for _ in 0..1 + self.rng.below(5) {
                    self.instruction();
                }
                let back = (self.pc() + 2 - top) / 2;
                if back < 64 {
                    self.put(0o077000 | r << 6 | back, &[]);
                }
            }
            34 | 35 => {
                let word = self
                    .rng
                    .pick(&[0o000137, 0o004737, 0o004537, 0o004767, 0o000167]);
                self.jumps.push(self.words.len());
                self.put(word, &[0]);
            }
            36 => {
                let word = self
                    .rng
                    .pick(&[0o000207, 0o000207, 0o000205, 0o000110, 0o004710]);
                let word = if word & 0o70 == 0o10 { word | r } else { word };
                self.put(word, &[]);
            }
            37 => {
                let word = 0o000240 + self.rng.below(32) as u16;
                self.put(word, &[]);
            }
            // The same with a pointer from the memory. So the store has its address late, and
            // the core can already have the instruction, which is often one of the next ones.
            // An INC makes another instruction in each pass of a loop.
            38 if self.mix.code && self.mix.stores && self.rng.one_in(2) => {
                let cell = self.data();
                let at = if self.rng.one_in(4) {
                    self.first + self.rng.below(CODE_BYTES.into()) as u16
                } else {
                    self.pc() + 12 + self.rng.below(40) as u16
                };
                self.put(0o012737, &[at & !1, cell]);
                let after = self.pc() + 4;
                self.put(0o005277, &[cell.wrapping_sub(after)]);
            }
            38 if self.mix.code => {
                // A NOP or an INC into the code.
                let word = self.rng.pick(&[0o000240, 0o005200, 0o005301]);
                let at = (self.first + self.rng.below(CODE_BYTES.into()) as u16) & !1;
                self.put(0o012737, &[word, at]);
            }
            39 if self.mix.other => {
                let word = self
                    .rng
                    .pick(&[0o007000, 0o000100, 0o075000, 0o170000, 0o000005]);
                self.put(word, &[]);
            }
            // A division near the limits of its result.
            40 => {
                let divisor = self.number() as i16;
                let minus = divisor.wrapping_neg();
                let near = [0, -1, divisor, divisor / 2, minus, -(divisor / 2), 1];
                let high = self.rng.pick(&near).wrapping_sub(self.rng.below(2) as i16);
                let low = self.number();
                self.put(0o012700 | r, &[high as u16]);
                self.put(0o012700 | r | 1, &[low]);
                self.put(0o071027 | r << 6, &[divisor as u16]);
            }
            // The index word is also the number.
            41 if self.rng.one_in(3) => {
                let at = self.data();
                let word = self.rng.pick(&[0o031737, 0o021737, 0o051737]);
                self.put(word, &[at]);
            }
            41 | 42 => {
                let op = self.rng.pick(&[0o070, 0o071, 0o072, 0o073, 0o073]);
                let d = self.operand(&mut extra, first, false);
                self.put(op << 9 | r << 6 | d, &extra);
            }
            43 | 44 => {
                let op = self.rng.pick(&[0o0065, 0o0066, 0o1065, 0o1066]);
                let d = self.operand(&mut extra, first, true);
                self.put(op << 6 | d, &extra);
            }
            45 => {
                let word = self.rng.pick(&[
                    0o104400, 0o104000, 0o000004, 0o000003, 0o000230, 0o000235, 0o000237,
                ]);
                self.put(word, &[]);
            }
            48.. => {
                let (address, word) = self.register();
                let op = self.rng.pick(&[
                    0o010037, 0o010037, 0o012737, 0o012737, 0o013700, 0o013700, 0o013746, 0o110037,
                    0o113700, 0o052737, 0o042737, 0o005237, 0o005737, 0o105037, 0o023700, 0o163700,
                ]);
                let op = match op & 0o77 {
                    0 => op | r,
                    _ if op & 0o7700 == 0 && op >> 12 & 7 != 0 => op | r << 6,
                    _ => op,
                };
                let odd = u16::from(op & 0o100000 != 0 && op >> 12 & 7 != 6 && self.rng.one_in(2));
                if op & 0o7777 == 0o2737 {
                    self.put(op, &[word, address]);
                } else {
                    self.put(op, &[address | odd]);
                }
            }
            // A new PS and a new PC, and then a return.
            46 => {
                let mut ps = self.rng.number() as u16 & 0o4357;
                if self.mix.modes {
                    ps |= self
                        .rng
                        .pick(&[0, 0o30000, 0o40000, 0o150000, 0o170000, 0o170000]);
                    ps |= self.rng.pick(&[0, 0, 0, 0, 0, 0, 0o20, 0o100000]);
                }
                self.put(0o012746, &[ps]);
                self.jumps.push(self.words.len());
                self.put(0o012746, &[0]);
                let word = self.rng.pick(&[0o000002, 0o000006]);
                self.put(word, &[]);
            }
            // Stores one after the other, more than the core has room for, as at the start of a
            // function.
            47 if self.mix.stores => {
                let count = 4 + self.rng.below(24) as u16;
                for _ in 0..count {
                    let r = self.rng.below(6) as u16;
                    self.put(0o010046 | r << 6, &[]);
                }
                self.put(0o062706, &[2 * count]);
            }
            _ => {
                // The PC as an operand, or a register that is not even.
                let word = self
                    .rng
                    .pick(&[0o010700, 0o005200, 0o060700, 0o020700, 0o112000]);
                self.put(word | r, &[]);
            }
        }
    }
}

/// A number in the format of the memory. Most numbers have near exponents, so that a sum needs all
/// steps.
fn floating_number(rng: &mut Random) -> u64 {
    let exponent = match rng.below(16) {
        0 => 0,
        1 => 1 + rng.below(3),
        2 => 253 + rng.below(3),
        3 => rng.below(256),
        4..=6 => 129 + rng.below(34),
        7 | 8 => 100 + rng.below(80),
        // The precisions of 24 and 56 bits below the others.
        9 | 10 => rng.pick(&[128 - 25, 128 - 57]) - 2 + rng.below(6),
        _ => 126 + rng.below(6),
    };
    const ONES: u64 = (1 << 55) - 1;
    let any = rng.number() & ONES;
    let fraction = match rng.below(8) {
        0 => 0,
        1 => ONES,
        2 => ONES << 32 & ONES,
        3 => 1 << rng.below(55),
        4 => ONES ^ 1 << rng.below(55),
        5 => any & !0xffff_ffff,
        _ => any,
    };
    (rng.number() & 1) << 63 | exponent << 55 | fraction
}

/// The address of the first instruction, and the first words of the memory.
pub fn memory(rng: &mut Random, mix: Mix, words: usize) -> (u16, Vec<u16>) {
    let mut memory = vec![0; words];
    let mut put = |at: u16, word: u16| memory[usize::from(at / 2)] = word;
    let code = rng.pick(&CODE);
    let mut w = Writer {
        rng,
        first: code,
        words: Vec::new(),
        starts: Vec::new(),
        branches: Vec::new(),
        jumps: Vec::new(),
        distances: Vec::new(),
        mix,
    };
    // Some programs are short loops, and others leave the lines of the cache.
    let end = code + w.rng.pick(&[40, 200, 1000, CODE_BYTES - 80]);
    while w.pc() < end {
        w.instruction();
    }
    w.jumps.push(w.words.len());
    w.put(0o000137, &[0]);
    let Writer {
        mut words,
        starts,
        branches,
        jumps,
        distances,
        rng,
        ..
    } = w;
    for at in branches {
        let pc = code + 2 * at as u16 + 2;
        let near: Vec<u16> = starts
            .iter()
            .copied()
            .filter(|&s| (-128..=127).contains(&((i32::from(s) - i32::from(pc)) / 2)))
            .collect();
        let target = rng.pick(&near);
        words[at] |= (target.wrapping_sub(pc) / 2) & 0o377;
    }
    for at in jumps {
        let target = rng.pick(&starts);
        let relative = words[at] & 0o77 == 0o67;
        let pc = code + 2 * at as u16 + 4;
        words[at + 1] = if relative {
            target.wrapping_sub(pc)
        } else {
            target
        };
    }
    for (at, after) in distances {
        words[at] = rng.pick(&starts).wrapping_sub(after);
    }
    for (k, &word) in words.iter().enumerate() {
        put(code + 2 * k as u16, word);
    }
    // Each vector has a handler that makes a new stack and goes on in the program.
    for vector in 0..64 {
        let handler = HANDLERS + 8 * vector;
        put(4 * vector, handler);
        let mut ps = if rng.one_in(4) { 0o4000 } else { 0 };
        if mix.modes {
            ps |= rng.pick(&[0, 0, 0o40000, 0o140000, 0o170000, 0o144000]);
        }
        put(4 * vector + 2, ps);
        let code = [0o012706, STACK, 0o000137, rng.pick(&starts)];
        for (k, word) in code.into_iter().enumerate() {
            put(handler + 2 * k as u16, word);
        }
    }
    for k in 0..DATA_BYTES as u16 / 2 {
        let word = match rng.below(4) {
            0 => (DATA + rng.below(DATA_BYTES) as u16) & !1,
            1 => rng.pick(&starts),
            _ => rng.number() as u16,
        };
        put(DATA + 2 * k, word);
    }
    for k in 0..if mix.numbers { ROUTINES_COUNT } else { 0 } {
        put(ROUTINES + ROUTINE_BYTES * k, 0o005200 | (k % 5));
        put(ROUTINES + ROUTINE_BYTES * k + 2, 0o000207);
    }
    for k in 0..if mix.floating {
        NUMBERS_COUNT as u16
    } else {
        0
    } {
        let number = floating_number(rng);
        for n in 0..4 {
            put(NUMBERS + 8 * k + 2 * n, (number >> (48 - 16 * n)) as u16);
        }
    }
    (code, memory)
}
