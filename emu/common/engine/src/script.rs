//! Script files (docs/pdp10/emulator.md, "Scripts"): one console command for
//! each line, with `expect TEXT [--steps N]` and `send TEXT`. A line that
//! starts with `#` is a comment.
//!
//! The machine thread runs the script, so that the instruction count of each step
//! depends only on the guest: an `expect` matches at the instruction that prints
//! the text, and a `send` comes when the output is quiet (`Machine::QUIET`), after
//! the previous step of the script.

use std::collections::VecDeque;
use std::path::Path;

use crate::command::{Call, Command, Table};

pub struct Script<C> {
    pub name: String,
    /// The steps with their line numbers.
    pub steps: VecDeque<(usize, Call<C>)>,
}

impl<C> Script<C> {
    pub fn parse(table: &Table<C>, name: &str, text: &str) -> Result<Self, String> {
        let mut steps = VecDeque::new();
        for (n, line) in text.lines().enumerate() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            match table.parse(t) {
                Ok(Some(c)) if matches!(c.command, Command::Cty) => {
                    return Err(format!("{name}:{}: cty has no use in a script", n + 1));
                }
                Ok(Some(c)) => steps.push_back((n + 1, c)),
                Ok(None) => {}
                Err(e) => return Err(format!("{name}:{}: {e}", n + 1)),
            }
        }
        Ok(Script {
            name: name.to_string(),
            steps,
        })
    }

    pub fn load(table: &Table<C>, path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Script::parse(table, &path.display().to_string(), &text)
    }
}
