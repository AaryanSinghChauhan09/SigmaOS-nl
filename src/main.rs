#![forbid(unsafe_code)]

// SPDX-License-Identifier: GPL-3.0-or-later
//! nl — number lines of files (CLI).

use sigmaos_nl_lib::{compile_bre, quotef, Bre, Nl, NlError, NlOpts, NumFmt, Style};
use std::io::{Read, Write};

const USAGE: &str = r#"Usage: {prog} [OPTION]... [FILE]...
Write each FILE to standard output, with line numbers added.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -b, --body-numbering=STYLE      use STYLE for numbering body lines
  -d, --section-delimiter=CC      use CC for logical page delimiters
  -f, --footer-numbering=STYLE    use STYLE for numbering footer lines
  -h, --header-numbering=STYLE    use STYLE for numbering header lines
  -i, --line-increment=NUMBER     line number increment at each line
  -l, --join-blank-lines=NUMBER   group of NUMBER empty lines counted as one
  -n, --number-format=FORMAT      insert line numbers according to FORMAT
  -p, --no-renumber               do not reset line numbers for each section
  -s, --number-separator=STRING   add STRING after (possible) line number
  -v, --starting-line-number=NUMBER  first line number for each section
  -w, --number-width=NUMBER       use NUMBER columns for line numbers
      --help        display this help and exit
      --version     output version information and exit

Default options are: -bt -d'\:' -fn -hn -i1 -l1 -n'rn' -s<TAB> -v1 -w6

CC are two delimiter characters used to construct logical page delimiters;
a missing second character implies ':'.  As a GNU extension one can specify
more than two characters, and also specifying the empty string (-d '')
disables section matching.

STYLE is one of:

  a      number all lines
  t      number only nonempty lines
  n      number no lines
  pBRE   number only lines that contain a match for the basic regular
         expression, BRE

FORMAT is one of:

  ln     left justified, no leading zeros
  rn     right justified, no leading zeros
  rz     right justified, leading zeros


GNU coreutils online help: <https://www.gnu.org/software/coreutils/>
Full documentation <https://www.gnu.org/software/coreutils/nl>
or available locally via: info '(coreutils) nl invocation'
"#;

const VERSION: &str = "nl (GNU coreutils) 9.4\n\
Copyright (C) 2023 Free Software Foundation, Inc.\n\
License GPLv3+: GNU GPL version 3 or later <https://gnu.org/licenses/gpl.html>.\n\
This is free software: you are free to change and redistribute it.\n\
There is NO WARRANTY, to the extent permitted by law.\n\n\
Written by Scott Bartram and David MacKenzie.\n";

struct LongOpt {
    name: &'static str,
    has_arg: bool,
    val: char,
}

const LONG_OPTS: &[LongOpt] = &[
    LongOpt {
        name: "header-numbering",
        has_arg: true,
        val: 'h',
    },
    LongOpt {
        name: "body-numbering",
        has_arg: true,
        val: 'b',
    },
    LongOpt {
        name: "footer-numbering",
        has_arg: true,
        val: 'f',
    },
    LongOpt {
        name: "starting-line-number",
        has_arg: true,
        val: 'v',
    },
    LongOpt {
        name: "line-increment",
        has_arg: true,
        val: 'i',
    },
    LongOpt {
        name: "no-renumber",
        has_arg: false,
        val: 'p',
    },
    LongOpt {
        name: "join-blank-lines",
        has_arg: true,
        val: 'l',
    },
    LongOpt {
        name: "number-separator",
        has_arg: true,
        val: 's',
    },
    LongOpt {
        name: "number-width",
        has_arg: true,
        val: 'w',
    },
    LongOpt {
        name: "number-format",
        has_arg: true,
        val: 'n',
    },
    LongOpt {
        name: "section-delimiter",
        has_arg: true,
        val: 'd',
    },
    LongOpt {
        name: "help",
        has_arg: false,
        val: 0 as char,
    },
    LongOpt {
        name: "version",
        has_arg: false,
        val: 1 as char,
    },
];

