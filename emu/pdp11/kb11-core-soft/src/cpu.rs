//! The state of the processor, its access to the memory, and the traps.

use crate::fpp::Fpp;
use crate::mmu::{Mapping, Mmu, Space, Window};

/// The physical address of the I/O page: the top 8 KiB of the 22 bits.
pub const IO_PAGE: u32 = 0o17_760_000;
/// Above this address, the Unibus answers and not the memory.
const UNIBUS: u32 = 0o17_000_000;

/// The memory and the devices, at physical addresses of 22 bits.
///
/// None says that nothing answers at the address.
pub trait Bus {
    /// Reads the word at an even address.
    fn read(&mut self, address: u32) -> Option<u16>;
    /// The same for a word of the instruction itself: also an index, a number or an absolute address.
    #[inline(always)]
    fn fetch(&mut self, address: u32) -> Option<u16> {
        self.read(address)
    }
    /// Writes the word at an even address.
    fn write(&mut self, address: u32, word: u16) -> Option<()>;
    /// Writes one byte.
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()>;
    /// The highest level at which a device requests an interrupt, or 0.
    fn request(&self) -> u8;
    /// Accepts the request at `level` and gives its vector.
    fn acknowledge(&mut self, level: u8) -> u16;
    /// The signal INIT of the RESET instruction.
    fn reset(&mut self);
    /// Bit 5 of MMR3 changed: the Unibus map relocates the addresses of the
    /// Unibus, or not.
    fn unibus_map(&mut self, _on: bool) {}
    /// The instruction read a register of the processor or of the memory management.
    fn internal_read(&mut self, _address: u32, _word: u16) {}
    /// The same for a write of the bits of `mask`.
    fn internal_write(&mut self, _address: u32, _word: u16, _mask: u16) {}
    /// The instruction ended with an error.
    fn error(&mut self) {}

    /// A trap starts, with this processor before it. This is for a debugger.
    fn trap(&mut self, _cpu: &Cpu) {}
}

#[inline(always)]
fn read_bus(bus: &mut impl Bus, space: Space, address: u32) -> Option<u16> {
    match space {
        Space::I => bus.fetch(address),
        _ => bus.read(address),
    }
}

/// What the processor does after a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Run,
    /// A WAIT instruction waits for an interrupt.
    Wait,
    /// A HALT instruction in kernel mode stopped the processor.
    Halt,
}

/// An error that ends an instruction before its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Abort {
    /// The access has an error. The CPU error register has the reason.
    Bus,
    /// The memory management does not permit the access. MMR0 has the reason.
    Memory,
    /// A push below the red zone of the kernel stack.
    RedZone,
    /// A trap through a vector that the instruction itself causes.
    Trap(u16),
}

pub(crate) type Access<T> = Result<T, Abort>;

// The processor status word.
pub(crate) const PS_C: u16 = 0o1;
pub(crate) const PS_V: u16 = 0o2;
pub(crate) const PS_Z: u16 = 0o4;
pub(crate) const PS_N: u16 = 0o10;
pub(crate) const PS_T: u16 = 0o20;
const PS_CC: u16 = 0o17;
const PS_PRIORITY: u16 = 0o340;
const PS_SET: u16 = 0o4000;
const PS_PREVIOUS: u16 = 0o30000;
const PS_CURRENT: u16 = 0o140000;
/// Bits 10 to 8 do not exist (Handbook, page 5-2).
const PS_BITS: u16 = !0o3400;

// The CPU error register (Handbook, pages 5-1 and 5-2).
const ERR_HALT: u16 = 0o200;
const ERR_ODD: u16 = 0o100;
const ERR_MEMORY: u16 = 0o40;
const ERR_TIMEOUT: u16 = 0o20;
const ERR_YELLOW: u16 = 0o10;
const ERR_RED: u16 = 0o4;

const KERNEL: usize = 0;
pub(crate) const SP: usize = 6;
pub(crate) const PC: usize = 7;

