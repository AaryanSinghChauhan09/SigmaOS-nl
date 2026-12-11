// SPDX-License-Identifier: GPL-3.0-or-later
//! nl — number lines of files (GNU nl-compatible).
//!
//! Faithful port of GNU coreutils `nl.c`: section delimiters
//! (header/body/footer), numbering styles a/t/n/pBRE, number formats
//! ln/rn/rz, blank-line joining, and per-section number resets.
//!
//! The `-p` style uses a POSIX-basic/GNU-hybrid BRE engine
//! (backtracking matcher supporting \( \) \| \{m,n\} \+ \? backrefs,
//! \w \W \s \S \b \B \< \> \` \' and POSIX bracket classes).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

/// Numbering style for a section.
#[derive(Debug, Clone)]
pub enum Style {
    /// `a` — number all lines.
    All,
    /// `t` — number only non-empty lines.
    NonEmpty,
    /// `n` — number no lines.
    None,
    /// `pBRE` — number lines matching the BRE.
    Regex(Bre),
}

/// Line-number field format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumFmt {
    /// `ln` — left justified, no leading zeros.
    Left,
    /// `rn` — right justified, no leading zeros.
    Right,
    /// `rz` — right justified, leading zeros.
    RightZero,
}

/// Errors from option parsing or processing.
#[derive(Debug, thiserror::Error)]
pub enum NlError {
    /// Invalid numbering style for a section.
    #[error("invalid {0} numbering style: \u{2018}{1}\u{2019}")]
    BadStyle(&'static str, String),
    /// Invalid numeric option value.
    #[error("invalid {0}: \u{2018}{1}\u{2019}")]
    BadNumber(&'static str, String),
    /// Invalid -n format.
    #[error("invalid line numbering format: \u{2018}{0}\u{2019}")]
    BadFormat(String),
    /// BRE compile error.
    #[error("{0}")]
    Bre(String),
    /// Line number overflow.
    #[error("line number overflow")]
    Overflow,
    /// File could not be opened.
    #[error("cannot open \u{2018}{0}\u{2019} for reading: {1}")]
    Open(String, String),
    /// File read error.
    #[error("{0}: {1}")]
    Read(String, String),
}

// ------------------------------------------------------------------
// BRE engine (POSIX basic + GNU operators, backtracking)
// ------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Ast {
    Alt(Vec<Ast>),
    Cat(Vec<Ast>),
    Rep(Box<Ast>, u32, Option<u32>),
    Atom(Atom),
}

#[derive(Debug, Clone)]
enum Atom {
    Char(u8),
    Any,
    Class { neg: bool, items: Vec<ClassItem> },
    Group(usize, Box<Ast>),
    Backref(usize),
    Bol,
    Eol,
    BufStart,
    BufEnd,
    WordStart,
    WordEnd,
    WordChar,
    NotWordChar,
    SpaceChar,
    NotSpaceChar,
    WordBoundary,
    NotWordBoundary,
}

#[derive(Debug, Clone)]
enum ClassItem {
    Ch(u8),
    Range(u8, u8),
    Posix(String),
}

/// A compiled BRE pattern.
#[derive(Debug, Clone)]
pub struct Bre {
    ast: Ast,
    ngroups: usize,
}

fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}
fn is_space_byte(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

struct BreParser<'a> {
    pat: &'a [u8],
    pos: usize,
    ngroups: usize,
}

