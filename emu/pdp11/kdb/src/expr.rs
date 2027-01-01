//! Expressions of C with the types of a program (docs/pdp11/debugger.md, "Expressions").

use std::fmt::Write;

use kb11_core_soft::view::{Mode, Space, View};
use kb11_debug::types::{Context, Function, Type, Types, Variable};
use kb11_debug::{Names, Place};

/// How a number is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Signed numbers are decimal, unsigned ones and addresses octal.
    Usual,
    Octal,
    Decimal,
    Hex,
    Character,
}

impl Format {
    /// `/o`, `/d`, `/x` or `/c`
    pub fn parse(text: &str) -> Result<Self, String> {
        Ok(match text {
            "o" => Self::Octal,
            "d" => Self::Decimal,
            "x" => Self::Hex,
            "c" => Self::Character,
            _ => return Err(format!("/{text}: /o, /d, /x or /c expected")),
        })
    }
}

/// The elements of an array that `p` shows, and the characters of a string.
const ELEMENTS: u32 = 64;
const CHARACTERS: u32 = 200;
/// The structures inside of structures that `p` shows.
const DEPTH: usize = 6;

/// What an expression sees: the program, and a function that runs or waits.
pub struct Scope<'a> {
    pub names: &'a Names,
    pub view: &'a View<'a>,
    pub place: Place,
    /// R0 and R1, if the function did not start yet: with `kb11cc -lto`, its first arguments can be there.
    pub registers: Option<[u16; 2]>,
    /// The address of the first argument on the stack, and R5 of the function, if they are known.
    pub arguments: Option<u16>,
    pub frame: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Number {
    Integer(i64),
    Float(f64),
}

/// A value, or a place in the memory with one.
#[derive(Clone, Debug)]
pub struct Value {
    kind: Type,
    /// The program with the names of the structures, and where in it the search starts.
    mode: Mode,
    context: Option<Context>,
    at: Result<(Space, u32), Number>,
    bits: Option<(u8, u8)>,
}

const INT: Type = Type::Basic(b'i');
const UNSIGNED: Type = Type::Basic(b'I');
const LONG: Type = Type::Basic(b'l');

/// A number of the D format or the first half of one.
fn floating(words: [u16; 4]) -> f64 {
    let exponent = i32::from(words[0] >> 7 & 0o377);
    if exponent == 0 {
        return 0.0;
    }
    let first = u64::from(words[0] & 0o177 | 0o200);
    let fraction = words[1..]
        .iter()
        .fold(first, |f, &w| f << 16 | u64::from(w));
    let value = fraction as f64 * 2f64.powi(exponent - 128 - 56);
    if words[0] >> 15 == 0 { value } else { -value }
}

/// A number as a variable of this type has it.
fn cut(kind: &Type, n: i64) -> i64 {
    match kind {
        Type::Basic(b'c') => (n as i8).into(),
        Type::Basic(b'C') => (n as u8).into(),
        Type::Basic(b'h' | b'i') => (n as i16).into(),
        Type::Basic(b'l') => (n as i32).into(),
        Type::Basic(b'L') => (n as u32).into(),
        _ => (n as u16).into(),
    }
}

/// The name of a type in C, for a message.
fn type_text(kind: &Type) -> String {
    let basic = |b: u8| match b {
        b'c' => "char",
        b'C' => "unsigned char",
        b'h' => "short",
        b'H' => "unsigned short",
        b'i' => "int",
        b'I' => "unsigned",
        b'l' => "long",
        b'L' => "unsigned long",
        b'f' => "float",
        b'd' => "double",
        _ => "void",
    };
    match kind {
        Type::Basic(b) => basic(*b).into(),
        Type::Pointer(t) => format!("{} *", type_text(t)),
        Type::Array(0, t) => format!("{} []", type_text(t)),
        Type::Array(n, t) => format!("{} [{n}]", type_text(t)),
        Type::Function(t) => format!("{} ()", type_text(t)),
        Type::Named(name) => format!("struct {name}"),
        Type::Structure(_) => "struct {...}".into(),
    }
}

