//! The types of a program: the parts `klty` of PROGRAM.kdbg (<https://github.com/NeoChen1024/kb11cc>, docs/debug.md, "The types").

use std::collections::HashMap;

/// The structures inside of a structure in which a member is looked for. In a damaged file, one can have itself as a member.
const DEPTH: usize = 8;

/// A basic type by its letter: `cChHiIlLfdv`.
pub type Letter = u8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Basic(Letter),
    Pointer(Box<Type>),
    /// 0 elements: the number is not known.
    Array(u16, Box<Type>),
    Function(Box<Type>),
    /// The structure or the union with this name. [`Types::structure`] has its members.
    Named(String),
    /// One without a name
    Structure(Box<Structure>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Structure {
    pub union: bool,
    pub size: u16,
    pub members: Vec<Member>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub place: u16,
    /// The lowest bit of a field, and the number of its bits.
    pub bits: Option<(u8, u8)>,
    pub kind: Type,
}

/// An argument or a variable of a function: its distance from the first argument or from R5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub place: i16,
    pub kind: Type,
}

#[derive(Clone, Debug, Default)]
pub struct Function {
    pub name: String,
    pub arguments: Vec<Variable>,
    pub variables: Vec<Variable>,
    structures: HashMap<String, Structure>,
}

#[derive(Clone, Debug, Default)]
struct Object {
    functions: Vec<Function>,
    structures: HashMap<String, Structure>,
    variables: HashMap<String, Type>,
}

/// The place in the program from which a name of a structure is looked for. All members and pointers of a variable keep that of
/// the variable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Context {
    object: usize,
    function: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Types {
    objects: Vec<Object>,
    /// `kb11cc -lto` put the functions of the objects together: the first arguments of a function can be in registers.
    pub together: bool,
    /// The first object with a structure or a variable of each name.
    structures: HashMap<String, usize>,
    variables: HashMap<String, usize>,
}

/// `kb11cc -lto` puts a number behind the name of a static function that two objects have: `name.12`.
fn plain(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((name, number)) if number.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => name,
    }
}

/// The lines of one part.
struct Lines<'a>(std::iter::Peekable<std::str::Lines<'a>>);

impl Lines<'_> {
    /// The rest of a line with a type, and the next lines for a structure without a name.
    fn kind(&mut self, text: &str) -> Option<Type> {
        let (first, rest) = text.split_at_checked(1)?;
        Some(match first {
            "*" => Type::Pointer(Box::new(self.kind(rest)?)),
            "(" => Type::Function(Box::new(self.kind(rest)?)),
            "[" => {
                let (number, rest) = rest.split_once(';')?;
                Type::Array(number.parse().ok()?, Box::new(self.kind(rest)?))
            }
            "S" | "U" => Type::Named(rest.into()),
            "{" | "<" => {
                let members = self.members()?;
                self.0.next_if_eq(&"}")?;
                Type::Structure(Box::new(Structure {
                    union: first == "<",
                    size: 0,
                    members,
                }))
            }
            _ => Type::Basic(
                *first
                    .as_bytes()
                    .first()
                    .filter(|b| b"cChHiIlLfdv".contains(b))?,
            ),
        })
    }

    fn members(&mut self) -> Option<Vec<Member>> {
        let mut members = Vec::new();
        while let Some(line) = self.0.next_if(|l| l.starts_with('m')) {
            let (place, rest) = line[1..].split_once(' ')?;
            let (name, kind) = rest.split_once(' ')?;
            let mut numbers = place.split(':');
            let place = numbers.next()?.parse().ok()?;
            let bits = match (numbers.next(), numbers.next()) {
                (Some(low), Some(bits)) => {
                    let (low, bits): (u8, u8) = (low.parse().ok()?, bits.parse().ok()?);
                    // A field is in one word.
                    (low < 16 && bits <= 16 - low).then_some(())?;
                    Some((low, bits))
                }
                _ => None,
            };
            members.push(Member {
                name: name.into(),
                place,
                bits,
                kind: self.kind(kind)?,
            });
        }
        Some(members)
    }
}