impl<'a> BreParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.pat.get(self.pos).copied()
    }
    fn peek2(&self) -> Option<u8> {
        self.pat.get(self.pos + 1).copied()
    }
    fn next(&mut self) -> Option<u8> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }
    fn eat_escape(&self, e: u8) -> bool {
        self.peek() == Some(b'\\') && self.peek2() == Some(e)
    }

    // branch := cat (\| cat)*
    fn parse_alt(&mut self) -> Result<Ast, String> {
        let mut branches = vec![self.parse_cat(true)?];
        while self.eat_escape(b'|') {
            self.pos += 2;
            branches.push(self.parse_cat(true)?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(Ast::Alt(branches))
        }
    }

    // cat := piece* until end / \) / \|
    fn parse_cat(&mut self, top: bool) -> Result<Ast, String> {
        let mut items = Vec::new();
        let mut first = true;
        loop {
            match self.peek() {
                None => break,
                Some(b'\\') if self.peek2() == Some(b')') => {
                    if top {
                        return Err("unmatched \\)".into());
                    }
                    break;
                }
                Some(b'\\') if self.peek2() == Some(b'|') => break,
                _ => {}
            }
            // ^ is an anchor only as the first piece of a branch/group
            if self.peek() == Some(b'^') && first {
                self.pos += 1;
                items.push(self.maybe_rep(Ast::Atom(Atom::Bol))?);
                first = false;
                continue;
            }
            let atom = self.parse_piece()?;
            items.push(self.maybe_rep(Ast::Atom(atom))?);
            first = false;
        }
        match items.len() {
            0 => Ok(Ast::Cat(vec![])),
            1 => Ok(items.pop().unwrap()),
            _ => Ok(Ast::Cat(items)),
        }
    }

    // apply postfix *, \+, \?, \{m,n\}
    fn maybe_rep(&mut self, node: Ast) -> Result<Ast, String> {
        let mut node = node;
        loop {
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    node = Ast::Rep(Box::new(node), 0, None);
                }
                Some(b'\\') if self.peek2() == Some(b'+') => {
                    self.pos += 2;
                    node = Ast::Rep(Box::new(node), 1, None);
                }
                Some(b'\\') if self.peek2() == Some(b'?') => {
                    self.pos += 2;
                    node = Ast::Rep(Box::new(node), 0, Some(1));
                }
                Some(b'\\') if self.peek2() == Some(b'{') => {
                    // try interval; if malformed treat \{ literally
                    let save = self.pos;
                    self.pos += 2;
                    match self.parse_interval() {
                        Ok((min, max)) => node = Ast::Rep(Box::new(node), min, max),
                        Err(_) => {
                            self.pos = save;
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
        Ok(node)
    }

    // after "\{": n, n,, n,m then \}
    fn parse_interval(&mut self) -> Result<(u32, Option<u32>), String> {
        let mut min = 0u32;
        let mut digits = 0;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                min = min
                    .saturating_mul(10)
                    .saturating_add((c - b'0') as u32);
                self.pos += 1;
                digits += 1;
            } else {
                break;
            }
        }
        let mut max = Some(min);
        if self.peek() == Some(b',') {
            self.pos += 1;
            let mut m = 0u32;
            let mut md = 0;
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    m = m.saturating_mul(10).saturating_add((c - b'0') as u32);
                    self.pos += 1;
                    md += 1;
                } else {
                    break;
                }
            }
            max = if md > 0 { Some(m) } else { None };
        }
        if self.eat_escape(b'}') {
            self.pos += 2;
            if digits == 0 {
                return Err("empty interval".into());
            }
            if let Some(mx) = max {
                if mx < min {
                    return Err("invalid interval".into());
                }
            }
            Ok((min, max))
        } else {
            Err("unmatched \\{".into())
        }
    }

    fn parse_piece(&mut self) -> Result<Atom, String> {
        let c = self.next().ok_or("unexpected end of pattern")?;
        match c {
            b'.' => Ok(Atom::Any),
            b'^' => Ok(Atom::Char(b'^')), // non-initial ^ is literal
            b'$' => {
                // $ is an anchor only at end of branch/group: next must be
                // end-of-pattern, \), or \|
                let anchor = match self.peek() {
                    None => true,
                    Some(b'\\') => matches!(self.peek2(), Some(b')') | Some(b'|')),
                    _ => false,
                };
                Ok(if anchor { Atom::Eol } else { Atom::Char(b'$') })
            }
            b'[' => self.parse_class(),
            b'\\' => {
                let e = self.next().ok_or("trailing backslash")?;
                match e {
                    b'(' => {
                        self.ngroups += 1;
                        let g = self.ngroups;
                        let inner = self.parse_alt()?;
                        if self.eat_escape(b')') {
                            self.pos += 2;
                            Ok(Atom::Group(g, Box::new(inner)))
                        } else {
                            Err("unmatched \\(".into())
                        }
                    }
                    b'1'..=b'9' => Ok(Atom::Backref((e - b'0') as usize)),
                    b'`' => Ok(Atom::BufStart),
                    b'\'' => Ok(Atom::BufEnd),
                    b'<' => Ok(Atom::WordStart),
                    b'>' => Ok(Atom::WordEnd),
                    b'w' => Ok(Atom::WordChar),
                    b'W' => Ok(Atom::NotWordChar),
                    b's' => Ok(Atom::SpaceChar),
                    b'S' => Ok(Atom::NotSpaceChar),
                    b'b' => Ok(Atom::WordBoundary),
                    b'B' => Ok(Atom::NotWordBoundary),
                    // \/ \| \+ \? \{ \} escaped forms handled by callers;
                    // here \) and \| can't reach (cat stops before them)
                    _ => Ok(Atom::Char(e)),
                }
            }
            _ => Ok(Atom::Char(c)),
        }
    }

    fn parse_class(&mut self) -> Result<Atom, String> {
        let mut neg = false;
        if self.peek() == Some(b'^') {
            neg = true;
            self.pos += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = match self.next() {
                Some(c) => c,
                None => return Err("unterminated [".into()),
            };
            if c == b']' && !first {
                break;
            }
            first = false;
            if c == b'[' && self.peek() == Some(b':') {
                self.pos += 1;
                let start = self.pos;
                while self.peek().is_some()
                    && !(self.peek() == Some(b':') && self.peek2() == Some(b']'))
                {
                    self.pos += 1;
                }
                if self.peek() == Some(b':') && self.peek2() == Some(b']') {
                    let name = String::from_utf8_lossy(&self.pat[start..self.pos]).into_owned();
                    self.pos += 2;
                    items.push(ClassItem::Posix(name));
                    continue;
                }
                items.push(ClassItem::Ch(b'['));
                items.push(ClassItem::Ch(b':'));
                continue;
            }
            if c == b'-'
                && !items.is_empty()
                && self.peek().map_or(false, |p| p != b']')
            {
                if let Some(ClassItem::Ch(lo)) = items.pop() {
                    let hi = self.next().unwrap();
                    if hi == b']' {
                        items.push(ClassItem::Ch(lo));
                        items.push(ClassItem::Ch(b'-'));
                        break;
                    }
                    items.push(ClassItem::Range(lo, hi));
                    continue;
                }
                items.push(ClassItem::Ch(b'-'));
                continue;
            }
            items.push(ClassItem::Ch(c));
        }
        Ok(Atom::Class { neg, items })
    }
}