impl<'a> Scope<'a> {
    fn types(&self, mode: Mode) -> Option<&'a Types> {
        self.names.of(mode).map(|s| &s.types)
    }

    fn mode(&self) -> Mode {
        match self.place.space {
            Space::I(mode) | Space::D(mode) => mode,
            Space::Physical => self.view.mode(),
        }
    }

    /// The types of the function of this scope.
    pub fn function(&self) -> Option<Context> {
        let (name, before) = self.names.function_number(self.place)?;
        let name = name.strip_prefix('_')?;
        self.types(self.mode())?.function(name, before)
    }

    /// Where the search for a structure starts, if no variable says it.
    fn context(&self) -> Option<Context> {
        let anywhere = || self.types(self.mode())?.anywhere();
        self.function().or_else(anywhere)
    }

    fn number(&self, kind: Type, n: i64) -> Value {
        Value {
            at: Err(Number::Integer(cut(&kind, n))),
            kind,
            mode: self.mode(),
            context: self.context(),
            bits: None,
        }
    }

    /// A structure at a place that no expression gives, for example in the physical memory.
    pub fn structure_at(&self, name: &str, space: Space, address: u32) -> Value {
        Value {
            kind: Type::Named(name.into()),
            mode: self.mode(),
            context: self.context(),
            at: Ok((space, address)),
            bits: None,
        }
    }

    /// None in place of a value: it was in a register, which can have something else now. `registers` is the number of the
    /// words that came in registers, before those on the stack.
    fn values(
        &self,
        of: &[Variable],
        from: Option<u16>,
        registers: u16,
    ) -> Vec<(String, Option<Value>)> {
        let values = of.iter().filter_map(|v| {
            let from = from?;
            let at = if (0..2 * registers as i16).contains(&v.place) {
                let word = self.registers.map(|r| r[v.place as usize / 2]);
                word.map(|w| Err(Number::Integer(cut(&v.kind, w.into()))))
            } else {
                let address = from
                    .wrapping_add_signed(v.place)
                    .wrapping_sub(2 * registers);
                Some(Ok((Space::D(self.mode()), address.into())))
            };
            let value = at.map(|at| Value {
                kind: v.kind.clone(),
                mode: self.mode(),
                context: self.function(),
                at,
                bits: None,
            });
            Some((v.name.clone(), value))
        });
        values.collect()
    }

    fn description(&self) -> Option<&'a Function> {
        self.types(self.mode())?.in_function(self.function()?)
    }

    /// The names and the values of the arguments of this function.
    pub fn arguments_of_function(&self) -> Vec<(String, Option<Value>)> {
        let registers = self.names.in_registers(self.place);
        self.description().map_or(Vec::new(), |f| {
            self.values(&f.arguments, self.arguments, registers)
        })
    }

    /// The arguments, and the variables of this function.
    pub fn variables(&self) -> Vec<(String, Option<Value>)> {
        let mut found = self.arguments_of_function();
        if let Some(f) = self.description() {
            found.extend(self.values(&f.variables, self.frame, 0));
        }
        found
    }

    fn name(&self, name: &str) -> Result<Value, String> {
        // The variable of an inner block comes first in the table.
        let mut own = self.variables().into_iter();
        if let Some((_, value)) = own.find(|v| v.0 == name) {
            return value.ok_or_else(|| {
                format!("{name} came in a register, which can have something else now")
            });
        }
        let modes = [self.mode()].into_iter().chain(Mode::ALL);
        for mode in modes {
            let Some(symbols) = self.names.of(mode) else {
                continue;
            };
            if let Some(address) = symbols.find_data(name) {
                let from = self.function().filter(|_| mode == self.mode());
                let known = symbols.types.variable(name, from);
                return Ok(Value {
                    kind: known.map_or(Type::Basic(b'v'), |k| k.1.clone()),
                    mode,
                    context: known.map(|k| k.0).or(symbols.types.anywhere()),
                    at: Ok((Space::D(mode), address.into())),
                    bits: None,
                });
            }
            if let Some((_, address)) = symbols.find(name) {
                return Ok(Value {
                    kind: Type::Function(Box::new(INT)),
                    mode,
                    context: symbols.types.anywhere(),
                    at: Ok((Space::I(mode), address.into())),
                    bits: None,
                });
            }
        }
        let registers = ["r0", "r1", "r2", "r3", "r4", "r5", "sp", "pc"];
        match registers.iter().position(|r| *r == name) {
            Some(n) => Ok(self.number(UNSIGNED, self.view.cpu.registers()[n].into())),
            None => Err(format!("{name}: no such name")),
        }
    }

    pub fn eval(&self, text: &str) -> Result<Value, String> {
        let mut parser = Parser {
            scope: self,
            rest: text.trim_start(),
        };
        let value = parser.binary(0)?;
        match parser.rest {
            "" => Ok(value),
            rest => Err(format!("{rest:?}: an operator expected")),
        }
    }

    /// An integer, for example a member of a structure.
    pub fn integer(&self, text: &str) -> Result<i64, String> {
        self.eval(text)?.integer(self)
    }
}

