//! The caches and the prediction of the branches. Each pipeline takes one of the caches and
//! one of the predictors.

use crate::insn::{Flow, Insn, Unit};

/// The sizes of the caches, in KiB, for the instructions and again for the data.
pub const CACHES: [usize; 4] = [8, 16, 32, 64];
pub const PREDICTORS: [(&str, Kind); 6] = [
    ("backward taken", Kind::Backward),
    (
        "2 Ki counters",
        Kind::Counters {
            bits: 11,
            history: 0,
        },
    ),
    (
        "2 Ki counters, history 8",
        Kind::Counters {
            bits: 11,
            history: 8,
        },
    ),
    (
        "4 Ki counters, history 10",
        Kind::Counters {
            bits: 12,
            history: 10,
        },
    ),
    (
        "16 Ki counters, history 12",
        Kind::Counters {
            bits: 14,
            history: 12,
        },
    ),
    ("perfect", Kind::Perfect),
];

const LINE: u32 = 32;
/// The entries of the table of targets.
const TARGETS: usize = 1024;
/// The return addresses for each link register.
const RETURNS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Backward,
    Counters { bits: u32, history: u32 },
    Perfect,
}

/// Two ways, with the least recently used one last. A write does not load a line.
struct Cache(Vec<[u32; 2]>);

impl Cache {
    fn new(kib: usize) -> Self {
        Self(vec![[u32::MAX; 2]; kib * 1024 / LINE as usize / 2])
    }

    /// Returns true if the cache had the line. After this, it does not have it.
    fn remove(&mut self, address: u32) -> bool {
        let line = address / LINE;
        let sets = self.0.len();
        let set = &mut self.0[line as usize & (sets - 1)];
        let found = set.contains(&line);
        if set[0] == line {
            set[0] = set[1];
            set[1] = u32::MAX;
        } else if set[1] == line {
            set[1] = u32::MAX;
        }
        found
    }

    /// Returns true for a miss, which loads the line.
    fn read(&mut self, address: u32) -> bool {
        let line = address / LINE;
        // The number of the sets is a power of two.
        let sets = self.0.len();
        let set = &mut self.0[line as usize & (sets - 1)];
        let miss = !set.contains(&line);
        if set[0] != line {
            *set = [line, set[0]];
        }
        miss
    }
}

/// What the front end of a pipeline finds at an instruction. The masks have a bit for each
/// cache or each predictor.
#[derive(Clone, Copy, Debug, Default)]
pub struct Found {
    pub fetch_misses: u8,
    pub wrong: u8,
    /// The decoder finds the target, and not the table of targets.
    pub late: bool,
    /// A store goes to a line that the instruction cache has. The cache loses the line.
    pub code: u8,
}

pub struct Front {
    instructions: Vec<Cache>,
    data: Vec<Cache>,
    counters: Vec<Vec<u8>>,
    history: usize,
    targets: Vec<(u16, u16)>,
    /// The targets of the indirect jumps, by the path to them.
    indirect: Vec<u16>,
    path: usize,
    returns: [Vec<u16>; 8],
}

impl Front {
    pub fn new() -> Self {
        let caches = || CACHES.into_iter().map(Cache::new).collect();
        let size = |k: Kind| match k {
            Kind::Counters { bits, .. } => 1 << bits,
            _ => 0,
        };
        Self {
            instructions: caches(),
            data: caches(),
            counters: PREDICTORS.iter().map(|p| vec![1; size(p.1)]).collect(),
            history: 0,
            targets: vec![(0, 0); TARGETS],
            indirect: vec![0; TARGETS],
            path: 0,
            returns: Default::default(),
        }
    }

    pub fn look(&mut self, insn: &mut Insn) -> Found {
        let mut found = Found::default();
        let last = insn.address + 2 * u32::from(insn.words) - 2;
        for (k, cache) in self.instructions.iter_mut().enumerate() {
            let miss = cache.read(insn.address) | cache.read(last);
            found.fetch_misses |= u8::from(miss) << k;
        }
        for part in insn.parts.iter_mut().filter(|p| p.unit == Unit::Load) {
            for (k, cache) in self.data.iter_mut().enumerate() {
                part.misses |= u8::from(cache.read(part.address)) << k;
            }
        }
        for part in insn
            .parts
            .iter()
            .filter(|p| matches!(p.unit, Unit::Store | Unit::StoreBack))
        {
            for (k, cache) in self.instructions.iter_mut().enumerate() {
                found.code |= u8::from(cache.remove(part.address)) << k;
            }
        }
        if insn.alone.is_none() {
            self.predict(insn, &mut found);
        }
        found
    }

    fn predict(&mut self, insn: &Insn, found: &mut Found) {
        let (n, taken) = (usize::from(insn.pc >> 1), insn.taken());
        let entry = &mut self.targets[n % TARGETS];
        let known = *entry == (insn.pc, insn.next);
        if taken {
            *entry = (insn.pc, insn.next);
        }
        let all = (1 << (PREDICTORS.len() - 1)) - 1;
        match insn.flow {
            Flow::Next => return,
            Flow::Condition => {
                found.wrong = self.condition(insn, n, taken);
                found.late = taken && !known;
            }
            Flow::Jump => found.late = !known,
            Flow::Call { link, indirect } => {
                if !indirect {
                    found.late = !known;
                } else if !self.back_to_the_caller(insn.next) {
                    found.wrong = if self.target(n, insn.next) { 0 } else { all };
                } else {
                    // Its own return address is only a place on the stack.
                    self.follow(insn.next);
                    return;
                }
                let returns = &mut self.returns[link];
                returns.push(insn.after());
                if returns.len() > RETURNS {
                    returns.remove(0);
                }
            }
            Flow::Return { link } => {
                if self.returns[link].pop() != Some(insn.next) {
                    found.wrong = all;
                }
            }
            Flow::Indirect => {
                if !self.back_to_the_caller(insn.next) && !self.target(n, insn.next) {
                    found.wrong = all;
                }
            }
        }
        if taken {
            self.follow(insn.next);
        }
    }

    fn follow(&mut self, next: u16) {
        self.path = (self.path << 2 ^ usize::from(next >> 1)) % TARGETS;
    }

    /// The C compilers call `csv` with JSR R5 at the start of a function, and `csv` goes back
    /// with JMP (Rn) or JSR PC,(Rn). So an indirect jump first tries the last link in R5.
    fn back_to_the_caller(&mut self, next: u16) -> bool {
        let back = self.returns[5].last() == Some(&next);
        if back {
            self.returns[5].pop();
        }
        back
    }

    fn target(&mut self, n: usize, next: u16) -> bool {
        let entry = &mut self.indirect[(n ^ self.path) % TARGETS];
        std::mem::replace(entry, next) == next
    }

    fn condition(&mut self, insn: &Insn, n: usize, taken: bool) -> u8 {
        let mut wrong = 0;
        for (k, (&(_, kind), counters)) in PREDICTORS.iter().zip(&mut self.counters).enumerate() {
            let guess = match kind {
                Kind::Perfect => taken,
                Kind::Backward => insn.back,
                Kind::Counters { bits, history } => {
                    let path = self.history & ((1 << history) - 1);
                    let counter = &mut counters[(n ^ path) & ((1 << bits) - 1)];
                    let guess = *counter > 1;
                    *counter = if taken {
                        (*counter + 1).min(3)
                    } else {
                        counter.saturating_sub(1)
                    };
                    guess
                }
            };
            wrong |= u8::from(guess != taken) << k;
        }
        self.history = self.history << 1 | usize::from(taken);
        wrong
    }
}
