//! The commands of the operator console and of the scripts. A command that
//! `neoks10` also has, has the same name (docs/pdp10/console.md).

use std::path::PathBuf;

use kb11_machine::Time;

/// The positions of the rotary switches, in the order of their lamps
/// (`spec/pdp11/panel.toml`).
pub const ADDRESS: [&str; 8] = [
    "user-d", "super-d", "kernel-d", "cons-phy", "user-i", "super-i", "kernel-i", "prog-phy",
];
pub const DATA: [&str; 4] = ["paths", "bus", "micro", "display"];

pub const HELP: &str = "\
boot disk [UNIT]              start the system on an RK05
disk UNIT attach FILE [--ro]  attach the image of an RK05
disk UNIT detach
cpu show | halt | continue    the state, the HALT and the CONT switch
cpu step [N]                  N instructions
cpu start ADDR                INIT, then start at an address
mem examine ADDR [N]          N words at physical addresses
mem deposit ADDR WORD...
panel address POSITION        the switch ADDRESS SELECT: user-d, super-d, kernel-d,
                              cons-phy, user-i, super-i, kernel-i or prog-phy
panel data POSITION           the switch DATA SELECT: paths, bus, micro or display
panel switches WORD           the switch register
send \"TEXT\"                   type text (\\r \\n \\t \\e \\xHH \\\\ \\\")
expect \"TEXT\" [--steps N]     in a script: wait for text on the terminal
quit                          end the program
An empty line returns to the terminal. ADDR and WORD are octal, N is decimal.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Quit,
    Boot(usize),
    Attach(usize, PathBuf, bool),
    Detach(usize),
    Show,
    Halt,
    Continue,
    Step(Time),
    Start(u16),
    Examine(u32, u32),
    Deposit(u32, Vec<u16>),
    /// The position of ADDRESS SELECT, of DATA SELECT, the switches.
    AddressSelect(usize),
    DataSelect(usize),
    Switches(u16),
    Send(Vec<u8>),
    Expect(Vec<u8>, Option<Time>),
}

/// The words of a line. A word in quotes can have spaces and escapes.
fn words(line: &str) -> Result<Vec<Vec<u8>>, String> {
    let mut words: Vec<Vec<u8>> = Vec::new();
    let mut chars = line.trim_start().chars().peekable();
    while chars.peek().is_some() {
        let quoted = chars.next_if_eq(&'"').is_some();
        let mut word = Vec::new();
        loop {
            let c = match chars.next() {
                None if quoted => return Err("no closing quote".into()),
                Some('"') if quoted => break,
                Some(c) if quoted || !c.is_whitespace() => c,
                _ => break,
            };
            if c != '\\' || !quoted {
                word.extend(c.encode_utf8(&mut [0; 4]).bytes());
                continue;
            }
            word.push(match chars.next() {
                Some('r') => b'\r',
                Some('n') => b'\n',
                Some('t') => b'\t',
                Some('e') => 0o33,
                Some('x') => {
                    let hex: String = chars.by_ref().take(2).collect();
                    u8::from_str_radix(&hex, 16).map_err(|_| format!("\\x{hex}: not a byte"))?
                }
                Some(c @ ('"' | '\\')) => c as u8,
                c => return Err(format!("\\{}: not an escape", c.unwrap_or(' '))),
            });
        }
        words.push(word);
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
    }
    Ok(words)
}

fn octal<T: TryFrom<u32>>(text: &str, max: u32) -> Result<T, String> {
    u32::from_str_radix(text, 8)
        .ok()
        .filter(|v| *v <= max)
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| format!("{text}: not an octal number up to {max:o}"))
}

fn decimal<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{text}: not a decimal number"))
}

fn position(names: &[&str], text: &str) -> Result<usize, String> {
    names
        .iter()
        .position(|n| *n == text)
        .ok_or_else(|| format!("{text}: not one of {}", names.join(", ")))
}

