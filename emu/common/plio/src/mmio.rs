//! Memory mappings of the PL registers and of physical memory.
//!
//! This is the only module of the workspace with `unsafe` code (AGENTS.md).
//! All functions outside it are safe: a [`Mapping`] checks each offset
//! against its length and alignment.
//!
//! Two kinds of mapping are used:
//! - The register window of a UIO device (`/dev/uioN`, map 0).
//! - Physical memory through `/dev/mem` opened with `O_SYNC`. On the board,
//!   Linux then maps it without the CPU cache. The reserved region of the
//!   board interface is mapped this way (see `docs/pl-interface.md` of the
//!   board repository, and `docs/pdp10/architecture.md`: the PS maps the guest
//!   memory without the CPU cache).

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::ptr::NonNull;

/// A shared memory mapping of a file, with volatile accesses.
#[derive(Debug)]
pub struct Mapping {
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: the mapping is plain memory or device registers; it has no thread
// affinity. The accesses are volatile and do not create references.
unsafe impl Send for Mapping {}

impl Mapping {
    /// Map `len` bytes of `file` from `offset`, for reading and writing,
    /// shared with other processes and with the device.
    pub fn new(file: &File, offset: u64, len: usize) -> io::Result<Self> {
        if len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "mapping of length 0",
            ));
        }
        let off = libc::off_t::try_from(offset)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "offset too large"))?;
        // SAFETY: a new mapping at an address that the kernel selects; it does
        // not change memory that Rust owns. The file descriptor is valid for
        // the call.
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                off,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let ptr = NonNull::new(p.cast::<u8>())
            .ok_or_else(|| io::Error::other("mmap gave a null pointer"))?;
        Ok(Mapping { ptr, len })
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Always false: a mapping has a length of 1 byte or more.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Read eight 32-bit words from byte offset `off` on, in the order of their addresses. On the board, this is one
    /// instruction, so the bus moves them in bursts. Panics if they are not inside the mapping or `off` is not a multiple
    /// of 32.
    pub fn read_burst(&self, off: usize) -> [u32; 8] {
        self.check(off, 32);
        let mut w = [0; 8];
        #[cfg(target_arch = "arm")]
        // SAFETY: check() keeps the words inside the mapping and aligned. LDM only reads them.
        unsafe {
            std::arch::asm!(
                "ldmia {p}, {{r0-r5, r8, r10}}",
                p = in(reg) self.ptr.as_ptr().add(off),
                out("r0") w[0], out("r1") w[1], out("r2") w[2], out("r3") w[3],
                out("r4") w[4], out("r5") w[5], out("r8") w[6], out("r10") w[7],
                options(nostack, preserves_flags, readonly)
            );
        }
        #[cfg(not(target_arch = "arm"))]
        for (k, w) in w.iter_mut().enumerate() {
            *w = self.read32(off + 4 * k);
        }
        w
    }

    fn check(&self, off: usize, size: usize) {
        assert!(
            off.is_multiple_of(size) && off.checked_add(size).is_some_and(|end| end <= self.len),
            "access of {size} bytes at offset {off:#x} outside a mapping of {:#x} bytes, or not aligned",
            self.len
        );
    }

    /// Read the 16-bit word at byte offset `off`. Panics if `off` is outside
    /// the mapping or not a multiple of 2.
    pub fn read16(&self, off: usize) -> u16 {
        self.check(off, 2);
        // SAFETY: check() keeps the access inside the mapping and aligned.
        unsafe { self.ptr.as_ptr().add(off).cast::<u16>().read_volatile() }
    }

    /// Write the 16-bit word at byte offset `off`. Panics as [`Self::read16`].
    pub fn write16(&self, off: usize, value: u16) {
        self.check(off, 2);
        // SAFETY: check() keeps the access inside the mapping and aligned.
        unsafe {
            self.ptr
                .as_ptr()
                .add(off)
                .cast::<u16>()
                .write_volatile(value)
        }
    }

    /// Read the 32-bit word at byte offset `off`. Panics if `off` is outside
    /// the mapping or not a multiple of 4.
    pub fn read32(&self, off: usize) -> u32 {
        self.check(off, 4);
        // SAFETY: check() keeps the access inside the mapping and aligned.
        unsafe { self.ptr.as_ptr().add(off).cast::<u32>().read_volatile() }
    }

    /// Write the 32-bit word at byte offset `off`. Panics as [`Self::read32`].
    pub fn write32(&self, off: usize, value: u32) {
        self.check(off, 4);
        // SAFETY: check() keeps the access inside the mapping and aligned.
        unsafe {
            self.ptr
                .as_ptr()
                .add(off)
                .cast::<u32>()
                .write_volatile(value)
        }
    }

    /// Read the 64-bit word at byte offset `off` with one access. Panics if
    /// `off` is outside the mapping or not a multiple of 8.
    pub fn read64(&self, off: usize) -> u64 {
        self.check(off, 8);
        // SAFETY: check() keeps the access inside the mapping and aligned.
        unsafe { self.ptr.as_ptr().add(off).cast::<u64>().read_volatile() }
    }

    /// Write the 64-bit word at byte offset `off`. Panics as [`Self::read64`].
    pub fn write64(&self, off: usize, value: u64) {
        self.check(off, 8);
        // SAFETY: check() keeps the access inside the mapping and aligned.
        unsafe {
            self.ptr
                .as_ptr()
                .add(off)
                .cast::<u64>()
                .write_volatile(value)
        }
    }

    /// Read many bytes from byte offset `off` on. A mapping without the CPU cache needs half of the
    /// time of [`Mapping::read64`], because the copy reads 32 bytes with one instruction.
    pub fn read_bytes(&self, off: usize, data: &mut [u8]) {
        self.check_range(off, data.len());
        // SAFETY: the range is inside of the mapping, and `data` is memory of the process.
        unsafe {
            std::ptr::copy_nonoverlapping(self.ptr.as_ptr().add(off), data.as_mut_ptr(), data.len())
        }
    }

    /// Write many bytes from byte offset `off` on.
    pub fn write_bytes(&self, off: usize, data: &[u8]) {
        self.check_range(off, data.len());
        // SAFETY: as in `read_bytes`.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr.as_ptr().add(off), data.len())
        }
    }

    fn check_range(&self, off: usize, len: usize) {
        assert!(
            off.checked_add(len).is_some_and(|end| end <= self.len),
            "{len} bytes at {off:#x} of a mapping of {:#x} bytes",
            self.len
        );
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: ptr and len are the values of the successful mmap; the
        // mapping is not used after this.
        unsafe {
            libc::munmap(self.ptr.as_ptr().cast(), self.len);
        }
    }
}

