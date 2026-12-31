//! The machine, through the control socket of `neokb11` (docs/common/engine.md).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use engine::control::Client;
use kb11_core_soft::view::View;
use kb11_core_soft::{CoreState, Cpu};
use serde_json::Value;

/// The words of one read of the memory.
const BLOCK: u32 = 128;

/// The words that one read gave, by the number of the block. A block at the end of the memory is short.
type Blocks = HashMap<u32, Vec<u16>>;

pub struct Link {
    path: PathBuf,
    client: RefCell<Client>,
}

/// The state of the processor at one moment.
pub struct Moment {
    pub cpu: Cpu,
    pub running: bool,
    /// Why it stopped.
    pub stopped: Option<String>,
    /// The number of instructions.
    pub count: u64,
    /// `cpu show` for a person.
    pub text: String,
}

fn octal(v: &Value) -> Result<u16, String> {
    let word = v.as_str().and_then(|t| u16::from_str_radix(t, 8).ok());
    word.ok_or_else(|| "the reply of the emulator has no octal word: another version?".into())
}

fn octals<const N: usize>(v: &Value) -> Result<[u16; N], String> {
    let mut words = [0; N];
    for (n, word) in words.iter_mut().enumerate() {
        *word = octal(&v[n])?;
    }
    Ok(words)
}

impl Moment {
    fn read(reply: &Value) -> Result<Self, String> {
        let result = &reply["result"];
        // The size of the memory is not in the view.
        let mut cpu = Cpu::new(0);
        let [.., pc] = octals::<8>(&result["registers"])?;
        cpu.set_core_state(&CoreState {
            registers: octals(&result["all_registers"])?,
            ps: octal(&result["ps"])?,
            pc,
            hold: false,
        });
        cpu.set_management(octals(&result["management"])?);
        for n in 0..cpu.pages().len() {
            let [address, descriptor] = octals(&result["pages"][n])?;
            cpu.set_page(n, (address, descriptor));
        }
        Ok(Self {
            cpu,
            running: result["running"].as_bool() == Some(true),
            stopped: result["stopped"].as_str().map(String::from),
            count: result["instructions"].as_u64().unwrap_or(0),
            text: reply["text"].as_str().unwrap_or("").into(),
        })
    }
}

fn send(client: &mut Client, line: &str) -> Result<Value, String> {
    let reply = client.send(line)?;
    if reply["ok"].as_bool() == Some(true) {
        Ok(reply)
    } else {
        Err(reply["error"].as_str().unwrap_or("error").into())
    }
}

impl Link {
    pub fn connect(path: &Path) -> Result<Self, String> {
        Ok(Self {
            path: path.into(),
            client: RefCell::new(Client::connect(path)?),
        })
    }

    /// The reply to a command of the emulator.
    pub fn send(&self, line: &str) -> Result<Value, String> {
        send(&mut self.client.borrow_mut(), line)
    }

    /// The text of the reply.
    pub fn text(&self, line: &str) -> Result<String, String> {
        let reply = self.send(line)?;
        Ok(reply["text"].as_str().unwrap_or("").into())
    }

    /// Calls `f` with the machine at one moment. A machine that runs waits for this.
    pub fn look<T>(&self, f: impl FnOnce(&Moment, &View) -> T) -> Result<T, String> {
        self.send("cpu hold")?;
        let result = self.moment().map(|moment| {
            let blocks = RefCell::new(Blocks::new());
            let memory = |address| self.word(&mut blocks.borrow_mut(), address);
            let view = View {
                cpu: &moment.cpu,
                memory: &memory,
            };
            f(&moment, &view)
        });
        self.send("cpu release")?;
        result
    }

    pub fn moment(&self) -> Result<Moment, String> {
        Moment::read(&self.send("cpu show")?)
    }

    fn word(&self, blocks: &mut Blocks, address: u32) -> Option<u16> {
        let number = address / 2;
        let block = blocks.entry(number / BLOCK).or_insert_with_key(|block| {
            let first = block * BLOCK * 2;
            let reply = self.send(&format!("mem peek phys:{first:o} {BLOCK}"));
            let words = reply.ok().and_then(|r| {
                let words = r["result"]["words"].as_array()?;
                words.iter().map(|w| octal(w).ok()).collect()
            });
            words.unwrap_or_default()
        });
        block.get((number % BLOCK) as usize).copied()
    }

    /// The state of the processor when it stops, from a connection of its own: this one stays free.
    pub fn wait(&self) -> Result<Receiver<Result<Moment, String>>, String> {
        let mut client = Client::connect(&self.path)?;
        let (tx, stop) = channel();
        std::thread::spawn(move || {
            let moment = send(&mut client, "cpu wait").and_then(|r| Moment::read(&r));
            // The debugger can go on without the answer.
            let _ = tx.send(moment);
        });
        Ok(stop)
    }
}
