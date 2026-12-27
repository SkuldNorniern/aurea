#!/usr/bin/env python3
"""Writes src/tables.rs from the Unicode Character Database.

    python tools/tables.py <ucd dir>

The directory holds LineBreak.txt, EastAsianWidth.txt, DerivedGeneralCategory.txt,
emoji-data.txt, DerivedBidiClass.txt, BidiBrackets.txt, GraphemeBreakProperty.txt and
DerivedCoreProperties.txt of one Unicode version.
"""

import os
import re
import sys

SIZE = 0x110000

# Line break classes after UAX #14 LB1: AI, SG and XX are AL, SA is CM or AL by general
# category, CJ is NS. QU splits by Pi and Pf, and U+25CC gets its own class for LB28a.
LINE = [
    "AL", "BK", "CR", "LF", "NL", "SP", "ZW", "ZWJ", "CM", "WJ", "GL", "BA", "HY", "HH",
    "CL", "CP", "EX", "SY", "OP", "QU", "QU_PI", "QU_PF", "IS", "NS", "B2", "CB", "BB", "IN",
    "NU", "PO", "PR", "ID", "EB", "EM", "JL", "JV", "JT", "H2", "H3", "HL", "AK", "AP",
    "AS", "VF", "VI", "RI", "DOTTED_CIRCLE",
]
EAST_ASIAN = 0x40
PICTOGRAPHIC_UNASSIGNED = 0x80

# Bidi classes, in the low five bits, then the paired bracket type.
BIDI = [
    "L", "R", "AL", "EN", "ES", "ET", "AN", "CS", "NSM", "BN", "B", "S", "WS", "ON", "LRE",
    "LRO", "RLE", "RLO", "PDF", "LRI", "RLI", "FSI", "PDI",
]
BIDI_LONG = {
    "Left_To_Right": "L", "Right_To_Left": "R", "Arabic_Letter": "AL",
    "European_Terminator": "ET", "Boundary_Neutral": "BN",
}
OPENING = 0x20
CLOSING = 0x40

# Grapheme_Cluster_Break in the low four bits, then Extended_Pictographic and Indic_Conjunct_Break.
GRAPHEME = [
    "OTHER", "CR", "LF", "CONTROL", "EXTEND", "ZWJ", "REGIONAL_INDICATOR", "PREPEND",
    "SPACING_MARK", "L", "V", "T", "LV", "LVT",
]
GRAPHEME_LONG = {"Regional_Indicator": "REGIONAL_INDICATOR", "SpacingMark": "SPACING_MARK"}
PICTOGRAPHIC = 0x10
CONJUNCT = {"Consonant": 0x20, "Linker": 0x40, "Extend": 0x60}


def ranges(path):
    """(first, last, value) for each data line, after the @missing defaults."""
    missing, given = [], []
    pattern = re.compile(r"([0-9A-F]+)(?:\.\.([0-9A-F]+))?\s*;\s*([^#\s]+)")
    with open(path, encoding="utf-8") as f:
        for line in f:
            at_missing = line.startswith("# @missing:")
            body = line[len("# @missing:"):] if at_missing else line.split("#", 1)[0]
            m = pattern.match(body.strip())
            if not m:
                continue
            first = int(m.group(1), 16)
            last = int(m.group(2), 16) if m.group(2) else first
            (missing if at_missing else given).append((first, last, m.group(3)))
    return missing + given


def table(path, default):
    values = [default] * SIZE
    for first, last, value in ranges(path):
        values[first:last + 1] = [value] * (last - first + 1)
    return values


