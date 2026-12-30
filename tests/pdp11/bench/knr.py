"""The files of CoreMark in the C of 2.11BSD, which has no function prototypes.

convert(FILE, DIRECTORY...) gives the text. The C preprocessor of this computer does the
preprocessing, with the headers of the directories. Then:

- A function definition gets the declarations of its parameters after the list of their names, and a
  function declaration loses its parameters.
- A prototype converts an argument to the type of its parameter. Without prototypes, the call needs a cast
  for this. The calls with an argument of the type ee_u8 have it in the source.
"""

import re
import subprocess
from pathlib import Path

NAME = r"[A-Za-z_]\w*"
# Types with a size that can differ from that of the argument.
SCALARS = {"ee_s16", "ee_u16", "ee_s32", "ee_u32", "ee_size_t", "CORE_TICKS", "int", "long"}


def close(text, start):
    """The place after the parenthesis or brace that closes the one at `start`. A text in quotes can have both."""
    depth, k = 0, start
    while True:
        if text[k] in "\"'":
            k = re.compile(r"(?:[^\\" + text[k] + r"]|\\.)*").match(text, k + 1).end()
        elif text[k] in "({[":
            depth += 1
        elif text[k] in ")}]":
            depth -= 1
            if depth == 0:
                return k + 1
        k += 1


def split(text):
    """The parts between the commas that are in no parenthesis."""
    parts, start, k = [], 0, 0
    while k < len(text):
        if text[k] in "({[":
            k = close(text, k)
        elif text[k] in "\"'":
            k = re.compile(r"(?:[^\\" + text[k] + r"]|\\.)*").match(text, k + 1).end() + 1
        elif text[k] == ",":
            parts.append(text[start:k])
            start = k = k + 1
        else:
            k += 1
    parts.append(text[start:])
    return [p.strip() for p in parts if p.strip()]


def casts(text, types):
    """The statements in `text` with a cast at each argument for a parameter in `types`."""
    out, k = "", 0
    for m in iter(lambda: re.compile(rf"\b({NAME})\s*\(").search(text, k), None):
        end = close(text, m.end() - 1)
        arguments = [casts(a, types) for a in split(text[m.end() : end - 1])]
        for n, t in types.get(m[1], {}).items():
            arguments[n] = f"({t})({arguments[n]})"
        out += text[k : m.end()] + ", ".join(arguments) + ")"
        k = end
    return out + text[k:]


def convert(file, *directories):
    command = ["cpp", "-P", "-nostdinc", "-undef", '-DFLAGS_STR="-O -i"', *(f"-I{d}" for d in directories), file]
    text = subprocess.run(command, check=True, capture_output=True, text=True).stdout
    text = re.sub(r"\b(const|volatile)\b", "", text)
    # The compiler does not put two strings together.
    while (joined := re.sub(r'"((?:[^"\\]|\\.)*)"\s+"', r'"\1', text)) != text:
        text = joined
    if Path(file).name == "core_list_join.c":
        # It has no initialization of an automatic structure. The two members get their values before their use.
        text, n = re.subn(r"list_data(\s+)info\s*=\s*\{\s*0\s*\};", r"list_data\1info;", text)
        assert n == 1
    types, out, k = {}, "", 0
    # Each declaration or definition at the top level, up to its semicolon or its body.
    while m := re.compile(r"[^;{]*[;{]").match(text, k):
        head, end = m[0], m.end()
        if head.endswith("{"):
            end = close(text, end - 1)
        # A pointer to a function, or a function.
        f = re.search(rf"(\(\s*\*\s*{NAME}\s*\))\s*\(", head) or re.search(rf"({NAME})\s*\(", head)
        if f and "=" not in head:
            stop = close(head, f.end() - 1)
            parameters = [p for p in split(head[f.end() : stop - 1]) if p != "void"]
            kinds = [(p, re.fullmatch(rf"({NAME})(\s+{NAME})?", p)) for p in parameters]
            types[f[1]] = {n: t[1] for n, (_, t) in enumerate(kinds) if t and t[1] in SCALARS}
            if head.endswith("{"):
                names = [re.search(rf"({NAME})\s*(\[\w*\])?$", p)[1] for p in parameters]
                declarations = "".join(f"\n{p};" for p in parameters)
                body = casts(text[m.end() - 1 : end], types)
                out += f"{head[: f.end()]}{', '.join(names)}){declarations}\n{body}"
            else:
                out += head[: f.end()] + ")" + head[stop:]
        else:
            out += head
            if head.endswith("{"):
                out += text[m.end() : end]
        k = end
    return out + text[k:]
