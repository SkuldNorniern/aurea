//! Line break opportunities, as UAX #14 finds them with its default rules.
// casts are classes, under 64, and table indexes; the const fns can't use From
#![allow(clippy::cast_possible_truncation, clippy::cast_lossless)]

use crate::tables::line::{
    AK, AL, AP, AS, ASCII, B2, BA, BB, BK, CB, CL, CLASS, CM, COUNT, CP, CR, DOTTED_CIRCLE,
    EAST_ASIAN, EB, EM, EX, GL, H2, H3, HH, HL, HY, ID, IN, IS, JL, JT, JV, LF, NL, NS, NU, OP,
    PICTOGRAPHIC_UNASSIGNED, PO, PR, QU, QU_PF, QU_PI, RI, SP, SY, VF, VI, WJ, ZW, ZWJ, props,
};

/// What may happen at a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    /// A line may end here.
    Allowed,
    /// A line ends here: after a hard line break, and at the end of the text.
    Mandatory,
}

/// Each place a line may or must end in `text`, as a byte offset, in order. The end of the text
/// always comes last, as [`Break::Mandatory`]; the start never comes.
///
/// ```
/// use aurea_unicode::line::{Break, breaks};
///
/// let found: Vec<_> = breaks("one two\nthree").collect();
/// assert_eq!(
///     found,
///     [(4, Break::Allowed), (8, Break::Mandatory), (13, Break::Mandatory)]
/// );
/// ```
pub fn breaks(text: &str) -> Breaks<'_> {
    let bytes = text.as_bytes();
    let first = props_at(bytes, 0);
    let a = first.map_or(NO_UNIT, |(p, _)| unit(p));
    Breaks {
        text: bytes,
        at: first.map_or(0, |(_, len)| len),
        a,
        state: enter(START, a.column()),
    }
}

/// Whether `c` closes something before it: a closing bracket or quotation mark, or a quotation
/// mark that may close, such as `"`. Korean attaches a particle after one to the word, as in
/// `“안녕”이라고`.
///
/// ```
/// use aurea_unicode::line::closing;
///
/// assert!(closing('”') && closing(')') && closing('」') && closing('"'));
/// assert!(!closing('“') && !closing('(') && !closing('가'));
/// assert!(!closing('。') && !closing('，'), "full stops and commas close nothing");
/// ```
pub fn closing(c: char) -> bool {
    let code = u32::from(c);
    let class = if code < 0x80 {
        ASCII[code as usize]
    } else {
        props(code)
    } & CLASS;
    // CL also holds the ideographic commas and full stops, which end a clause, not a quote
    const STOPS: [char; 11] = [
        '\u{3001}', '\u{3002}', '\u{FE10}', '\u{FE11}', '\u{FE12}', '\u{FE50}', '\u{FE52}',
        '\u{FF0C}', '\u{FF0E}', '\u{FF61}', '\u{FF64}',
    ];
    matches!(class, CL | CP | QU | QU_PF) && !STOPS.contains(&c)
}

/// The iterator [`breaks`] returns. It reads each character once, and further ahead only where a
/// rule looks there.
#[derive(Debug)]
pub struct Breaks<'a> {
    text: &'a [u8],
    /// The next character to read.
    at: usize,
    /// The unit before the next boundary. Marks after it still join it. [`NO_UNIT`] once the
    /// end has come.
    a: Unit,
    /// `a`'s class with what the rules remember up to it.
    state: u8,
}