impl Value {
    fn number(&self, scope: &Scope) -> Result<Number, String> {
        let (space, address) = match self.at {
            Ok(place) => place,
            Err(number) => return Ok(number),
        };
        let word = |k: u32| {
            let last = space.last();
            let place = Place {
                space,
                overlay: 0,
                address: (address + k) & last,
            };
            scope.names.word(scope.view, place)
        };
        let integer = match &self.kind {
            Type::Basic(b'f') => {
                return Ok(Number::Float(floating([word(0)?, word(2)?, 0, 0])));
            }
            Type::Basic(b'd') => {
                let words = [word(0)?, word(2)?, word(4)?, word(6)?];
                return Ok(Number::Float(floating(words)));
            }
            Type::Basic(b'c' | b'C') => {
                let word = scope.names.word(
                    scope.view,
                    Place {
                        space,
                        overlay: 0,
                        address: address & !1,
                    },
                )?;
                i64::from(word.to_le_bytes()[address as usize & 1])
            }
            // The high word comes first.
            Type::Basic(b'l' | b'L') => i64::from(word(0)?) << 16 | i64::from(word(2)?),
            Type::Basic(b'v') => {
                return Err("no type is known: use a cast, for example *(int *)&NAME".into());
            }
            Type::Basic(_) | Type::Pointer(_) => word(0)?.into(),
            // As in C, these are their address.
            Type::Array(..) | Type::Function(_) => address.into(),
            Type::Named(_) | Type::Structure(_) => {
                return Err(format!("{} is no number", type_text(&self.kind)));
            }
        };
        Ok(Number::Integer(match self.bits {
            Some((low, bits)) => integer >> low & ((1 << bits) - 1),
            None => cut(&self.kind, integer),
        }))
    }

    pub fn integer(&self, scope: &Scope) -> Result<i64, String> {
        match self.number(scope)? {
            Number::Integer(n) => Ok(n),
            Number::Float(_) => Err("an integer expected".into()),
        }
    }

    pub fn address(&self) -> Option<u32> {
        self.at.ok().map(|a| a.1)
    }

    /// What the value points to. An array points to its first element.
    fn target(&self) -> Option<&Type> {
        match &self.kind {
            Type::Pointer(t) | Type::Array(_, t) => Some(t),
            _ => None,
        }
    }

    fn size(&self, scope: &Scope, kind: &Type) -> Result<i64, String> {
        let types = scope.types(self.mode).zip(self.context);
        let size = types.and_then(|(types, context)| types.size(context, kind));
        // Without types, the basic ones are known too.
        let size = size.or_else(|| match kind {
            Type::Basic(b'v') | Type::Function(_) => Some(1),
            Type::Basic(_) | Type::Pointer(_) => Types::default().size(Context::default(), kind),
            _ => None,
        });
        let size = size.map(i64::from);
        size.ok_or_else(|| format!("the size of {} is not known", type_text(kind)))
    }

