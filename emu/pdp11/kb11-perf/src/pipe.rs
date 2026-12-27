//! The clocks of a pipeline for a sequence of instructions.
//!
//! The model does not simulate each clock. For each part of an instruction, it calculates
//! the first clock in which the part can start: its sources are there, and its unit is
//! free. All clocks are those of the start of a part ("issue"). A part with the latency 1
//! gives its result to a part that starts in the next clock.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};

use crate::front::Found;
use crate::insn::{Alone, Insn, NAMES, NONE, Name, Part, Unit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// The address comes first, and the operation `load` clocks later. An instruction that
    /// waits stops those after it.
    In,
    Out,
}

/// What takes one place in the pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Places {
    /// An instruction, or two if it has two loads or two stores.
    Instructions,
    /// Each part, and the change of an address register.
    Parts,
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub name: &'static str,
    pub order: Order,
    pub places: Places,
    /// The places that start and that end in each clock.
    pub width: u64,
    /// The places between the start and the end (the reorder buffer).
    pub window: usize,
    /// The parts that wait for a load or store unit, and for an ALU.
    pub queues: [usize; 2],
    /// Each unit has its own queue with a half of these places. The place of an instruction
    /// in its clock selects the ALU.
    pub split: bool,
    pub alus: u8,
    pub loads: u8,
    /// A load and a store share one address unit.
    pub shared: bool,
    /// The clocks from the start of a load to the start of a part that needs its data.
    pub load: u64,
    /// A load does not wait for the addresses of the stores before it.
    pub pass: bool,
    /// The clocks from the result of a wrong branch to the next instruction.
    pub penalty: u64,
    /// The instructions after a wrong branch wait for the end of the branch.
    pub repair_at_end: bool,
    /// The clocks that a part stays in its queue after its start.
    pub hold: u64,
    /// A store to a line of the instruction cache starts the front end again.
    pub code: bool,
    /// The clocks that a taken branch adds.
    pub bubble: u64,
    /// The bytes that the front end reads in each clock, and how many of these reads can
    /// wait for the decoder.
    pub fetch: u32,
    pub buffer: usize,
    /// The clocks of a miss.
    pub miss: u64,
    /// The clocks after an instruction that is alone, for the PS and the memory
    /// management, and for the others.
    pub alone: [u64; 2],
    /// The index in [`crate::front::CACHES`], or none for a perfect cache.
    pub cache: Option<usize>,
    /// The index in [`crate::front::PREDICTORS`].
    pub predictor: usize,
}

/// The clocks that a unit has already used.
struct Port(Vec<(u64, u8)>);

impl Port {
    const CLOCKS: usize = 4096;

    /// The first clock from `clock` on with one of `units` free.
    fn take(&mut self, units: u8, mut clock: u64) -> u64 {
        loop {
            let entry = &mut self.0[clock as usize % Self::CLOCKS];
            if entry.0 != clock {
                *entry = (clock, 0);
            }
            if entry.1 < units {
                entry.1 += 1;
                return clock;
            }
            clock += 1;
        }
    }
}

/// The parts that wait, by the clock of their start.
#[derive(Default)]
struct Queue(BinaryHeap<Reverse<u64>>);

impl Queue {
    /// The first clock from `clock` on with a free entry.
    fn free(&mut self, size: usize, mut clock: u64) -> u64 {
        while self.0.peek().is_some_and(|e| e.0 < clock) {
            self.0.pop();
        }
        while self.0.len() >= size {
            clock = clock.max(self.0.pop().map_or(0, |e| e.0 + 1));
        }
        clock
    }
}

struct Store {
    /// The first clock in which a load can take the data from the queue of the stores.
    ready: u64,
    /// The clock from which the cache has the data.
    done: u64,
}

pub struct Pipe {
    pub config: Config,
    /// The clock of the next instruction, and the places that this clock already has.
    clock: u64,
    used: u64,
    /// The last part of the memory that the front end read, and its clock.
    chunk: Option<u32>,
    fetched: u64,
    /// The clock in which the last instruction of each earlier part left the buffer.
    buffer: VecDeque<u64>,
    ready: [u64; NAMES],
    window: VecDeque<u64>,
    /// For the loads, the stores, the first ALU and the second one. Without `split`, the
    /// loads have a queue with the stores, and the first ALU has one with the second.
    queues: [Queue; 4],
    /// Loads, stores and ALUs.
    ports: [Port; 4],
    stores: HashMap<u32, Store>,
    /// The addresses of all stores are known from this clock on.
    addresses: u64,
    /// The end of the last instruction, and the places that end in this clock.
    end: u64,
    ended: u64,
    /// In order: the last clock of an address and of an operation.
    address: u64,
    operation: u64,
}

