//! What a machine gives to the engine.

use std::collections::VecDeque;
use std::fmt::Debug;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use front_panel::Layout;
use serde::Serialize;
use serde::de::DeserializeOwned;
use unibus_devices::dz11::Dz11;

use crate::command::Table;
use crate::{Engine, Input, Kind, Reply, Stamped};

/// Work of the host for the guest, for the lamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    /// The console terminal.
    Console,
    /// A terminal line.
    Line(usize),
}

/// A machine, with the parts of the program that only it has.
///
/// The functions with `e` get the whole engine: they can change its state, and give
/// inputs with [`Engine::input`], so that a record has them.
pub trait Machine: Sized + Send + 'static {
    /// The commands that only this machine has.
    type Command: Clone + Debug + PartialEq + Send + 'static;
    /// The inputs that only this machine has. They have the same form in a record as the
    /// common ones.
    type Input: Clone + Debug + PartialEq + Serialize + DeserializeOwned + Send + 'static;
    /// What the threads of this machine ask.
    type Request: Send + 'static;

    /// The name of the program.
    const NAME: &'static str;
    const TABLE: &'static Table<Self::Command>;
    /// The lamps of the front panel.
    const PANEL: &'static Layout;
    /// The characters that open the operator console. The guest does not get them.
    const ESCAPES: &'static [u8];
    /// The output is quiet after this count without a character.
    const QUIET: u64;

    // ---- Time ----------------------------------------------------------------------

    /// The instructions between two looks at the requests, the wall clock and the lamps. `None`: the engine can end
    /// [`Machine::step_idle`] at any time, and does so for each look.
    fn batch(&self) -> Option<u64>;

    /// The count that a record stamps its inputs with: the instructions, and the idle time
    /// in the same units.
    fn count(&self) -> u64;

    /// The virtual time in ns, for `--pace realtime`.
    fn virtual_ns(&self) -> u64;

    /// One instruction. An error is a stop of the processor, as text.
    fn step(&mut self) -> Result<(), String>;

    /// [`Machine::step`], or the idle time at once, but not after the count `limit`.
    /// Returns the count of the idle time. With `waiting`, a request waits for the engine: a machine whose step has
    /// many instructions ends it soon.
    fn step_idle(&mut self, limit: u64, waiting: &AtomicBool) -> Result<u64, String>;

    /// The state of the machine changed, or will change, from outside of a step.
    fn wake(&mut self) {}

    /// [`Machine::wake`] for an input that comes now. A machine can do less for an input that changes only one device.
    fn wake_for(&mut self, _: &Input<Self::Input>) {
        self.wake();
    }

    /// Take the clock from the host (`--pace normal`), or from the instructions.
    fn set_wall_clock(&mut self, on: bool) -> Result<(), String> {
        if on {
            return Err(format!("{} has no --pace normal", Self::NAME));
        }
        Ok(())
    }

    /// With the wall clock: one tick of 1 ms. True if the caller must give the processor
    /// instructions before the next one.
    fn tick(&mut self) -> bool {
        false
    }

    /// With the wall clock: the instructions in 1 ms. `None` if the machine takes the time
    /// of the host itself.
    fn rate(&self) -> Option<u64> {
        None
    }

    /// The processor only waits.
    fn idle(&self) -> bool {
        false
    }

    // ---- The console terminal --------------------------------------------------------

    /// All characters that the terminal got.
    fn output(&self) -> &[u8];

    fn type_text(&mut self, text: &[u8]);

    /// The guest took all characters.
    fn input_taken(&self) -> bool;

    /// The count at which the output is quiet, `quiet` after its last character. `None`
    /// while the machine has work for the terminal.
    fn quiet_at(&self, quiet: u64) -> Option<u64>;

    /// The first count at which [`Machine::quiet_at`] can be: a bound for a caller that
    /// waits for it.
    fn quiet_bound(&self, quiet: u64) -> u64;

    // ---- The operator ------------------------------------------------------------------

    /// Where the processor is, for a message: "PC 001000".
    fn place(&self) -> String;

    /// The operator stops the processor.
    fn halt(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Continue after a stop.
    fn resume(&mut self);

    /// `cpu show`.
    fn show(e: &Engine<Self>) -> Reply;

    /// `cpu continue` or `cpu step N` after a stop that is not a stop of the guest (a
    /// breakpoint): no input for the record. `None` if there was no such stop.
    fn leave_stop(_e: &mut Engine<Self>, _steps: Option<u64>) -> Option<Reply> {
        None
    }

    /// `model` is the type of the unit, from the configuration or from `--type`.
    fn attach(
        &mut self,
        kind: Kind,
        unit: usize,
        file: File,
        read_only: bool,
        model: Option<&str>,
    ) -> Result<(), String>;

    fn detach(&mut self, kind: Kind, unit: usize) -> Result<(), String>;

    /// Make a new empty image. The file must not exist.
    fn create(kind: Kind, path: &Path, model: Option<&str>) -> Result<(), String>;

    /// The terminal lines.
    fn lines(&mut self) -> &mut Dz11;

    // ---- What only this machine has ----------------------------------------------------

    fn command(e: &mut Engine<Self>, command: Self::Command) -> Reply;

    /// Do an own input.
    fn apply(e: &mut Engine<Self>, input: Self::Input) -> Result<String, String>;

    /// Before an input is recorded. `recorded` is true if the run has a record.
    fn check(&self, _input: &Input<Self::Input>, _recorded: bool) -> Result<(), String> {
        Ok(())
    }

    /// Before an input is applied.
    fn before(&mut self, _input: &Input<Self::Input>) {}

    /// The file of an own input, and the place for its SHA-256.
    fn file(_input: &mut Self::Input) -> Option<(&mut PathBuf, &mut Option<String>)> {
        None
    }

    /// The inputs of a record before its replay.
    fn prepare(
        &mut self,
        _replay: &mut VecDeque<Stamped<Self::Input>>,
        _record: &Path,
    ) -> Result<(), String> {
        Ok(())
    }

    fn request(e: &mut Engine<Self>, request: Self::Request);

    /// Give the output of the own devices to the host.
    fn distribute(_e: &mut Engine<Self>) {}

    /// The lines of `--stats` about the state at the end.
    fn report(&mut self) -> Vec<String> {
        Vec::new()
    }

    // ---- The lamps -----------------------------------------------------------------------

    /// Work of the host for the guest.
    fn note(&mut self, _work: Work) {}

    /// The machine makes the brightness of its lamps itself, and needs the samples also
    /// without a panel.
    fn own_lamps(&self) -> bool {
        false
    }

    /// Give a sample or a frame to the feed of the engine. It must only read the state of
    /// the guest.
    fn lamps(e: &mut Engine<Self>, now: Instant);
}
