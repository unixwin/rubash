use super::*;

/// The machine-driven scan, spelled out the way
/// `declare_option_scan`'s slow path performs it — the
/// reference the flag-only fast path must agree with.
fn machine_scan(row: &'static BuiltinRow, args: &[String]) -> (Vec<(char, bool)>, Option<String>) {
    let mut sink = Vec::new();
    let mut diag = Diag::new(row, &mut sink);
    let mut opt = BuiltinOpt::new(row, args, &mut diag, false);
    let mut letters = Vec::new();
    loop {
        match opt.next() {
            OptEvent::Opt(c) => letters.push((c as char, opt.opttype() == b'-')),
            OptEvent::OptArg(_, _) => {}
            OptEvent::Help | OptEvent::End => break,
        }
    }
    (
        letters,
        opt.optopt()
            .map(|c| String::from_utf8_lossy(&[c]).into_owned()),
    )
}

#[test]
fn flag_only_fast_scan_agrees_with_machine() {
    let row = builtin_table_row("declare").expect("declare row");
    let OptSpec::Getopt(spec) = row.opt_spec else {
        panic!("declare row must carry a getopt spec");
    };
    let shapes: &[&[&str]] = &[
        &[],
        &["x=1"],
        &["-a", "x"],
        &["-aA", "x=1"],
        &["+a", "x"],
        &["-p"],
        &["--", "-a"],
        &["--help"],
        &["-a", "--help", "x"],
        &["-Z"],
        &["-aZ", "x"],
        &["-"],
        &["+"],
        &["++"],
        &["-p", "--", "-f"],
        &["x", "-a"],
        &["-ai", "x=1", "-r"],
        &["-\u{c3}\u{a9}"],
        &["-fF", "g"],
        &["-g", "-n", "r=v"],
    ];
    for shape in shapes {
        let args: Vec<String> = shape.iter().map(|s| s.to_string()).collect();
        let fast = scan_flag_only_spec(spec, &args)
            .expect("declare spec is flag-only and must take the fast path");
        assert_eq!(fast, machine_scan(row, &args), "shape {shape:?}");
        assert_eq!(declare_option_scan(row, &args), fast, "shape {shape:?}");
    }
}

#[test]
fn flag_only_fast_scan_declines_argument_specs() {
    let args: Vec<String> = vec!["-e".to_string(), "vi".to_string()];
    assert!(scan_flag_only_spec("e:lnrs", &args).is_none());
    assert!(scan_flag_only_spec("o;v", &args).is_none());
    assert!(scan_flag_only_spec("n#", &args).is_none());
    assert!(scan_flag_only_spec(":e:lnrs", &args).is_none());
}
