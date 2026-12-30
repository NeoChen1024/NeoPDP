//! The inputs that only the KS10 has.

use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::path::PathBuf;

use engine::{Kind, Pace, Stamped};
use ks10_machine::imp::Address;
use ks10_machine::time::Increment;
use ks10_panel::table::{CHAOS, IMP};
use pdp10::W36;
use serde::{Deserialize, Serialize};

use crate::cmd::Space;
use crate::cpu::{self, Cpu};
use crate::debug::{BUILT_IN, microcode_note};
use crate::ks10::{self, Engine, Input};

/// The highest rate: instructions for each millisecond of virtual time
/// (1000 MIPS).
pub const MAX_PER_MS: u64 = 1_000_000;

/// An input that only the KS10 has, as the record file has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Own {
    /// A boot command: `BT` or `MT`, or with `keep_microcode` `LB` or
    /// `MB`; `diag` selects the diagnostic pre-boot of a disk (`BT 1`).
    Boot {
        kind: Kind,
        unit: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        diag: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_microcode: bool,
    },
    /// Load the control RAM from a file of the host (`microcode load`,
    /// `run --microcode`), then start the microcode.
    Microcode {
        path: PathBuf,
        /// The SHA-256 of the file; a record has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
    Start {
        space: Space,
        addr: u32,
    },
    Deposit {
        space: Space,
        addr: u32,
        word: u64,
    },
    /// Complement bits of a stored word (docs/pdp10/memory-word.md, "Errors
    /// and injection").
    Inject {
        space: Space,
        addr: u32,
        data: u64,
        check: u8,
    },
    /// The address of the CH11 (`[chaosnet] address`), before the boot.
    ChaosAddress(u16),
    /// A message for the CH11, with its 3 last words: destination, source,
    /// check word.
    Chaos(Vec<u16>),
    /// The IP address that the IMP gives to ITS (`[imp] address`), before the
    /// boot. Without it, no IMP is connected.
    ImpAddress(Address),
    /// An IP datagram for ITS.
    Ip(Vec<u8>),
    /// The processor of the run (`[machine] cpu`, `run --cpu`), before
    /// the first instruction and the other inputs.
    Cpu(cpu::Kind),
    /// The rate of the software processor: instructions for each
    /// millisecond of virtual time (`[machine] instructions_per_ms`,
    /// `run --mips`), before the first instruction.
    Rate {
        per_ms: u64,
    },
    /// The time of one microcycle of the model in device time
    /// (`[machine] ucycle_ns`, `run --ucycle-ns`; docs/pdp10/time.md), before
    /// the first instruction. A record of the model has it after
    /// `Own::Cpu`, before the other inputs.
    UcycleNs(Increment),
    /// Load a checkpoint (`run --checkpoint`), after `Own::Cpu` and the
    /// time setting, before the other inputs. It sets the images and the
    /// state of the run, with the time setting of a checkpoint of the
    /// same processor (docs/pdp10/emulator.md, "Checkpoints").
    Load {
        path: PathBuf,
        /// The SHA-256 of the checkpoint file; a record has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
}

/// The error of an input of a record of the model before its time.
pub const MODEL_TIME_FIRST: &str =
    "a record of the model (--cpu uop) has ucycle_ns after the processor, before the other inputs";

/// A record of the model has `Own::UcycleNs` after `Own::Cpu`, before
/// the other inputs (docs/pdp10/time.md, "Records and checkpoints"). A record of
/// the model without it is older than the time base: its run cannot be
/// repeated. The processor is the first input; a later one is refused in
/// the run and in the replay.
pub fn check_model_time(replay: &VecDeque<Stamped<Own>>) -> Result<(), String> {
    let mut it = replay.iter().map(|s| &s.input);
    if it.next() == Some(&Input::Machine(Own::Cpu(cpu::Kind::Uop)))
        && !matches!(it.next(), Some(Input::Machine(Own::UcycleNs(_))))
    {
        return Err(format!(
            "{MODEL_TIME_FIRST}; this record has none, so it is not a record of this \
             neoks10: make it again"
        ));
    }
    Ok(())
}

/// Do an input of the KS10.
pub fn apply(e: &mut Engine, input: Own) -> Result<String, String> {
    match input {
        Own::Boot {
            kind,
            unit,
            diag,
            keep_microcode,
        } => {
            if diag && kind == Kind::Tape {
                return Err("boot: --diag is for a disk".into());
            }
            e.m.boot(kind == Kind::Disk, unit as u16, !keep_microcode, diag)
                .map_err(|e| format!("boot: {e}"))?;
            let loaded = !keep_microcode && e.m.control_ram().is_some();
            if loaded {
                e.m.microcode = format!("{} {unit}", kind.name());
            }
            e.start_running();
            Ok(format!(
                "booted from {} {unit}{}",
                kind.name(),
                if loaded {
                    microcode_note(e.m.its_microcode())
                } else {
                    ""
                }
            ))
        }
        Own::Microcode { path, .. } => {
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let (cram, form) = ks10_core_uop::cram::cram_from_file(&bytes)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            e.m.load_microcode(&cram)?;
            e.running = false;
            e.m.microcode = path.display().to_string();
            Ok(format!(
                "microcode: {} ({form}){}; the processor is halted",
                path.display(),
                microcode_note(e.m.its_microcode())
            ))
        }
        Own::Start { space, addr } => {
            if space != Space::Phys && e.m.paging() != Some(false) {
                return Err("cpu start: give a physical address, or one without paging".into());
            }
            e.m.start_at(addr)?;
            e.start_running();
            Ok(format!("running from PC {}", e.m.pc()))
        }
        Own::Deposit { space, addr, word } => {
            let p =
                e.m.physical(space, addr)?
                    .ok_or("no access to this address")?;
            e.m.phys_write(p, W36::wrap(word))?;
            Ok(format!("{p:o}/ {}", W36::wrap(word).halves_text()))
        }
        Own::Inject {
            space,
            addr,
            data,
            check,
        } => {
            let p =
                e.m.physical(space, addr)?
                    .ok_or("no access to this address")?;
            let data = W36::new(data).ok_or("more than 36 data bits")?;
            if !e.m.memory_mut().inject(p as usize, data, check) {
                return Err(format!("{p:o}: no such memory word"));
            }
            let s = e.m.memory().stored(p as usize);
            Ok(format!(
                "{p:o}/ {}, correction code {:03o}",
                s.data.halves_text(),
                s.code()
            ))
        }
        Own::Cpu(kind) => {
            if e.m.configured {
                return Err("the processor is set before the other inputs".into());
            }
            e.m.cpu = Cpu::new(kind, e.m.pl_model.as_deref())?;
            e.m.cpu.set_wall_clock(e.opts.pace == Pace::Normal);
            e.m.ucycle_due = kind == cpu::Kind::Uop;
            e.m.microcode = BUILT_IN.into();
            Ok(format!("processor {}", kind.name()))
        }
        Own::Rate { per_ms } => {
            if e.m.count() != 0 {
                return Err("the rate is set before the first instruction".into());
            }
            if !(1..=MAX_PER_MS).contains(&per_ms) {
                return Err(format!(
                    "rate {per_ms}: 1 to {MAX_PER_MS} instructions for each ms"
                ));
            }
            e.m.set_rate(per_ms)?;
            Ok(format!("{per_ms} instructions for each ms"))
        }
        Own::UcycleNs(inc) => {
            if e.m.count() != 0 {
                return Err("ucycle_ns is set before the first instruction".into());
            }
            e.m.set_ucycle_ns(inc)?;
            e.m.ucycle_due = false;
            Ok(format!("{inc} ns for each microcycle"))
        }
        Own::Load { path, .. } => {
            let r = if e.m.started {
                Err("a checkpoint is loaded before the other inputs, after the processor and its time".into())
            } else {
                e.m.started = true;
                ks10::load(e, &path)
            };
            // A replay without its checkpoint is another run.
            if r.is_err() && e.replaying() {
                e.exit = 1;
                e.quit = true;
            }
            r
        }
        Own::ChaosAddress(a) => {
            e.m.io().chaos.address = a;
            Ok(format!("chaosnet: address {a:o}"))
        }
        Own::Chaos(msg) => {
            e.m.panel.note(CHAOS, 0);
            e.m.io().chaos.arrive(msg);
            Ok(String::new())
        }
        Own::ImpAddress(a) => {
            e.m.io().imp.address = Some(a);
            let ip = Ipv4Addr::from(a.ip);
            Ok(format!("imp: address {ip}/{}", a.prefix))
        }
        Own::Ip(d) => {
            e.m.panel.note(IMP, 0);
            e.m.io().imp_arrive(&d);
            Ok(String::new())
        }
    }
}
