//! Where a design is: the board, or a Verilator model as a child process.

use std::fs::{File, TryLockError};
use std::path::Path;

use crate::Regs;
use crate::afi::{Afi, Channel};
use crate::board;
use crate::mmio::Mapping;
use crate::sim::PipeRegs;

/// The registers of a design, and the memory that it uses.
pub struct Place {
    pub regs: Box<dyn Regs + Send>,
    pub memory: Mapping,
    /// The PL of the board is for this program ([`lock`]) as long as this file is open.
    pub lock: Option<File>,
}

/// What a design has, from its register map.
pub struct Design {
    /// The size of the register window in bytes.
    pub window: usize,
    /// The offset of a register that always has an answer.
    pub id: usize,
    /// The bus address and the size of the region of the memory.
    pub base: u32,
    pub size: u32,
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
pub fn on_board(design: &Design, bytes: usize) -> Result<Place, String> {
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
    Ok(Place {
        regs: Box::new(regs),
        memory,
        lock: Some(lock),
    })
}

/// The model `program`. The memory is a file that has no name after the start.
pub fn on_model(design: &Design, program: &Path, bytes: usize) -> Result<Place, String> {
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
        let mut regs = PipeRegs::spawn(&p, &[&m]).map_err(|e| format!("{p}: {e}"))?;
        // The answer comes after the model has opened the file.
        regs.read32(design.id);
        match regs.fault() {
            Some(f) => Err(format!("{p}: {f}")),
            None => Ok(Place {
                regs: Box::new(regs),
                memory,
                lock: None,
            }),
        }
    })();
    std::fs::remove_file(&path).map_err(e)?;
    made
}