/// Complete all earlier memory accesses before the next one. Use it after the
/// CPU writes to a non-cached mapping and before a register write that makes
/// the PL read that memory: the writes can wait in a write buffer.
pub fn barrier() {
    #[cfg(target_arch = "arm")]
    // SAFETY: DSB has no operands and changes no register.
    unsafe {
        std::arch::asm!("dsb sy", options(nostack, preserves_flags));
    }
    #[cfg(not(target_arch = "arm"))]
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
}

/// Open `/dev/mem` with `O_SYNC`.
pub fn open_dev_mem() -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_SYNC)
        .open("/dev/mem")
}

/// Map `len` bytes of physical memory from `addr` (a multiple of the page size).
pub fn map_phys(addr: u64, len: usize) -> io::Result<Mapping> {
    Mapping::new(&open_dev_mem()?, addr, len)
}

/// Read one 32-bit register of the PS at physical address `addr`.
pub fn read_phys32(addr: u64) -> io::Result<u32> {
    let page = addr & !0xFFF;
    let m = map_phys(page, 0x1000)?;
    Ok(m.read32(usize::try_from(addr - page).unwrap_or(0)))
}

/// The first CPU of a list of Linux, for example `1` or `2-3,5`.
fn first_cpu(list: &str) -> Option<usize> {
    list.trim().split([',', '-']).next()?.parse().ok()
}