impl Iterator for Breaks<'_> {
    type Item = (usize, Break);

    #[inline(always)]
    fn next(&mut self) -> Option<(usize, Break)> {
        // in locals, so the loop keeps them in registers
        let mut a = self.a;
        if a == NO_UNIT {
            return None;
        }
        let mut at = self.at;
        let mut state = self.state;
        let text = self.text;
        loop {
            let Some((p, len)) = props_at(text, at) else {
                // LB3
                self.a = NO_UNIT;
                return Some((text.len(), Break::Mandatory));
            };
            let b = if matches!(p & CLASS, CM | ZWJ) {
                // LB9: X (CM | ZWJ)* is X, unless X ends a line or is a space
                if !matches!(a.class(), BK | CR | LF | NL | SP | ZW) {
                    a = a.joined(p & CLASS == ZWJ);
                    at += len;
                    continue;
                }
                unit(p)
            } else {
                Unit(u16::from(p))
            };
            let start = at;
            at += len;
            let step = STEPS[usize::from(state)][usize::from(b.column())];
            // a joiner after `a` makes any answer LOOK
            let code = (step >> 8) | (u16::from(a.joiner()) * LOOK);
            let (after, last) = (a, state);
            state = step as u8;
            a = b;
            // most boundaries are no break: one test for them
            if code == KEEP {
                continue;
            }
            let kind = match code {
                ALLOW => Break::Allowed,
                MUST => Break::Mandatory,
                _ => match look(text, start, after, b, last) {
                    Some(kind) => kind,
                    None => continue,
                },
            };
            self.a = a;
            self.at = at;
            self.state = state;
            return Some((start, kind));
        }
    }
}

/// A character with the marks that join it: the table byte of the character, its class in the
/// low six bits and the East Asian and pictographic flags above, and [`JOINER`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Unit(u16);

/// The unit's last character is a zero width joiner (LB8a).
const JOINER: u16 = 0x100;
/// A class no character has: before the start or past the end of the text.
const NONE: u8 = CLASS;
const NO_UNIT: Unit = Unit(NONE as u16);

impl Unit {
    const fn class(self) -> u8 {
        self.0 as u8 & CLASS
    }

    /// Its class and East Asian flag, a column of [`STEPS`].
    const fn column(self) -> u8 {
        self.0 as u8 & (CLASS | EAST_ASIAN)
    }

    const fn east_asian(self) -> bool {
        self.0 & EAST_ASIAN as u16 != 0
    }

    const fn pictographic_unassigned(self) -> bool {
        self.0 & PICTOGRAPHIC_UNASSIGNED as u16 != 0
    }

    const fn joiner(self) -> bool {
        self.0 & JOINER != 0
    }

    /// With a mark joined on, a zero width joiner when `joiner`.
    const fn joined(self, joiner: bool) -> Self {
        Self(self.0 & !JOINER | if joiner { JOINER } else { 0 })
    }
}

/// The unit of one character with table byte `p`. A lone mark is a letter that is not East Asian
/// (LB10).
#[inline]
fn unit(p: u8) -> Unit {
    match p & CLASS {
        CM => Unit(AL as u16),
        ZWJ => Unit(AL as u16 | JOINER),
        _ => Unit(u16::from(p)),
    }
}

/// The unit at byte `at` with the marks that join it, and where it ends.
fn unit_at(text: &[u8], at: usize) -> Option<(Unit, usize)> {
    let (p, len) = props_at(text, at)?;
    let mut unit = unit(p);
    let mut end = at + len;
    if !matches!(unit.class(), BK | CR | LF | NL | SP | ZW) {
        while let Some((p, len)) = props_at(text, end) {
            if !matches!(p & CLASS, CM | ZWJ) {
                break;
            }
            unit = unit.joined(p & CLASS == ZWJ);
            end += len;
        }
    }
    Some((unit, end))
}

/// The table byte of the character at byte `at` of valid UTF-8, and its length.
#[inline]
fn props_at(text: &[u8], at: usize) -> Option<(u8, usize)> {
    let lead = *text.get(at)?;
    if lead < 0x80 {
        return Some((ASCII[usize::from(lead)], 1));
    }
    let tail = |i: usize| u32::from(text.get(at + i).copied().unwrap_or(0) & 0x3f);
    let (code, len) = match lead {
        0xc0..0xe0 => (u32::from(lead & 0x1f) << 6 | tail(1), 2),
        0xe0..0xf0 => (u32::from(lead & 0x0f) << 12 | tail(1) << 6 | tail(2), 3),
        _ => (
            u32::from(lead & 0x07) << 18 | tail(1) << 12 | tail(2) << 6 | tail(3),
            4,
        ),
    };
    Some((props(code), len))
}