    /// `*`: also of a number, which is then the address of a word.
    fn star(self, scope: &Scope) -> Result<Self, String> {
        let kind = match (&self.kind, self.target()) {
            (Type::Function(_), _) => return Ok(self),
            (Type::Basic(b'i' | b'I'), _) => INT,
            (_, Some(t)) => t.clone(),
            _ => return Err(format!("{} is no pointer", type_text(&self.kind))),
        };
        let address = self.integer(scope)? as u32 & 0o177_777;
        // A pointer in the kernel is one to the data of the kernel, also if the pointer itself has a physical address.
        let space = match (&kind, self.at) {
            (Type::Function(_), _) => Space::I(self.mode),
            (_, Ok((space, _))) if matches!(self.kind, Type::Array(..)) => space,
            _ => Space::D(self.mode),
        };
        let address = match self.at {
            Ok((_, whole)) if matches!(self.kind, Type::Array(..)) => whole,
            _ => address,
        };
        Ok(Self {
            kind,
            at: Ok((space, address)),
            bits: None,
            ..self
        })
    }

    pub fn member(self, scope: &Scope, name: &str) -> Result<Self, String> {
        let types = scope.types(self.mode).zip(self.context);
        let structure = types.and_then(|(t, c)| Some((t, c, t.members(c, &self.kind)?)));
        let Some((types, context, structure)) = structure else {
            return Err(match &self.kind {
                Type::Named(_) => format!("the members of {} are not known", type_text(&self.kind)),
                _ => format!("{} has no members", type_text(&self.kind)),
            });
        };
        let (place, member) = types
            .member(context, structure, name)
            .ok_or_else(|| format!("{} has no member {name}", type_text(&self.kind)))?;
        let (space, address) = self.at.map_err(|_| "no place in the memory".to_string())?;
        Ok(Self {
            kind: member.kind.clone(),
            at: Ok((space, (address + place) & space.last())),
            bits: member.bits,
            ..self
        })
    }

    /// The text of a string in the memory, up to its end, the `size` of its array or the most characters that `p` shows.
    fn string(&self, scope: &Scope, size: u32) -> Option<String> {
        let (space, address) = self.at.ok()?;
        let mut text = String::from("\"");
        for k in 0..size.min(CHARACTERS) {
            let c = Self {
                kind: Type::Basic(b'C'),
                at: Ok((space, (address + k) & space.last())),
                bits: None,
                ..*self
            };
            match c.integer(scope).ok()? as u8 {
                0 => return Some(text + "\""),
                b'\n' => text += "\\n",
                b'\t' => text += "\\t",
                b'"' => text += "\\\"",
                c if c == b' ' || c.is_ascii_graphic() => text.push(c.into()),
                c => {
                    let _ = write!(text, "\\{c:03o}");
                }
            }
        }
        Some(text + if size > CHARACTERS { "\"..." } else { "\"" })
    }

    fn integer_text(&self, scope: &Scope, n: i64, format: Format) -> String {
        let size = self.size(scope, &self.kind).unwrap_or(2);
        let bits = n & ((1i64 << (8 * size)) - 1);
        let octal = |n: i64| match n {
            0 => "0".into(),
            n => format!("0{n:o}"),
        };
        let character = |n: i64| match n as u8 {
            c if c == b' ' || c.is_ascii_graphic() => format!("'{}'", char::from(c)),
            c => format!("'\\{c:o}'"),
        };
        match (format, &self.kind) {
            (Format::Octal, _) => octal(bits),
            (Format::Hex, _) => format!("{bits:#x}"),
            (Format::Decimal, _) => n.to_string(),
            (Format::Character, _) => character(n),
            (Format::Usual, Type::Basic(b'c')) if n != 0 => format!("{n} {}", character(n)),
            (Format::Usual, Type::Basic(b'c' | b'h' | b'i' | b'l')) if self.bits.is_none() => {
                n.to_string()
            }
            _ => octal(bits),
        }
    }