const LOADS: usize = 0;
const STORES: usize = 1;
const ALUS: usize = 2;

impl Pipe {
    pub fn new(config: Config) -> Self {
        let port = || Port(vec![(0, 0); Port::CLOCKS]);
        Self {
            config,
            clock: 0,
            used: 0,
            chunk: None,
            fetched: 0,
            buffer: VecDeque::new(),
            ready: [0; NAMES],
            window: VecDeque::new(),
            queues: Default::default(),
            ports: [port(), port(), port(), port()],
            stores: HashMap::new(),
            addresses: 0,
            end: 0,
            ended: 0,
            address: 0,
            operation: 0,
        }
    }

    /// The clocks up to now.
    pub fn clocks(&self) -> u64 {
        self.end.max(self.clock)
    }

    pub fn step(&mut self, insn: &Insn, found: &Found) {
        let c = self.config;
        if let Some(why) = insn.alone {
            self.alone(c.alone[usize::from(why != Alone::Internal)]);
            return;
        }
        if c.cache.is_some_and(|k| found.fetch_misses >> k & 1 != 0) {
            self.restart(self.fetched + c.miss);
        }
        self.fetch(insn);
        let branch = match c.order {
            Order::In => self.in_order(insn),
            Order::Out => self.out_of_order(insn),
        };
        if found.wrong >> c.predictor & 1 != 0 {
            self.buffer.clear();
            self.restart(branch + c.penalty);
            if c.repair_at_end {
                self.wait(self.end + 2);
            }
        } else if c.code && c.cache.is_some_and(|k| found.code >> k & 1 != 0) {
            self.buffer.clear();
            self.restart(self.end + c.penalty);
        } else if insn.taken() {
            // If only the decoder finds the target, the front end loses two clocks.
            let lost = if found.late { 2 } else { c.bubble };
            self.restart(self.fetched + 1 + lost);
        }
    }

    /// The next read of the front end is in the clock `clock`.
    fn restart(&mut self, clock: u64) {
        if self.chunk.take().is_some() {
            self.buffer.push_back(self.clock);
        }
        self.fetched = self.fetched.max(clock);
    }

    /// All before it ends, then the instruction, and then the front end starts again.
    fn alone(&mut self, clocks: u64) {
        let clock = self.clocks().max(self.address).max(self.operation) + clocks;
        self.restart(clock);
        self.wait(clock);
        (self.end, self.ended) = (clock, 0);
        (self.address, self.operation) = (clock, clock);
        self.window.clear();
        for ready in &mut self.ready {
            *ready = (*ready).min(clock);
        }
    }

    /// The front end reads one aligned part of the memory in each clock, if there is room.
    fn fetch(&mut self, insn: &Insn) {
        let last = (insn.address + 2 * u32::from(insn.words) - 2) / self.config.fetch;
        if self.chunk != Some(last) {
            if let Some(chunk) = self.chunk {
                self.restart(self.fetched + u64::from(last.wrapping_sub(chunk).clamp(1, 2)));
            }
            while self.buffer.len() >= self.config.buffer {
                let left = self.buffer.pop_front().unwrap_or(0);
                self.fetched = self.fetched.max(left);
            }
            self.chunk = Some(last);
        }
        self.wait(self.fetched);
    }

    fn places(&self, insn: &Insn) -> usize {
        match self.config.places {
            Places::Instructions => insn.places(),
            Places::Parts => insn.parts.len() + insn.updates(),
        }
    }

    /// The first clock with room for an instruction.
    fn start(&mut self, places: usize) {
        for _ in 0..places {
            if self.used >= self.config.width {
                self.clock += 1;
                self.used = 0;
            }
            if self.window.len() >= self.config.window {
                let end = self.window.pop_front().unwrap_or(0);
                self.wait(end + 1);
            }
            self.used += 1;
        }
    }

    fn wait(&mut self, clock: u64) {
        if clock > self.clock {
            self.clock = clock;
            self.used = 0;
        }
    }

