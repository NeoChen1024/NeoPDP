//! An instruction of the program as a pipeline sees it: its parts, with the results that
//! they need and give.

use kb11_core_soft::IO_PAGE;
use kb11_core_soft::instructions::{Op, decode};

/// A result: a register, the flags or a value inside of an instruction.
pub type Name = u8;
pub const NONE: Name = Name::MAX;
pub const NAMES: usize = 32;
/// R0 to R5 of the two sets are 0 to 11, and the SP of each mode is 12 to 15.
const STACK: Name = 12;
/// MOV, BIT, BIC, BIS, INC and DEC do not change C, so it is a result of its own.
const NZV: Name = 16;
const C: Name = 17;
/// The floating point registers and their status, as one result.
const FLOAT: Name = 18;
/// The values inside of an instruction, which has four at most.
const VALUE: Name = 19;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Load,
    Store,
    /// The store of an instruction that also reads the place: it has the address.
    StoreBack,
    Alu,
}

/// The work of one unit.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub unit: Unit,
    /// The register of the address.
    pub base: Name,
    pub sources: [Name; 3],
    pub results: [Name; 3],
    /// The register that the calculation of the address changes: (Rn)+ or -(Rn).
    pub update: Name,
    /// The clocks of the ALU.
    pub latency: u64,
    /// The physical address.
    pub address: u32,
    /// A bit for each cache: the load misses.
    pub misses: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flow {
    #[default]
    Next,
    Condition,
    /// A jump whose target the instruction has.
    Jump,
    /// A jump through a register or the memory.
    Indirect,
    /// JSR with its link register.
    Call {
        link: usize,
        indirect: bool,
    },
    /// RTS with its link register.
    Return {
        link: usize,
    },
}

/// Why an instruction waits for all before it, and those after it wait for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alone {
    Interrupt,
    /// A trap, an abort, or an instruction of the kernel for them.
    Trap,
    /// An access to the PS or to a register of the memory management.
    Internal,
    /// An access to a register of a device.
    Device,
}

#[derive(Clone, Debug, Default)]
pub struct Insn {
    pub pc: u16,
    /// The physical address.
    pub address: u32,
    pub words: u16,
    pub parts: Vec<Part>,
    pub flow: Flow,
    /// A conditional branch goes backward.
    pub back: bool,
    pub next: u16,
    pub alone: Option<Alone>,
}

impl Insn {
    pub fn after(&self) -> u16 {
        self.pc.wrapping_add(2 * self.words)
    }

    pub fn taken(&self) -> bool {
        self.next != self.after()
    }

    pub fn count(&self, unit: Unit) -> usize {
        self.parts.iter().filter(|p| p.unit == unit).count()
    }

    pub fn stores(&self) -> usize {
        self.count(Unit::Store) + self.count(Unit::StoreBack)
    }

    pub fn updates(&self) -> usize {
        self.parts.iter().filter(|p| p.update != NONE).count()
    }

    /// The places in the pipeline, if one place has a load, an operation and a store.
    pub fn places(&self) -> usize {
        self.count(Unit::Load).max(self.stores()).max(1)
    }
}

/// An access to the bus.
#[derive(Clone, Copy, Debug)]
pub struct Access {
    pub address: u32,
    pub write: bool,
}

enum Operand {
    Register(Name),
    Immediate,
    Memory { base: Name, update: Name },
}

/// Divides an instruction into its parts. `accesses` are those of the instruction, in
/// their order.
pub struct Divider<'a> {
    ps: u16,
    accesses: std::slice::Iter<'a, Access>,
    insn: &'a mut Insn,
    values: Name,
    /// An access that the instruction does was not on the bus, or it was of another kind.
    missing: bool,
}