impl Types {
    /// The types of one more object. None: the text has an error.
    pub(crate) fn part(&mut self, text: &[u8]) -> Option<()> {
        let text = String::from_utf8_lossy(text);
        let mut lines = Lines(text.lines().peekable());
        let mut object = Object::default();
        let mut ended = false;
        while let Some(line) = lines.0.next() {
            let Some((letter, rest)) = line.split_at_checked(1) else {
                continue;
            };
            let function = object.functions.last_mut().filter(|_| !ended);
            match letter {
                "e" => ended = true,
                "f" => {
                    let (name, result) = rest.split_once(' ')?;
                    lines.kind(result)?;
                    object.functions.push(Function {
                        name: name.into(),
                        ..Function::default()
                    });
                }
                "a" | "l" => {
                    let (place, rest) = rest.split_once(' ')?;
                    let (name, kind) = rest.split_once(' ')?;
                    let variable = Variable {
                        name: name.into(),
                        place: place.parse().ok()?,
                        kind: lines.kind(kind)?,
                    };
                    let function = function?;
                    match letter {
                        "a" => function.arguments.push(variable),
                        _ => function.variables.push(variable),
                    }
                }
                "s" | "u" => {
                    let mut words = rest.split(' ');
                    let (size, _, name) = (words.next()?, words.next()?, words.next()?);
                    let structure = Structure {
                        union: letter == "u",
                        size: size.parse().ok()?,
                        members: lines.members()?,
                    };
                    let structures = match function {
                        Some(f) => &mut f.structures,
                        None => &mut object.structures,
                    };
                    structures.entry(name.into()).or_insert(structure);
                }
                "v" | "w" => {
                    let (name, kind) = rest.split_once(' ')?;
                    object.variables.insert(name.into(), lines.kind(kind)?);
                }
                _ => return None,
            }
        }
        let number = self.objects.len();
        for name in object.structures.keys() {
            self.structures.entry(name.clone()).or_insert(number);
        }
        for (name, kind) in &object.variables {
            // `extern int x[]` in one file says less than the definition in another one.
            let known = !matches!(kind, Type::Array(0, _));
            match self.variables.get(name) {
                Some(&n)
                    if !known || !matches!(self.objects[n].variables[name], Type::Array(0, _)) => {}
                _ => {
                    self.variables.insert(name.clone(), number);
                }
            }
        }
        self.objects.push(object);
        Some(())
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub(crate) fn with_functions(&self) -> usize {
        let objects = self.objects.iter();
        objects.filter(|o| !o.functions.is_empty()).count()
    }

    /// The number of the structures and of the functions.
    pub fn count(&self) -> (usize, usize) {
        let functions = self.objects.iter().map(|o| o.functions.len()).sum();
        (self.structures.len(), functions)
    }

    /// The place of a function, by its name in C. If static functions of more than one object have this name, it is the first
    /// one with this address in the order of the program: `before` is the number of those before it.
    pub fn function(&self, name: &str, before: usize) -> Option<Context> {
        let all = self.objects.iter().enumerate();
        let mut found = all.flat_map(|(object, o)| {
            let functions = o.functions.iter().enumerate();
            let same = functions.filter(|(_, f)| f.name == name || f.name == plain(name));
            same.map(move |(function, _)| Context {
                object,
                function: Some(function),
            })
        });
        let first = found.next()?;
        match before {
            0 => Some(first),
            n => found.nth(n - 1).or(Some(first)),
        }
    }

    pub fn in_function(&self, context: Context) -> Option<&Function> {
        self.objects[context.object]
            .functions
            .get(context.function?)
    }

    /// A variable outside of a function: that of the object of `from`, or the first one with this name.
    pub fn variable(&self, name: &str, from: Option<Context>) -> Option<(Context, &Type)> {
        let own = from.map(|c| c.object);
        let own = own.filter(|&n| self.objects[n].variables.contains_key(name));
        let first = || self.variables.get(name).or(self.variables.get(plain(name)));
        let object = own.or_else(|| first().copied())?;
        let variables = &self.objects[object].variables;
        let kind = variables.get(name).or(variables.get(plain(name)))?;
        let context = Context {
            object,
            function: None,
        };
        Some((context, kind))
    }

    /// A place to look for a structure if there is no variable or function.
    pub fn anywhere(&self) -> Option<Context> {
        (!self.objects.is_empty()).then_some(Context {
            object: 0,
            function: None,
        })
    }

    pub fn structure(&self, context: Context, name: &str) -> Option<&Structure> {
        let object = &self.objects[context.object];
        let function = context.function.and_then(|f| object.functions.get(f));
        let own = function.and_then(|f| f.structures.get(name));
        own.or_else(|| object.structures.get(name)).or_else(|| {
            self.objects[*self.structures.get(name)?]
                .structures
                .get(name)
        })
    }

    /// The structure of a type.
    pub fn members<'a>(&'a self, context: Context, kind: &'a Type) -> Option<&'a Structure> {
        match kind {
            Type::Named(name) => self.structure(context, name),
            Type::Structure(s) => Some(s),
            _ => None,
        }
    }

    /// The size in bytes, if the type is complete.
    pub fn size(&self, context: Context, kind: &Type) -> Option<u32> {
        Some(match kind {
            Type::Basic(b'c' | b'C') => 1,
            Type::Basic(b'h' | b'H' | b'i' | b'I') | Type::Pointer(_) => 2,
            Type::Basic(b'l' | b'L' | b'f') => 4,
            Type::Basic(b'd') => 8,
            Type::Basic(_) | Type::Function(_) => return None,
            Type::Array(n, of) => self.size(context, of)?.checked_mul((*n).into())?,
            Type::Named(name) => self.structure(context, name)?.size.into(),
            Type::Structure(s) => {
                let ends = s.members.iter().map(|m| match m.bits {
                    Some(_) => Some(u32::from(m.place) + 2),
                    None => self.size(context, &m.kind)?.checked_add(m.place.into()),
                });
                let end = ends.collect::<Option<Vec<_>>>()?.into_iter().max();
                end.unwrap_or(0).checked_next_multiple_of(2)?
            }
        })
    }

    /// A member by its name, with its distance from the start. If the structure itself has none, it can be in the structures
    /// inside of it: the macros of the kernel hide these, as `p_addr` for `p_un.p_alive.P_addr`.
    pub fn member<'a>(
        &'a self,
        context: Context,
        structure: &'a Structure,
        name: &str,
    ) -> Option<(u32, &'a Member)> {
        self.member_in(context, structure, name, DEPTH)
    }

