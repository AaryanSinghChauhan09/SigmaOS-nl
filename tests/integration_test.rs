use sigmaos_nl_lib::{compile_bre, Nl, NlOpts, NumFmt, Style};

fn run(input: &[u8], configure: impl Fn(&mut NlOpts)) -> Vec<u8> {
    let mut opts = NlOpts::default();
    configure(&mut opts);
    let mut nl = Nl::new(opts).unwrap();
    let mut out = Vec::new();
    nl.process(input, &mut out).unwrap();
    out
}

#[test]
fn default_numbers_nonempty_lines() {
    let out = run(b"a\nb\n\nc\n", |_| {});
    assert_eq!(out, b"     1\ta\n     2\tb\n       \n     3\tc\n");
}

#[test]
fn style_all_numbers_blank_lines() {
    let out = run(b"a\n\nb\n", |o| o.body = Style::All);
    assert_eq!(out, b"     1\ta\n     2\t\n     3\tb\n");
}

#[test]
fn style_none_leaves_spaces() {
    let out = run(b"a\n", |o| o.body = Style::None);
    assert_eq!(out, b"       a\n");
}

#[test]
fn number_formats() {
    let mk = |f: NumFmt| run(b"a\n", |o| o.num_fmt = f);
    assert_eq!(mk(NumFmt::Left), b"1     \ta\n");
    assert_eq!(mk(NumFmt::Right), b"     1\ta\n");
    assert_eq!(mk(NumFmt::RightZero), b"000001\ta\n");
}

#[test]
fn custom_width_and_separator() {
    let out = run(b"a\n", |o| {
        o.lineno_width = 3;
        o.separator = "| ".into();
    });
    assert_eq!(out, b"  1| a\n");
}

#[test]
fn increment_and_start() {
    let out = run(b"a\nb\n", |o| {
        o.starting_line_number = 5;
        o.page_incr = 2;
    });
    assert_eq!(out, b"     5\ta\n     7\tb\n");
}

#[test]
fn sections_reset_numbering() {
    let data = b"x\n\\:\\:\\:\nh1\nh2\n\\:\\:\nb1\nb2\n\\:\nf1\n";
    let out = run(data, |_| {});
    // header (hn) and footer (fn) unnumbered; body restarts at 1
    let s = String::from_utf8(out).unwrap();
    assert!(s.contains("     1\tx\n"));
    assert!(s.contains("       h1\n"));
    assert!(s.contains("     1\tb1\n"));
    assert!(s.contains("       f1\n"));
}

#[test]
fn no_renumber_continues() {
    let data = b"\\:\\:\nb1\n\\:\\:\nb2\n";
    let out = run(data, |o| o.no_renumber = true);
    let s = String::from_utf8(out).unwrap();
    assert!(s.contains("     1\tb1\n"));
    assert!(s.contains("     2\tb2\n"));
}

#[test]
fn regex_style() {
    let out = run(b"foo1\nbar\nfoo2\n", |o| {
        o.body = Style::Regex(compile_bre("[0-9]").unwrap());
    });
    let s = String::from_utf8(out).unwrap();
    assert!(s.contains("     1\tfoo1\n"));
    assert!(s.contains("       bar\n"));
    assert!(s.contains("     2\tfoo2\n"));
}

#[test]
fn bre_backreference_and_alternation() {
    let b = compile_bre("\\(ab\\)\\1").unwrap();
    assert!(b.is_match(b"xxababyy"));
    assert!(!b.is_match(b"abxy"));
    let b2 = compile_bre("a\\|b").unwrap();
    assert!(b2.is_match(b"zzbzz"));
    assert!(!b2.is_match(b"zzczz"));
}

#[test]
fn missing_final_newline_is_added() {
    let out = run(b"a", |_| {});
    assert_eq!(out, b"     1\ta\n");
}

#[test]
fn empty_input_produces_nothing() {
    let out = run(b"", |_| {});
    assert!(out.is_empty());
}

#[test]
fn stdin_marker_via_process() {
    // '-' is handled in main; library just processes bytes
    let opts = NlOpts {
        separator: String::new(),
        ..Default::default()
    };
    let mut nl = Nl::new(opts).unwrap();
    let mut out = Vec::new();
    nl.process(b"x\n", &mut out).unwrap();
    assert_eq!(out, b"     1x\n");
}

// ---------------------------------------------------------------------------
// Binary-level differential tests vs GNU nl
// ---------------------------------------------------------------------------

use std::io::Write;
use std::process::Command;