impl<'a> Divider<'a> {
    /// `insn` has the PC and the next PC.
    pub fn divide(insn: &'a mut Insn, ps: u16, word: u16, accesses: &'a [Access]) {
        insn.parts.clear();
        insn.words = 1;
        insn.flow = Flow::Next;
        insn.back = word & 0o200 != 0 || word >> 9 == 0o077;
        insn.alone = None;
        let mut d = Self {
            ps,
            accesses: accesses.iter(),
            insn,
            values: 0,
            missing: false,
        };
        let op = decode(word);
        let known = d.instruction(op, word);
        let rest = d.accesses.len() != 0;
        let missing = d.missing;
        d.insn.alone = if accesses.iter().any(|a| a.address >= IO_PAGE) {
            Some(Alone::Device)
        } else if !known || rest {
            Some(Alone::Trap)
        } else if missing {
            Some(Alone::Internal)
        } else {
            None
        };
    }

    // ---- Names and accesses ------------------------------------------------------------

    fn register(&self, n: u16) -> Name {
        match n & 7 {
            6 => STACK + (self.ps >> 14) as Name,
            7 => NONE,
            n if self.ps & 0o4000 != 0 => n as Name + 6,
            n => n as Name,
        }
    }

    fn value(&mut self) -> Name {
        self.values += 1;
        VALUE + self.values - 1
    }

    fn access(&mut self, write: bool) -> u32 {
        match self.accesses.next() {
            Some(a) if a.write == write => a.address,
            _ => {
                self.missing = true;
                0
            }
        }
    }

    /// The next word of the instruction.
    fn word(&mut self) {
        self.access(false);
        self.insn.words += 1;
    }

    // ---- Parts -------------------------------------------------------------------------

    fn part(&mut self, unit: Unit, base: Name, sources: [Name; 3], results: [Name; 3]) {
        self.insn.parts.push(Part {
            unit,
            base,
            sources,
            results,
            update: NONE,
            latency: 1,
            address: 0,
            misses: 0,
        });
    }

    fn alu(&mut self, latency: u64, sources: [Name; 3], results: [Name; 3]) {
        self.part(Unit::Alu, NONE, sources, results);
        self.insn.parts.last_mut().unwrap().latency = latency;
    }

    fn load(&mut self, base: Name, update: Name, results: [Name; 3]) {
        let address = self.access(false);
        self.part(Unit::Load, base, [NONE; 3], results);
        let part = self.insn.parts.last_mut().unwrap();
        (part.update, part.address) = (update, address);
    }

    fn store(&mut self, unit: Unit, base: Name, update: Name, source: Name, results: [Name; 3]) {
        let address = self.access(true);
        self.part(unit, base, [source, NONE, NONE], results);
        let part = self.insn.parts.last_mut().unwrap();
        (part.update, part.address) = (update, address);
    }

    // ---- Operands ----------------------------------------------------------------------

    fn operand(&mut self, spec: u16) -> Operand {
        let r = self.register(spec);
        let (mode, pc) = (spec >> 3 & 7, spec & 7 == 7);
        match mode {
            0 if pc => Operand::Immediate,
            0 => Operand::Register(r),
            2 if pc => {
                self.word();
                Operand::Immediate
            }
            3 if pc => {
                self.word();
                Operand::Memory {
                    base: NONE,
                    update: NONE,
                }
            }
            1 => Operand::Memory {
                base: r,
                update: NONE,
            },
            2 | 4 => Operand::Memory { base: r, update: r },
            6 => {
                self.word();
                Operand::Memory {
                    base: r,
                    update: NONE,
                }
            }
            _ => {
                let update = if mode == 7 {
                    self.word();
                    NONE
                } else {
                    r
                };
                let value = self.value();
                self.load(r, update, [value, NONE, NONE]);
                Operand::Memory {
                    base: value,
                    update: NONE,
                }
            }
        }
    }

    fn read(&mut self, operand: &Operand) -> Name {
        match *operand {
            Operand::Register(r) => r,
            Operand::Immediate => NONE,
            Operand::Memory { base, update } => {
                let value = self.value();
                self.load(base, update, [value, NONE, NONE]);
                value
            }
        }
    }

    fn source(&mut self, spec: u16) -> Name {
        let operand = self.operand(spec);
        self.read(&operand)
    }

    /// Writes `source` and the flags. `c` is also a result, or NONE.
    fn put(&mut self, spec: u16, source: Name, c: Name) {
        match self.operand(spec) {
            Operand::Register(r) => self.alu(1, [source, NONE, NONE], [r, NZV, c]),
            Operand::Immediate => self.jump(source),
            Operand::Memory { base, update } => {
                self.store(Unit::Store, base, update, source, [NZV, c, NONE]);
            }
        }
    }