/// The boundary before `b` with the units around it, where the step table can't tell. Kept out
/// of the loop, which it would crowd.
#[cold]
#[inline(never)]
fn look(text: &[u8], start: usize, a: Unit, b: Unit, state: u8) -> Option<Break> {
    // only a closing quote asks about the unit before its own (LB19a); the other states that
    // do know it
    let before = if a.class() == QU_PF {
        unit_before(text, base_start(text, start))
    } else {
        units_of(state).1
    };
    decide(window(text, start, before, a, b), context(state))
}

/// Where the character before byte `at` starts, `None` at the start of the text.
fn char_before(text: &[u8], at: usize) -> Option<usize> {
    let mut i = at.checked_sub(1)?;
    while i > 0 && text[i] & 0xc0 == 0x80 {
        i -= 1;
    }
    Some(i)
}

/// Where the unit ending at byte `end` starts: back past the marks that joined it.
fn base_start(text: &[u8], end: usize) -> usize {
    let mut at = end;
    while let Some(i) = char_before(text, at) {
        let joins = props_at(text, i).is_some_and(|(p, _)| matches!(p & CLASS, CM | ZWJ));
        at = i;
        if !joins {
            break;
        }
    }
    at
}

/// The unit ending at byte `end`, [`NO_UNIT`] at the start of the text. Marks after a line end
/// or a space make their own unit (LB10).
fn unit_before(text: &[u8], end: usize) -> Unit {
    let start = base_start(text, end);
    let Some((p, _)) = props_at(text, start) else {
        return NO_UNIT;
    };
    let base = unit(p);
    let marked = start + props_at(text, start).map_or(0, |(_, len)| len) < end;
    if marked && matches!(base.class(), BK | CR | LF | NL | SP | ZW) {
        return Unit(AL as u16);
    }
    base
}

/// The boundary before `b`, which starts at byte `start`, with the units around it. It reads on
/// past `b` only where a rule looks there.
fn window(text: &[u8], start: usize, before: Unit, a: Unit, b: Unit) -> Window {
    let (ac, bc) = (a.class(), b.class());
    let ahead =
        quote(bc) || bc == IS || (matches!(ac, PO | PR) && bc == OP) || (aksara(ac) && aksara(bc));
    let next = if ahead {
        unit_at(text, start).and_then(|(_, end)| unit_at(text, end))
    } else {
        None
    };
    let after_next = next.and_then(|(unit, end)| {
        if unit.class() == IS {
            unit_at(text, end)
        } else {
            None
        }
    });
    Window {
        before,
        a,
        b,
        next: next.map_or(NO_UNIT, |(unit, _)| unit),
        after_next: after_next.map_or(NONE, |(unit, _)| unit.class()),
    }
}

/// The units around a boundary, which falls between `a` and `b`. [`NO_UNIT`] past either end.
#[derive(Clone, Copy)]
struct Window {
    before: Unit,
    a: Unit,
    b: Unit,
    next: Unit,
    after_next: u8,
}

/// What the rules look back on, for one boundary.
#[derive(Clone, Copy)]
struct Context {
    /// The class of the last unit before the boundary that is not a space.
    spaced: u8,
    /// The class of the unit before that one, [`NONE`] at the start of the text.
    before_spaced: u8,
    /// [`NUMBER`], [`NUMBER_CLOSED`] and [`INDICATORS_ODD`].
    flags: u8,
}

/// The unit before the boundary ends `NU (SY | IS)*`.
const NUMBER: u8 = 1;
/// ... or `NU (SY | IS)* (CL | CP)`.
const NUMBER_CLOSED: u8 = 2;
/// Regional indicators right before the boundary, odd.
const INDICATORS_ODD: u8 = 4;