fn nl_shim_dir(gnu: bool) -> std::path::PathBuf {
    static OURS: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    static GNU: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let slot = if gnu { &GNU } else { &OURS };
    slot.get_or_init(|| {
        let tag = if gnu { "gnu" } else { "sigmaos" };
        let dir =
            std::env::temp_dir().join(format!("sigmaos-nl-{tag}-shim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("nl");
        let _ = std::fs::remove_file(&link);
        let target = if gnu {
            "/usr/bin/nl"
        } else {
            env!("CARGO_BIN_EXE_nl")
        };
        std::os::unix::fs::symlink(target, &link).unwrap();
        dir
    })
    .clone()
}

fn run_nl(
    shim: &std::path::Path,
    cwd: &std::path::Path,
    args: &[&str],
    input: &[u8],
) -> (Option<i32>, Vec<u8>, Vec<u8>) {
    let mut child = Command::new("nl")
        .args(args)
        .current_dir(cwd)
        .env("PATH", format!("{}:/usr/bin:/bin", shim.display()))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    let out = child.wait_with_output().unwrap();
    (out.status.code(), out.stdout, out.stderr)
}

#[test]
fn binary_matches_gnu_matrix() {
    let cwd = std::env::temp_dir();
    let long_line = b"a".repeat(100);
    let inputs: &[&[u8]] = &[
        b"",
        b"hello\nworld\n",
        b"\n\n\nfoo\n\nbar\n",
        b"\x0c\nheader1\nheader2\n\x0c\nbody1\n\x0c\nfooter1\nfooter2\n",
        b"\x0c:header\nline\n\x0c:body\nmore\n\x0c:foot\nx\n",
        long_line.as_slice(),
        &[0x01u8, 0x02, b'a', b'\n', 0x7f, b'b', b'\n'],
        b"no trailing newline",
        b"\x0c\x0c\x0c\n",
        b"\x0c##h\nx\n\x0c##b\ny\n\x0c##f\nz\n",
        b"line\n\n\n\n\n\n\n\nnext\n",
        b"\xff\xfe binary \x80\nplain\n",
    ];
    let cases: &[&[&str]] = &[
        &[],
        &["-b", "a"],
        &["-b", "t"],
        &["-b", "n"],
        &["-b", "p."],
        &["-b", "p[aeiou]"],
        &["-bt"],
        &["-bp", "x"],
        &["-h", "a"],
        &["-f", "a"],
        &["-d", ":"],
        &["-d", "\\:"],
        &["-d", "::"],
        &["-d", ""],
        &["-i", "2"],
        &["-i", "10"],
        &["-l", "2"],
        &["-l", "5"],
        &["-n", "ln"],
        &["-n", "rn"],
        &["-n", "rz"],
        &["-p"],
        &["-s", ""],
        &["-s", "-"],
        &["-s", "@@"],
        &["-v", "5"],
        &["-v", "100"],
        &["-w", "3"],
        &["-w", "10"],
        &["-w", "1"],
        &[
            "-ba", "-ha", "-fa", "-i3", "-l2", "-nrz", "-v7", "-w2", "-s", "|",
        ],
        &["--body-numbering=all"],
        &["--number-format=rz"],
        &["--section-delimiter=##"],
        &["--starting-line-number=42"],
        &["--no-renumber"],
        &["--join-blank-lines=3"],
        &["--line-increment=5"],
        &["--number-separator=>>"],
        &["--number-width=8"],
        &["--footer-numbering=t"],
        &["--header-numbering=n"],
        &["--help"],
        &["--version"],
        &["--bogus"],
        &["-x"],
        &["-b"],
        &["-i"],
        &["-s"],
        &["-b", "x"],
        &["-i", "0"],
        &["-i", "-1"],
        &["-l", "0"],
        &["-w", "0"],
        &["-v", "x"],
        &["-n", "xx"],
        &["-p", "["],
        &["-h", "p("],
        &["-w", "99999999999999999999"],
        &["-i", "99999999999999999999"],
        &["-d"],
        &["--", "-"],
    ];
    for args in cases {
        for inp in inputs {
            let gnu = run_nl(&nl_shim_dir(true), &cwd, args, inp);
            let ours = run_nl(&nl_shim_dir(false), &cwd, args, inp);
            assert_eq!(
                ours,
                gnu,
                "nl {args:?} on {:?} differs\ngnu: {:?}\nours: {:?}",
                String::from_utf8_lossy(&inp[..inp.len().min(40)]),
                gnu,
                ours
            );
        }
    }
}

#[test]
fn binary_matches_gnu_files_and_quoting() {
    let base = std::env::temp_dir().join(format!("sigmaos-nl-files-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("a"), b"aaa\nbbb\n").unwrap();
    std::fs::write(base.join("b"), b"ccc\nddd").unwrap(); // no trailing NL
    std::fs::write(base.join("a b"), b"spaced\n").unwrap();
    std::fs::write(base.join("}"), b"brace\n").unwrap();
    for args in [
        &["a", "b"][..],
        &["-s", "|", "a", "b"][..],
        &["nofile", "a"][..],
        &["a", "nofile", "b"][..],
        &["-", "a"][..],
        &["a", "-"][..],
        &["--", "a", "b"][..],
        &["a b"][..],
        &["}"][..],
        &["{a}"][..],
        &["~"][..],
        &["#x"][..],
        &["a=b"][..],
        &["a:b"][..],
        &["[x"][..],
        &["x]y"][..],
        &["don't"][..],
        &["a\tb"][..],
        &[""][..],
        &["-d", "::", "a"][..],
        &["-ba", "a", "b"][..],
    ] {
        let gnu = run_nl(&nl_shim_dir(true), &base, args, b"STDIN\n");
        let ours = run_nl(&nl_shim_dir(false), &base, args, b"STDIN\n");
        assert_eq!(
            ours, gnu,
            "nl {args:?} on files differs\ngnu: {:?}\nours: {:?}",
            gnu, ours
        );
    }
    let _ = std::fs::remove_dir_all(&base);
}