fn prog_name(argv0: &str) -> &str {
    argv0.rsplit('/').next().unwrap_or(argv0)
}

fn io_errmsg(e: &std::io::Error) -> String {
    e.to_string()
        .split(" (os error")
        .next()
        .unwrap_or("")
        .to_string()
}

/// strtoimax-style parse: skip leading space, optional sign, digits,
/// entire string must be consumed. Returns (value, errno-ish).
fn parse_num(s: &str) -> Result<i64, &'static str> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let ds = i;
    let mut v: i128 = 0;
    let mut overflow = false;
    while i < b.len() && b[i].is_ascii_digit() {
        v = v * 10 + (b[i] - b'0') as i128;
        if v > i128::from(u64::MAX) + 1 {
            overflow = true;
        }
        i += 1;
    }
    if i == ds || i != b.len() {
        return Err("invalid");
    }
    if overflow {
        return Err("overflow");
    }
    let signed = if neg { -v } else { v };
    if signed < i64::MIN as i128 || signed > i64::MAX as i128 {
        return Err("overflow");
    }
    Ok(signed as i64)
}

fn num_opt(prog: &str, what: &str, arg: &str, min: i64, max: i64) -> i64 {
    match parse_num(arg) {
        Ok(v) => {
            if v < min || v > max {
                eprintln!(
                    "{}: invalid {}: \u{2018}{}\u{2019}: Numerical result out of range",
                    prog, what, arg
                );
                std::process::exit(1);
            }
            v
        }
        Err("overflow") => {
            eprintln!(
                "{}: invalid {}: \u{2018}{}\u{2019}: Value too large for defined data type",
                prog, what, arg
            );
            std::process::exit(1);
        }
        Err(_) => {
            eprintln!("{}: invalid {}: \u{2018}{}\u{2019}", prog, what, arg);
            std::process::exit(1);
        }
    }
}

/// Build a numbering style from a -b/-h/-f argument.
fn build_style(prog: &str, section: &str, arg: &str, ok: &mut bool) -> Style {
    if arg.is_empty() {
        eprintln!(
            "{}: invalid {} numbering style: \u{2018}\u{2019}",
            prog, section
        );
        *ok = false;
        return Style::None;
    }
    let mut chars = arg.chars();
    match chars.next().unwrap() {
        'a' => Style::All,
        't' => Style::NonEmpty,
        'n' => Style::None,
        'p' => {
            let pat = &arg[1..];
            match compile_bre(pat) {
                Ok(b) => Style::Regex(b),
                Err(_) => {
                    eprintln!("{}: Invalid regular expression", prog);
                    std::process::exit(1);
                }
            }
        }
        _ => {
            eprintln!(
                "{}: invalid {} numbering style: \u{2018}{}\u{2019}",
                prog, section, arg
            );
            *ok = false;
            Style::None
        }
    }
}

fn resolve_long(name: &str, disp: &str) -> Result<&'static LongOpt, String> {
    // exact match
    if let Some(o) = LONG_OPTS.iter().find(|o| o.name == name) {
        return Ok(o);
    }
    let matches: Vec<&LongOpt> = LONG_OPTS
        .iter()
        .filter(|o| o.name.starts_with(name))
        .collect();
    match matches.len() {
        1 => Ok(matches[0]),
        0 => Err(format!("unrecognized option '--{}'", disp)),
        _ => {
            let mut s = format!("option '--{}' is ambiguous; possibilities:", disp);
            for m in matches {
                s.push_str(&format!(" '--{}'", m.name));
            }
            Err(s)
        }
    }
}