    /// The instruction that has its places now goes to a later clock.
    fn move_to(&mut self, clock: u64, places: usize) {
        if clock > self.clock {
            self.clock = clock;
            self.used = self.config.width.min(places as u64);
        }
    }

    fn ready(&self, name: Name) -> u64 {
        if name == NONE {
            0
        } else {
            self.ready[usize::from(name)]
        }
    }

    fn sources(&self, part: &Part) -> u64 {
        part.sources
            .map(|s| self.ready(s))
            .into_iter()
            .max()
            .unwrap_or(0)
    }

    fn give(&mut self, names: &[Name], clock: u64) {
        for &n in names.iter().filter(|&&n| n != NONE) {
            self.ready[usize::from(n)] = clock;
        }
    }

    /// The clock in which the data of a load are there.
    fn loaded(&self, part: &Part, start: u64) -> u64 {
        let c = &self.config;
        if let Some(s) = self.stores.get(&(part.address >> 1))
            && s.done > start
        {
            return (start + c.load).max(s.ready);
        }
        let miss = c.cache.is_some_and(|k| part.misses >> k & 1 != 0);
        start + c.load + if miss { c.miss } else { 0 }
    }

    /// Returns the clock in which the result of its last operation is there: for a branch,
    /// this is the clock of the right target.
    fn out_of_order(&mut self, insn: &Insn) -> u64 {
        let c = self.config;
        let places = self.places(insn);
        self.start(places);
        let alu = if c.split {
            ALUS + usize::from(self.used.is_multiple_of(2))
        } else {
            ALUS
        };
        let queue = |unit| match unit {
            Unit::Alu => alu,
            Unit::Store if c.split => STORES,
            _ => LOADS,
        };
        for part in insn.parts.iter().filter(|p| p.unit != Unit::StoreBack) {
            let size = c.queues[usize::from(part.unit == Unit::Alu)];
            let size = if c.split { size / 2 } else { size };
            let clock = self.queues[queue(part.unit)].free(size, self.clock);
            self.move_to(clock, places);
        }
        let first = self.clock + 1;
        let (mut done, mut result) = (0, 0);
        for part in &insn.parts {
            let base = self.ready(part.base).max(first);
            let start = match part.unit {
                Unit::Load => {
                    let clock = if c.pass {
                        base
                    } else {
                        base.max(self.addresses)
                    };
                    let start = self.ports[LOADS].take(c.loads, clock);
                    let data = self.loaded(part, start);
                    self.give(&part.results, data);
                    done = done.max(data);
                    start
                }
                Unit::Store | Unit::StoreBack => {
                    let start = if part.unit == Unit::StoreBack {
                        base
                    } else {
                        let port = if c.shared { LOADS } else { STORES };
                        self.ports[port].take(1, base)
                    };
                    self.addresses = self.addresses.max(start + 1);
                    let ready = self.sources(part).max(start) + 1;
                    self.give(&part.results, ready);
                    self.stores.insert(
                        part.address >> 1,
                        Store {
                            ready,
                            done: u64::MAX,
                        },
                    );
                    done = done.max(ready);
                    start
                }
                Unit::Alu => {
                    let alus = if c.split { 1 } else { c.alus };
                    let start = self.ports[alu].take(alus, first.max(self.sources(part)));
                    result = start + part.latency;
                    self.give(&part.results, result);
                    done = done.max(result);
                    start
                }
            };
            if part.unit != Unit::StoreBack {
                self.queues[queue(part.unit)]
                    .0
                    .push(Reverse(start + c.hold));
            }
            if part.update != NONE {
                let start = match c.places {
                    Places::Instructions => start,
                    Places::Parts => self.ports[ALUS].take(c.alus, base),
                };
                self.give(&[part.update], start + 1);
            }
        }
        self.finish(insn, places, done);
        result
    }

    /// The end of the instructions is in order.
    fn finish(&mut self, insn: &Insn, places: usize, done: u64) {
        if done > self.end {
            (self.end, self.ended) = (done, 0);
        }
        for _ in 0..places {
            if self.ended >= self.config.width {
                self.end += 1;
                self.ended = 0;
            }
            self.ended += 1;
            self.window.push_back(self.end);
        }
        self.leave(insn, self.end + 2);
    }

    /// The stores of an instruction are in the cache from `clock` on.
    fn leave(&mut self, insn: &Insn, clock: u64) {
        for part in &insn.parts {
            if let (Unit::Store | Unit::StoreBack, Some(s)) =
                (part.unit, self.stores.get_mut(&(part.address >> 1)))
            {
                s.done = clock;
            }
        }
        if self.stores.len() > 4096 {
            let now = self.clock;
            self.stores.retain(|_, s| s.done > now);
        }
    }

