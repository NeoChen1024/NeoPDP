//! The kernel of 2.11BSD: its processes and its buffers. The places of all members come from the types of the kernel, but macros are
//! not in them, so the numbers of the states are here.

use std::fmt::Write;

use kb11_core_soft::CoreState;
use kb11_core_soft::view::{Mode, Space, View};

use crate::Kdb;
use crate::expr::{Scope, Value};
use crate::here;

/// `p_stat` and `p_flag` (`h/proc.h`)
const STATES: [&str; 7] = ["-", "sleep", "wait", "run", "idle", "zombie", "stop"];
const ZOMBIE: i64 = 5;
const LOADED: i64 = 1;
/// `b_flags` (`h/buf.h`)
const FLAGS: [&str; 16] = [
    "read", "done", "error", "busy", "phys", "map", "wanted", "age", "async", "delwri", "tape",
    "inval", "bad", "locked", "ubaremap", "ramremap",
];
/// The page registers of the kernel that `resume` (`pdp/mch_xxx.s`) sets: the data page 6 has the user structure.
const USER_PAGE: usize = 0o16;
/// The kernel looks at a buffer through the data page 5 (`mapseg5` in `pdp/seg.h`). In this time, the end of its tables is not there.
const WINDOW: usize = 0o15;
/// More than the kernel can have
const MOST: i64 = 1000;

struct Process<'a> {
    value: Value,
    scope: &'a Scope<'a>,
}

impl Process<'_> {
    fn get(&self, member: &str) -> Result<i64, String> {
        let value = self.value.clone().member(self.scope, member)?;
        value.integer(self.scope)
    }

    /// The user structure in the memory, if the process is there.
    fn user(&self) -> Result<Option<Value>, String> {
        if self.get("p_flag")? & LOADED == 0 || self.get("p_stat")? == ZOMBIE {
            return Ok(None);
        }
        let blocks = self.get("P_addr")? as u32;
        let user = self
            .scope
            .structure_at("user", Space::Physical, 64 * blocks);
        Ok(Some(user))
    }
}

/// The processes of the table `proc`.
fn all<'a>(scope: &'a Scope<'a>) -> Result<Vec<Process<'a>>, String> {
    let n = scope.integer("nproc")?;
    let mut found = Vec::new();
    for k in 0..n.clamp(0, MOST) {
        let value = scope.eval(&format!("proc[{k}]"))?;
        let process = Process { value, scope };
        if process.get("p_stat")? != 0 {
            found.push(process);
        }
    }
    Ok(found)
}

impl Kdb {
    /// Calls `f` with the names of the kernel, also if the processor is in another mode.
    fn kernel<T>(&self, f: impl FnOnce(&Scope) -> Result<T, String>) -> Result<T, String> {
        self.look(|_, view| {
            if self.names.of(Mode::Kernel).is_none_or(|s| s.types.is_empty()) {
                return Err("the types of the kernel are necessary: `sym load` with a kernel from `kb11cc -g`".into());
            }
            let place = here(&self.names, view);
            let place = kb11_debug::Place {
                space: Space::I(Mode::Kernel),
                overlay: 0,
                address: if view.mode() == Mode::Kernel { place.address } else { 0 },
            };
            let scope = |view| Scope {
                names: &self.names,
                view,
                place,
                registers: None,
                arguments: None,
                frame: None,
            };
            // As `normalseg5`
            let mut cpu = view.cpu.clone();
            let now = scope(view);
            let page = |member| now.integer(&format!("seg5.{member}"));
            if let (Ok(address), Ok(descriptor @ 1..)) = (page("se_addr"), page("se_desc")) {
                cpu.set_page(WINDOW, (address as u16, descriptor as u16));
            }
            f(&scope(&View {
                cpu: &cpu,
                memory: view.memory,
            }))
        })?
    }