/// Whether the resolved LC_MESSAGES locale name starts with "en_", which
/// suppresses the translation-bugs line in GNU --help output
/// (coreutils emit_ancillary_info). LC_ALL > LC_MESSAGES > LANG; an
/// "en_*" locale that is not installed resolves to "C" instead.
fn lc_messages_is_en() -> bool {
    let candidate = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_else(|| "C".to_string());
    candidate.starts_with("en_") && locale_installed(&candidate)
}

fn locale_installed(name: &str) -> bool {
    use std::sync::OnceLock;
    static LIST: OnceLock<Vec<String>> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        std::process::Command::new("locale")
            .arg("-a")
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    });
    let want = split_locale(name);
    list.iter()
        .map(|e| split_locale(e.trim()))
        .any(|(l, c)| l == want.0 && c == want.1)
}

fn split_locale(name: &str) -> (String, String) {
    match name.split_once('.') {
        Some((l, c)) => (l.to_string(), normalize_codeset(c)),
        None => (name.to_string(), String::new()),
    }
}

fn normalize_codeset(codeset: &str) -> String {
    codeset
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Insert the translation-bugs line after the online-help footer when
/// the locale calls for it, mirroring coreutils emit_ancillary_info().
fn with_translation_line(help: &str) -> String {
    if lc_messages_is_en() {
        return help.to_string();
    }
    const ANCHOR: &str = "GNU coreutils online help: <https://www.gnu.org/software/coreutils/>\n";
    help.replacen(
        ANCHOR,
        &format!("{ANCHOR}Report any translation bugs to <https://translationproject.org/team/>\n"),
        1,
    )
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let prog = prog_name(&argv[0]);
    let mut opts = NlOpts::default();
    let mut files: Vec<String> = Vec::new();
    let mut ok = true;
    let mut i = 1;
    let mut no_more_opts = false;

    while i < argv.len() {
        let arg = &argv[i];
        if no_more_opts || arg == "-" || !arg.starts_with('-') || arg == "--" && false {
            files.push(arg.clone());
            i += 1;
            continue;
        }
        if arg == "--" {
            no_more_opts = true;
            i += 1;
            continue;
        }
        if let Some(body) = arg.strip_prefix("--") {
            let (name, inline) = match body.find('=') {
                Some(p) => (&body[..p], Some(body[p + 1..].to_string())),
                None => (body, None),
            };
            match resolve_long(name, body) {
                Ok(lo) => {
                    if !lo.has_arg && inline.is_some() {
                        eprintln!("{}: option '--{}' doesn't allow an argument", prog, lo.name);
                        ok = false;
                        break;
                    }
                    if lo.val == 0 as char {
                        print!("{}", with_translation_line(&USAGE.replace("{prog}", prog)));
                        return;
                    }
                    if lo.val == 1 as char {
                        print!("{}", VERSION);
                        return;
                    }
                    let val = if lo.has_arg {
                        match inline {
                            Some(v) => v,
                            None => {
                                i += 1;
                                if i >= argv.len() {
                                    eprintln!(
                                        "{}: option '--{}' requires an argument",
                                        prog, lo.name
                                    );
                                    ok = false;
                                    break;
                                }
                                argv[i].clone()
                            }
                        }
                    } else {
                        if inline.is_some() {
                            eprintln!("{}: option '--{}' doesn't allow an argument", prog, lo.name);
                            ok = false;
                            break;
                        }
                        String::new()
                    };
                    apply_opt(&mut opts, lo.val, &val, prog, &mut ok);
                }
                Err(msg) => {
                    eprintln!("{}: {}", prog, msg);
                    ok = false;
                }
            }
            i += 1;
            continue;
        }
        // short option cluster
        let bytes = arg.as_bytes();
        let mut j = 1;
        let mut consumed_next = false;
        let mut stop = false;
        while j < bytes.len() {
            let c = bytes[j] as char;
            match c {
                'b' | 'd' | 'f' | 'h' | 'i' | 'l' | 'n' | 's' | 'v' | 'w' => {
                    // required arg: rest of cluster or next argv
                    let val = if j + 1 < bytes.len() {
                        arg[j + 1..].to_string()
                    } else {
                        i += 1;
                        consumed_next = true;
                        if i >= argv.len() {
                            eprintln!("{}: option requires an argument -- '{}'", prog, c);
                            ok = false;
                            stop = true;
                            break;
                        }
                        argv[i].clone()
                    };
                    apply_opt(&mut opts, c, &val, prog, &mut ok);
                    stop = true;
                    break;
                }
                'p' => {
                    opts.no_renumber = true;
                    j += 1;
                }
                _ => {
                    eprintln!("{}: invalid option -- '{}'", prog, c);
                    ok = false;
                    j += 1;
                }
            }
        }
        let _ = consumed_next;
        if stop {
            i += 1;
            continue;
        }
        i += 1;
    }

    if !ok {
        eprintln!("Try '{} --help' for more information.", prog);
        std::process::exit(1);
    }

    let mut nl = match Nl::new(opts) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("{}: {}", prog, e);
            std::process::exit(1);
        }
    };

    let mut out: Vec<u8> = Vec::new();
    let mut status = 0;
    let operands: Vec<String> = if files.is_empty() {
        vec!["-".to_string()]
    } else {
        files
    };
    for f in &operands {
        let mut data = Vec::new();
        let read_result = if f == "-" {
            std::io::stdin().read_to_end(&mut data)
        } else {
            std::fs::File::open(f).and_then(|mut fh| fh.read_to_end(&mut data))
        };
        match read_result {
            Ok(_) => {
                if let Err(e) = nl.process(&data, &mut out) {
                    let _ = std::io::stdout().write_all(&out);
                    match e {
                        NlError::Overflow => {
                            eprintln!("{}: line number overflow", prog);
                        }
                        other => eprintln!("{}: {}", prog, other),
                    }
                    std::process::exit(1);
                }
            }
            Err(e) => {
                let mut msg = Vec::new();
                msg.extend_from_slice(prog.as_bytes());
                msg.extend_from_slice(b": ");
                msg.extend_from_slice(&quotef(f.as_bytes()));
                msg.extend_from_slice(b": ");
                msg.extend_from_slice(io_errmsg(&e).as_bytes());
                msg.push(b'\n');
                let _ = std::io::stderr().write_all(&msg);
                status = 1;
            }
        }
    }
    let _ = std::io::stdout().write_all(&out);
    std::process::exit(status);
}