/// Give this thread the CPU that Linux keeps free (`isolcpus`), if there is one. Linux itself puts no thread there.
///
/// The threads that this one starts later also have this CPU, but not those from before.
pub fn take_isolated_cpu() -> io::Result<()> {
    let list = std::fs::read_to_string("/sys/devices/system/cpu/isolated")?;
    let Some(cpu) = first_cpu(&list).filter(|&n| n < libc::CPU_SETSIZE as usize) else {
        return Ok(());
    };
    // SAFETY: the set is plain bits, `cpu` is one of them, and the call only reads the set.
    let result = unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_SET(cpu, &mut set);
        libc::sched_setaffinity(0, size_of::<libc::cpu_set_t>(), &raw const set)
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn lists_of_cpus() {
        assert_eq!(first_cpu("\n"), None);
        assert_eq!(first_cpu("1\n"), Some(1));
        assert_eq!(first_cpu("2-3,5\n"), Some(2));
        assert_eq!(first_cpu("4,6\n"), Some(4));
    }

    fn temp_file(tag: &str, len: usize) -> (File, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("plio-mmio-{tag}-{}", std::process::id()));
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        f.write_all(&vec![0u8; len]).unwrap();
        (f, path)
    }

    #[test]
    fn read_write_through_a_file_mapping() {
        let (f, path) = temp_file("rw", 8192);
        let m = Mapping::new(&f, 4096, 4096).unwrap();
        m.write32(0, 0x1234_5678);
        m.write32(4092, 0xDEAD_BEEF);
        assert_eq!(m.read32(0), 0x1234_5678);
        assert_eq!(m.read32(4092), 0xDEAD_BEEF);
        m.write16(4090, 0xA5C3);
        assert_eq!(m.read16(4090), 0xA5C3);
        assert_eq!(m.read32(4092), 0xDEAD_BEEF);
        drop(m);
        let data = std::fs::read(&path).unwrap();
        assert_eq!(&data[4096..4100], &0x1234_5678u32.to_ne_bytes());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_burst_has_the_order_of_the_addresses() {
        let (f, path) = temp_file("burst", 4096);
        let m = Mapping::new(&f, 0, 4096).unwrap();
        for k in 0..1024 {
            m.write32(4 * k, 0x0101_0000 + k as u32);
        }
        for off in [0, 32, 4064] {
            let first = 0x0101_0000 + off as u32 / 4;
            assert_eq!(m.read_burst(off), std::array::from_fn(|k| first + k as u32));
        }
        drop(m);
        std::fs::remove_file(path).unwrap();
    }

    // read_phys32 maps PS registers at offsets above 2 GiB of /dev/mem; the
    // offset must survive the 32-bit ABI of the board.
    #[test]
    fn mapping_above_2_gib() {
        let path = std::env::temp_dir().join(format!("plio-mmio-sparse-{}", std::process::id()));
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        f.set_len(0xF800_8000).unwrap();
        let m = Mapping::new(&f, 0xF800_7000, 0x1000).unwrap();
        m.write32(0xC, 0x0000_0004);
        drop(m);
        let m = Mapping::new(&f, 0xF800_7000, 0x1000).unwrap();
        assert_eq!(m.read32(0xC), 4);
        drop(m);
        drop(f);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn words_of_64_bits() {
        let (f, path) = temp_file("w64", 4096);
        let m = Mapping::new(&f, 0, 4096).unwrap();
        m.write64(8, 0x0123_4567_89AB_CDEF);
        assert_eq!(m.read64(8), 0x0123_4567_89AB_CDEF);
        assert_eq!(
            m.read32(8),
            u32::from_ne_bytes(
                0x0123_4567_89AB_CDEFu64.to_ne_bytes()[..4]
                    .try_into()
                    .unwrap()
            )
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    #[should_panic(expected = "not aligned")]
    fn unaligned_64_bit_access_panics() {
        let (f, path) = temp_file("u64", 4096);
        let m = Mapping::new(&f, 0, 4096).unwrap();
        std::fs::remove_file(path).unwrap();
        m.read64(4);
    }

    #[test]
    #[should_panic(expected = "outside a mapping")]
    fn access_outside_panics() {
        let (f, path) = temp_file("outside", 4096);
        let m = Mapping::new(&f, 0, 4096).unwrap();
        std::fs::remove_file(path).unwrap();
        m.read32(4096);
    }

    #[test]
    #[should_panic(expected = "not aligned")]
    fn unaligned_access_panics() {
        let (f, path) = temp_file("unaligned", 4096);
        let m = Mapping::new(&f, 0, 4096).unwrap();
        std::fs::remove_file(path).unwrap();
        m.write32(2, 0);
    }
}