/// Compile a BRE pattern (POSIX basic + GNU operators).
pub fn compile_bre(pattern: &str) -> Result<Bre, String> {
    let mut p = BreParser {
        pat: pattern.as_bytes(),
        pos: 0,
        ngroups: 0,
    };
    let ast = p.parse_alt()?;
    if p.pos != p.pat.len() {
        return Err("unmatched \\)".into());
    }
    Ok(Bre {
        ast,
        ngroups: p.ngroups,
    })
}

/// A match state: end position plus capture spans.
type State = (usize, Vec<Option<(usize, usize)>>);

impl Bre {
    /// Does the pattern match anywhere in `text`?
    pub fn is_match(&self, text: &[u8]) -> bool {
        let mut budget = 4_000_000usize;
        for start in 0..=text.len() {
            let caps = vec![None; self.ngroups + 1];
            if !self.m(&self.ast, text, start, &caps, &mut budget).is_empty() {
                return true;
            }
            if budget == 0 {
                return false;
            }
        }
        false
    }

    fn m(
        &self,
        node: &Ast,
        text: &[u8],
        pos: usize,
        caps: &[Option<(usize, usize)>],
        budget: &mut usize,
    ) -> Vec<State> {
        *budget = budget.saturating_sub(1);
        if *budget == 0 {
            return Vec::new();
        }
        match node {
            Ast::Atom(a) => self.m_atom(a, text, pos, caps, budget),
            Ast::Cat(items) => {
                let mut states: Vec<State> = vec![(pos, caps.to_vec())];
                for it in items {
                    let mut next = Vec::new();
                    for (p, c) in &states {
                        next.extend(self.m(it, text, *p, c, budget));
                        if *budget == 0 {
                            return Vec::new();
                        }
                    }
                    if next.is_empty() {
                        return Vec::new();
                    }
                    states = next;
                }
                states
            }
            Ast::Alt(branches) => {
                let mut out = Vec::new();
                for b in branches {
                    out.extend(self.m(b, text, pos, caps, budget));
                    if *budget == 0 {
                        return Vec::new();
                    }
                }
                out
            }
            Ast::Rep(inner, min, max) => {
                let max_k = max.unwrap_or(text.len() as u32 + 1);
                let mut states: Vec<State> = vec![(pos, caps.to_vec())];
                let mut results: Vec<State> = Vec::new();
                let mut k = 0u32;
                loop {
                    if k >= *min {
                        results.extend(states.iter().cloned());
                    }
                    if k >= max_k || states.is_empty() {
                        break;
                    }
                    let mut next = Vec::new();
                    for (p, c) in &states {
                        for (e, c2) in self.m(inner, text, *p, c, budget) {
                            if e != *p {
                                next.push((e, c2));
                            } else if k + 1 == *min {
                                // empty body only useful to satisfy min
                                next.push((e, c2));
                            }
                        }
                        if *budget == 0 {
                            return Vec::new();
                        }
                    }
                    // dedup by (pos,caps)
                    next.sort_by_key(|(p, c)| (*p, format!("{:?}", c)));
                    next.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
                    states = next;
                    k += 1;
                    if k > text.len() as u32 + 2 {
                        break;
                    }
                }
                results
            }
        }
    }