def line_props(ucd):
    line = table(os.path.join(ucd, "LineBreak.txt"), "XX")
    category = table(os.path.join(ucd, "DerivedGeneralCategory.txt"), "Cn")
    width = table(os.path.join(ucd, "EastAsianWidth.txt"), "N")
    pictographic = [False] * SIZE
    for first, last, value in ranges(os.path.join(ucd, "emoji-data.txt")):
        if value == "Extended_Pictographic":
            pictographic[first:last + 1] = [True] * (last - first + 1)
    props = []
    for cp in range(SIZE):
        lb, gc = line[cp], category[cp]
        if lb in ("AI", "SG", "XX"):
            lb = "AL"
        elif lb == "SA":
            lb = "CM" if gc in ("Mn", "Mc") else "AL"
        elif lb == "CJ":
            lb = "NS"
        elif lb == "QU" and gc == "Pi":
            lb = "QU_PI"
        elif lb == "QU" and gc == "Pf":
            lb = "QU_PF"
        if cp == 0x25CC:
            lb = "DOTTED_CIRCLE"
        value = LINE.index(lb)
        if width[cp] in ("F", "W", "H"):
            value |= EAST_ASIAN
        if pictographic[cp] and gc == "Cn":
            value |= PICTOGRAPHIC_UNASSIGNED
        props.append(value)
    return props


def bidi_props(ucd):
    classes = table(os.path.join(ucd, "DerivedBidiClass.txt"), "L")
    props = [BIDI.index(BIDI_LONG.get(c, c)) for c in classes]
    pairs = []
    with open(os.path.join(ucd, "BidiBrackets.txt"), encoding="utf-8") as f:
        for line in f:
            fields = [x.strip() for x in line.split("#", 1)[0].split(";")]
            if len(fields) == 3:
                code, pair, kind = int(fields[0], 16), int(fields[1], 16), fields[2]
                props[code] |= OPENING if kind == "o" else CLOSING
                pairs.append((code, pair))
    return props, sorted(pairs)


def grapheme_props(ucd):
    props = [0] * SIZE
    for first, last, value in ranges(os.path.join(ucd, "GraphemeBreakProperty.txt")):
        name = GRAPHEME_LONG.get(value, value.upper())
        for code in range(first, last + 1):
            props[code] = GRAPHEME.index(name)
    for first, last, value in ranges(os.path.join(ucd, "emoji-data.txt")):
        if value == "Extended_Pictographic":
            for code in range(first, last + 1):
                props[code] |= PICTOGRAPHIC
    pattern = re.compile(r"([0-9A-F]+)(?:\.\.([0-9A-F]+))?\s*;\s*InCB\s*;\s*(\w+)")
    with open(os.path.join(ucd, "DerivedCoreProperties.txt"), encoding="utf-8") as f:
        for line in f:
            m = pattern.match(line)
            if not m:
                continue
            first = int(m.group(1), 16)
            last = int(m.group(2), 16) if m.group(2) else first
            for code in range(first, last + 1):
                props[code] |= CONJUNCT[m.group(3)]
    return props


def emoji_ranges(ucd):
    """The Emoji_Presentation ranges, merged and sorted."""
    found = sorted((first, last) for first, last, value in ranges(os.path.join(ucd, "emoji-data.txt"))
                   if value == "Emoji_Presentation")
    merged = []
    for first, last in found:
        if merged and first <= merged[-1][1] + 1:
            merged[-1] = (merged[-1][0], max(merged[-1][1], last))
        else:
            merged.append((first, last))
    return merged


def module(name, doc, consts, props, lookup):
    """A table module: constants, the two-level table and its lookup, and an ASCII table."""
    shift, index, blocks = split(props)
    print(f"{name}: shift {shift}, {2 * len(index) + len(blocks)} bytes")
    return f"""{doc}
pub(crate) mod {name} {{
{consts}

const SHIFT: u32 = {shift};

#[rustfmt::skip]
{array("INDEX", "u16", index)}

#[rustfmt::skip]
{array("BLOCKS", "u8", blocks)}

/// The table byte of each ASCII character.
#[rustfmt::skip]
pub(crate) {array("ASCII", "u8", props[:128])}

/// {lookup} of code point `code`, which is at most U+10FFFF.
#[inline]
pub(crate) fn props(code: u32) -> u8 {{
    let cp = code as usize;
    let block = usize::from(INDEX[cp >> SHIFT]);
    BLOCKS[block << SHIFT | cp & ((1 << SHIFT) - 1)]
}}
}}
"""