    /// The name of the code or the data with this address.
    fn name(&self, scope: &Scope, address: i64) -> Option<String> {
        let code = matches!(self.target(), Some(Type::Function(_)))
            || matches!(self.kind, Type::Function(_));
        let space = if code {
            Space::I(self.mode)
        } else {
            Space::D(self.mode)
        };
        let place = Place {
            space,
            overlay: 0,
            address: address as u32,
        };
        let name = scope.names.text(place);
        (address != 0 && !name.starts_with(|c: char| c.is_ascii_digit())).then_some(name)
    }

    /// An address as a name, or as a number.
    pub fn place_text(&self, scope: &Scope) -> String {
        let address = match self.integer(scope) {
            Ok(n) => n,
            Err(e) => return e,
        };
        let name = self.name(scope, address);
        name.unwrap_or_else(|| format!("{address:06o}"))
    }

    /// The value in one line, for an argument.
    pub fn short(&self, scope: &Scope) -> String {
        match &self.kind {
            Type::Named(_) | Type::Structure(_) | Type::Array(..) => "{...}".into(),
            _ => self.text(scope, Format::Usual),
        }
    }

    pub fn text(&self, scope: &Scope, format: Format) -> String {
        let mut text = String::new();
        if let Err(e) = self.write(scope, format, 0, &mut text) {
            text += &format!("<{e}>");
        }
        text
    }

    fn write(
        &self,
        scope: &Scope,
        format: Format,
        depth: usize,
        text: &mut String,
    ) -> Result<(), String> {
        let types = scope.types(self.mode).zip(self.context);
        if let Some(structure) = types.and_then(|(t, c)| t.members(c, &self.kind)) {
            if depth == DEPTH {
                *text += "{...}";
                return Ok(());
            }
            let (space, address) = self.at.map_err(|_| "no place in the memory".to_string())?;
            let margin = "  ".repeat(depth + 1);
            *text += "{\n";
            for m in &structure.members {
                let member = Self {
                    kind: m.kind.clone(),
                    at: Ok((space, (address + u32::from(m.place)) & space.last())),
                    bits: m.bits,
                    ..*self
                };
                let _ = write!(text, "{margin}{} = ", m.name);
                if let Err(e) = member.write(scope, format, depth + 1, text) {
                    let _ = write!(text, "<{e}>");
                }
                *text += "\n";
            }
            *text += &margin[2..];
            *text += "}";
            return Ok(());
        }
        match &self.kind {
            Type::Named(_) => {
                return Err(format!(
                    "the members of {} are not known",
                    type_text(&self.kind)
                ));
            }
            Type::Array(n, of) => {
                let n = u32::from(*n);
                if matches!(**of, Type::Basic(b'c' | b'C')) && format == Format::Usual {
                    *text += &self.string(scope, n).ok_or("no memory")?;
                    return Ok(());
                }
                let size = self.size(scope, of)? as u32;
                let (space, address) = self.at.map_err(|_| "no place in the memory".to_string())?;
                let element = |k: u32| {
                    let element = Self {
                        kind: (**of).clone(),
                        at: Ok((
                            space,
                            address.wrapping_add(k.wrapping_mul(size)) & space.last(),
                        )),
                        bits: None,
                        ..*self
                    };
                    let mut text = String::new();
                    element
                        .write(scope, format, depth, &mut text)
                        .map(|()| text)
                };
                // Equal elements one after the other come one time.
                let mut groups: Vec<(String, u32)> = Vec::new();
                for k in 0..n.min(ELEMENTS) {
                    let one = element(k)?;
                    match groups.last_mut() {
                        Some((last, count)) if *last == one => *count += 1,
                        _ => groups.push((one, 1)),
                    }
                }
                let groups = groups.into_iter().map(|(text, count)| match count {
                    1 => text,
                    n => format!("{text} <{n} times>"),
                });
                let more = if n > ELEMENTS { ", ..." } else { "" };
                *text += &format!("{{{}{more}}}", groups.collect::<Vec<_>>().join(", "));
                return Ok(());
            }
            _ => {}
        }
        let n = match self.number(scope)? {
            Number::Float(x) => {
                let _ = write!(text, "{x}");
                return Ok(());
            }
            Number::Integer(n) => n,
        };
        *text += &self.integer_text(scope, n, format);
        if format != Format::Usual {
            return Ok(());
        }
        if let Type::Pointer(to) = &self.kind
            && matches!(**to, Type::Basic(b'c' | b'C'))
            && n != 0
        {
            let string = self.clone().star(scope)?.string(scope, u32::MAX);
            if let Some(string) = string.filter(|s| !s.contains('\\')) {
                let _ = write!(text, " {string}");
                return Ok(());
            }
        }
        if matches!(self.kind, Type::Pointer(_) | Type::Function(_))
            && let Some(name) = self.name(scope, n)
        {
            let _ = write!(text, " <{name}>");
        }
        Ok(())
    }
}

