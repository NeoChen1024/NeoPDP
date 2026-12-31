//! The text of an instruction in the form of MACRO-11, from the table of the instructions.

use crate::instructions::{Format, Info, OPS, Op};

const REGISTERS: [&str; 8] = ["R0", "R1", "R2", "R3", "R4", "R5", "SP", "PC"];

/// The entry of the table for an instruction word.
pub fn info(word: u16) -> Option<&'static Info> {
    let n = OPS.partition_point(|i| i.code <= word);
    let info = OPS.get(n.checked_sub(1)?)?;
    (u32::from(word - info.code) < 1 << info.bits).then_some(info)
}

/// The words behind the instruction word, which the operands take in their order.
struct Words<'a> {
    words: [u16; 3],
    taken: u16,
    pc: u16,
    name: &'a dyn Fn(u16) -> String,
}

impl Words<'_> {
    fn word(&mut self) -> u16 {
        self.taken += 1;
        self.words[usize::from(self.taken)]
    }

    /// The address after the words up to here.
    fn after(&self) -> u16 {
        self.pc.wrapping_add(2 * self.taken + 2)
    }

    /// An operand. With `floating`, the mode 0 is an accumulator.
    fn operand(&mut self, spec: u16, floating: bool) -> String {
        let register = usize::from(spec & 7);
        let r = REGISTERS[register];
        match (spec >> 3 & 7, register) {
            (0, _) if floating => format!("AC{register}"),
            (0, _) => r.into(),
            (1, _) => format!("({r})"),
            (2, 7) => format!("#{:o}", self.word()),
            (2, _) => format!("({r})+"),
            (3, 7) => {
                let address = self.word();
                format!("@#{}", (self.name)(address))
            }
            (3, _) => format!("@({r})+"),
            (4, _) => format!("-({r})"),
            (5, _) => format!("@-({r})"),
            (mode, 7) => {
                let distance = self.word();
                let address = (self.name)(self.after().wrapping_add(distance));
                format!("{}{address}", if mode == 7 { "@" } else { "" })
            }
            (mode, _) => format!("{}{:o}({r})", if mode == 7 { "@" } else { "" }, self.word()),
        }
    }
}

/// CLC, SEC and the others: bit 4 says set, and bits 3 to 0 are N, Z, V and C.
fn condition_codes(word: u16) -> String {
    let set = word & 0o20 != 0;
    match (word & 0o17, set) {
        (0, _) => "NOP".into(),
        (0o17, false) => "CCC".into(),
        (0o17, true) => "SCC".into(),
        (codes, _) => (0..4)
            .filter(|bit| codes & 1 << bit != 0)
            .map(|bit| {
                format!(
                    "{}{}",
                    if set { "SE" } else { "CL" },
                    ["C", "V", "Z", "N"][bit]
                )
            })
            .collect::<Vec<_>>()
            .join("!"),
    }
}

/// The text of the instruction at `pc`, and its length in bytes. `words` has its word and the two words behind it, and
/// `name` gives the text of an address. A floating point instruction has the name of its form for single precision and
/// short integers.
pub fn disassemble(words: [u16; 3], pc: u16, name: &dyn Fn(u16) -> String) -> (String, u16) {
    let word = words[0];
    let Some(info) = info(word) else {
        return (format!(".WORD {word:06o}"), 2);
    };
    let mut rest = Words {
        words,
        taken: 0,
        pc,
        name,
    };
    let r = REGISTERS[usize::from(word >> 6 & 7)];
    let ac = format!("AC{}", word >> 6 & 3);
    let target = |words: i16| pc.wrapping_add(2).wrapping_add_signed(2 * words);
    let operands = match info.format {
        Format::None => String::new(),
        Format::Cc => return (condition_codes(word), 2),
        Format::R => REGISTERS[usize::from(word & 7)].into(),
        Format::N => format!("{:o}", word & 7),
        Format::Nn => format!("{:o}", word & 0o77),
        Format::Code => format!("{:o}", word & 0o377),
        Format::Branch => name(target((word as i8).into())),
        Format::Rnn => format!("{r},{}", name(target(-((word & 0o77) as i16)))),
        Format::Dd => rest.operand(word, false),
        Format::Fop => rest.operand(word, true),
        Format::Ssdd => {
            let source = rest.operand(word >> 6, false);
            format!("{source},{}", rest.operand(word, false))
        }
        Format::Rdd => format!("{r},{}", rest.operand(word, false)),
        Format::Rss => format!("{},{r}", rest.operand(word, false)),
        Format::Acfop | Format::Acdd => {
            let operand = rest.operand(word, info.format == Format::Acfop);
            if matches!(info.op, Op::Stf | Op::Stcfd | Op::Stexp | Op::Stcfi) {
                format!("{ac},{operand}")
            } else {
                format!("{operand},{ac}")
            }
        }
    };
    let space = if operands.is_empty() { "" } else { " " };
    (
        format!("{}{space}{operands}", info.name),
        2 * rest.taken + 2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(words: [u16; 3]) -> (String, u16) {
        disassemble(words, 0o1000, &|a| format!("{a:o}"))
    }

    // The words are from the PDP-11/70 Processor Handbook, 1977-78: chapter 3 for the modes, and chapters 4 and 11 for
    // the instructions. tests/oracle.rs compares all words with SIMH.
    #[test]
    fn the_modes() {
        for (words, expected, length) in [
            ([0o005203, 0, 0], "INC R3", 2),
            ([0o005025, 0, 0], "CLR (R5)+", 2),
            ([0o105740, 0, 0], "TSTB -(R0)", 2),
            ([0o060274, 0o200, 0], "ADD R2,@200(R4)", 4),
            ([0o062700, 0o10, 0], "ADD #10,R0", 4),
            ([0o005037, 0o1100, 0], "CLR @#1100", 4),
            ([0o005267, 0o54, 0], "INC 1060", 4),
            ([0o016767, 2, 0o177774], "MOV 1006,1002", 6),
            ([0o000777, 0, 0], "BR 1000", 2),
            ([0o000401, 0, 0], "BR 1004", 2),
            ([0o077102, 0, 0], "SOB R1,776", 2),
            ([0o004767, 0o100, 0], "JSR PC,1104", 4),
            ([0o000261, 0, 0], "SEC", 2),
            ([0o000243, 0, 0], "CLC!CLV", 2),
            ([0o000240, 0, 0], "NOP", 2),
            ([0o000007, 0, 0], ".WORD 000007", 2),
            ([0o172467, 0o10, 0], "LDF 1014,AC0", 4),
            ([0o174146, 0, 0], "STF AC1,-(SP)", 2),
            ([0o071227, 0o12, 0], "DIV #12,R2", 4),
        ] {
            assert_eq!(
                text(words),
                (expected.to_string(), length),
                "{:06o}",
                words[0]
            );
        }
    }

    // The search in the table agrees with `decode`.
    #[test]
    fn all_words_have_their_name() {
        for word in 0..=u16::MAX {
            let op = info(word).map_or(Op::Reserved, |i| i.op);
            assert_eq!(op, crate::instructions::decode(word), "{word:06o}");
        }
    }
}
