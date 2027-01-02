//! Where a design is: the board, or a Verilator model as a child process.

use std::fs::{File, TryLockError};
use std::path::Path;

use crate::afi::{Afi, Channel};
use crate::board;
use crate::core::Core;
use crate::mmio::Mapping;
use crate::sim::PipeRegs;
use crate::{Field, Mem, Reg};

/// A core, and the memory that it uses.
pub struct Place {
    pub core: Core,
    pub memory: Mapping,
}

/// What a design has, from its register map.
pub struct Design {
    /// The size of the register window in bytes.
    pub window: usize,
    /// The bus address and the size of the region of the memory.
    pub base: u32,
    pub size: u32,
    /// The registers that tell the design, with their values.
    pub id: (Reg, u32),
    pub version: (Reg, u32),
    pub link: Link,
    /// The two halves of the counter of the clocks.
    pub clocks: [Reg; 2],
    pub trace: Mem,
    pub trace_position: Reg,
    /// The brightness of the lamps of the front panel.
    pub lamps: Mem,
}

/// The start and the stop of a core (rtl/common/pl/pl_link.sv), from its register map.
pub struct Link {
    pub command: Reg,
    /// The command to stop.
    pub stop: u32,
    pub status: Reg,
    /// 0 while the core runs, else the reason of its stop.
    pub state: Field,
    pub bus_error: Field,
    /// The instructions of this run.
    pub done: Field,
    /// Lines of the memory that go out of the caches: the first one, and their number.
    pub forget: Reg,
    pub line: Field,
    pub lines: Field,
}

/// Take the PL for this program. Two programs that use the core at the same
/// time write each other's guest memory and registers. The lock is that of
/// `flock` on `/dev/mem`, so it ends with the program.
fn lock() -> Result<File, String> {
    let e = |e: std::io::Error| format!("/dev/mem: {e}");
    let f = File::open("/dev/mem").map_err(e)?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(TryLockError::WouldBlock) => Err("another program uses the core in the PL".into()),
        Err(TryLockError::Error(x)) => Err(e(x)),
    }
}

/// The board. The memory is the first `bytes` of the region.
pub fn on_board(design: &'static Design, bytes: usize) -> Result<Place, String> {
    let e = |e: board::BoardError| e.to_string();
    let lock = lock()?;
    board::check_pl_ready().map_err(e)?;
    // With 32-bit data on the port, the 64-bit writes of the core can stop the PS
    // (docs/pdp10/unknowns.md). `crate::afi` tells why this program cannot change it.
    let wide = Afi::open()
        .and_then(|a| Ok(!a.is_32bit(0, Channel::Read)? && !a.is_32bit(0, Channel::Write)?));
    if !wide.map_err(|e| format!("the AFI registers: {e}"))? {
        return Err("the port HP0 has 32-bit data: only a reset of the PS changes it".into());
    }
    let regs = board::RegWindow::open("pl", design.window).map_err(e)?;
    let memory = board::map_region(design.base.into(), design.size as usize, bytes).map_err(e)?;
    let core = Core::new(Box::new(regs), design, Some(lock))?;
    Ok(Place { core, memory })
}

/// The model `program`. The memory is a file that has no name after the start.
pub fn on_model(design: &'static Design, program: &Path, bytes: usize) -> Result<Place, String> {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("plio-model-{}-{n}", std::process::id());
    let path = std::env::temp_dir().join(name);
    let e = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(e)?;
    let made = (|| {
        file.set_len(bytes as u64).map_err(e)?;
        let memory = Mapping::new(&file, 0, bytes).map_err(e)?;
        let (p, m) = (program.to_string_lossy(), path.to_string_lossy());
        let regs = PipeRegs::spawn(&p, &[&m]).map_err(|e| format!("{p}: {e}"))?;
        // The first answer comes after the model has opened the file.
        let core = Core::new(Box::new(regs), design, None).map_err(|e| format!("{p}: {e}"))?;
        Ok(Place { core, memory })
    })();
    std::fs::remove_file(&path).map_err(e)?;
    made
}
