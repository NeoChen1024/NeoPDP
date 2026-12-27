//! Devices of the Unibus that know no machine.
//!
//! A machine puts a device at an address, and gives it the reads and writes of its
//! registers: the offset from that address, and for a write the mask of the bits (a
//! byte or the word). All devices have the same functions for the time:
//!
//! - `next` gives the first time at which the device has work, if the program does not
//!   write its registers. `event` does the work that is due.
//! - The unit of the time is a choice of the machine. A device gets the number of units
//!   in one second when it is made.
//!
//! A request for an interrupt is a public field. The machine has the vector and the
//! level. It calls `acknowledge` when the processor takes the interrupt, or clears the
//! field if the device has no such function.
//!
//! A device that moves data gets the memory of the machine with the call of `event`.

#[rustfmt::skip]
pub mod devregs;
pub mod deuna;
pub mod dz11;
pub mod rh11;
pub mod tape;

/// The memory, as a device sees it. A transfer moves the words at `address`, `address` +
/// `step` and so on. `data` has them in the form of the image of the device. The result is
/// the number of the words before the first one that got no answer.
pub trait Memory {
    /// From the memory to `data`.
    fn load(&mut self, address: u32, step: u32, data: &mut [u8], words: usize) -> usize;
    /// From `data` to the memory.
    fn store(&mut self, address: u32, step: u32, data: &[u8], words: usize) -> usize;
}