impl Context {
    const fn has(self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

// States: a class, for the unit before the boundary, or one of these, which carry what the rules
// remember. A class state is the plain case: a space after nothing the space rules name, a
// quote that opens nothing, a number separator outside a number, an even regional indicator, a
// closing parenthesis that is not East Asian, a hyphen inside a word.
const SPACE_AFTER_ZW: u8 = COUNT as u8;
const SPACE_AFTER_OP: u8 = SPACE_AFTER_ZW + 1;
const SPACE_AFTER_OPENING_QUOTE: u8 = SPACE_AFTER_ZW + 2;
const SPACE_AFTER_QUOTE: u8 = SPACE_AFTER_ZW + 3;
const SPACE_AFTER_CLOSE: u8 = SPACE_AFTER_ZW + 4;
const SPACE_AFTER_B2: u8 = SPACE_AFTER_ZW + 5;
/// A QU_PI at the start, or after an opening (LB15a).
const OPENING_QUOTE: u8 = SPACE_AFTER_ZW + 6;
const SY_IN_NUMBER: u8 = SPACE_AFTER_ZW + 7;
const IS_IN_NUMBER: u8 = SPACE_AFTER_ZW + 8;
const CL_AFTER_NUMBER: u8 = SPACE_AFTER_ZW + 9;
const CP_AFTER_NUMBER: u8 = SPACE_AFTER_ZW + 10;
const RI_ODD: u8 = SPACE_AFTER_ZW + 11;
/// East Asian closing parentheses (LB30).
const WIDE_CP: u8 = SPACE_AFTER_ZW + 12;
const WIDE_CP_AFTER_NUMBER: u8 = SPACE_AFTER_ZW + 13;
/// Hyphens that start a word (LB20a) or follow a Hebrew letter (LB21a).
const HY_STARTS_WORD: u8 = SPACE_AFTER_ZW + 14;
const HH_STARTS_WORD: u8 = SPACE_AFTER_ZW + 15;
const HY_AFTER_HL: u8 = SPACE_AFTER_ZW + 16;
const HH_AFTER_HL: u8 = SPACE_AFTER_ZW + 17;
/// A virama after an aksara (LB28a).
const VI_AFTER_AKSARA: u8 = SPACE_AFTER_ZW + 18;
/// Before the first unit.
const START: u8 = SPACE_AFTER_ZW + 19;
const STATES: usize = START as usize + 1;
/// A column of [`STEPS`]: a class and the East Asian flag.
const COLUMNS: usize = 0x80;

/// The class of the unit a state stands for.
const fn class_of(state: u8) -> u8 {
    match state {
        SPACE_AFTER_ZW..=SPACE_AFTER_B2 => SP,
        OPENING_QUOTE => QU_PI,
        SY_IN_NUMBER => SY,
        IS_IN_NUMBER => IS,
        CL_AFTER_NUMBER => CL,
        CP_AFTER_NUMBER | WIDE_CP | WIDE_CP_AFTER_NUMBER => CP,
        RI_ODD => RI,
        HY_STARTS_WORD | HY_AFTER_HL => HY,
        HH_STARTS_WORD | HH_AFTER_HL => HH,
        VI_AFTER_AKSARA => VI,
        START => NONE,
        class => class,
    }
}

/// The state after a unit with column `column` follows state `state`.
const fn enter(state: u8, column: u8) -> u8 {
    let b = column & CLASS;
    match b {
        SP => space_after(state),
        QU_PI => quote_after(state),
        SY | IS | CL | CP => punctuation_after(state, b, column & EAST_ASIAN != 0),
        RI if state == RI_ODD => RI,
        RI => RI_ODD,
        HY | HH | VI => joiner_after(state, b),
        _ => b,
    }
}

/// An initial quote opens at the start or after an opening (LB15a).
const fn quote_after(state: u8) -> u8 {
    let a = class_of(state);
    if state == START || matches!(a, BK | CR | LF | NL | OP | GL | SP | ZW) || quote(a) {
        OPENING_QUOTE
    } else {
        QU_PI
    }
}

/// Separators keep a number going, and closing punctuation ends one (LB25). East Asian closing
/// parentheses go apart (LB30).
const fn punctuation_after(state: u8, b: u8, wide: bool) -> u8 {
    let number = matches!(state, NU | SY_IN_NUMBER | IS_IN_NUMBER);
    match (b, number, wide) {
        (SY, true, _) => SY_IN_NUMBER,
        (IS, true, _) => IS_IN_NUMBER,
        (CL, true, _) => CL_AFTER_NUMBER,
        (CP, true, true) => WIDE_CP_AFTER_NUMBER,
        (CP, true, false) => CP_AFTER_NUMBER,
        (CP, false, true) => WIDE_CP,
        _ => b,
    }
}

/// Hyphens remember starting a word (LB20a) or following a Hebrew letter (LB21a), viramas an
/// aksara before them (LB28a).
const fn joiner_after(state: u8, b: u8) -> u8 {
    let a = class_of(state);
    let starts_word = state == START || matches!(a, BK | CR | LF | NL | SP | ZW | CB | GL);
    match b {
        HY if starts_word => HY_STARTS_WORD,
        HH if starts_word => HH_STARTS_WORD,
        HY if a == HL => HY_AFTER_HL,
        HH if a == HL => HH_AFTER_HL,
        VI if aksara(a) => VI_AFTER_AKSARA,
        _ => b,
    }
}

/// The state of a space after state `state`: spaces carry on what came before them.
const fn space_after(state: u8) -> u8 {
    match state {
        SP | SPACE_AFTER_ZW..=SPACE_AFTER_B2 => state,
        ZW => SPACE_AFTER_ZW,
        OP => SPACE_AFTER_OP,
        OPENING_QUOTE => SPACE_AFTER_OPENING_QUOTE,
        QU_PI => SPACE_AFTER_QUOTE,
        CL | CP | CL_AFTER_NUMBER | CP_AFTER_NUMBER | WIDE_CP | WIDE_CP_AFTER_NUMBER => {
            SPACE_AFTER_CLOSE
        }
        B2 => SPACE_AFTER_B2,
        _ => SP,
    }
}

/// The context a state stands for. Past a space, a class stands in for the classes the space
/// rules treat alike.
const fn context(state: u8) -> Context {
    let a = class_of(state);
    let (spaced, before_spaced) = match state {
        SP => (AL, AL),
        SPACE_AFTER_ZW => (ZW, AL),
        SPACE_AFTER_OP => (OP, AL),
        SPACE_AFTER_OPENING_QUOTE | OPENING_QUOTE => (QU_PI, NONE),
        SPACE_AFTER_QUOTE | QU_PI => (QU_PI, AL),
        SPACE_AFTER_CLOSE => (CL, AL),
        SPACE_AFTER_B2 => (B2, AL),
        _ => (a, AL),
    };
    let flags = match state {
        NU | SY_IN_NUMBER | IS_IN_NUMBER => NUMBER,
        CL_AFTER_NUMBER | CP_AFTER_NUMBER | WIDE_CP_AFTER_NUMBER => NUMBER_CLOSED,
        RI_ODD => INDICATORS_ODD,
        _ => 0,
    };
    Context {
        spaced,
        before_spaced,
        flags,
    }
}

/// The unit a state stands for, and the one before it where the state knows it.
const fn units_of(state: u8) -> (Unit, Unit) {
    let a = class_of(state) as u16;
    let a = match state {
        WIDE_CP | WIDE_CP_AFTER_NUMBER => Unit(a | EAST_ASIAN as u16),
        _ => Unit(a),
    };
    let before = match state {
        HY_STARTS_WORD | HH_STARTS_WORD => NO_UNIT,
        HY_AFTER_HL | HH_AFTER_HL => Unit(HL as u16),
        VI_AFTER_AKSARA => Unit(AK as u16),
        _ => Unit(AL as u16),
    };
    (a, before)
}

// What a step says: no break, a break, a hard break, or ask [`decide`].
const KEEP: u16 = 0;
const ALLOW: u16 = 1;
const MUST: u16 = 2;
const LOOK: u16 = 3;

/// Whether the boundary between a state and a column can depend on more: on the units after
/// the boundary, the East Asian width before a closing quote, or emoji flags.
const fn looks(state: u8, column: u8) -> bool {
    let (a, b) = (class_of(state), column & CLASS);
    a == QU_PF
        || matches!(b, QU_PI | QU_PF | EM)
        || (matches!(a, PO | PR) && b == OP)
        || (a == SP && b == IS)
        || (aksara(a) && aksara(b))
}

/// For each state and column after it: the next state, and the answer in the high byte.
static STEPS: [[u16; COLUMNS]; STATES] = steps();

const fn steps() -> [[u16; COLUMNS]; STATES] {
    let mut table = [[0; COLUMNS]; STATES];
    let mut state = 0;
    while state < START {
        let mut column = 0;
        while column < COLUMNS as u8 {
            let answer = if column & CLASS >= COUNT as u8 || looks(state, column) {
                LOOK
            } else {
                code(decide(step_window(state, column), context(state)))
            };
            table[state as usize][column as usize] = answer << 8 | enter(state, column) as u16;
            column += 1;
        }
        state += 1;
    }
    table
}

/// The units around a boundary as far as the state and the column know them.
const fn step_window(state: u8, column: u8) -> Window {
    let (a, before) = units_of(state);
    Window {
        before,
        a,
        b: Unit(column as u16),
        next: NO_UNIT,
        after_next: NONE,
    }
}

const fn code(found: Option<Break>) -> u16 {
    match found {
        None => KEEP,
        Some(Break::Allowed) => ALLOW,
        Some(Break::Mandatory) => MUST,
    }
}

const fn quote(class: u8) -> bool {
    matches!(class, QU | QU_PI | QU_PF)
}

const fn letter(class: u8) -> bool {
    matches!(class, AL | HL | DOTTED_CIRCLE)
}

/// U+25CC goes with the aksaras in LB28a.
const fn aksara(class: u8) -> bool {
    matches!(class, AK | DOTTED_CIRCLE | AS)
}

const fn korean(class: u8) -> bool {
    matches!(class, JL | JV | JT | H2 | H3)
}

/// What a group of rules says: `Some` with the answer when one of them applies, `None` to go on.
type Rule = Option<Option<Break>>;

const NO_BREAK: Rule = Some(None);
const BREAK: Rule = Some(Some(Break::Allowed));

/// The boundary in `window`: `Some` where a line may or must end, `None` where it may not.
const fn decide(window: Window, context: Context) -> Option<Break> {
    if let Some(found) = hard(window) {
        return found;
    }
    if let Some(found) = explicit(window, context) {
        return found;
    }
    if let Some(found) = spaces(window, context) {
        return found;
    }
    if let Some(found) = quotes(window) {
        return found;
    }
    if let Some(found) = hyphens(window) {
        return found;
    }
    let (ac, bc) = (window.a.class(), window.b.class());
    if numbers(ac, bc, window.next.class(), window.after_next, context) {
        return None;
    }
    if let Some(found) = words(window) {
        return found;
    }
    if let Some(found) = last(window, context) {
        return found;
    }
    // LB31
    Some(Break::Allowed)
}

/// LB4 to LB7: hard line breaks, and none before spaces.
const fn hard(window: Window) -> Rule {
    let (ac, bc) = (window.a.class(), window.b.class());
    if ac == BK || (ac == CR && bc != LF) || matches!(ac, LF | NL) {
        return Some(Some(Break::Mandatory));
    }
    if ac == CR || matches!(bc, BK | CR | LF | NL | SP | ZW) {
        return NO_BREAK;
    }
    None
}

/// LB8 to LB13: zero width spaces and joiners, word joiners, glue, closing punctuation.
const fn explicit(window: Window, context: Context) -> Rule {
    let Window { a, b, .. } = window;
    let (ac, bc) = (a.class(), b.class());
    if context.spaced == ZW {
        return BREAK;
    }
    if a.joiner()
        || ac == WJ
        || bc == WJ
        || ac == GL
        || (bc == GL && !matches!(ac, SP | BA | HY | HH))
        || matches!(bc, CL | CP | EX | SY)
    {
        return NO_BREAK;
    }
    None
}

/// LB14 to LB18: what spaces do and don't break.
const fn spaces(window: Window, context: Context) -> Rule {
    let (ac, bc) = (window.a.class(), window.b.class());
    let spaced = context.spaced;
    let opener = context.before_spaced;
    let next = window.next.class();
    // LB14, LB15a
    if spaced == OP
        || (spaced == QU_PI
            && (matches!(opener, NONE | BK | CR | LF | NL | OP | GL | SP | ZW) || quote(opener)))
    {
        return NO_BREAK;
    }
    // LB15b
    if bc == QU_PF
        && (matches!(
            next,
            NONE | SP | GL | WJ | CL | CP | EX | IS | SY | BK | CR | LF | NL | ZW
        ) || quote(next))
    {
        return NO_BREAK;
    }
    // LB15c, LB15d
    if bc == IS {
        return if ac == SP && next == NU {
            BREAK
        } else {
            NO_BREAK
        };
    }
    // LB16, LB17
    if (matches!(spaced, CL | CP) && bc == NS) || (spaced == B2 && bc == B2) {
        return NO_BREAK;
    }
    // LB18
    if ac == SP {
        return BREAK;
    }
    None
}

/// LB19 and LB19a: quotation marks, unless East Asian text is on both sides. Past either end
/// counts as not East Asian.
const fn quotes(window: Window) -> Rule {
    let Window { a, b, .. } = window;
    let (ac, bc) = (a.class(), b.class());
    if matches!(bc, QU | QU_PF)
        || matches!(ac, QU | QU_PI)
        || (quote(bc) && (!a.east_asian() || !window.next.east_asian()))
        || (quote(ac) && (!b.east_asian() || !window.before.east_asian()))
    {
        return NO_BREAK;
    }
    None
}

/// LB20 to LB22: conditional breaks, hyphens, solidus and ellipses.
const fn hyphens(window: Window) -> Rule {
    let (ac, bc) = (window.a.class(), window.b.class());
    let before = window.before.class();
    if ac == CB || bc == CB {
        return BREAK;
    }
    // LB20a, LB21, LB21a, LB21b, LB22
    let word_initial = matches!(before, NONE | BK | CR | LF | NL | SP | ZW | CB | GL);
    if (matches!(ac, HY | HH) && letter(bc) && word_initial)
        || matches!(bc, BA | HH | HY | NS | IN)
        || ac == BB
        || (matches!(ac, HY | HH) && before == HL && bc != HL)
        || (ac == SY && bc == HL)
    {
        return NO_BREAK;
    }
    None
}

/// LB26 to LB28a: Korean syllables, words, Brahmic syllables.
const fn words(window: Window) -> Rule {
    let (ac, bc) = (window.a.class(), window.b.class());
    let before = window.before.class();
    let next = window.next.class();
    if (ac == JL && matches!(bc, JL | JV | H2 | H3))
        || (matches!(ac, JV | H2) && matches!(bc, JV | JT))
        || (matches!(ac, JT | H3) && bc == JT)
        || (korean(ac) && bc == PO)
        || (ac == PR && korean(bc))
        || (letter(ac) && letter(bc))
        || (ac == AP && aksara(bc))
        || (aksara(ac) && matches!(bc, VF | VI))
        || (ac == VI && aksara(before) && matches!(bc, AK | DOTTED_CIRCLE))
        || (aksara(ac) && aksara(bc) && next == VF)
    {
        return NO_BREAK;
    }
    None
}

/// LB29 to LB30b: punctuation in words, parentheses, regional indicators, emoji modifiers.
const fn last(window: Window, context: Context) -> Rule {
    let Window { a, b, .. } = window;
    let (ac, bc) = (a.class(), b.class());
    if (ac == IS && letter(bc))
        || ((letter(ac) || ac == NU) && bc == OP && !b.east_asian())
        || (ac == CP && !a.east_asian() && (letter(bc) || bc == NU))
        || (ac == RI && bc == RI && context.has(INDICATORS_ODD))
        || (bc == EM && (ac == EB || a.pictographic_unassigned()))
    {
        return NO_BREAK;
    }
    None
}

/// LB23 to LB25: letters, digits, prefixes and postfixes stay together.
const fn numbers(ac: u8, bc: u8, next: u8, after_next: u8, context: Context) -> bool {
    let ideograph_a = matches!(ac, ID | EB | EM);
    let ideograph_b = matches!(bc, ID | EB | EM);
    // LB23, LB23a, LB24
    if (letter(ac) && bc == NU)
        || (ac == NU && letter(bc))
        || (ac == PR && ideograph_b)
        || (ideograph_a && bc == PO)
        || (matches!(ac, PR | PO) && letter(bc))
        || (letter(ac) && matches!(bc, PR | PO))
    {
        return true;
    }
    // LB25
    let number = context.has(NUMBER);
    let opens_number = next == NU || (next == IS && after_next == NU);
    ((number || context.has(NUMBER_CLOSED)) && matches!(bc, PO | PR))
        || (matches!(ac, PO | PR) && (bc == NU || (bc == OP && opens_number)))
        || (matches!(ac, HY | IS) && bc == NU)
        || (number && bc == NU)
}

#[cfg(test)]
mod tests {
    use super::{
        Break, COLUMNS, COUNT, CP, EAST_ASIAN, HH, HY, IS, LOOK, NO_UNIT, NONE, START, STEPS, Unit,
        VI, Window, breaks, class_of, code, context, decide, units_of,
    };
    use alloc::vec::Vec;

    fn unit(class: u8, wide: bool) -> Unit {
        Unit(u16::from(class) | (u16::from(wide) * u16::from(EAST_ASIAN)))
    }

    /// Every class, and past either end.
    fn classes() -> Vec<u8> {
        (0..COUNT as u8).chain([NONE]).collect()
    }

    #[test]
    fn the_steps_hold_in_every_context() {
        for state in 0..START {
            for column in 0..COLUMNS as u8 {
                let answer = STEPS[usize::from(state)][usize::from(column)] >> 8;
                if answer != LOOK {
                    holds(state, column, answer);
                }
            }
        }
    }

    /// `decide` gives `answer` after `state` before `column`, whatever the state and the column
    /// leave open: the units further out, and East Asian width before a class that ignores it.
    fn holds(state: u8, column: u8, answer: u16) {
        let (a, known_before) = units_of(state);
        let free_width = class_of(state) != CP;
        // hyphens and viramas know the unit before them
        let knows_before = matches!(class_of(state), HY | HH | VI);
        for x in classes() {
            for widths in 0..8u8 {
                let wide_a = free_width && widths & 1 != 0;
                let mut window = Window {
                    before: known_before,
                    a: Unit(a.0 | (u16::from(wide_a) * u16::from(EAST_ASIAN))),
                    b: Unit(u16::from(column)),
                    next: NO_UNIT,
                    after_next: NONE,
                };
                match widths >> 1 {
                    0 if !knows_before => window.before = unit(x, true),
                    1 => window.next = unit(x, true),
                    2 => window.next = unit(x, false),
                    _ => {
                        window.next = unit(IS, false);
                        window.after_next = x;
                    }
                }
                assert_eq!(
                    code(decide(window, context(state))),
                    answer,
                    "state {state} column {column} x {x} widths {widths}"
                );
            }
        }
    }

    fn allowed(text: &str) -> Vec<usize> {
        breaks(text).map(|(at, _)| at).collect()
    }

    #[test]
    fn spaces_hyphens_and_numbers() {
        assert_eq!(allowed("a b"), [2, 3]);
        assert_eq!(allowed("well-known"), [5, 10]);
        assert_eq!(allowed("$(12.35) x"), [9, 10]);
        assert_eq!(allowed(""), [] as [usize; 0]);
    }

    #[test]
    fn hard_breaks_are_mandatory() {
        let found: Vec<_> = breaks("a\r\nb\u{2028}c").collect();
        assert_eq!(
            found,
            [
                (3, Break::Mandatory),
                (7, Break::Mandatory),
                (8, Break::Mandatory)
            ]
        );
    }
}
