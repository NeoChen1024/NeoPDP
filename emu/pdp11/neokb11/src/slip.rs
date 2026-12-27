//! `[slip]`: the serial line of the second DL11 with IP datagrams (SLIP, RFC 1055), and
//! the NAT at its other end.

use engine::nat::{Nat, Network};

/// The address of the guest, if the configuration has none. The host is then 10.0.2.2,
/// as in QEMU.
pub const ADDRESS: &str = "10.0.2.15/24";

/// The longest datagram (RFC 1055: 1006 bytes). It is also the limit of 2.11BSD.
pub const MTU: usize = 1006;

const END: u8 = 0o300;
const ESC: u8 = 0o333;
const ESC_END: u8 = 0o334;
const ESC_ESC: u8 = 0o335;

pub struct Slip {
    pub network: Network,
    pub nat: Nat,
    pub decoder: Decoder,
}

/// The characters of a datagram. The first END ends what noise on the line was.
pub fn encode(datagram: &[u8]) -> Vec<u8> {
    let mut line = vec![END];
    for &b in datagram {
        match b {
            END => line.extend([ESC, ESC_END]),
            ESC => line.extend([ESC, ESC_ESC]),
            _ => line.push(b),
        }
    }
    line.push(END);
    line
}

/// The datagrams in the characters of the line.
#[derive(Default)]
pub struct Decoder {
    datagram: Vec<u8>,
    escape: bool,
}

impl Decoder {
    /// The datagram that `c` ends, if there is one.
    pub fn take(&mut self, c: u8) -> Option<Vec<u8>> {
        let c = match (std::mem::take(&mut self.escape), c) {
            (_, END) => {
                let d = std::mem::take(&mut self.datagram);
                return (!d.is_empty() && d.len() <= MTU).then_some(d);
            }
            (false, ESC) => {
                self.escape = true;
                return None;
            }
            (true, ESC_END) => END,
            (true, ESC_ESC) => ESC,
            // Another character after ESC is an error: RFC 1055 leaves it as it is.
            (_, c) => c,
        };
        // A line without SLIP gives no END: do not keep all that it sends.
        if self.datagram.len() <= MTU {
            self.datagram.push(c);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(line: &[u8]) -> Vec<Vec<u8>> {
        let mut d = Decoder::default();
        line.iter().filter_map(|&c| d.take(c)).collect()
    }

    // RFC 1055: END is 192, ESC 219, ESC_END 220 and ESC_ESC 221.
    #[test]
    fn the_characters() {
        let d = [1, 192, 2, 219, 220, 221];
        let line = [192, 1, 219, 220, 2, 219, 221, 220, 221, 192];
        assert_eq!(encode(&d), line);
        assert_eq!(decode(&line), [d]);
    }

    #[test]
    fn many_datagrams() {
        let all: Vec<u8> = (0..=255).collect();
        let long = vec![7; 1006];
        let line = [encode(&all), encode(&[]), encode(&[0; 1007]), encode(&long)].concat();
        assert_eq!(decode(&line), [all, long]);
        // An END in the place of the second character.
        assert_eq!(decode(&[1, 219, 192, 2, 192]), [[1], [2]]);
    }
}