    fn in_order(&mut self, insn: &Insn) -> u64 {
        let c = self.config;
        let places = self.places(insn);
        self.start_in_order(places);
        let mut address = self.address.max(self.clock + 1);
        let mut operation = self.operation;
        let mut result = 0;
        for part in &insn.parts {
            let base = self.ready(part.base).max(address);
            match part.unit {
                Unit::Load => {
                    address = self.ports[LOADS].take(c.loads, base);
                    let data = self.loaded(part, address);
                    self.give(&part.results, data);
                    // A miss stops the pipeline.
                    address = data - c.load;
                    operation = operation.max(data - 1);
                }
                Unit::Store | Unit::StoreBack => {
                    if part.unit == Unit::Store {
                        address = self.ports[STORES].take(1, base);
                    }
                    let ready = self.sources(part).max(address + c.load) + 1;
                    self.give(&part.results, ready);
                    operation = operation.max(ready - 1);
                    let store = Store {
                        ready,
                        done: ready + 2,
                    };
                    self.stores.insert(part.address >> 1, store);
                }
                Unit::Alu => {
                    let clock = self.sources(part).max(address + c.load).max(operation);
                    operation = self.ports[ALUS].take(c.alus, clock);
                    result = operation + part.latency;
                    self.give(&part.results, result);
                    if part.latency > 3 {
                        operation = result;
                    }
                }
            }
            if part.update != NONE {
                self.give(&[part.update], address + 1);
            }
        }
        self.address = address.max(operation.saturating_sub(c.load));
        self.operation = operation;
        self.move_to(self.address - 1, places);
        self.end = self.end.max(operation + 1);
        result
    }