def split(values):
    """The two-level split with the fewest bytes: (shift, index, blocks)."""
    best = None
    for shift in range(4, 11):
        span = 1 << shift
        seen, index, blocks = {}, [], []
        for start in range(0, SIZE, span):
            block = tuple(values[start:start + span])
            if block not in seen:
                seen[block] = len(seen)
                blocks.extend(block)
            index.append(seen[block])
        size = 2 * len(index) + len(blocks)
        if best is None or size < best[0]:
            best = (size, shift, index, blocks)
    return best[1:]


def array(name, kind, values):
    lines = [f"static {name}: [{kind}; {len(values)}] = ["]
    row = "   "
    for value in values:
        item = f" {value},"
        if len(row) + len(item) > 100:
            lines.append(row)
            row = "   "
        row += item
    lines.append(row)
    lines.append("];")
    return "\n".join(lines)


def main():
    ucd = sys.argv[1]
    with open(os.path.join(ucd, "LineBreak.txt"), encoding="utf-8") as f:
        version = re.search(r"LineBreak-([\d.]+)\.txt", f.readline()).group(1)
    line_consts = "\n".join(f"pub(crate) const {name}: u8 = {i};" for i, name in enumerate(LINE))
    line_consts += f"""
/// East_Asian_Width is F, W or H.
pub(crate) const EAST_ASIAN: u8 = {EAST_ASIAN:#x};
/// Extended_Pictographic and not yet assigned.
pub(crate) const PICTOGRAPHIC_UNASSIGNED: u8 = {PICTOGRAPHIC_UNASSIGNED:#x};
pub(crate) const CLASS: u8 = 0x3f;
/// How many classes there are.
pub(crate) const COUNT: usize = {len(LINE)};"""
    bidi, pairs = bidi_props(ucd)
    bidi_consts = "\n".join(f"pub(crate) const {name}: u8 = {i};" for i, name in enumerate(BIDI))
    bidi_consts += f"""
/// An opening paired bracket.
pub(crate) const OPENING: u8 = {OPENING:#x};
/// A closing paired bracket.
pub(crate) const CLOSING: u8 = {CLOSING:#x};
pub(crate) const CLASS: u8 = 0x1f;

/// Each paired bracket and its pair, by code point.
#[rustfmt::skip]
pub(crate) {array("PAIRS", "(u32, u32)", [f"(0x{a:04x}, 0x{b:04x})" for a, b in pairs])}"""
    grapheme_consts = "\n".join(f"pub(crate) const {name}: u8 = {i};" for i, name in enumerate(GRAPHEME) if i > 0)
    grapheme_consts += f"""
/// 0 is any other character.
pub(crate) const CLASS: u8 = 0x0f;
/// Extended_Pictographic.
pub(crate) const PICTOGRAPHIC: u8 = {PICTOGRAPHIC:#x};
/// Indic_Conjunct_Break, two bits.
pub(crate) const CONJUNCT: u8 = 0x60;
pub(crate) const CONSONANT: u8 = {CONJUNCT["Consonant"]:#x};
pub(crate) const LINKER: u8 = {CONJUNCT["Linker"]:#x};
pub(crate) const CONJUNCT_EXTEND: u8 = {CONJUNCT["Extend"]:#x};"""
    out = f"""//! Generated by `tools/tables.py` from the Unicode Character Database {version}. Do not edit.

{module("line", "/// Line break classes, resolved as UAX #14 LB1 says, in the low six bits.", line_consts, line_props(ucd), "The class and flags")}
{module("bidi", "/// Bidi classes in the low five bits, then the paired bracket type.", bidi_consts, bidi, "The class and bracket type")}
{module("grapheme", "/// Grapheme cluster break classes, with Extended_Pictographic and Indic_Conjunct_Break.", grapheme_consts, grapheme_props(ucd), "The class and flags")}
/// Characters shown as emoji unless asked otherwise.
pub(crate) mod emoji {{
/// Emoji_Presentation, as inclusive code point ranges in order.
#[rustfmt::skip]
pub(crate) {array("PRESENTATION", "(u32, u32)", [f"(0x{a:04x}, 0x{b:04x})" for a, b in emoji_ranges(ucd)])}
}}"""
    path = os.path.join(os.path.dirname(__file__), "..", "src", "tables.rs")
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(out.rstrip("\n") + "\n")


if __name__ == "__main__":
    main()
