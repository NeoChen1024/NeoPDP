//! The program that the core runs: the source in a loop, or a call of a function of a library. The assembler and the
//! linker are those of binutils for `pdp11-aout`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use kb11_core_soft::disasm::disassemble;
use kb11_cosim::bench::R;

/// The program starts here, behind the vectors.
const TEXT: u16 = 0o2000;
/// The stack goes down from here.
pub const STACK: u16 = 0o157000;
/// The program ends before this address.
const LAST: u16 = STACK - 0o4000;

pub struct Program {
    /// The memory from the address 0 on.
    pub words: Vec<u16>,
    pub start: u16,
    /// The first instruction of an iteration.
    pub body: u16,
    /// The address after the code.
    end: u16,
    /// The names of the code and of the data.
    pub labels: BTreeMap<u16, String>,
}

fn run(tools: &Path, tool: &str, arguments: &[&Path]) -> R<String> {
    let program = tools.join(format!("pdp11-aout-{tool}"));
    let out = Command::new(&program)
        .args(arguments)
        .output()
        .map_err(|e| format!("{}: {e} (make gcc-pdp11 builds it)", program.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim_end().into())
    }
}

/// The words of a number in the double format of the FP11, the high one first. A number that is too small becomes 0,
/// and one that is too large is an error.
fn double(x: f64) -> R<[u16; 4]> {
    if x == 0.0 {
        return Ok([0; 4]);
    }
    let bits = x.to_bits();
    let exponent = (bits >> 52 & 0x7ff) as i32 - 1023 + 129;
    if exponent > 255 || !x.is_finite() {
        return Err(format!("{x} has no form in the FP11"));
    }
    if exponent < 1 {
        return Ok([0; 4]);
    }
    let word = bits & 1 << 63 | (exponent as u64) << 55 | (bits & ((1 << 52) - 1)) << 3;
    Ok([48, 32, 16, 0].map(|shift| (word >> shift) as u16))
}

/// The source for `NAME(ARGUMENT, ...)`: the call is the body. An argument is a number of 16 bits, a number with a
/// point (a double), `"text"`, `text:N` for a string with N characters, or `room:N` for N bytes of memory.
pub fn call(text: &str) -> R<String> {
    let form = || format!("{text:?}: NAME(ARGUMENT, ...) expected");
    let (name, arguments) = text
        .trim()
        .strip_suffix(')')
        .and_then(|t| t.split_once('('))
        .ok_or_else(form)?;
    let (mut pushes, mut data, mut bytes) = (Vec::new(), String::new(), 0);
    let arguments: Vec<&str> = arguments.split(',').map(str::trim).collect();
    for (n, argument) in arguments.iter().enumerate().filter(|(_, a)| !a.is_empty()) {
        let size = |text: &str| -> R<u32> { text.parse().map_err(|_| form()) };
        let mut memory = |line: String| {
            data += &format!("arg{n}: {line}\n .even\n");
            bytes += 2;
            pushes.push(format!(" mov $arg{n},-(sp)\n"));
        };
        if let Some(string) = argument.strip_prefix('"').and_then(|a| a.strip_suffix('"')) {
            memory(format!(".asciz \"{string}\""));
        } else if let Some(length) = argument.strip_prefix("text:") {
            memory(format!(
                ".rept {}\n .byte 141\n .endr\n .byte 0",
                size(length)?
            ));
        } else if let Some(length) = argument.strip_prefix("room:") {
            memory(format!(".space {}", size(length)?));
        } else if argument.contains('.') {
            let words = double(argument.parse().map_err(|_| form())?)?;
            let push = |w: &u16| format!(" mov ${w},-(sp)\n");
            pushes.push(words.iter().rev().map(push).collect());
            bytes += 8;
        } else {
            let number: i32 = argument.parse().map_err(|_| form())?;
            pushes.push(format!(" mov ${},-(sp)\n", number as u16));
            bytes += 2;
        }
    }
    let pushes: String = pushes.into_iter().rev().collect();
    let back = if bytes == 0 {
        String::new()
    } else {
        format!(" add ${bytes},sp\n")
    };
    Ok(format!(
        "body:\n{pushes} jsr pc,{name}\n{back} .data\n{data}"
    ))
}