    fn start_in_order(&mut self, places: usize) {
        for _ in 0..places {
            if self.used >= self.config.width {
                self.clock += 1;
                self.used = 0;
            }
            self.used += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::insn::Flow;

    /// Two instructions in each clock, a load of 4 clocks, and no miss.
    const CORE: Config = Config {
        name: "",
        order: Order::Out,
        places: Places::Instructions,
        width: 2,
        window: 32,
        queues: [8, 8],
        split: false,
        alus: 2,
        loads: 1,
        shared: false,
        load: 4,
        pass: false,
        penalty: 6,
        repair_at_end: false,
        hold: 0,
        code: false,
        bubble: 0,
        fetch: 8,
        buffer: 4,
        miss: 30,
        alone: [3, 10],
        cache: None,
        predictor: 0,
    };

    fn part(unit: Unit, base: Name, source: Name, result: Name) -> Part {
        Part {
            unit,
            base,
            sources: [source, NONE, NONE],
            results: [result, NONE, NONE],
            update: NONE,
            latency: 1,
            address: 0o1000,
            misses: 0,
        }
    }

    /// The instructions with one word each, one after the other.
    fn clocks(config: Config, program: &[Vec<Part>]) -> u64 {
        let mut pipe = Pipe::new(config);
        for (n, parts) in program.iter().enumerate() {
            let pc = 2 * n as u16;
            let insn = Insn {
                pc,
                address: pc.into(),
                words: 1,
                parts: parts.clone(),
                next: pc + 2,
                ..Insn::default()
            };
            pipe.step(&insn, &Found::default());
        }
        pipe.end
    }

    fn alu(source: Name, result: Name) -> Vec<Part> {
        vec![part(Unit::Alu, NONE, source, result)]
    }

    // By hand. The first instruction starts in clock 1, and its result is there in clock 2.
    #[test]
    fn two_instructions_start_in_a_clock_if_they_do_not_wait() {
        let free: Vec<_> = (0..16).map(|n| alu(NONE, n % 8)).collect();
        assert_eq!(clocks(CORE, &free), 9);
        // Each one needs the result of the one before it.
        let chain = vec![alu(0, 0); 16];
        assert_eq!(clocks(CORE, &chain), 17);
        assert_eq!(clocks(Config { alus: 1, ..CORE }, &free), 17);
        // The two places of a clock have an ALU each.
        let split = Config {
            split: true,
            ..CORE
        };
        assert_eq!(clocks(split, &free), 9);
        assert_eq!(clocks(split, &chain), 17);
        assert_eq!(clocks(Config { width: 1, ..CORE }, &free), 17);
    }

    #[test]
    fn work_goes_on_behind_a_load() {
        // A load, its user, and six instructions that need neither. The user starts in
        // clock 5 and the last one in clock 4. The load ends in clock 5, and then two
        // instructions end in each clock.
        let mut program = vec![vec![part(Unit::Load, 1, NONE, 2)], alu(2, 3)];
        program.extend((0..6).map(|_| alu(NONE, 4)));
        assert_eq!(clocks(CORE, &program), 9);
        // With a window of 2, the third one waits for the end of the load in clock 5: it
        // starts in clock 7.
        let small = Config { window: 2, ..CORE };
        assert_eq!(clocks(small, &program[..3]), 8);
        // In order, the user starts 4 clocks after the address of the load.
        let in_order = Config {
            order: Order::In,
            ..CORE
        };
        assert_eq!(clocks(in_order, &program[..2]), 6);
    }

    // By hand, from the diagram of a pipeline in order: the address is in A, and the
    // operation two clocks later in X. The first instruction has A in clock 1.
    #[test]
    fn in_order() {
        let config = Config {
            order: Order::In,
            load: 2,
            queues: [0, 0],
            ..CORE
        };
        // ADD (R1)+,R2: the next one has the new R1 after one clock, and R2 after its
        // own load. The last X is in clock 10.
        let mut add = part(Unit::Load, 1, NONE, 20);
        add.update = 1;
        let mut sum = part(Unit::Alu, NONE, 20, 2);
        sum.sources[1] = 2;
        assert_eq!(clocks(config, &vec![vec![add, sum]; 8]), 11);
        // MOV R0,R1 has its result after X in clock 3, so MOV (R1),R2 has A in clock 4,
        // and INC R2 has X in clock 6.
        let load = vec![part(Unit::Load, 1, NONE, 2)];
        let program = [alu(0, 1), load.clone(), alu(2, 2)];
        assert_eq!(clocks(config, &program), 7);
        // Two instructions without a dependence have each clock together: the last X is in
        // clock 10.
        let free: Vec<_> = (0..16).map(|n| alu(NONE, n % 8)).collect();
        assert_eq!(clocks(config, &free), 11);
        // If the second one of a pair needs the first one, each X has one instruction.
        assert_eq!(clocks(config, &vec![alu(0, 0); 16]), 19);
        // After a wait, a clock has two instructions, and not more: A of the load is in
        // clock 4, with the first INC. The others have A in the clocks 5 to 7.
        let mut program = vec![alu(0, 1), load];
        program.extend((0..7).map(|n| alu(NONE, n)));
        assert_eq!(clocks(config, &program), 10);
    }

    #[test]
    fn a_load_takes_the_data_of_a_store() {
        // The store gets its data in clock 2, and gives them in clock 3. The load waits for
        // the address, in clock 2, and has its data after 4 clocks.
        let program = [
            alu(NONE, 0),
            vec![part(Unit::Store, 1, 0, NONE)],
            vec![part(Unit::Load, 1, NONE, 2)],
            alu(2, 3),
        ];
        assert_eq!(clocks(CORE, &program), 7);
        // A division gives the data late, in clock 19.
        let mut late = program.to_vec();
        late[0][0].latency = 18;
        assert_eq!(clocks(CORE, &late), 21);
    }

    #[test]
    fn a_wrong_branch_costs_the_front_end() {
        let branch = Insn {
            words: 1,
            next: 0o100,
            flow: Flow::Condition,
            parts: alu(0, NONE),
            ..Insn::default()
        };
        let next = Insn {
            pc: 0o100,
            address: 0o100,
            next: 0o102,
            words: 1,
            parts: alu(NONE, 1),
            ..Insn::default()
        };
        let end = |found| {
            let mut pipe = Pipe::new(CORE);
            pipe.step(&branch, &found);
            pipe.step(&next, &Found::default());
            pipe.end
        };
        // Right: the target is in the next clock. Late: two clocks later.
        assert_eq!(end(Found::default()), 3);
        let late = Found {
            late: true,
            ..Found::default()
        };
        assert_eq!(end(late), 5);
        // Wrong: the branch has its result in clock 2, so the target comes in clock 8.
        let wrong = Found {
            wrong: 1,
            ..Found::default()
        };
        assert_eq!(end(wrong), 10);
    }
}