    pub(crate) fn processes(&self) -> Result<String, String> {
        self.kernel(|scope| {
            let current = scope.integer("u.u_procp")?;
            let mut text = String::from(
                "     PID  PPID   UID  PRI  STATE   ADDRESS  COMMAND         WAITS FOR\n",
            );
            for p in all(scope)? {
                let state = p.get("p_stat")?;
                let address = p.value.address().unwrap_or(0);
                let command = match p.user()? {
                    Some(user) => user
                        .member(scope, "u_comm")?
                        .text(scope, crate::Format::Usual),
                    None if state == ZOMBIE => String::new(),
                    None => "(swapped out)".into(),
                };
                let (priority, waits) = match state {
                    ZOMBIE => (0, String::new()),
                    1 => (
                        p.get("P_pri")?,
                        p.value.clone().member(scope, "P_wchan")?.place_text(scope),
                    ),
                    _ => (p.get("P_pri")?, String::new()),
                };
                let line = format!(
                    "{} {:5} {:5} {:5} {priority:4}  {:<6}  {address:06o}   {:<14}  {waits}",
                    if i64::from(address) == current {
                        '>'
                    } else {
                        ' '
                    },
                    p.get("p_pid")?,
                    p.get("p_ppid")?,
                    p.get("p_uid")?,
                    STATES.get(state as usize).unwrap_or(&"?"),
                    command.trim_matches('"'),
                );
                let _ = writeln!(text, "{}", line.trim_end());
            }
            Ok(text)
        })
    }

    /// The calls in the kernel of a process that waits. `swtch` put its registers into `u.u_rsave`.
    pub(crate) fn process_calls(&self, pid: u64) -> Result<String, String> {
        self.kernel(|scope| {
            let find = |p: &Process| p.get("p_pid") == Ok(pid as i64);
            let process = all(scope)?.into_iter().find(find);
            let process = process.ok_or_else(|| format!("bt: there is no process {pid}"))?;
            if i64::from(process.value.address().unwrap_or(0)) == scope.integer("u.u_procp")? {
                return Ok(self.calls_text(scope.view));
            }
            let user = process
                .user()?
                .ok_or("bt: the process is not in the memory")?;
            let save = user.member(scope, "u_rsave")?.member(scope, "val")?;
            let Some(first) = save.address() else {
                return Err("bt: u_rsave has no place".into());
            };
            let word = |n: u32| scope.view.word_at(first + 2 * n);
            // r2 to r5, sp, the stack of the network, the overlay and the pc
            let mut cpu = scope.view.cpu.clone();
            let mut state = CoreState {
                registers: cpu.all_registers(),
                ps: 0,
                pc: word(7)?,
                hold: false,
            };
            for (n, register) in (0..4).zip(&mut state.registers[2..]) {
                *register = word(n)?;
            }
            state.registers[12] = word(4)?;
            cpu.set_core_state(&state);
            let (_, descriptor) = cpu.pages()[USER_PAGE];
            cpu.set_page(USER_PAGE, (process.get("P_addr")? as u16, descriptor));
            let symbols = self.names.of(Mode::Kernel);
            if let Some(first) = symbols.and_then(|s| s.overlays)
                && let overlay @ 1.. = word(6)?
            {
                let page = usize::from(first >> 13);
                let of = |table: &str| scope.integer(&format!("*((int *)&{table} + {overlay})"));
                cpu.set_page(page, (of("ova")? as u16, of("ovd")? as u16));
            }
            let view = View {
                cpu: &cpu,
                memory: scope.view.memory,
            };
            Ok(self.calls_text(&view))
        })
    }

    pub(crate) fn buffers(&self) -> Result<String, String> {
        self.kernel(|scope| {
            let mut text = String::from("ADDRESS  DEVICE   BLOCK      COUNT  FLAGS\n");
            for k in 0..scope.integer("nbuf")?.clamp(0, MOST) {
                let b = scope.eval(&format!("buf[{k}]"))?;
                let get = |member| b.clone().member(scope, member)?.integer(scope);
                let (device, flags) = (get("b_dev")?, get("b_flags")?);
                let names = FLAGS.iter().enumerate();
                let names = names.filter(|(n, _)| flags >> n & 1 != 0).map(|f| *f.1);
                let line = format!(
                    "{:06o}   {:<7}  {:<9}  {:5}  {}",
                    b.address().unwrap_or(0),
                    format!("{},{}", device >> 8 & 0o377, device & 0o377),
                    get("b_blkno")?,
                    get("b_bcount")?,
                    names.collect::<Vec<_>>().join(" ")
                );
                let _ = writeln!(text, "{}", line.trim_end());
            }
            Ok(text)
        })
    }
}