fn apply_opt(opts: &mut NlOpts, c: char, val: &str, prog: &str, ok: &mut bool) {
    match c {
        'b' => {
            let s = build_style(prog, "body", val, ok);
            opts.body = s;
        }
        'h' => {
            let s = build_style(prog, "header", val, ok);
            opts.header = s;
        }
        'f' => {
            let s = build_style(prog, "footer", val, ok);
            opts.footer = s;
        }
        'd' => opts.section_del = val.to_string(),
        'i' => opts.page_incr = num_opt(prog, "line number increment", val, i64::MIN, i64::MAX),
        'l' => opts.blank_join = num_opt(prog, "line number of blank lines", val, 1, i64::MAX),
        'n' => match val {
            "ln" => opts.num_fmt = NumFmt::Left,
            "rn" => opts.num_fmt = NumFmt::Right,
            "rz" => opts.num_fmt = NumFmt::RightZero,
            _ => {
                eprintln!(
                    "{}: invalid line numbering format: \u{2018}{}\u{2019}",
                    prog, val
                );
                *ok = false;
            }
        },
        's' => opts.separator = val.to_string(),
        'v' => {
            opts.starting_line_number =
                num_opt(prog, "starting line number", val, i64::MIN, i64::MAX)
        }
        'w' => {
            opts.lineno_width = num_opt(prog, "line number field width", val, 1, i64::MAX) as usize
        }
        _ => {}
    }
}

// keep Bre referenced for docs
#[allow(dead_code)]
fn _unused(_: Option<Bre>) {}
