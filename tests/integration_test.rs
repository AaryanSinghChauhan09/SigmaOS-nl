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
