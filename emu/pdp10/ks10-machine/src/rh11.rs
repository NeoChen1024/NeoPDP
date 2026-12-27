//! The memory of the KS10 for the transfers of the disk RH11 (`unibus_devices::rh11`,
//! docs/pdp10/machine.md).
//!
//! The word count counts words of 18 bits, two for each KS10 word (disk.1228: -4000 for
//! a block of 2000 words) **[its]**. The disk image has 8 bytes for each KS10 word.

use pdp10::W36;
use unibus_devices::rh11::{DriveType, Words};

use crate::memory::Memory;
use crate::unibus::Uba;

/// The bytes of a full RP06 image.
pub const IMAGE_BYTES: u64 = DriveType::Rp06.image_bytes(Words::Bits18);

/// The memory through the map of a Unibus adapter.
pub(crate) struct Mapped<'a> {
    pub uba: &'a Uba,
    pub mem: &'a mut Memory,
}

impl Mapped<'_> {
    /// Calls `one` for each part of a transfer: the KS10 word, whether it is the right
    /// half, the place in `data`, and the number of halves, 1 or 2. Most transfers have
    /// the halves of a word of the disk in one word of the memory: they move together.
    fn each(
        &mut self,
        address: u32,
        step: u32,
        words: usize,
        mut one: impl FnMut(&mut Self, usize, bool, usize, usize) -> Option<()>,
    ) -> usize {
        let whole_words = step == 2 && self.mem.whole_words();
        let mut n = 0;
        while n < words {
            let place = (address + step * n as u32) & 0o777_777;
            let Some((word, right)) = self.uba.map(place) else {
                break;
            };
            let halves = if whole_words && n % 2 == 0 && !right && n + 1 < words {
                2
            } else {
                1
            };
            if one(self, word, right, n, halves).is_none() {
                break;
            }
            n += halves;
        }
        n
    }
}

/// The KS10 word of the image that has word `n` of 18 bits.
fn word_of(data: &[u8], n: usize) -> W36 {
    let bytes = data[n / 2 * 8..][..8].try_into().unwrap_or_default();
    W36::wrap(u64::from_le_bytes(bytes) & 0o777777_777777)
}

impl unibus_devices::Memory for Mapped<'_> {
    fn load(&mut self, address: u32, step: u32, data: &mut [u8], words: usize) -> usize {
        self.each(address, step, words, |m, word, right, n, halves| {
            let got = m.uba.dma_read(m.mem, word)?;
            let old = word_of(data, n);
            let half = if right { got.rh() } else { got.lh() };
            let new = match (halves, n % 2) {
                (2, _) => got,
                (_, 0) => W36::from_halves(half, old.rh()),
                _ => W36::from_halves(old.lh(), half),
            };
            data[n / 2 * 8..][..8].copy_from_slice(&new.get().to_le_bytes());
            Some(())
        })
    }

    fn store(&mut self, address: u32, step: u32, data: &[u8], words: usize) -> usize {
        self.each(address, step, words, |m, word, right, n, halves| {
            let new = word_of(data, n);
            if halves == 2 {
                return m.mem.device_write(word, new).then_some(());
            }
            let half = if n % 2 == 0 { new.lh() } else { new.rh() };
            m.uba.dma_write_half(m.mem, word, right, half)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devregs::{rh11 as r, uba::page::W_VAL};
    use unibus_devices::rh11::{Model, Rh11};

    // A transfer of whole words has the result of one in halves: the memory, the
    // disk and the registers. With the log of the device writes, a transfer is in
    // halves. The addresses, the counts and the pages are random: odd halves,
    // more than one sector, pages that are not valid, and the end of the memory.
    #[test]
    fn whole_words_are_as_halves() {
        const DISK: usize = 8; // sectors
        let mut x = 1u64;
        let mut next = move |n: u64| {
            x = x
                .wrapping_mul(0x5851_F42D_4C95_7F2D)
                .wrapping_add(0x1405_7B7E_F767_814F);
            (x >> 33) % n
        };
        let image: Vec<u8> = (0..DISK * 128)
            .flat_map(|_| (next(1 << 31) << 5 | next(32)).to_le_bytes())
            .collect();
        let path = |n| std::env::temp_dir().join(format!("rh11-{}-{n}", std::process::id()));
        let mut all = [0, 1].map(|n| {
            std::fs::write(path(n), &image).unwrap();
            let f = std::fs::File::options()
                .read(true)
                .write(true)
                .open(path(n))
                .unwrap();
            let mut rh = Rh11::new(Model::Rh11, Words::Bits18, 1_000_000_000);
            rh.attach(0, DriveType::Rp06, f, false);
            let mut mem = Memory::new(1024);
            mem.log_device_writes(n == 1);
            (rh, Uba::default(), mem)
        });
        let (mut errors, mut wholes) = (0, 0);
        for _ in 0..2000 {
            let pages = [0, 1].map(|_| match next(8) {
                0 => 0,
                1 => W_VAL | 2,
                _ => W_VAL | next(2),
            });
            let ba = 2 * next(2048) as u16;
            let most = [8, 700][next(2) as usize];
            let wc = (1 + next(most)) as u16;
            let sector = next(DISK as u64 - 3) as u16;
            let cmd = [r::cs1_cmd::READ, r::cs1_cmd::WRITE][next(2) as usize];
            let got = all.each_mut().map(|(rh, uba, mem)| {
                uba.page[..2].copy_from_slice(&pages);
                for (reg, v) in [
                    (r::CS2, r::cs2::CLR),
                    (r::BA, ba),
                    (r::WC, wc.wrapping_neg()),
                    (r::DA, sector),
                    (r::CS1, cmd),
                ] {
                    rh.write(reg, v, !0, 0);
                }
                rh.event(u64::MAX, &mut Mapped { uba, mem });
                let log = mem.take_device_log().len();
                let regs = [r::BA, r::WC, r::DA, r::CS1, r::CS2, r::DS].map(|a| rh.read(a, 0));
                (regs, mem.data().into_owned(), log)
            });
            assert_eq!(
                got[0].0, got[1].0,
                "BA {ba:o}, {wc} halves, pages {pages:?}"
            );
            assert_eq!(
                got[0].1, got[1].1,
                "BA {ba:o}, {wc} halves, pages {pages:?}"
            );
            errors += u32::from(got[0].0[3] & r::cs1::TRE != 0);
            wholes += got[1].2;
        }
        assert!(errors > 100 && wholes > 10_000, "{errors} {wholes}");
        let [a, b] = [0, 1].map(|n| std::fs::read(path(n)).unwrap());
        assert!(a == b && a != image);
        for n in [0, 1] {
            std::fs::remove_file(path(n)).unwrap();
        }
    }
}