    /// Writes a result that needs the old value.
    fn change(&mut self, spec: u16, sources: [Name; 2], c: Name) {
        let [a, b] = sources;
        match self.operand(spec) {
            Operand::Register(r) => self.alu(1, [r, a, b], [r, NZV, c]),
            Operand::Immediate => self.jump(a),
            Operand::Memory { base, update } => {
                let (old, new) = (self.value(), self.value());
                self.load(base, update, [old, NONE, NONE]);
                self.alu(1, [old, a, b], [new, NZV, c]);
                self.store(Unit::StoreBack, NONE, NONE, new, [NONE; 3]);
            }
        }
    }

    /// The register that has the target of a JMP or a JSR.
    fn target(&mut self, spec: u16) -> Name {
        match self.operand(spec) {
            Operand::Memory { base, update } => {
                if update != NONE {
                    self.alu(1, [base, NONE, NONE], [update, NONE, NONE]);
                }
                base
            }
            _ => {
                self.missing = true;
                NONE
            }
        }
    }

    fn jump(&mut self, target: Name) {
        self.alu(1, [target, NONE, NONE], [NONE; 3]);
        self.insn.flow = Flow::Indirect;
    }

    // ---- The instructions --------------------------------------------------------------

    /// Returns false for an instruction that always waits for all before it.
    fn instruction(&mut self, op: Op, word: u16) -> bool {
        let sp = self.register(6);
        let source = word >> 6;
        let indirect = !matches!(word & 0o77, 0o67 | 0o37);
        match op {
            Op::Mov | Op::Movb => match (self.operand(source), word >> 3 & 7) {
                (Operand::Memory { base, update }, 0) if word & 7 != 7 => {
                    let r = self.register(word);
                    self.load(base, update, [r, NZV, NONE]);
                }
                (operand, _) => {
                    let value = self.read(&operand);
                    self.put(word, value, NONE);
                }
            },
            Op::Cmp | Op::Cmpb | Op::Bit | Op::Bitb => {
                let a = self.source(source);
                let b = self.source(word);
                let c = if matches!(op, Op::Cmp | Op::Cmpb) {
                    C
                } else {
                    NONE
                };
                self.alu(1, [a, b, NONE], [NZV, c, NONE]);
            }
            Op::Bic | Op::Bicb | Op::Bis | Op::Bisb => {
                let a = self.source(source);
                self.change(word, [a, NONE], NONE);
            }
            Op::Add | Op::Sub => {
                let a = self.source(source);
                self.change(word, [a, NONE], C);
            }
            Op::Xor => {
                let r = self.register(source);
                self.change(word, [r, NONE], NONE);
            }
            Op::Clr | Op::Clrb => self.clear(word),
            Op::Tst | Op::Tstb => match self.operand(word) {
                Operand::Memory { base, update } => self.load(base, update, [NZV, C, NONE]),
                Operand::Register(r) => self.alu(1, [r, NONE, NONE], [NZV, C, NONE]),
                Operand::Immediate => self.alu(1, [NONE; 3], [NZV, C, NONE]),
            },
            Op::Inc | Op::Incb | Op::Dec | Op::Decb => self.change(word, [NONE; 2], NONE),
            Op::Com
            | Op::Comb
            | Op::Neg
            | Op::Negb
            | Op::Swab
            | Op::Asr
            | Op::Asrb
            | Op::Asl
            | Op::Aslb => self.change(word, [NONE; 2], C),
            Op::Adc | Op::Adcb | Op::Sbc | Op::Sbcb | Op::Ror | Op::Rorb | Op::Rol | Op::Rolb => {
                self.change(word, [C, NONE], C);
            }
            Op::Sxt => self.put(word, NZV, NONE),
            Op::Mul | Op::Div | Op::Ash | Op::Ashc => {
                let value = self.source(word);
                let (r, odd) = (self.register(source), self.register(source | 1));
                let (latency, low) = match op {
                    Op::Mul => (3, NONE),
                    Op::Div => (18, odd),
                    Op::Ash => (1, NONE),
                    _ => (2, odd),
                };
                let second = if op == Op::Ash { NONE } else { odd };
                // The flags are those of the first result.
                self.alu(latency, [value, r, low], [r, second, NZV]);
            }
            Op::Br => {
                self.alu(1, [NONE; 3], [NONE; 3]);
                self.insn.flow = Flow::Jump;
            }
            Op::Bne
            | Op::Beq
            | Op::Bge
            | Op::Blt
            | Op::Bgt
            | Op::Ble
            | Op::Bpl
            | Op::Bmi
            | Op::Bvc
            | Op::Bvs => self.branch([NZV, NONE], NONE),
            Op::Bhi | Op::Blos => self.branch([NZV, C], NONE),
            Op::Bcc | Op::Bcs => self.branch([C, NONE], NONE),
            Op::Sob => {
                let r = self.register(source);
                self.branch([r, NONE], r);
            }
            Op::Jmp => {
                let target = self.target(word);
                self.jump(target);
                if !indirect {
                    self.insn.flow = Flow::Jump;
                }
            }
            Op::Jsr => {
                let target = self.target(word);
                let link = self.register(source);
                self.store(Unit::Store, sp, sp, link, [NONE; 3]);
                // The link register gets the PC, which the instruction has.
                self.alu(1, [target, NONE, NONE], [link, NONE, NONE]);
                self.insn.flow = Flow::Call {
                    link: usize::from(source & 7),
                    indirect,
                };
            }
            Op::Rts => {
                let link = self.register(word);
                let value = self.value();
                let (target, result) = if link == NONE {
                    (value, value)
                } else {
                    (link, link)
                };
                // RTS Rn jumps through the old value of Rn.
                if link != NONE {
                    self.alu(1, [target, NONE, NONE], [NONE; 3]);
                }
                self.load(sp, sp, [result, NONE, NONE]);
                if link == NONE {
                    self.alu(1, [target, NONE, NONE], [NONE; 3]);
                }
                self.insn.flow = Flow::Return {
                    link: usize::from(word & 7),
                };
            }
            Op::Mfpi | Op::Mfpd => {
                let value = self.source(word);
                self.store(Unit::Store, sp, sp, value, [NZV, NONE, NONE]);
            }
            Op::Mtpi | Op::Mtpd => {
                let value = self.value();
                self.load(sp, sp, [value, NONE, NONE]);
                self.put(word, value, NONE);
            }
            Op::Ccc => self.alu(1, [NZV, C, NONE], [NZV, C, NONE]),
            // The priority changes at the end of the instruction, as an interrupt does.
            Op::Spl => self.alu(1, [NONE; 3], [NONE; 3]),
            _ if word >= 0o170000 => self.floating(),
            _ => return false,
        }
        true
    }

    fn branch(&mut self, sources: [Name; 2], result: Name) {
        self.alu(1, [sources[0], sources[1], NONE], [result, NONE, NONE]);
        self.insn.flow = Flow::Condition;
    }

    fn clear(&mut self, word: u16) {
        match self.operand(word) {
            Operand::Register(r) => self.alu(1, [NONE; 3], [r, NZV, C]),
            Operand::Immediate => self.missing = true,
            Operand::Memory { base, update } => {
                // The processor reads the place first. A pipeline does not need this.
                if self.accesses.as_slice().first().is_some_and(|a| !a.write) {
                    self.accesses.next();
                }
                self.store(Unit::Store, base, update, NONE, [NZV, C, NONE]);
            }
        }
    }

    /// One operation after the other, with the accesses that the instruction has.
    fn floating(&mut self) {
        let value = self.value();
        while let Some(a) = self.accesses.as_slice().first() {
            if a.write {
                self.store(Unit::Store, NONE, NONE, FLOAT, [NONE; 3]);
            } else {
                self.load(NONE, NONE, [value, NONE, NONE]);
            }
        }
        self.alu(6, [FLOAT, value, NONE], [FLOAT, NONE, NONE]);
    }
}