    fn m_atom(
        &self,
        a: &Atom,
        text: &[u8],
        pos: usize,
        caps: &[Option<(usize, usize)>],
        budget: &mut usize,
    ) -> Vec<State> {
        *budget = budget.saturating_sub(1);
        let one = |e: usize| vec![(e, caps.to_vec())];
        let none: Vec<State> = Vec::new();
        match a {
            Atom::Char(c) => {
                if pos < text.len() && text[pos] == *c {
                    one(pos + 1)
                } else {
                    none
                }
            }
            Atom::Any => {
                if pos < text.len() && text[pos] != b'\n' {
                    one(pos + 1)
                } else {
                    none
                }
            }
            Atom::Class { neg, items } => {
                if pos >= text.len() {
                    return none;
                }
                let c = text[pos];
                let mut m = false;
                for it in items {
                    m |= match it {
                        ClassItem::Ch(x) => c == *x,
                        ClassItem::Range(lo, hi) => *lo <= c && c <= *hi,
                        ClassItem::Posix(name) => posix_class(name, c),
                    };
                    if m {
                        break;
                    }
                }
                if m != *neg {
                    one(pos + 1)
                } else {
                    none
                }
            }
            Atom::Group(g, inner) => {
                let mut out = Vec::new();
                for (e, mut c2) in self.m(inner, text, pos, caps, budget) {
                    if *g < c2.len() {
                        c2[*g] = Some((pos, e));
                    }
                    out.push((e, c2));
                }
                out
            }
            Atom::Backref(g) => {
                if let Some(Some((s, e))) = caps.get(*g) {
                    let (s, e) = (*s, *e);
                    let len = e.saturating_sub(s);
                    if pos + len <= text.len() && text[pos..pos + len] == text[s..e] {
                        one(pos + len)
                    } else {
                        none
                    }
                } else {
                    none
                }
            }
            Atom::Bol | Atom::BufStart => {
                if pos == 0 {
                    one(pos)
                } else {
                    none
                }
            }
            Atom::Eol | Atom::BufEnd => {
                if pos == text.len() {
                    one(pos)
                } else {
                    none
                }
            }
            Atom::WordStart => {
                let pw = pos > 0 && is_word_byte(text[pos - 1]);
                let cw = pos < text.len() && is_word_byte(text[pos]);
                if !pw && cw {
                    one(pos)
                } else {
                    none
                }
            }
            Atom::WordEnd => {
                let pw = pos > 0 && is_word_byte(text[pos - 1]);
                let cw = pos < text.len() && is_word_byte(text[pos]);
                if pw && !cw {
                    one(pos)
                } else {
                    none
                }
            }
            Atom::WordChar => {
                if pos < text.len() && is_word_byte(text[pos]) {
                    one(pos + 1)
                } else {
                    none
                }
            }
            Atom::NotWordChar => {
                if pos < text.len() && !is_word_byte(text[pos]) {
                    one(pos + 1)
                } else {
                    none
                }
            }
            Atom::SpaceChar => {
                if pos < text.len() && is_space_byte(text[pos]) {
                    one(pos + 1)
                } else {
                    none
                }
            }
            Atom::NotSpaceChar => {
                if pos < text.len() && !is_space_byte(text[pos]) {
                    one(pos + 1)
                } else {
                    none
                }
            }
            Atom::WordBoundary => {
                let pw = pos > 0 && is_word_byte(text[pos - 1]);
                let cw = pos < text.len() && is_word_byte(text[pos]);
                if pw != cw {
                    one(pos)
                } else {
                    none
                }
            }
            Atom::NotWordBoundary => {
                let pw = pos > 0 && is_word_byte(text[pos - 1]);
                let cw = pos < text.len() && is_word_byte(text[pos]);
                if pw == cw {
                    one(pos)
                } else {
                    none
                }
            }
        }
    }
}