/// The operators with two sides, the weakest first.
const OPERATORS: [&[&str]; 8] = [
    &["|"],
    &["^"],
    &["&"],
    &["==", "!="],
    &["<=", ">=", "<", ">"],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];

struct Parser<'a> {
    scope: &'a Scope<'a>,
    rest: &'a str,
}

impl<'a> Parser<'a> {
    fn accept(&mut self, text: &str) -> bool {
        let Some(rest) = self.rest.strip_prefix(text) else {
            return false;
        };
        self.rest = rest.trim_start();
        true
    }

    fn need(&mut self, text: &str) -> Result<(), String> {
        if self.accept(text) {
            return Ok(());
        }
        Err(match self.rest {
            "" => format!("{text:?} expected at the end"),
            rest => format!("{rest:?}: {text:?} expected"),
        })
    }

    /// Two characters that would be two operators here, but another one in C.
    fn refuse(&self) -> Result<(), String> {
        let found = ["&&", "||", "++", "--"]
            .iter()
            .find(|o| self.rest.starts_with(**o));
        found.map_or(Ok(()), |o| {
            Err(format!("{o}: `print` does not have this operator"))
        })
    }

    fn word(&mut self) -> Option<&'a str> {
        let end = self
            .rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest.trim_start();
        (!word.is_empty()).then_some(word)
    }

    fn binary(&mut self, level: usize) -> Result<Value, String> {
        let Some(operators) = OPERATORS.get(level) else {
            return self.unary();
        };
        let mut left = self.binary(level + 1)?;
        loop {
            self.refuse()?;
            let found = operators.iter().find(|o| {
                let rest = self.rest.strip_prefix(**o);
                // `<` is not the start of `<<`.
                rest.is_some_and(|r| level != 4 || o.len() == 2 || !r.starts_with(['<', '>']))
            });
            let Some(operator) = found else {
                return Ok(left);
            };
            self.accept(operator);
            let right = self.binary(level + 1)?;
            left = self.operation(operator, left, right)?;
        }
    }

    fn operation(&self, operator: &str, left: Value, right: Value) -> Result<Value, String> {
        let scope = self.scope;
        if let (Number::Float(_), _) | (_, Number::Float(_)) =
            (left.number(scope)?, right.number(scope)?)
        {
            return Err("only integers have operators here".into());
        }
        let (a, b) = (left.integer(scope)?, right.integer(scope)?);
        // A pointer and a number, or two pointers
        let pointer = |v: &Value, n: i64, by: i64| {
            let to = v.target().cloned().unwrap_or(INT);
            let step = v.size(scope, &to)?;
            Ok::<_, String>(Value {
                at: Err(Number::Integer((n + step * by) & 0o177_777)),
                kind: Type::Pointer(Box::new(to)),
                bits: None,
                ..*v
            })
        };
        match (operator, left.target(), right.target()) {
            ("+", Some(_), None) => return pointer(&left, a, b),
            ("+", None, Some(_)) => return pointer(&right, b, a),
            ("-", Some(_), None) => return pointer(&left, a, -b),
            ("-", Some(to), Some(_)) => {
                let size = left.size(scope, to)?;
                return Ok(scope.number(INT, (a - b) / size));
            }
            _ => {}
        }
        let truth = |t: bool| Ok(scope.number(INT, t.into()));
        let n = match operator {
            "|" => a | b,
            "^" => a ^ b,
            "&" => a & b,
            "==" => return truth(a == b),
            "!=" => return truth(a != b),
            "<=" => return truth(a <= b),
            ">=" => return truth(a >= b),
            "<" => return truth(a < b),
            ">" => return truth(a > b),
            "<<" => a << (b & 31),
            ">>" => a >> (b & 31),
            "+" => a + b,
            "-" => a - b,
            "*" => a.wrapping_mul(b),
            _ if b == 0 => return Err("a division by 0".into()),
            "/" => a / b,
            _ => a % b,
        };
        let is = |letters: &[u8]| {
            let one = |v: &Value| matches!(v.kind, Type::Basic(k) if letters.contains(&k));
            one(&left) || one(&right)
        };
        let kind = match (is(b"lL"), is(b"HIL") || left.target().is_some()) {
            (true, false) => LONG,
            (true, true) => Type::Basic(b'L'),
            (false, true) => UNSIGNED,
            _ => INT,
        };
        Ok(scope.number(kind, n))
    }

    /// A type in parentheses, after `(`. None: it is no type, and nothing is read.
    fn cast(&mut self) -> Result<Option<Type>, String> {
        let start = self.rest;
        let (mut unsigned, mut kind) = (false, None);
        loop {
            let before = self.rest;
            let Some(word) = self.word() else {
                break;
            };
            kind = Some(match word {
                "struct" | "union" => {
                    let name = self.word().ok_or("the name of a structure expected")?;
                    Type::Named(name.into())
                }
                "unsigned" => {
                    unsigned = true;
                    kind.unwrap_or(INT)
                }
                "char" => Type::Basic(b'c'),
                "short" => Type::Basic(b'h'),
                "int" => kind.unwrap_or(INT),
                "long" => LONG,
                "float" => Type::Basic(b'f'),
                "double" => Type::Basic(b'd'),
                "void" => Type::Basic(b'v'),
                _ => {
                    self.rest = before;
                    break;
                }
            });
        }
        let Some(mut kind) = kind else {
            self.rest = start;
            return Ok(None);
        };
        if let Type::Basic(b) = &mut kind
            && unsigned
        {
            *b = b.to_ascii_uppercase();
        }
        while self.accept("*") {
            kind = Type::Pointer(Box::new(kind));
        }
        self.need(")")?;
        Ok(Some(kind))
    }

    fn unary(&mut self) -> Result<Value, String> {
        let scope = self.scope;
        self.refuse()?;
        if self.accept("*") {
            return self.unary()?.star(scope);
        }
        if self.accept("&") {
            let value = self.unary()?;
            if value.bits.is_some() {
                return Err("a bit field has no address".into());
            }
            let (_, address) = value.at.map_err(|_| "& of a number".to_string())?;
            return Ok(Value {
                at: Err(Number::Integer(address.into())),
                kind: Type::Pointer(Box::new(value.kind)),
                bits: None,
                ..value
            });
        }
        for operator in ["-", "~", "!"] {
            if self.accept(operator) {
                let value = self.unary()?;
                let n = value.integer(scope)?;
                let kind = match value.kind {
                    Type::Basic(b'l' | b'L') => value.kind,
                    _ => INT,
                };
                return Ok(match operator {
                    "-" => scope.number(kind, -n),
                    "~" => scope.number(kind, !n),
                    _ => scope.number(INT, (n == 0).into()),
                });
            }
        }
        let value = if self.accept("(") {
            if let Some(kind) = self.cast()? {
                let value = self.unary()?;
                let n = value.integer(scope)?;
                return Ok(Value {
                    at: Err(Number::Integer(cut(&kind, n))),
                    kind,
                    bits: None,
                    context: value
                        .context
                        .or_else(|| scope.types(value.mode).and_then(Types::anywhere)),
                    ..value
                });
            }
            let value = self.binary(0)?;
            self.need(")")?;
            value
        } else {
            self.primary()?
        };
        self.postfix(value)
    }

    fn postfix(&mut self, mut value: Value) -> Result<Value, String> {
        let scope = self.scope;
        loop {
            let arrow = self.accept("->");
            if arrow || self.accept(".") {
                let name = self.word().ok_or("the name of a member expected")?;
                // As the old compiler, `.` is also good for a pointer.
                if arrow || matches!(value.kind, Type::Pointer(_)) {
                    value = value.star(scope)?;
                }
                value = value.member(scope, name)?;
            } else if self.accept("[") {
                let index = self.binary(0)?;
                self.need("]")?;
                let (space, whole) = match (&value.kind, value.at) {
                    (Type::Array(..), Ok(place)) => place,
                    _ => {
                        let sum = self.operation("+", value, index)?;
                        value = sum.star(scope)?;
                        continue;
                    }
                };
                let to = value.target().cloned().unwrap_or(INT);
                let offset = value.size(scope, &to)? * index.integer(scope)?;
                let address = (i64::from(whole) + offset) as u32 & space.last();
                value = Value {
                    kind: to,
                    at: Ok((space, address)),
                    bits: None,
                    ..value
                };
            } else {
                return Ok(value);
            }
        }
    }

    fn primary(&mut self) -> Result<Value, String> {
        let scope = self.scope;
        if let Some(rest) = self.rest.strip_prefix('\'') {
            let mut c = rest.chars();
            let (value, end) = (c.next(), c.next());
            if let (Some(value), Some('\'')) = (value.filter(char::is_ascii), end) {
                self.rest = c.as_str().trim_start();
                return Ok(scope.number(INT, u32::from(value).into()));
            }
            return Err(format!("{:?}: a character as 'a' expected", self.rest));
        }
        let start = self.rest;
        let word = self.word();
        let word = word.ok_or_else(|| match start {
            "" => "an expression expected".to_string(),
            _ => format!("{start:?}: a name or a number expected"),
        })?;
        if !word.starts_with(|c: char| c.is_ascii_digit()) {
            return scope.name(word);
        }
        // As in C: 0 is before an octal number.
        let digits = word.trim_end_matches(['l', 'L']);
        let n = match digits.strip_prefix("0x") {
            Some(hex) => i64::from_str_radix(hex, 16),
            None if digits.starts_with('0') => i64::from_str_radix(digits, 8),
            None => digits.parse(),
        };
        let n = n.ok().filter(|&n| n <= u32::MAX.into());
        let n = n.ok_or_else(|| format!("{word}: a number of C expected"))?;
        let kind = match n {
            _ if digits != word || n > 0o177_777 => LONG,
            n if n > 0o77_777 => UNSIGNED,
            _ => INT,
        };
        Ok(scope.number(kind, n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_the_d_format() {
        // The words are those that the cc of 2.11BSD gives for these constants.
        assert_eq!(floating([0o40200, 0, 0, 0]), 1.0);
        assert_eq!(floating([0o140400, 0, 0, 0]), -2.0);
        assert_eq!(floating([0o37600, 0, 0, 0]), 0.25);
        assert_eq!(
            floating([0o40511, 0o7732, 0o121041, 0o64302]),
            std::f64::consts::PI
        );
        assert_eq!(floating([0, 1, 1, 1]), 0.0);
    }
}