    fn member_in<'a>(
        &'a self,
        context: Context,
        structure: &'a Structure,
        name: &str,
        depth: usize,
    ) -> Option<(u32, &'a Member)> {
        let own = structure.members.iter().find(|m| m.name == name);
        if let Some(m) = own {
            return Some((m.place.into(), m));
        }
        let depth = depth.checked_sub(1)?;
        structure.members.iter().find_map(|m| {
            let inner = self.members(context, &m.kind)?;
            let (place, found) = self.member_in(context, inner, name, depth)?;
            Some((u32::from(m.place) + place, found))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types(parts: &[&str]) -> Types {
        let mut all = Types::default();
        for part in parts {
            let text: String = part.split('|').map(|l| format!("{l}\n")).collect();
            all.part(text.as_bytes()).expect(part);
        }
        all
    }

    // The cases in which the first structure with a name is not the right one.
    #[test]
    fn the_order_of_a_search() {
        let all = types(&[
            "fone i|e|vfirst Sa|wmine Sbar|s2 1:1 a|m0 x i|s1 2:2 bar|m0 c c|s2 3:3 foo|m0 p *Sbar",
            // `foo` is the same as that of the first object, but `bar` is not.
            "ftwo i|a0 q *Sa|s4 4:4 a|m0 inside l|fhelp.3 i|e|vother Sfoo|wmine Sbar|s8 5:5 a|m0 y d|s6 6:6 bar|m0 c c|m2 more l",
            "ftwo i|e",
        ]);
        let size = |context, name: &str| all.structure(context, name).unwrap().size;
        let one = all.function("one", 0).unwrap();
        assert_eq!((size(one, "a"), size(one, "bar")), (2, 1));
        let two = all.function("two", 0).unwrap();
        // That of the function, that of the object, and the first one of the program
        assert_eq!(
            (size(two, "a"), size(two, "bar"), size(two, "foo")),
            (4, 6, 2)
        );
        let (other, kind) = all.variable("other", None).unwrap();
        let foo = all.members(other, kind).unwrap();
        let Type::Pointer(bar) = &foo.members[0].kind else {
            panic!("{foo:?}");
        };
        assert_eq!(all.size(other, bar), Some(6), "the bar of the variable");
        // The same names for static variables
        let mine = |from| {
            let (context, kind) = all.variable("mine", from).unwrap();
            all.size(context, kind)
        };
        assert_eq!(
            (mine(Some(one)), mine(Some(two)), mine(None)),
            (Some(1), Some(6), Some(1))
        );
        // The second static function with this name, and the numbers of -lto
        assert_eq!(all.function("two", 1).unwrap().object, 2);
        assert_eq!(all.function("one.12", 0), Some(one));
        assert_eq!(all.function("three", 0), None);
    }

    #[test]
    fn sizes_and_members() {
        let all = types(&[
            "e|vx Sproc|vtab [3;Sproc|vtab2 [0;i|vname [2;[3;*c|s14 1:1 proc|m0 p_nxt *Sproc|m2 flag c|m4:3:9 low I|m6 un <|m0 pri i\
             |m0 alive {|m0 c c|m2 P_addr [2;I|}|}",
            "e|vtab2 [5;i",
        ]);
        let size = |name| {
            let (context, kind) = all.variable(name, None).unwrap();
            all.size(context, kind)
        };
        assert_eq!(
            (size("x"), size("tab"), size("name")),
            (Some(14), Some(42), Some(12))
        );
        assert_eq!(size("tab2"), Some(10), "the array with its size");
        let (context, kind) = all.variable("x", None).unwrap();
        let proc = all.members(context, kind).unwrap();
        let (place, member) = all.member(context, proc, "P_addr").unwrap();
        assert_eq!((place, member.place), (8, 2));
        assert_eq!(
            all.member(context, proc, "low").unwrap().1.bits,
            Some((3, 9))
        );
        assert!(all.member(context, proc, "nobody").is_none());
        assert_eq!(all.size(context, &proc.members[3].kind), Some(6));
    }

    #[test]
    fn impossible_types() {
        let all = types(&[
            "e|vlarge [65535;[65535;[65535;i|vsame Ssame|vfar {|m65535 x [65535;[65535;c|}|s2 1:1 same|m0 inside Ssame|m1 more Ssame",
        ]);
        let of = |name| all.variable(name, None).unwrap();
        let size = |name| all.size(of(name).0, of(name).1);
        assert_eq!((size("large"), size("far")), (None, Some(65535 * 65536)));
        let (context, kind) = of("same");
        let same = all.members(context, kind).unwrap();
        assert!(all.member(context, same, "nobody").is_none());
        for bits in ["16:1", "0:17", "200:200"] {
            let text = format!("e\ns2 1:1 a\nm0:{bits} x i\n");
            assert!(Types::default().part(text.as_bytes()).is_none(), "{bits}");
        }
    }

    #[test]
    fn damaged_parts() {
        let text = "fone i|a0 q *Sa|s4 4:4 a|m0 un <|m0 l [2;l|}|e|vother Sfoo";
        for n in 0..text.len() {
            for c in ["", "9", "|", ";", "{", " ", "}"] {
                let part = format!("{}{c}{}", &text[..n], &text[n + 1..]).replace('|', "\n");
                let mut all = Types::default();
                if all.part(part.as_bytes()).is_some() {
                    let _ = (
                        all.function("one", 1),
                        all.variable("other", None),
                        all.count(),
                    );
                }
            }
        }
    }
}