fn posix_class(name: &str, c: u8) -> bool {
    match name {
        "alnum" => c.is_ascii_alphanumeric(),
        "alpha" => c.is_ascii_alphabetic(),
        "blank" => c == b' ' || c == b'\t',
        "cntrl" => c.is_ascii_control(),
        "digit" => c.is_ascii_digit(),
        "graph" => c.is_ascii_graphic(),
        "lower" => c.is_ascii_lowercase(),
        "print" => c.is_ascii_graphic() || c == b' ',
        "punct" => c.is_ascii_punctuation(),
        "space" => is_space_byte(c),
        "upper" => c.is_ascii_uppercase(),
        "xdigit" => c.is_ascii_hexdigit(),
        _ => false,
    }
}

// ------------------------------------------------------------------
// nl processor
// ------------------------------------------------------------------

/// Options for the nl processor.
#[derive(Debug)]
pub struct NlOpts {
    /// Body numbering style.
    pub body: Style,
    /// Header numbering style.
    pub header: Style,
    /// Footer numbering style.
    pub footer: Style,
    /// First line number of each section.
    pub starting_line_number: i64,
    /// Line number increment.
    pub page_incr: i64,
    /// Do not reset numbers at section boundaries (-p).
    pub no_renumber: bool,
    /// Blank lines counted as one group (-l).
    pub blank_join: i64,
    /// String printed after the line number.
    pub separator: String,
    /// Width of the line-number field.
    pub lineno_width: usize,
    /// Number field format.
    pub num_fmt: NumFmt,
    /// Section delimiter spec (raw -d argument).
    pub section_del: String,
}

