// SPDX-License-Identifier: GPL-3.0-or-later
//! nl — number lines of files (CLI).

use sigmaos_nl_lib::{compile_bre, Bre, Nl, NlError, NlOpts, NumFmt, Style};
use std::io::{Read, Write};

const USAGE: &str = "Usage: {prog} [OPTION]... [FILE]...\n\
Write each FILE to standard output, with line numbers added.\n\
\n\
With no FILE, or when FILE is -, read standard input.\n\
\n\
Mandatory arguments to long options are mandatory for short options too.\n\
  -b, --body-numbering=STYLE      use STYLE for numbering body lines\n\
  -d, --section-delimiter=CC      use CC for logical page delimiters\n\
  -f, --footer-numbering=STYLE    use STYLE for numbering footer lines\n\
  -h, --header-numbering=STYLE    use STYLE for numbering header lines\n\
  -i, --line-increment=NUMBER     line number increment at each line\n\
  -l, --join-blank-lines=NUMBER   group of NUMBER empty lines counted as one\n\
  -n, --number-format=FORMAT      insert line numbers according to FORMAT\n\
  -p, --no-renumber               do not reset line numbers for each section\n\
  -s, --number-separator=STRING   add STRING after (possible) line number\n\
  -v, --starting-line-number=NUMBER  first line number for each section\n\
  -w, --number-width=NUMBER       use NUMBER columns for line numbers\n\
      --help        display this help and exit\n\
      --version     output version information and exit\n";

const VERSION: &str = "nl (GNU coreutils) 9.4-compatible\n\
Copyright (C) 2026 SigmaOS contributors.\n\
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
        name: "body-numbering",
        has_arg: true,
        val: 'b',
    },
    LongOpt {
        name: "section-delimiter",
        has_arg: true,
        val: 'd',
    },
    LongOpt {
        name: "footer-numbering",
        has_arg: true,
        val: 'f',
    },
    LongOpt {
        name: "header-numbering",
        has_arg: true,
        val: 'h',
    },
    LongOpt {
        name: "line-increment",
        has_arg: true,
        val: 'i',
    },
    LongOpt {
        name: "join-blank-lines",
        has_arg: true,
        val: 'l',
    },
    LongOpt {
        name: "number-format",
        has_arg: true,
        val: 'n',
    },
    LongOpt {
        name: "no-renumber",
        has_arg: false,
        val: 'p',
    },
    LongOpt {
        name: "number-separator",
        has_arg: true,
        val: 's',
    },
    LongOpt {
        name: "starting-line-number",
        has_arg: true,
        val: 'v',
    },
    LongOpt {
        name: "number-width",
        has_arg: true,
        val: 'w',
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
    argv0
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

fn resolve_long(name: &str) -> Result<&'static LongOpt, String> {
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
        0 => Err(format!("unrecognized option '--{}'", name)),
        _ => {
            let mut s = format!("option '--{}' is ambiguous; possibilities:", name);
            for m in matches {
                s.push_str(&format!(" '--{}'", m.name));
            }
            Err(s)
        }
    }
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
            match resolve_long(name) {
                Ok(lo) => {
                    if lo.val == 0 as char {
                        print!("{}", USAGE.replace("{prog}", prog));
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
                if f == "-" {
                    eprintln!("{}: -: {}", prog, io_errmsg(&e));
                } else {
                    eprintln!("{}: {}: {}", prog, f, io_errmsg(&e));
                }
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