/// The command of a line; None for an empty line and for a comment.
pub fn parse(line: &str) -> Result<Option<Command>, String> {
    if line.trim_start().starts_with('#') {
        return Ok(None);
    }
    let bytes = words(line)?;
    let text: Vec<_> = bytes.iter().map(|w| String::from_utf8_lossy(w)).collect();
    let text: Vec<&str> = text.iter().map(|w| &**w).collect();
    const WORD: u32 = 0o177777;
    const PHYSICAL: u32 = 0o17_777_777;
    Ok(Some(match text[..] {
        [] => return Ok(None),
        ["help"] => Command::Help,
        ["quit"] => Command::Quit,
        ["boot", "disk"] => Command::Boot(0),
        ["boot", "disk", unit] => Command::Boot(decimal(unit)?),
        ["disk", unit, "attach", file] => Command::Attach(decimal(unit)?, file.into(), false),
        ["disk", unit, "attach", file, "--ro"] => {
            Command::Attach(decimal(unit)?, file.into(), true)
        }
        ["disk", unit, "detach"] => Command::Detach(decimal(unit)?),
        ["cpu", "show"] => Command::Show,
        ["cpu", "halt"] => Command::Halt,
        ["cpu", "continue"] => Command::Continue,
        ["cpu", "step"] => Command::Step(1),
        ["cpu", "step", n] => Command::Step(decimal(n)?),
        ["cpu", "start", address] => Command::Start(octal(address, WORD)?),
        ["mem", "examine", address] => Command::Examine(octal(address, PHYSICAL)?, 1),
        ["mem", "examine", address, n] => Command::Examine(octal(address, PHYSICAL)?, decimal(n)?),
        ["mem", "deposit", address, ref data @ ..] if !data.is_empty() => {
            let data: Result<_, _> = data.iter().map(|w| octal(w, WORD)).collect();
            Command::Deposit(octal(address, PHYSICAL)?, data?)
        }
        ["panel", "address", p] => Command::AddressSelect(position(&ADDRESS, p)?),
        ["panel", "data", p] => Command::DataSelect(position(&DATA, p)?),
        ["panel", "switches", word] => Command::Switches(octal(word, WORD)?),
        ["send", _] => Command::Send(bytes[1].clone()),
        ["expect", _] => Command::Expect(bytes[1].clone(), None),
        ["expect", _, "--steps", n] => Command::Expect(bytes[1].clone(), Some(decimal(n)?)),
        _ => return Err(format!("{}: not a command; try help", line.trim())),
    }))
}

/// The commands of a script with their line numbers.
pub fn script(name: &str, text: &str) -> Result<Vec<(usize, Command)>, String> {
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        match parse(line) {
            Ok(Some(c)) => steps.push((n + 1, c)),
            Ok(None) => {}
            Err(e) => return Err(format!("{name}:{}: {e}", n + 1)),
        }
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_has_commands_and_comments() {
        let text =
            "# start\nboot disk\n\nexpect \"\\r\\n.\" --steps 5000\nsend \"a\\x20\\\"b \\r\"\n";
        let steps = script("s", text).unwrap();
        let expected = [
            (2, Command::Boot(0)),
            (4, Command::Expect(b"\r\n.".to_vec(), Some(5000))),
            (5, Command::Send(b"a \"b \r".to_vec())),
        ];
        assert_eq!(steps, expected);
        let e = script("s", "boot disk\nboot tape\n").unwrap_err();
        assert_eq!(e, "s:2: boot tape: not a command; try help");
    }

    #[test]
    fn an_error_names_the_word() {
        for (line, error) in [
            ("mem examine 9", "9: not an octal number up to 17777777"),
            (
                "mem deposit 0 200000",
                "200000: not an octal number up to 177777",
            ),
            ("panel data x", "x: not one of paths, bus, micro, display"),
            ("send \"a", "no closing quote"),
            ("mem deposit 0", "mem deposit 0: not a command; try help"),
        ] {
            assert_eq!(parse(line).unwrap_err(), error);
        }
    }
}