impl Program {
    /// Assembles `source` in the new directory `work`, and links it with `libraries`. The code runs again from `body`
    /// on: this is a label of the source, or its first instruction.
    pub fn new(source: &str, libraries: &[PathBuf], tools: &Path, work: &Path) -> R<Self> {
        let first = if source.lines().any(|l| l.trim_start().starts_with("body:")) {
            ""
        } else {
            "body:\n"
        };
        let file = |name: &str| work.join(name);
        // A store to a line of the instruction cache takes the line away, so the data must not have one with the code.
        let text = format!(
            " .data\n .space 64\n .text\n .globl start\nstart:\n{first}{source}\n .text\n jmp body\n"
        );
        std::fs::write(file("mca.s"), text).map_err(|e| format!("{}: {e}", work.display()))?;
        run(
            tools,
            "as",
            &[Path::new("-o"), &file("mca.o"), &file("mca.s")],
        )?;
        let place = format!("-Ttext={TEXT:#x}");
        let (output, object) = (file("mca.out"), file("mca.o"));
        let mut arguments: Vec<&Path> = ["-N", &place, "-e", "start", "-o"].map(Path::new).to_vec();
        arguments.extend([output.as_path(), object.as_path()]);
        arguments.extend(libraries.iter().map(PathBuf::as_path));
        run(tools, "ld", &arguments)?;

        let out = std::fs::read(&output).map_err(|e| format!("{}: {e}", output.display()))?;
        let words: Vec<u16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&w| u16::from_le_bytes(w))
            .collect();
        let [0o407, text, data, rest @ ..] = &words[..] else {
            return Err("the linker gave another format than a.out".into());
        };
        let bss = rest.first().copied().unwrap_or(0);
        let bytes = [TEXT, *text, *data, bss].map(u32::from).iter().sum::<u32>();
        if bytes > LAST.into() {
            return Err(format!(
                "the program needs {bytes:o} bytes, and has {LAST:o}"
            ));
        }
        let length = usize::from(text / 2 + data / 2);
        let mut memory = vec![0; usize::from(TEXT / 2)];
        memory.extend(
            rest.get(5..5 + length)
                .ok_or("the output of the linker is too short")?,
        );

        let (start, mut body) = (TEXT, TEXT);
        let mut labels = BTreeMap::new();
        for line in run(tools, "nm", &[&output])?.lines() {
            if let [address, "t" | "T" | "d" | "D" | "b" | "B", name] =
                line.split_whitespace().collect::<Vec<_>>()[..]
                && let Ok(address) = u16::from_str_radix(address, 16)
                && !name.ends_with(".o")
            {
                // Another label can have the same address.
                if name == "body" {
                    body = address;
                }
                labels.insert(address, name.to_string());
            }
        }
        labels.insert(body, "body".into());
        Ok(Self {
            words: memory,
            start,
            body,
            end: TEXT + text,
            labels,
        })
    }

    pub fn has_code(&self, address: u16) -> bool {
        (TEXT..self.end).contains(&address)
    }

    fn name(&self, address: u16) -> String {
        self.labels
            .get(&address)
            .cloned()
            .unwrap_or_else(|| format!("{address:o}"))
    }

    /// The text of the instruction at an address, and the address after it.
    pub fn instruction(&self, address: u16) -> (String, u16) {
        let word = |k: usize| {
            self.words
                .get(usize::from(address / 2) + k)
                .copied()
                .unwrap_or(0)
        };
        let (text, length) = disassemble([word(0), word(1), word(2)], address, &|a| self.name(a));
        (text, address.wrapping_add(length))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_the_fp11() {
        // The PDP-11/70 processor handbook, chapter 11: excess 128, and a fraction from 1/2 on.
        assert_eq!(double(1.0), Ok([0o040200, 0, 0, 0]));
        assert_eq!(double(-0.5), Ok([0o140000, 0, 0, 0]));
        assert_eq!(double(1000.0), Ok([0o042572, 0, 0, 0]));
        assert_eq!(double(0.1), Ok([0o037314, 0o146314, 0o146314, 0o146320]));
        assert_eq!(double(1e-300), Ok([0; 4]));
        assert!(double(1e300).is_err());
    }

    #[test]
    fn a_call() {
        let source = call("_f(1, 2.0, \"ab\")").unwrap();
        assert!(source.contains(" mov $arg2,-(sp)\n mov $0,-(sp)\n mov $0,-(sp)\n mov $0,-(sp)\n mov $16640,-(sp)\n mov $1,-(sp)\n jsr pc,_f\n add $12,sp\n"));
        assert!(call("_f").is_err());
        assert!(call("_f(x)").is_err());
        assert!(call("_f()").unwrap().contains("body:\n jsr pc,_f\n .data"));
    }
}
