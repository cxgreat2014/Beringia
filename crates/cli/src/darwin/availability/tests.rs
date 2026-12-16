// SPDX-License-Identifier: GPL-2.0-only
//! AvailabilityVersions on synthetic data: every directive on tests/fixtures/availability/synthetic.* (the expected
//! header is what Apple's script made of the same data and template), and the edge cases one at a time.
use super::*;

const DATA: &str = include_str!("../../../tests/fixtures/availability/synthetic.dsl");
const TEMPLATE: &str = include_str!("../../../tests/fixtures/availability/synthetic.h");
const EXPECTED: &str = include_str!("../../../tests/fixtures/availability/synthetic.out.h");

fn dsl(text: &str) -> Dsl {
    Dsl::parse(text).unwrap()
}

fn report(r: Result<Dsl, Fail>) -> String {
    match r {
        Err(Fail::Report(m)) => m,
        other => panic!("not a report: {other:?}"),
    }
}

fn is_error<T: std::fmt::Debug>(r: Result<T, Fail>) -> bool {
    matches!(r, Err(Fail::Error(_)))
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn every_directive_makes_what_the_reference_made() {
    assert_eq!(dsl(DATA).preprocess(TEMPLATE).unwrap(), EXPECTED);
}

#[test]
fn versions_read_as_the_reference_reads_them() {
    let v = Version::parse("10.9.1").unwrap();
    assert_eq!((v.major, v.minor, v.patch), (10, 9, 1));
    assert_eq!(
        (v.name(), v.decimal(true), v.decimal(false), v.hex()),
        ("10_9_1".into(), "1091".into(), "100901".into(), "0x000a0901".into())
    );
    assert_eq!(Version::parse("3.4.0").unwrap().name(), "3_4");
    assert_eq!(Version::parse("01.02.03").unwrap().name(), "1_2_3");
    assert_eq!(Version::parse("0.5").unwrap().decimal(false), "00500");
    assert_eq!(Version::parse("10.9.300").unwrap().decimal(true), "109300");
    assert_eq!(Version::parse("10.10").unwrap().decimal(true), "101000");
    assert_eq!(Version::parse("1.256").unwrap().hex(), "0x000110000");
    // any one character between the numbers, any script's decimal digits
    assert_eq!(Version::parse("1-2").unwrap().name(), "1_2");
    assert_eq!(Version::parse("0x10.1").unwrap().name(), "0_10_1");
    assert_eq!(Version::parse("\u{663}.\u{0e51}").unwrap().name(), "3_1");
    assert_eq!(Version::parse("1-2").unwrap().text, "1-2");
    assert!(matches!(Version::parse("12"), Err(Fail::Report(m)) if m == "Invalid version number (missing minor)"));
    for bad in ["1.2.3.4", "a.0", "1.", ".1", "1..2", "1.2x", "1\u{b2}", "", "+1.0"] {
        assert!(is_error(Version::parse(bad)), "{bad}");
    }
}

#[test]
fn a_version_must_follow_the_one_before_by_the_reference_s_test() {
    let p = "platform a A AA\n";
    // some number greater is enough
    assert!(Dsl::parse(&format!("{p}version a 100.2.3\nversion a 3.5\n")).is_ok());
    assert_eq!(
        report(Dsl::parse(&format!("{p}version a 2.0\nversion a 2.0\n"))),
        "Out of order version 2.0 for platform a"
    );
    assert_eq!(
        report(Dsl::parse(&format!("{p}version a 2.1\nversion a 1.0\n"))),
        "Out of order version 1.0 for platform a"
    );
    // kept in the order written
    let d = dsl(&format!("{p}version a 100.2.3\nversion a 3.5\n"));
    assert_eq!(d.versions("a").unwrap(), "100.2.3 3.5\n");
}

#[test]
fn data_lines_and_their_failures() {
    let d = dsl("  # only a comment\n\nplatform a A AA -bleached x=1 # comment\r\nversion a 1.0\rset s 2020.1 u\n");
    assert_eq!(d.platforms.len(), 1);
    assert!(d.platforms[0].bleached());
    assert_eq!(
        d.sets[0].entries,
        vec![("a".to_string(), Version::parse("1.0").unwrap())]
    );
    assert_eq!(report(Dsl::parse("version b 1.0\n")), "Unknown platform \"b\"");
    assert_eq!(report(Dsl::parse("variant b B BB\n")), "Unknown platform \"b\"");
    // the platform is looked for before the version is read
    assert_eq!(report(Dsl::parse("version b x\n")), "Unknown platform \"b\"");
    for bad in [
        "Platform a A AA",
        "platform a A",
        "platform a A AA BB",
        "platform a A AA name=x",
        "platform a A AA -macroName",
        "platform a A AA -cmd_aliases",
        "platform a A AA ios_implicit_min=x",
        "platform a A AA\nversion a 1.0 platform=1",
        "platform a A AA\nversion a 1.0 2.0",
        "platform a A AA\nvariant a V VV macroName=1",
        "platform a A AA\nversion a 1.0\nset s 2020.1 u -x",
        "platform a A AA\nversion a 1.0\nset s 2020.1",
        "platform a A AA\nset s 2020.1 u",
        "platform a A AA\nversion a 1.0\nset s 2020.1.1.1 u",
    ] {
        assert!(is_error(Dsl::parse(bad)), "{bad}");
    }
    // options the reference does not know are kept; one of a variant's own words is not a clash
    assert!(Dsl::parse("platform a A AA\nversion a 1.0 note=x\nvariant a V VV stylizedName=1\n").is_ok());
    assert_eq!(
        report(Dsl::parse("platform a A AA ios_implicit_min=5\n")),
        "Invalid version number (missing minor)"
    );
}

#[test]
fn options_and_flags_of_a_platform() {
    let d = dsl(
        "platform a A AA bleached= short_version_numbers=0 -version_define_name availability_aliases= \
         cmd_aliases=x,,y\nversion a 10.5\n",
    );
    let p = &d.platforms[0];
    // a flag given a value is true unless the value is empty
    assert!(!p.bleached() && p.short());
    assert_eq!(p.version_name(), "True");
    assert_eq!(p.availability_aliases, vec![String::new()]);
    assert_eq!(p.cmd_aliases, ["x", "", "y"]);
    assert!(d.version_defines().starts_with("#define __True_10_5 "));
}

#[test]
fn a_platform_defined_again_is_replaced_where_it_stood() {
    let d = dsl(
        "platform a A AA\nversion a 1.0\nplatform b B BB\nversion b 1.0\nset s 2020.1.1 0\nplatform a A2 AA2\n\
         version a 3.0\nset t 2021.1.1 0\n",
    );
    assert_eq!(d.platforms[0].macro_name, "AA2");
    assert_eq!(d.versions("a").unwrap(), "3.0\n");
    assert_eq!(d.sets[0].entries[0].1.text, "1.0");
    assert_eq!(d.sets[1].entries[0].1.text, "3.0");
}

#[test]
fn template_lines_and_directives() {
    let d = dsl("platform a A AA\nversion a 1.0\n");
    // not directives: copied as they are
    for line in [
        "//@@VERSION_MAP()@@",
        " // @@VERSION_MAP()@@",
        "// @@ VERSION_MAP)@@",
        "// @@VERSION_MAP()@",
    ] {
        assert_eq!(d.preprocess(&format!("{line}\n")).unwrap(), format!("{line}\n"));
    }
    // line ends read as \n, the last line kept without one
    assert_eq!(d.preprocess("a\r\nb\rc").unwrap(), "a\nb\nc");
    // the longest name, the longest arguments, anything after
    assert_eq!(
        directive("// @@A(B(x)@@ y)@@ tail"),
        Some(("A(B".into(), "x)@@ y".into()))
    );
    assert_eq!(directive("//\u{c}@@N()@@"), Some(("N".into(), String::new())));
    assert!(is_error(d.preprocess("// @@NOPE()@@\n")));
    assert!(is_error(d.preprocess("// @@VERSION_MAP(x)@@\n")));
    assert!(is_error(d.preprocess("// @@AVAILABILITY_DEFINES(a=1)@@\n")));
    assert!(is_error(d.preprocess("// @@ALIAS_VERSION_MACROS(a,N)@@\n")));
    assert!(is_error(d.preprocess("// @@ALIAS_VERSION_MACROS(aa,N,O)@@\n")));
    assert!(is_error(
        d.preprocess("// @@ALIAS_VERSION_MACROS(a,N,O,minVersion=x)@@\n")
    ));
    assert!(is_error(
        d.preprocess("// @@AVAILABILITY_MACRO_INTERFACE(N,M,argCount=x)@@\n")
    ));
    assert!(is_error(
        dsl("platform a A AA\n").preprocess("// @@AVAILABILITY_MIN_MAX_DEFINES()@@\n")
    ));
}

#[test]
fn alias_macros_pick_versions_by_their_dyld_number() {
    let d = dsl("platform a A AA\nversion a 1.256\nversion a 2.0\nversion a 2.0.1\n");
    let run = |args: &str| d.preprocess(&format!("// @@ALIAS_VERSION_MACROS({args})@@\n")).unwrap();
    // 1.256 is 0x110000 as dyld writes it, above 2.0's 0x20000
    assert_eq!(
        run("a,X,Y,maxVersion=0x00030000"),
        format!("#define {:<48} Y2_0\n#define {:<48} Y2_0_1\n", "X2_0", "X2_0_1")
    );
    assert_eq!(
        run("a,X,Y,minVersion=0x00030000,other=1"),
        format!("#define {:<48} Y1_256\n", "X1_256")
    );
    assert_eq!(
        run("a, X,Y,maxVersion=0b10_0000_0000_0000_0001"),
        format!("#define {:<48} Y2_0\n", " X2_0")
    );
    assert_eq!(run("a,X,Y,minVersion=True,maxVersion=-1"), "");
}

#[test]
fn macro_impl_and_interface_count_platforms_and_variants() {
    let none = Dsl::default();
    assert_eq!(
        none.macro_impl("N", "I", None),
        "    #define N_GET_MACRO_93585900(,NAME,...) NAME\n"
    );
    assert_eq!(
        none.macro_impl("N", "I", Some("")),
        "    #define N_GET_MACRO_93585900(_0,NAME,...) NAME\n"
    );
    assert_eq!(
        none.macro_interface("A", "M", -3, false),
        "    #define A(...) M_GET_MACRO_93585900(__VA_ARGS__,,0)(__VA_ARGS__)\n"
    );
    let d = dsl("platform a A AA\nvariant a V VV\nversion a 1.0\n");
    assert_eq!(d.targets(), 2);
    assert_eq!(
        d.preprocess("// @@AVAILABILITY_MACRO_INTERFACE(A,M,argCount= +2,scoped_availablity=true)@@\n")
            .unwrap(),
        "    #define A(...) M_GET_MACRO_93585900(__VA_ARGS__,M1,M0,0,0,0)(__VA_ARGS__)\n"
    );
}

#[test]
fn python_integers() {
    assert_eq!(py_int(" +1_0 ").unwrap(), 10);
    assert_eq!(py_int("-3").unwrap(), -3);
    assert_eq!(py_int("\u{663}").unwrap(), 3);
    for bad in ["", "x", "1__0", "_1", "0x10", "1.0"] {
        assert!(is_error(py_int(bad)), "{bad}");
    }
    assert_eq!(py_int_literal("0x_1f").unwrap(), 31);
    assert_eq!(py_int_literal(" -0o17").unwrap(), -15);
    assert_eq!(py_int_literal("0B101").unwrap(), 5);
    assert_eq!(py_int_literal("000").unwrap(), 0);
    assert_eq!(py_int_literal("False").unwrap(), 0);
    for bad in ["", "07", "1.5", "x", "0x", "\u{663}", "1 2"] {
        assert!(is_error(py_int_literal(bad)), "{bad}");
    }
}

#[test]
fn queries() {
    let d = dsl(DATA);
    assert_eq!(d.versions("alpha").unwrap(), "10.8 10.9.1\n");
    assert_eq!(
        d.sets_yaml(),
        "---\nfirst:\n alpha: \"10.9.1\"\nsecond:\n alpha: \"10.9.1\"\n beta: \"1.256\"\n"
    );
    let parse = |a: &[&str]| parse_args(&d, &args(a));
    assert_eq!(parse(&["--al"]), Ok(Some(Action::Platform("alpha".into()))));
    assert_eq!(parse(&["--bet"]), Ok(Some(Action::Platform("beta".into()))));
    assert_eq!(parse(&["--se", "--sets"]), Ok(Some(Action::Sets)));
    assert_eq!(
        parse(&["--av_version", "1", "--preprocess", "i", "o"]),
        Ok(Some(Action::Preprocess("i".into(), "o".into())))
    );
    assert_eq!(parse(&[]), Ok(None));
    assert_eq!(parse(&["-h"]), Err(Usage::Help));
    for bad in [
        &["--alpha", "--beta"][..],
        &["--a"],
        &["--alpha", "x"],
        &["--preprocess", "i"],
        &["--alpha=1"],
        &["--nope"],
    ] {
        assert!(matches!(parse(bad), Err(Usage::Error(_))), "{bad:?}");
    }
}

#[test]
fn the_command_line_exits_as_the_reference_did() {
    let dir = std::env::temp_dir().join(format!("beringia-availability-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let main_in = |data: &str, a: &[&str]| {
        fs::write(dir.join(DSL), data).unwrap();
        main("availability.pl", &dir, &args(a))
    };
    assert_eq!(main_in(DATA, &["--alpha"]), ExitCode::SUCCESS);
    assert_eq!(main_in(DATA, &[]), ExitCode::from(2));
    assert_eq!(main_in(DATA, &["--x"]), ExitCode::from(2));
    assert_eq!(main_in("version x 1.0\n", &["--sets"]), ExitCode::from(255));
    assert_eq!(main_in("bogus\n", &["--sets"]), ExitCode::FAILURE);
    // an option named twice fails whatever is asked
    assert_eq!(
        main_in("platform a A AA cmd_aliases=sets\n", &["--a"]),
        ExitCode::FAILURE
    );
    assert_eq!(main_in("platform a A AA cmd_aliases=,\n", &["--a"]), ExitCode::FAILURE);
    let (t, o) = (dir.join("t.h"), dir.join("o.h"));
    fs::write(&t, "// @@NOPE()@@\n").unwrap();
    assert_eq!(
        main_in(DATA, &["--preprocess", t.to_str().unwrap(), o.to_str().unwrap()]),
        ExitCode::FAILURE
    );
    assert!(!o.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn install_lays_out_what_the_project_installs() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("beringia-availability-install-{}", std::process::id()));
    let (src, obj, dst) = (dir.join("src"), dir.join("obj"), dir.join("dst"));
    fs::create_dir_all(src.join("templates")).unwrap();
    fs::write(src.join(DSL), DATA).unwrap();
    for t in TEMPLATES {
        fs::write(
            src.join("templates").join(t),
            format!("{t}\n// @@AVAILABILITY_VERSION_DEFINES()@@\n"),
        )
        .unwrap();
    }
    let program = Path::new("/opt/beringia/bin/beringia");
    install(&src, &obj, &dst, program).unwrap();
    for t in TEMPLATES {
        assert!(fs::read_to_string(obj.join(t))
            .unwrap()
            .starts_with(&format!("{t}\n#define __AV_10_8 ")));
    }
    for (made, to) in INSTALLED {
        assert_eq!(fs::read(dst.join(to)).unwrap(), fs::read(obj.join(made)).unwrap());
        assert_eq!(
            fs::metadata(dst.join(to)).unwrap().permissions().mode() & 0o7777,
            0o644,
            "{to}"
        );
    }
    let kernel = dst.join("System/Library/Frameworks/Kernel.framework/Versions/A");
    for (link, target) in KERNEL_LINKS {
        assert_eq!(fs::read_link(kernel.join(link)).unwrap(), Path::new(target));
        // each resolves to the installed header of its name
        assert_eq!(
            fs::read(kernel.join(link)).unwrap(),
            fs::read(kernel.join(link).parent().unwrap().join(target)).unwrap()
        );
    }
    assert_eq!(
        fs::metadata(dst.join("AppleInternal")).unwrap().permissions().mode() & 0o7777,
        0o755
    );
    assert_eq!(fs::read_link(dst.join(SCRIPT)).unwrap(), program);
    let data = dst.join("usr/local/libexec").join(DSL);
    assert_eq!(fs::read_to_string(&data).unwrap(), DATA);
    assert_eq!(fs::metadata(&data).unwrap().permissions().mode() & 0o7777, 0o644);
    // again over the same tree
    install(&src, &obj, &dst, program).unwrap();
    let _ = fs::remove_dir_all(&dir);
}