/// The vector of a bus error, of a stack error and of an illegal instruction.
pub(crate) const VECTOR_ERROR: u16 = 0o4;
const VECTOR_TRACE: u16 = 0o14;
const VECTOR_PIRQ: u16 = 0o240;
const VECTOR_FLOATING: u16 = 0o244;
const VECTOR_MEMORY: u16 = 0o250;
/// The traps of one step, at most.
const MAX_TRAPS: u32 = 16;

/// The state that the core in the PL has in the place of [`Cpu`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoreState {
    /// As [`Cpu::all_registers`].
    pub registers: [u16; 16],
    pub ps: u16,
    pub pc: u16,
    /// The last instruction was SPL: one more comes before an interrupt.
    pub hold: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cpu {
    /// The registers of the current set, and the stack pointer of the current mode.
    pub(crate) r: [u16; 8],
    /// R0 to R5 of each set. The entry of the current set is not current.
    sets: [[u16; 6]; 2],
    /// The stack pointer of each mode. The entry of the current mode is not current.
    stacks: [u16; 4],
    pub(crate) ps: u16,
    error: u16,
    stack_limit: u16,
    pirq: u16,
    micro_break: u16,
    pub(crate) mmu: Mmu,
    pub fpp: Fpp,
    /// The last virtual address, for the front panel.
    last_address: u16,
    /// The switches of the console, which a program reads at 177570.
    pub switches: u16,
    /// The display register of the console, which a program writes at 177570.
    pub display: u16,
    /// The System I/O register at 177764: a number of this machine.
    pub system_id: u16,
    /// The last block of 32 words of the memory (Handbook, page 5-2).
    size: u16,
    pub(crate) state: State,
    /// A push into the yellow zone: a trap comes at the end of the instruction.
    yellow: bool,
    /// SPL: one more instruction comes before the traps and the interrupts
    /// (EKBB, test 32).
    pub(crate) hold: bool,
    /// The T bit was on at the end of an instruction other than RTT.
    pub(crate) trace: bool,
}

/// The byte of a word at an address.
fn byte_of(word: u16, address: u16) -> u16 {
    if address & 1 != 0 {
        word >> 8
    } else {
        word & 0o377
    }
}

impl Cpu {
    /// A processor with `memory` bytes of memory, after a power-on.
    pub fn new(memory: u32) -> Self {
        Self {
            r: [0; 8],
            sets: [[0; 6]; 2],
            stacks: [0; 4],
            ps: 0,
            error: 0,
            stack_limit: 0,
            pirq: 0,
            micro_break: 0,
            mmu: Mmu::new(),
            fpp: Fpp::default(),
            last_address: 0,
            switches: 0,
            display: 0,
            system_id: 0,
            size: (memory / 64).saturating_sub(1) as u16,
            state: State::Run,
            yellow: false,
            hold: false,
            trace: false,
        }
    }

    /// R0 to R5 of the current set, the stack pointer and the PC.
    pub fn registers(&self) -> [u16; 8] {
        self.r
    }

    /// All registers without the PC: R0 to R5 of the two sets, and the stack pointer of each
    /// mode.
    pub fn all_registers(&self) -> [u16; 16] {
        let mut all = [0; 16];
        all[..6].copy_from_slice(&self.sets[0]);
        all[6..12].copy_from_slice(&self.sets[1]);
        all[12..].copy_from_slice(&self.stacks);
        let set = usize::from(self.ps & PS_SET != 0);
        all[6 * set..][..6].copy_from_slice(&self.r[..6]);
        all[12 + self.mode()] = self.r[SP];
        all
    }

    /// If a trap waits that the last instruction caused, or if the instructions are not to
    /// go on: then the next step is more than one instruction.
    pub fn waits(&self) -> bool {
        self.pirq != 0 || self.waits_for_trap()
    }

    /// [`Cpu::waits`] without the program interrupt requests.
    fn waits_for_trap(&self) -> bool {
        self.hold
            || self.mmu.trap
            || self.yellow
            || self.fpp.trap
            || self.trace
            || self.state != State::Run
    }

    pub fn set_register(&mut self, n: usize, value: u16) {
        self.r[n] = value;
    }

    pub fn ps(&self) -> u16 {
        self.ps
    }