impl Default for NlOpts {
    fn default() -> Self {
        NlOpts {
            body: Style::NonEmpty,
            header: Style::None,
            footer: Style::None,
            starting_line_number: 1,
            page_incr: 1,
            no_renumber: false,
            blank_join: 1,
            separator: "\t".into(),
            lineno_width: 6,
            num_fmt: NumFmt::Right,
            section_del: "\\:".into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Section {
    Header,
    Body,
    Footer,
    Text,
}

/// Per-section numbering style (kind char + optional compiled BRE).
#[derive(Debug, Clone)]
struct SectionStyle {
    kind: u8,
    re: Option<Bre>,
}

impl SectionStyle {
    fn of(style: &Style) -> Self {
        match style {
            Style::All => SectionStyle { kind: b'a', re: None },
            Style::NonEmpty => SectionStyle { kind: b't', re: None },
            Style::None => SectionStyle { kind: b'n', re: None },
            Style::Regex(b) => SectionStyle {
                kind: b'p',
                re: Some(b.clone()),
            },
        }
    }
}

/// Stateful line numberer; persists across files like GNU nl.
pub struct Nl {
    opts: NlOpts,
    header_del: Vec<u8>,
    body_del: Vec<u8>,
    footer_del: Vec<u8>,
    section_del: Vec<u8>,
    line_no: i64,
    line_no_overflow: bool,
    blank_lines: i64,
    cur: SectionStyle,
}

impl Nl {
    /// Build a processor from options.
    pub fn new(opts: NlOpts) -> Result<Self, NlError> {
        let section_del = expand_section_del(&opts.section_del);
        let dlen = section_del.len();
        let mut header_del = Vec::with_capacity(dlen.saturating_mul(3));
        for _ in 0..3 {
            header_del.extend_from_slice(&section_del);
        }
        let body_del = if dlen >= 2 { header_del[dlen..dlen * 2].to_vec() } else { Vec::new() };
        let footer_del = if dlen >= 1 { header_del[dlen * 2..dlen * 3].to_vec() } else { Vec::new() };
        let mut n = Nl {
            line_no: opts.starting_line_number,
            cur: SectionStyle::of(&opts.body),
            opts,
            header_del,
            body_del,
            footer_del,
            section_del,
            line_no_overflow: false,
            blank_lines: 0,
        };
        n.section_del = n.section_del.clone();
        Ok(n)
    }

    fn switch_to(&mut self, style: &Style) {
        self.cur = SectionStyle::of(style);
        self.reset_lineno();
    }

    fn reset_lineno(&mut self) {
        if !self.opts.no_renumber {
            self.line_no = self.opts.starting_line_number;
            self.line_no_overflow = false;
        }
    }

    fn fmt_number(&self, n: i64) -> String {
        let w = self.opts.lineno_width;
        match self.opts.num_fmt {
            NumFmt::Left => format!("{:<w$}", n, w = w),
            NumFmt::Right => format!("{:>w$}", n, w = w),
            NumFmt::RightZero => {
                // C %0*wld semantics
                let neg = n < 0;
                let digits = n.unsigned_abs().to_string();
                let width = if neg { w.saturating_sub(1) } else { w };
                if digits.len() >= width {
                    format!("{}{}", if neg { "-" } else { "" }, digits)
                } else {
                    format!(
                        "{}{}{}",
                        if neg { "-" } else { "" },
                        "0".repeat(width - digits.len()),
                        digits
                    )
                }
            }
        }
    }

    fn print_lineno(&mut self, out: &mut Vec<u8>) -> Result<(), NlError> {
        if self.line_no_overflow {
            return Err(NlError::Overflow);
        }
        let num = self.fmt_number(self.line_no);
        out.extend_from_slice(num.as_bytes());
        out.extend_from_slice(self.opts.separator.as_bytes());
        match self.line_no.checked_add(self.opts.page_incr) {
            Some(v) => self.line_no = v,
            None => self.line_no_overflow = true,
        }
        Ok(())
    }

    fn no_line_fmt(&self) -> Vec<u8> {
        vec![b' '; self.opts.lineno_width + self.opts.separator.len()]
    }

    /// Process one file's bytes, appending output to `out`.
    /// State (line number, blank counter, section) persists across calls.
    pub fn process(&mut self, data: &[u8], out: &mut Vec<u8>) -> Result<(), NlError> {
        // GNU readlinebuffer appends \n to a final unterminated line
        let mut owned;
        let mut slice: &[u8] = data;
        if !slice.is_empty() && !slice.ends_with(b"\n") {
            owned = slice.to_vec();
            owned.push(b'\n');
            slice = &owned;
        }
        for line in slice.split_inclusive(|&b| b == b'\n') {
            match self.check_section(line) {
                Section::Header => {
                    let s = SectionStyle::of(&self.opts.header.clone());
                    self.cur = s;
                    self.reset_lineno();
                    out.push(b'\n');
                }
                Section::Body => {
                    let s = SectionStyle::of(&self.opts.body.clone());
                    self.cur = s;
                    self.reset_lineno();
                    out.push(b'\n');
                }
                Section::Footer => {
                    let s = SectionStyle::of(&self.opts.footer.clone());
                    self.cur = s;
                    self.reset_lineno();
                    out.push(b'\n');
                }
                Section::Text => self.proc_text(line, out)?,
            }
        }
        Ok(())
    }

    fn check_section(&self, line: &[u8]) -> Section {
        if line.is_empty() {
            return Section::Text;
        }
        let content = &line[..line.len() - 1];
        let len = content.len();
        if len < 2 || self.footer_del.len() < 2 {
            return Section::Text;
        }
        if self.section_del.len() >= 2 && !content.starts_with(&self.section_del[..2]) {
            return Section::Text;
        }
        if len == self.header_del.len() && content == self.header_del.as_slice() {
            return Section::Header;
        }
        if len == self.body_del.len() && content == self.body_del.as_slice() {
            return Section::Body;
        }
        if len == self.footer_del.len() && content == self.footer_del.as_slice() {
            return Section::Footer;
        }
        Section::Text
    }

    fn proc_text(&mut self, line: &[u8], out: &mut Vec<u8>) -> Result<(), NlError> {
        // line_buf.length includes \n; "non-empty" means length > 1
        let nonempty = line.len() > 1;
        let mut number = false;
        match self.cur.kind {
            b'a' => {
                if self.opts.blank_join > 1 {
                    if nonempty
                        || {
                            self.blank_lines += 1;
                            self.blank_lines == self.opts.blank_join
                        }
                    {
                        number = true;
                        self.blank_lines = 0;
                    }
                } else {
                    number = true;
                }
            }
            b't' => number = nonempty,
            b'n' => number = false,
            b'p' => {
                number = self
                    .cur
                    .re
                    .as_ref()
                    .map_or(false, |b| b.is_match(&line[..line.len() - 1]));
            }
            _ => number = false,
        }
        if number {
            self.print_lineno(out)?;
        } else {
            out.extend_from_slice(&self.no_line_fmt());
        }
        out.extend_from_slice(line);
        Ok(())
    }
}

/// Expand the -d argument into the effective section delimiter.
///
/// GNU: len 1 or 2 uses a fixed 2-char buffer where a missing second
/// char keeps the previous value (default ':'); len 0 or >=3 uses the
/// argument verbatim.
fn expand_section_del(arg: &str) -> Vec<u8> {
    let b = arg.as_bytes();
    if b.len() == 1 || b.len() == 2 {
        // fixed buffer initialized to "\:" — second char defaults ':'
        let mut buf = vec![b'\\', b':', 0];
        for (i, &c) in b.iter().enumerate() {
            buf[i] = c;
        }
        buf.truncate(if b.len() == 1 { 2 } else { 2 });
        buf
    } else {
        b.to_vec()
    }
}