    pub fn error(&self) -> u16 {
        self.error
    }

    /// The Program Interrupt Request register.
    pub fn program_requests(&self) -> u16 {
        self.pirq
    }

    /// The highest level of these requests, or 0.
    pub fn program_level(&self) -> u8 {
        (self.pirq >> 5 & 7) as u8
    }

    /// The highest level at which a device or the program requests an interrupt, or 0.
    pub fn request(&self, bus: &impl Bus) -> u8 {
        bus.request().max(self.program_level())
    }

    pub fn mapping(&self) -> Mapping {
        self.mmu.mapping()
    }

    /// The virtual address of the last reference, and if it was in a D space.
    pub fn last_reference(&self) -> (u16, bool) {
        let data = self.mapping() != Mapping::Bits16 && self.mmu.last_was_data();
        (self.last_address, data)
    }

    /// If an access after the last call used a page with a trap, for a comparison with another
    /// core.
    pub fn trap_page(&mut self) -> bool {
        std::mem::take(&mut self.mmu.trap_page)
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Starts the processor at `pc`, as the console does.
    pub fn start(&mut self, pc: u16, ps: u16) {
        self.set_ps(ps);
        self.r[PC] = pc;
        self.state = State::Run;
        self.yellow = false;
        self.hold = false;
        self.trace = false;
    }

    /// The CONT switch: the processor goes on after a HALT.
    pub fn resume(&mut self) {
        if self.state == State::Halt {
            self.state = State::Run;
        }
    }

    /// An access of the operator to a physical address, a word at an even address.
    /// Returns the word that the address has, or the word of a write.
    pub fn access(&mut self, bus: &mut impl Bus, address: u32, write: Option<u16>) -> Option<u16> {
        let internal = address >= IO_PAGE;
        match write {
            Some(word) if internal && self.write_internal(bus, address, word, 0o177777) => {
                Some(word)
            }
            Some(word) => bus.write(address, word).map(|()| word),
            None if internal && let Some(word) = self.read_internal(address) => Some(word),
            None => bus.read(address),
        }
    }

    /// A write that an instruction did, as the core in the PL tells it. Bit 0 of `bytes` is the low byte.
    pub fn write_io(
        &mut self,
        bus: &mut impl Bus,
        address: u32,
        word: u16,
        bytes: u32,
    ) -> Option<()> {
        let mask = [0, 0o377, 0o177400, 0o177777][bytes as usize & 3];
        if self.write_internal(bus, address, word & mask, mask) {
            return Some(());
        }
        match bytes {
            1 => bus.write_byte(address, word as u8),
            2 => bus.write_byte(address + 1, (word >> 8) as u8),
            _ => bus.write(address, word),
        }
    }

    // ---- The core in the PL ---------------------------------------------------------

    /// If the core can go on from here (docs/pdp11/core.md, "What is built"): no trap waits,
    /// and the PS and the memory management have no mode that it does not know.
    pub fn core_can(&self) -> bool {
        !self.waits_for_trap() && self.ps & PS_T == 0 && self.mode() != 2 && !self.mmu.maintenance()
    }

    /// The state that the core changes, without the pages.
    pub fn core_state(&self) -> CoreState {
        CoreState {
            registers: self.all_registers(),
            ps: self.ps,
            pc: self.r[PC],
            hold: self.hold,
        }
    }

    pub fn set_core_state(&mut self, s: &CoreState) {
        self.sets[0].copy_from_slice(&s.registers[..6]);
        self.sets[1].copy_from_slice(&s.registers[6..12]);
        self.stacks.copy_from_slice(&s.registers[12..]);
        self.ps = s.ps;
        self.r[..6].copy_from_slice(&self.sets[usize::from(s.ps & PS_SET != 0)]);
        self.r[SP] = self.stacks[self.mode()];
        self.r[PC] = s.pc;
        self.hold = s.hold;
    }

    /// The page address and the page descriptor of each page: 8 for each space of each mode.
    pub fn pages(&self) -> &[(u16, u16); 64] {
        self.mmu.pages()
    }

    /// A bit for each page that can have other registers than at the last call.
    pub fn take_changed_pages(&mut self) -> u64 {
        self.mmu.take_changed()
    }

    pub fn set_page(&mut self, page: usize, value: (u16, u16)) {
        self.mmu.set_page(page, value);
    }

    /// MMR0 to MMR3.
    pub fn management(&self) -> [u16; 4] {
        self.mmu.registers()
    }

    /// Takes MMR0 to MMR3 from another processor, as a debugger in another program does.
    pub fn set_management(&mut self, registers: [u16; 4]) {
        self.mmu.set_registers(registers);
    }

    /// MMR0, without the page of the last reference.
    pub fn page_status(&self) -> u16 {
        self.mmu.status()
    }

    /// MMR0, MMR1 and MMR2 while they keep the state of an abort of the memory management.
    pub fn page_abort(&self) -> Option<[u16; 3]> {
        self.mmu.abort()
    }

    /// The bits 2 to 0 of MMR3: the modes with a D space.
    pub fn data_spaces(&self) -> u16 {
        self.mmu.data_spaces()
    }

    /// The physical address of the next instruction, if the last ones used the same page.
    pub fn next_address(&self) -> Option<u32> {
        self.mmu.peek(self.r[PC], self.ps)
    }

    /// The Stack Limit register.
    pub fn stack_limit(&self) -> u16 {
        self.stack_limit
    }

    // ---- Software JIT hooks --------------------------------------------------------

    /// True if a JIT burst can run without first servicing traps or interrupts.
    #[inline]
    pub fn jit_can(&self, bus: &impl Bus) -> bool {
        let priority = (self.ps >> 5 & 7) as u8;
        self.core_can() && self.program_level() <= priority && bus.request() <= priority
    }

    /// Active translation windows (8 I-read, 8 D-read, 8 D-write) clamped to `ram_bytes`.
    pub fn jit_windows(&self, ram_bytes: u32) -> [Window; 24] {
        self.mmu.jit_windows(self.ps, ram_bytes)
    }

    /// `(mode, d_space_on)` key components for JIT code cache entries.
    #[inline]
    pub fn jit_mode_key(&self) -> (u8, u8) {
        (
            self.mode() as u8,
            u8::from(self.mmu.jit_data_space(self.ps)),
        )
    }

    /// Lowest safe kernel stack write address (`stack_limit + 0o400`, saturating).
    #[inline]
    pub fn jit_stack_guard(&self) -> u16 {
        self.stack_limit.saturating_add(0o400)
    }

    /// Commit registers and condition codes produced by a JIT burst.
    #[inline]
    pub fn jit_commit(&mut self, regs: [u16; 8], cc: u16) {
        self.r = regs;
        self.ps = self.ps & !PS_CC | (cc & PS_CC);
    }

    /// As [`Cpu::step`], after an interrupt whose vector the core has got already.
    pub fn step_after_interrupt(&mut self, bus: &mut impl Bus, vector: u16) -> State {
        self.trap(bus, vector, true);
        self.step(bus)
    }

    // ---- The processor status word -------------------------------------------------

    fn mode(&self) -> usize {
        usize::from(self.ps >> 14)
    }

    pub(crate) fn kernel(&self) -> bool {
        self.mode() == KERNEL
    }

    pub(crate) fn previous(&self) -> usize {
        usize::from(self.ps >> 12 & 3)
    }

    /// Loads the PS, and exchanges the register set and the stack pointer.
    pub(crate) fn set_ps(&mut self, value: u16) {
        let value = value & PS_BITS;
        let changed = self.ps ^ value;
        if changed & PS_SET != 0 {
            let old = usize::from(self.ps & PS_SET != 0);
            self.sets[old].copy_from_slice(&self.r[..6]);
            self.r[..6].copy_from_slice(&self.sets[1 - old]);
        }
        if changed & PS_CURRENT != 0 {
            self.stacks[self.mode()] = self.r[SP];
            self.r[SP] = self.stacks[usize::from(value >> 14)];
        }
        self.ps = value;
    }

    /// The PS that RTI and RTT load. Outside the kernel mode, a program cannot
    /// change the priority or give itself more rights.
    pub(crate) fn return_ps(&mut self, value: u16) {
        let new = if self.kernel() {
            value
        } else {
            let keep = PS_CURRENT | PS_PREVIOUS | PS_SET;
            value & !(PS_PRIORITY | keep) | self.ps & PS_PRIORITY | (self.ps | value) & keep
        };
        self.set_ps(new);
    }

    pub(crate) fn set_priority(&mut self, level: u16) {
        self.ps = self.ps & !PS_PRIORITY | level << 5;
    }

    /// Sets the condition codes of a result. An instruction does this before it
    /// writes the result: if the result goes to the PS, the PS gets the data and
    /// not the condition codes (TM, page II-3-8).
    pub(crate) fn set_cc(&mut self, cc: u16) {
        self.ps = self.ps & !PS_CC | cc;
    }

    /// The stack pointer of the previous mode.
    pub(crate) fn previous_sp(&mut self) -> &mut u16 {
        let mode = self.previous();
        if mode == self.mode() {
            &mut self.r[SP]
        } else {
            &mut self.stacks[mode]
        }
    }

    // ---- The memory ----------------------------------------------------------------

    fn physical(&mut self, address: u16, space: Space, write: bool) -> Access<u32> {
        self.last_address = address;
        self.mmu
            .physical(address, space, write, self.ps)
            .ok_or(Abort::Memory)
    }

    fn no_answer(&mut self, address: u32) -> Abort {
        self.error |= if address >= UNIBUS {
            ERR_TIMEOUT
        } else {
            ERR_MEMORY
        };
        Abort::Bus
    }

    /// An odd address is an error before the relocation.
    fn even(&mut self, address: u16) -> Access<()> {
        if address & 1 != 0 {
            self.error |= ERR_ODD;
            return Err(Abort::Bus);
        }
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn read(&mut self, bus: &mut impl Bus, space: Space, address: u16) -> Access<u16> {
        self.even(address)?;
        self.read_any(bus, space, address, false)
    }

    /// Reads an operand that the instruction writes after that.
    pub(crate) fn read_to_change<const B: bool>(
        &mut self,
        bus: &mut impl Bus,
        space: Space,
        address: u16,
    ) -> Access<u16> {
        if B {
            let word = self.read_any(bus, space, address, true)?;
            return Ok(byte_of(word, address));
        }
        self.even(address)?;
        self.read_any(bus, space, address, true)
    }

    #[inline(always)]
    fn read_any(
        &mut self,
        bus: &mut impl Bus,
        space: Space,
        address: u16,
        write: bool,
    ) -> Access<u16> {
        if let Some(pa) = self.mmu.hit(address, space, write, self.ps) {
            self.last_address = address;
            return read_bus(bus, space, pa & !1).ok_or_else(|| self.no_answer(pa & !1));
        }
        self.read_slowly(bus, space, address, write)
    }

    /// As [`Cpu::read_any`], with all that a reference does.
    #[inline(never)]
    fn read_slowly(
        &mut self,
        bus: &mut impl Bus,
        space: Space,
        address: u16,
        write: bool,
    ) -> Access<u16> {
        let pa = self.physical(address, space, write)? & !1;
        if pa >= IO_PAGE
            && let Some(word) = self.read_internal(pa)
        {
            bus.internal_read(pa, word);
            return Ok(word);
        }
        read_bus(bus, space, pa).ok_or_else(|| self.no_answer(pa))
    }

    pub(crate) fn read_byte(
        &mut self,
        bus: &mut impl Bus,
        space: Space,
        address: u16,
    ) -> Access<u16> {
        let word = self.read_any(bus, space, address, false)?;
        Ok(byte_of(word, address))
    }

    pub(crate) fn write(
        &mut self,
        bus: &mut impl Bus,
        space: Space,
        address: u16,
        word: u16,
    ) -> Access<()> {
        self.even(address)?;
        if let Some(pa) = self.mmu.hit(address, space, true, self.ps) {
            self.last_address = address;
            return bus.write(pa, word).ok_or_else(|| self.no_answer(pa));
        }
        let pa = self.physical(address, space, true)?;
        if pa >= IO_PAGE && self.write_internal(bus, pa, word, 0o177777) {
            bus.internal_write(pa, word, 0o177777);
            return Ok(());
        }
        bus.write(pa, word).ok_or_else(|| self.no_answer(pa))
    }

    pub(crate) fn write_byte(
        &mut self,
        bus: &mut impl Bus,
        space: Space,
        address: u16,
        byte: u16,
    ) -> Access<()> {
        let pa = self.physical(address, space, true)?;
        if pa >= IO_PAGE {
            let (word, mask) = if pa & 1 != 0 {
                (byte << 8, 0o177400)
            } else {
                (byte & 0o377, 0o377)
            };
            if self.write_internal(bus, pa & !1, word, mask) {
                bus.internal_write(pa & !1, word, mask);
                return Ok(());
            }
        }
        bus.write_byte(pa, byte as u8)
            .ok_or_else(|| self.no_answer(pa))
    }

    /// The registers of the processor in the I/O page.
    /// Those of the memory system (177740 to 177752) and of the Unibus map are
    /// not here: they are behind [`Bus`].
    fn read_internal(&self, address: u32) -> Option<u16> {
        Some(match address & 0o17777 {
            0o17570 => self.switches,
            0o17760 => self.size,
            0o17762 => 0,
            0o17764 => self.system_id,
            0o17766 => self.error,
            0o17770 => self.micro_break,
            0o17772 => self.pirq,
            0o17774 => self.stack_limit,
            0o17776 => self.ps,
            _ => return self.mmu.read(address),
        })
    }

    /// Writes the bits of `mask`. Returns false if the address is not a
    /// register of the processor.
    fn write_internal(&mut self, bus: &mut impl Bus, address: u32, word: u16, mask: u16) -> bool {
        let merge = |old: u16| old & !mask | word & mask;
        match address & 0o17777 {
            0o17570 => self.display = merge(self.display),
            0o17760 | 0o17762 | 0o17764 => {}
            // A write of any value clears it.
            0o17766 => self.error = 0,
            0o17770 => self.micro_break = merge(self.micro_break) & 0o377,
            0o17772 => self.set_pirq(merge(self.pirq)),
            0o17774 => self.stack_limit = merge(self.stack_limit) & 0o177400,
            0o17776 => {
                // Table B, item 14: a write does not change the T bit.
                self.set_ps(merge(self.ps) & !PS_T | self.ps & PS_T);
            }
            _ => {
                let map = self.mmu.unibus_map();
                let register = self.mmu.write(address, word, mask);
                if self.mmu.unibus_map() != map {
                    bus.unibus_map(!map);
                }
                return register;
            }
        }
        true
    }

    /// Bits 7 to 5 and 3 to 1 give the highest level of bits 15 to 9.
    fn set_pirq(&mut self, value: u16) {
        let requests = value & 0o177000;
        let level = if requests == 0 {
            0
        } else {
            7 - requests.leading_zeros() as u16
        };
        self.pirq = requests | level << 5 | level << 1;
    }

    // ---- The stack -----------------------------------------------------------------

    /// The check of a write that R6 addresses, in kernel mode (TM, page II-6-8).
    pub(crate) fn check_stack(&mut self, address: u16) -> Access<()> {
        if !self.kernel() || address >= self.stack_limit.saturating_add(0o400) && address < 0o177776
        {
            return Ok(());
        }
        if address >= self.stack_limit + 0o340 && address < 0o177776 {
            self.error |= ERR_YELLOW;
            self.yellow = true;
            return Ok(());
        }
        self.error |= ERR_RED;
        Err(Abort::RedZone)
    }

    pub(crate) fn push(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        self.mmu.changed(SP, -2);
        self.r[SP] = self.r[SP].wrapping_sub(2);
        self.check_stack(self.r[SP])?;
        self.write(bus, Space::D, self.r[SP], word)
    }

    /// The pushes of a trap. The SP and MMR1 have both changes also if the first
    /// push has an error (EKBE, at 56710).
    fn push_ps_and_pc<const CHECK: bool>(
        &mut self,
        bus: &mut impl Bus,
        ps: u16,
        pc: u16,
    ) -> Access<()> {
        let sp = self.r[SP];
        self.r[SP] = sp.wrapping_sub(4);
        self.mmu.changed(SP, -2);
        self.mmu.changed(SP, -2);
        for (address, word) in [(sp.wrapping_sub(2), ps), (sp.wrapping_sub(4), pc)] {
            if CHECK {
                self.check_stack(address)?;
            }
            self.write(bus, Space::D, address, word)?;
        }
        Ok(())
    }

    /// The SP does not change if the read has an error, as in SIMH. No
    /// document gives this case.
    pub(crate) fn pop(&mut self, bus: &mut impl Bus) -> Access<u16> {
        let word = self.read(bus, Space::D, self.r[SP])?;
        self.mmu.changed(SP, 2);
        self.r[SP] = self.r[SP].wrapping_add(2);
        Ok(word)
    }

    // ---- Traps and interrupts --------------------------------------------------------

    /// Does the traps and the interrupts that wait at the end of an
    /// instruction, in the order of their priority (Handbook, page 5-3).
    /// The next step starts with a trap or an interrupt, if no device changes before it.
    pub fn trap_waits(&self, bus: &impl Bus) -> bool {
        let priority = (self.ps >> 5 & 7) as u8;
        let level = self.request(bus);
        !self.hold
            && (self.mmu.trap || self.yellow || self.fpp.trap || self.trace || level > priority)
    }

    /// Returns true if the next instruction can start.
    ///
    /// If a vector does not raise the priority, its trap comes again before the
    /// first instruction of the handler, without an end. Thus the number of the
    /// traps has a limit, and the caller gets the control back.
    #[inline]
    pub fn service(&mut self, bus: &mut impl Bus) -> bool {
        let waits = self.hold | self.mmu.trap | self.yellow | self.fpp.trap | self.trace;
        let priority = (self.ps >> 5 & 7) as u8;
        if !waits && self.pirq == 0 && self.state == State::Run && bus.request() <= priority {
            return true;
        }
        self.service_now(bus)
    }

    /// As [`Cpu::service`], if something waits.
    fn service_now(&mut self, bus: &mut impl Bus) -> bool {
        if std::mem::take(&mut self.hold) {
            return true;
        }
        for _ in 0..MAX_TRAPS {
            if self.state == State::Halt {
                return false;
            }
            let priority = (self.ps >> 5 & 7) as u8;
            let program = self.program_level();
            let device = bus.request();
            let vector = if std::mem::take(&mut self.mmu.trap) {
                VECTOR_MEMORY
            } else if self.yellow {
                bus.error();
                VECTOR_ERROR
            } else if std::mem::take(&mut self.fpp.trap) {
                VECTOR_FLOATING
            } else if program > priority && program >= device {
                VECTOR_PIRQ
            } else if device > priority {
                bus.acknowledge(device)
            } else if self.trace && self.state != State::Wait {
                // Table B, item 13: the T bit does not end a WAIT.
                VECTOR_TRACE
            } else {
                return self.state == State::Run;
            };
            self.state = State::Run;
            bus.trap(self);
            self.trap(bus, vector, true);
        }
        false
    }

    /// Ends the instruction that caused `abort`.
    pub(crate) fn abort(&mut self, bus: &mut impl Bus, abort: Abort) {
        if !matches!(abort, Abort::Trap(_)) {
            bus.error();
        }
        match abort {
            Abort::Trap(vector) => self.trap(bus, vector, false),
            Abort::Bus => self.trap(bus, VECTOR_ERROR, true),
            Abort::Memory => self.trap(bus, VECTOR_MEMORY, true),
            Abort::RedZone => self.fatal_stack_error(bus, self.ps, self.r[PC]),
        }
    }

    /// Loads the PC and the PS from a vector, and saves the old ones on the
    /// stack of the new mode. The previous mode is then the old mode. `record` is
    /// off for a trap that the instruction itself causes: MMR2 keeps its address.
    fn trap(&mut self, bus: &mut impl Bus, vector: u16, record: bool) {
        let (old_ps, old_pc) = (self.ps, self.r[PC]);
        // The pushes of a yellow zone trap cause no second one (Handbook, page 5-4).
        // After a trap with a higher priority, it still waits.
        let block = vector == VECTOR_ERROR && std::mem::take(&mut self.yellow);
        self.trace = false;
        let (mut vector, mut record) = (vector, record);
        for _ in 0..MAX_TRAPS {
            if record {
                self.mmu.start_service(vector);
            }
            let saved = self
                .enter(bus, vector, old_ps)
                .and_then(|()| self.push_ps_and_pc::<true>(bus, old_ps, old_pc));
            if block {
                self.yellow = false;
            }
            // An error on another stack than that of the kernel is a new trap, with
            // the first PS and PC (TM, page II-6-5, "PS restore").
            let Err(error) = saved else { return };
            bus.error();
            vector = match error {
                Abort::Memory if !self.kernel() => VECTOR_MEMORY,
                _ if !self.kernel() => VECTOR_ERROR,
                _ => return self.fatal_stack_error(bus, old_ps, old_pc),
            };
            record = true;
        }
        // The trap causes itself, without an end: only the operator can stop that
        // (Handbook, page 6-10).
        self.state = State::Halt;
    }

    fn enter(&mut self, bus: &mut impl Bus, vector: u16, old_ps: u16) -> Access<()> {
        let pc = self.read(bus, Space::Vector, vector)?;
        let ps = self.read(bus, Space::Vector, vector + 2)?;
        self.set_ps(ps & !PS_PREVIOUS | old_ps >> 2 & PS_PREVIOUS);
        self.r[PC] = pc;
        Ok(())
    }

    /// A red zone, or an odd or missing kernel stack: the kernel stack is at 4, and
    /// the old PC and PS go to 0 and 2 (Handbook, page 5-4). A kernel stack that the
    /// memory management does not permit is the same, as in SIMH. No document
    /// gives this case.
    fn fatal_stack_error(&mut self, bus: &mut impl Bus, old_ps: u16, old_pc: u16) {
        self.yellow = false;
        self.trace = false;
        self.r[SP] = 4;
        self.mmu.start_service(VECTOR_ERROR);
        // The vector can also select another stack (EKBE, at 76666).
        let saved = self
            .enter(bus, VECTOR_ERROR, old_ps)
            .and_then(|()| self.push_ps_and_pc::<false>(bus, old_ps, old_pc));
        if saved.is_err() {
            self.state = State::Halt;
        }
    }

    // ---- The step ------------------------------------------------------------------

    /// Does the waiting traps and one instruction.
    pub fn step(&mut self, bus: &mut impl Bus) -> State {
        if self.service(bus) {
            self.execute(bus);
        }
        self.state
    }

    /// Does the trap of an interrupt whose vector the caller has.
    pub fn interrupt(&mut self, bus: &mut impl Bus, vector: u16) {
        self.trap(bus, vector, true);
    }

    /// Does one instruction. The caller called [`Cpu::service`] before.
    pub fn execute(&mut self, bus: &mut impl Bus) {
        self.mmu.start(self.r[PC]);
        match self.fetch(bus).and_then(|word| self.instruction(bus, word)) {
            Ok(()) => {}
            Err(abort) => self.abort(bus, abort),
        }
    }

    /// Reads the word at the PC. The PC changes also if the read has an error
    /// (Table B, item 28).
    #[inline(always)]
    pub(crate) fn fetch(&mut self, bus: &mut impl Bus) -> Access<u16> {
        let address = self.r[PC];
        self.r[PC] = address.wrapping_add(2);
        self.read(bus, Space::I, address)
    }

    pub(crate) fn halt_error(&mut self) {
        self.error |= ERR_HALT;
    }

    /// RESET: clears the registers that INIT clears, and the devices.
    pub(crate) fn init(&mut self, bus: &mut impl Bus) {
        self.stack_limit = 0;
        self.pirq = 0;
        self.mmu.init();
        self.fpp.init();
        bus.unibus_map(false);
        bus.reset();
    }
}
