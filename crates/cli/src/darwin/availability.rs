// SPDX-License-Identifier: GPL-2.0-only
//! Apple's AvailabilityVersions on a Linux host without Python: the version data (`availability.dsl`) read, the
//! headers made from its templates, and `availability.pl`'s queries. Written from what Apple's `availability` script
//! (AvailabilityVersions-157.2, the commit DroidVM's lock pins) does, as a black box: its output compared for the
//! real data and templates and for synthetic ones; its code was not read.
//!
//! `beringia xnu fakeroot` makes the headers in-process (what `make -C refer-AvailabilityVersions install` did) and
//! installs `usr/local/libexec/availability.pl` as a link to this program with `availability.dsl` beside it; XNU's
//! `bsd/sys/make_symbol_aliasing.sh` runs `$SDKROOT/usr/local/libexec/availability.pl --ios` (`--macosx`), and this
//! program, started under that name, answers from the data beside the link ([`main`]).
//!
//! **The data**, a line at a time; `#` starts a comment; a line is a command and its words (split at white space):
//! a word with `=` is an option `KEY=VALUE` (split at the first `=`), else a word starting with `-` is a flag
//! (`-KEY`), else a positional argument.
//! - `platform NAME STYLIZED MACRO [options]`: a platform (again: replaced where it stood). Options: `cmd_aliases`,
//!   `availability_aliases` (comma lists), `dyld_version_define_name`, `min_max_define_name`,
//!   `availability_deprecation_define_name`, `platform_define_name`, `version_define_name` (each MACRO when absent),
//!   `ios_implicit_min` (a version), and the flags `short_version_numbers`, `bleached`,
//!   `supports_legacy_environment_defines` (true when given as a flag or with a value that is not empty). Others are
//!   kept and not used.
//! - `variant PLATFORM STYLIZED MACRO`: an application extension or Catalyst variant of a platform.
//! - `version PLATFORM X.Y[.Z]`: the platform's next version ([`Version::parse`]); it must come after the one before
//!   it, where "after" is the reference's own test: any of major, minor or patch greater (so 3.5 may follow 100.2.3).
//! - `set NAME YEAR.MONTH[.DAY] UVERSION`: a version set: each platform's latest version at this point (UVERSION is
//!   not used).
//!
//! Failures end as the reference's did: an inconsistency it reports itself (an unknown platform, a version out of
//! order, a version without a minor number) is a line on stdout and exit status 255; anything else (a malformed
//! line, an unknown directive, a bad option) is a message on stderr and exit status 1. A failed `--preprocess`
//! writes nothing.
//!
//! **The templates**: a line `//<white space>@@NAME(ARGS)@@...` is replaced by what directive NAME makes; ARGS split
//! at `,` (nothing trimmed), `KEY=VALUE` an option. Every other line is copied (line ends read as `\n`, `\r\n` or
//! `\r`, written `\n`). The directives: `AVAILABILITY_DEFINES()`, `AVAILABILITY_MIN_MAX_DEFINES()`,
//! `AVAILABILITY_PLATFORM_DEFINES()`, `AVAILABILITY_VERSION_DEFINES()`, `DYLD_HEADER_VERSIONS()`, `VERSION_MAP()`,
//! `ALIAS_VERSION_MACROS(PLATFORM,NEW,OLD[,minVersion=N][,maxVersion=N])`,
//! `AVAILABILITY_MACRO_IMPL(NAME,IMPL[,args=A])` and `AVAILABILITY_MACRO_INTERFACE(NAME,MACRO[,argCount=N]
//! [,scoped_availablity=TRUE])`; each one's output is described at its function.
//!
//! Known differences from the reference, none of them in the pinned data or templates: its `--help` text (argparse's)
//! is not reproduced, nor the text of a failure on stderr (a Python traceback there), only its exit status; option
//! values it would evaluate as Python (`minVersion=1.5`, `maxVersion='a'`) are refused unless they are integers;
//! numbers are 64-bit (Python's have no limit).
use std::fs;
use std::path::Path;
use std::process::ExitCode;

/// The data file, beside `availability.pl`.
pub const DSL: &str = "availability.dsl";

/// The number every `_GET_MACRO_` name of the reference carries.
const GET_MACRO: &str = "93585900";

/// How a step failed: `Report` is the reference's own message (stdout, exit status 255), `Error` any other failure
/// (stderr, exit status 1).
#[derive(Debug, PartialEq)]
pub enum Fail {
    Report(String),
    Error(String),
}

impl Fail {
    fn error(s: impl Into<String>) -> Fail {
        Fail::Error(s.into())
    }
}

/// Python's `str.isspace()`: Unicode's white space and the four separator controls U+001C..U+001F.
pub fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// The lines of a text as Python's text mode reads them: `\r\n` and `\r` are `\n`; each line keeps its `\n` (the
/// last may have none).
pub fn py_lines(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.split_inclusive('\n').map(str::to_string).collect()
}

/// A version as written (`text`) and its numbers (patch 0 when absent).
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub text: String,
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Two or three numbers (decimal digits, any script's) with one character that is not a digit between each two:
    /// `X.Y`, `X.Y.Z` (and, as the reference reads them, `1-2` or `0x10.1`: 0.10.1). One number alone is reported as
    /// a version without its minor number.
    pub fn parse(s: &str) -> Result<Version, Fail> {
        static FORM: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let form = FORM.get_or_init(|| regex::Regex::new(r"^(\d+)(?:\D(\d+))?(?:\D(\d+))?$").unwrap());
        let c = form
            .captures(s)
            .ok_or_else(|| Fail::error(format!("not a version: \"{s}\"")))?;
        let n = |i: usize| -> Result<u64, Fail> {
            c.get(i).map_or(Ok(0), |m| {
                decimal_value(m.as_str()).ok_or_else(|| Fail::error(format!("number too large in \"{s}\"")))
            })
        };
        if c.get(2).is_none() {
            return Err(Fail::Report("Invalid version number (missing minor)".into()));
        }
        Ok(Version {
            text: s.to_string(),
            major: n(1)?,
            minor: n(2)?,
            patch: n(3)?,
        })
    }

    /// The name part of a macro: `X_Y`, `X_Y_Z` when Z is not 0.
    pub fn name(&self) -> String {
        if self.patch == 0 {
            format!("{}_{}", self.major, self.minor)
        } else {
            format!("{}_{}_{}", self.major, self.minor, self.patch)
        }
    }

    /// The dyld form: `0x00` and each number in two or more hex digits.
    pub fn hex(&self) -> String {
        format!("0x00{:02x}{:02x}{:02x}", self.major, self.minor, self.patch)
    }

    /// The dyld form as a number (what `minVersion`/`maxVersion` are compared with).
    fn hex_value(&self) -> u128 {
        u128::from_str_radix(&self.hex()[2..], 16).unwrap_or(u128::MAX)
    }

    /// The `__MAC_10_9` form: X, then Y and Z in two or more digits; with `short` (a platform's
    /// `short_version_numbers`) 10.0 to 10.9.x are X, Y, Z in as few digits as they have (10.9.1: 1091).
    pub fn decimal(&self, short: bool) -> String {
        if short && self.major == 10 && self.minor < 10 {
            format!("{}{}{}", self.major, self.minor, self.patch)
        } else {
            format!("{}{:02}{:02}", self.major, self.minor, self.patch)
        }
    }

    /// The order test of `version` lines: some number of `next` greater than the same one here.
    fn before(&self, next: &Version) -> bool {
        self.major < next.major || self.minor < next.minor || self.patch < next.patch
    }
}

/// An option of a data line: `KEY=VALUE` or the flag `-KEY` (Python's True).
#[derive(Clone, Debug, PartialEq)]
pub enum Opt {
    Str(String),
    Flag,
}

impl Opt {
    fn text(&self) -> String {
        match self {
            Opt::Str(s) => s.clone(),
            Opt::Flag => "True".into(),
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Opt::Str(s) => !s.is_empty(),
            Opt::Flag => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub stylized: String,
    pub macro_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Platform {
    pub name: String,
    pub stylized: String,
    pub macro_name: String,
    opts: Vec<(String, Opt)>,
    pub cmd_aliases: Vec<String>,
    pub availability_aliases: Vec<String>,
    pub ios_implicit_min: Option<Version>,
    pub variants: Vec<Variant>,
    pub versions: Vec<Version>,
}

impl Platform {
    fn opt(&self, key: &str) -> Option<&Opt> {
        self.opts.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// A name option, the macro name when absent.
    fn named(&self, key: &str) -> String {
        self.opt(key).map_or_else(|| self.macro_name.clone(), Opt::text)
    }

    fn flag(&self, key: &str) -> bool {
        self.opt(key).is_some_and(Opt::truthy)
    }

    fn list(opt: Option<&Opt>, key: &str) -> Result<Vec<String>, Fail> {
        match opt {
            None => Ok(vec![]),
            Some(Opt::Str(s)) => Ok(s.split(',').map(str::to_string).collect()),
            Some(Opt::Flag) => Err(Fail::error(format!("{key} needs a value"))),
        }
    }

    fn version_name(&self) -> String {
        self.named("version_define_name")
    }

    fn short(&self) -> bool {
        self.flag("short_version_numbers")
    }

    fn bleached(&self) -> bool {
        self.flag("bleached")
    }
}

/// A version set: each platform there was then, with its latest version.
#[derive(Clone, Debug, PartialEq)]
pub struct Set {
    pub name: String,
    pub version: Version,
    pub entries: Vec<(String, Version)>,
}

impl Set {
    /// The entries by platform name.
    fn sorted(&self) -> Vec<&(String, Version)> {
        let mut e: Vec<_> = self.entries.iter().collect();
        e.sort_by(|a, b| a.0.cmp(&b.0));
        e
    }
}

/// The data of `availability.dsl`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dsl {
    pub platforms: Vec<Platform>,
    pub sets: Vec<Set>,
}

/// A line's words: positional arguments, and options in order.
fn words(line: &str) -> Vec<&str> {
    line.split(py_space).filter(|w| !w.is_empty()).collect()
}

impl Dsl {
    pub fn parse(text: &str) -> Result<Dsl, Fail> {
        let mut d = Dsl::default();
        for (n, raw) in py_lines(text).iter().enumerate() {
            let line = raw.split('#').next().unwrap_or_default();
            let w = words(line);
            let Some((cmd, rest)) = w.split_first() else {
                continue;
            };
            let (mut pos, mut kw) = (Vec::new(), Vec::new());
            for word in rest {
                if let Some((k, v)) = word.split_once('=') {
                    kw.push((k.to_string(), Opt::Str(v.to_string())));
                } else if let Some(k) = word.strip_prefix('-') {
                    kw.push((k.to_string(), Opt::Flag));
                } else {
                    pos.push(word.to_string());
                }
            }
            d.command(cmd, pos, kw).map_err(|e| match e {
                Fail::Error(m) => Fail::Error(format!("{DSL} line {}: {m}", n + 1)),
                r => r,
            })?;
        }
        Ok(d)
    }

    fn platform(&self, name: &str) -> Result<usize, Fail> {
        self.platforms
            .iter()
            .position(|p| p.name == name)
            .ok_or_else(|| Fail::Report(format!("Unknown platform \"{name}\"")))
    }

    fn command(&mut self, cmd: &str, pos: Vec<String>, kw: Vec<(String, Opt)>) -> Result<(), Fail> {
        // the reference's parameter names: an option of the same name is an error, as is a wrong count
        let params: &[&str] = match cmd {
            "platform" => &["name", "stylizedName", "macroName"],
            "variant" => &["platform", "name", "macroName"],
            "version" => &["platform", "version"],
            "set" => &["name", "version", "uversion"],
            _ => return Err(Fail::error(format!("unknown command \"{cmd}\""))),
        };
        if pos.len() != params.len() {
            return Err(Fail::error(format!(
                "{cmd} takes {} arguments, {} given",
                params.len(),
                pos.len()
            )));
        }
        if let Some((k, _)) = kw.iter().find(|(k, _)| params.contains(&k.as_str()) || cmd == "set") {
            return Err(Fail::error(format!("{cmd}: unexpected option \"{k}\"")));
        }
        match cmd {
            "platform" => {
                let find = |key: &str| kw.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v);
                let ios_implicit_min = match find("ios_implicit_min") {
                    None => None,
                    Some(Opt::Str(s)) => Some(Version::parse(s)?),
                    Some(Opt::Flag) => return Err(Fail::error("ios_implicit_min needs a value")),
                };
                let p = Platform {
                    name: pos[0].clone(),
                    stylized: pos[1].clone(),
                    macro_name: pos[2].clone(),
                    cmd_aliases: Platform::list(find("cmd_aliases"), "cmd_aliases")?,
                    availability_aliases: Platform::list(find("availability_aliases"), "availability_aliases")?,
                    ios_implicit_min,
                    opts: kw,
                    variants: vec![],
                    versions: vec![],
                };
                match self.platforms.iter().position(|q| q.name == p.name) {
                    Some(i) => self.platforms[i] = p,
                    None => self.platforms.push(p),
                }
            }
            "variant" => {
                let i = self.platform(&pos[0])?;
                self.platforms[i].variants.push(Variant {
                    stylized: pos[1].clone(),
                    macro_name: pos[2].clone(),
                });
            }
            "version" => {
                let i = self.platform(&pos[0])?;
                let v = Version::parse(&pos[1])?;
                let p = &mut self.platforms[i];
                if p.versions.last().is_some_and(|last| !last.before(&v)) {
                    return Err(Fail::Report(format!(
                        "Out of order version {} for platform {}",
                        v.text, p.name
                    )));
                }
                p.versions.push(v);
            }
            _ => {
                let version = Version::parse(&pos[1])?;
                let mut entries = Vec::new();
                for p in &self.platforms {
                    let v = p
                        .versions
                        .last()
                        .ok_or_else(|| Fail::error(format!("set {}: platform {} has no version", pos[0], p.name)))?;
                    entries.push((p.name.clone(), v.clone()));
                }
                self.sets.push(Set {
                    name: pos[0].clone(),
                    version,
                    entries,
                });
            }
        }
        Ok(())
    }

    /// Platforms and variants: the count of the `_GET_MACRO_` arguments.
    fn targets(&self) -> usize {
        self.platforms.iter().map(|p| 1 + p.variants.len()).sum()
    }

    /// A template with its directives replaced.
    pub fn preprocess(&self, template: &str) -> Result<String, Fail> {
        let mut out = String::with_capacity(template.len() * 4);
        for line in py_lines(template) {
            match directive(line.trim_end_matches('\n')) {
                Some((name, args)) => out.push_str(&self.expand(&name, &args)?),
                None => out.push_str(&line),
            }
        }
        Ok(out)
    }

    fn expand(&self, name: &str, args: &str) -> Result<String, Fail> {
        let (pos, kw) = split_args(args);
        let none = |out: String| -> Result<String, Fail> {
            if !pos.is_empty() || !kw.is_empty() {
                return Err(Fail::error(format!("{name} takes no arguments")));
            }
            Ok(out)
        };
        let count = |n: usize| -> Result<(), Fail> {
            if pos.len() != n {
                return Err(Fail::error(format!("{name} takes {n} arguments, {} given", pos.len())));
            }
            Ok(())
        };
        let get = |key: &str| kw.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        match name {
            "AVAILABILITY_DEFINES" => none(self.availability_defines()),
            "AVAILABILITY_MIN_MAX_DEFINES" => none(self.min_max_defines()?),
            "AVAILABILITY_PLATFORM_DEFINES" => none(self.platform_defines()),
            "AVAILABILITY_VERSION_DEFINES" => none(self.version_defines()),
            "DYLD_HEADER_VERSIONS" => none(self.dyld_header_versions()),
            "VERSION_MAP" => none(self.version_map()),
            "ALIAS_VERSION_MACROS" => {
                count(3)?;
                let min = get("minVersion").map(py_int_literal).transpose()?;
                let max = get("maxVersion").map(py_int_literal).transpose()?;
                self.alias_version_macros(&pos[0], &pos[1], &pos[2], min, max)
            }
            "AVAILABILITY_MACRO_IMPL" => {
                count(2)?;
                Ok(self.macro_impl(&pos[0], &pos[1], get("args")))
            }
            "AVAILABILITY_MACRO_INTERFACE" => {
                count(2)?;
                let n = get("argCount").map(py_int).transpose()?.unwrap_or(0);
                Ok(self.macro_interface(&pos[0], &pos[1], n, get("scoped_availablity") == Some("TRUE")))
            }
            _ => Err(Fail::error(format!("unknown directive \"{name}\""))),
        }
    }

    /// `__API_TO_BE_DEPRECATED_X 100000` for each platform (its `availability_deprecation_define_name`) and variant,
    /// unless already defined; a blank line after each platform.
    fn availability_defines(&self) -> String {
        let mut s = String::new();
        for p in &self.platforms {
            bleach_open(&mut s, p);
            let names = std::iter::once(p.named("availability_deprecation_define_name"))
                .chain(p.variants.iter().map(|v| v.macro_name.clone()));
            for x in names {
                s +=
                    &format!("#ifndef __API_TO_BE_DEPRECATED_{x}\n#define __API_TO_BE_DEPRECATED_{x} 100000\n#endif\n");
            }
            bleach_close(&mut s, p);
            s.push('\n');
        }
        s
    }

    /// `__M_VERSION_MIN_REQUIRED` and `__M_VERSION_MAX_ALLOWED` (M: `min_max_define_name`) for each platform from
    /// `__is_target_os`, with legacy environment defines when the platform supports them; the latest version is the
    /// maximum.
    fn min_max_defines(&self) -> Result<String, Fail> {
        let mut s = String::new();
        for p in &self.platforms {
            let last = p
                .versions
                .last()
                .ok_or_else(|| Fail::error(format!("platform {} has no version", p.name)))?;
            let mm = p.named("min_max_define_name");
            let max = format!("__{}_{}", p.version_name(), last.name());
            let compat = |indent: &str| match &p.ios_implicit_min {
                Some(v) => format!(
                    "{indent}/* for compatibility with existing code.  New code should use platform specific \
                     checks */\n{indent}#define __IPHONE_OS_VERSION_MIN_REQUIRED __IPHONE_{}\n",
                    v.name()
                ),
                None => String::new(),
            };
            bleach_open(&mut s, p);
            s += &format!("#ifndef __{mm}_VERSION_MIN_REQUIRED\n");
            s += "    #if defined(__has_builtin)\n";
            s += "        #if __has_builtin(__is_target_os)\n";
            s += &format!("            #if __is_target_os({})\n", p.name);
            s += &format!(
                "                #define __{mm}_VERSION_MIN_REQUIRED __ENVIRONMENT_OS_VERSION_MIN_REQUIRED__\n"
            );
            s += &format!("                #define __{mm}_VERSION_MAX_ALLOWED {max}\n");
            s += &compat("                ");
            s += "            #endif\n";
            if p.flag("supports_legacy_environment_defines") {
                s += &format!("        #elif  __ENVIRONMENT_{mm}_VERSION_MIN_REQUIRED__ \n");
                s += &format!(
                    "            #define __{mm}_VERSION_MIN_REQUIRED __ENVIRONMENT_{mm}_VERSION_MIN_REQUIRED__\n"
                );
                s += &format!("            #define __{mm}_VERSION_MAX_ALLOWED {max}\n");
                s += &compat("            ");
            }
            s += "        #endif /* __has_builtin(__is_target_os) */\n";
            s += "    #endif /* defined(__has_builtin) */\n";
            s += &format!("#endif /* __{mm}_VERSION_MIN_REQUIRED */\n");
            bleach_close(&mut s, p);
            s.push('\n');
        }
        Ok(s)
    }

    /// `__API_{AVAILABLE,DEPRECATED,OBSOLETED,UNAVAILABLE}_PLATFORM_N` for each platform under its name and its
    /// `availability_aliases`, and for each variant.
    fn platform_defines(&self) -> String {
        let four = |n: &str, t: &str| {
            format!(
                "   #define __API_AVAILABLE_PLATFORM_{n}(x) {t},introduced=x\n   \
                 #define __API_DEPRECATED_PLATFORM_{n}(x,y) {t},introduced=x,deprecated=y\n   \
                 #define __API_OBSOLETED_PLATFORM_{n}(x,y,z) {t},introduced=x,deprecated=y,obsoleted=z\n   \
                 #define __API_UNAVAILABLE_PLATFORM_{n} {t},unavailable\n"
            )
        };
        let mut s = String::from(
            "#if defined(__has_feature) && defined(__has_attribute)\n #if __has_attribute(availability)\n",
        );
        for p in &self.platforms {
            bleach_open(&mut s, p);
            for n in std::iter::once(&p.name).chain(&p.availability_aliases) {
                s += &four(n, &p.name);
            }
            for v in &p.variants {
                s += &four(&v.stylized, &v.stylized);
            }
            bleach_close(&mut s, p);
        }
        s += " #endif /* __has_attribute(availability) */\n";
        s += "#endif /* defined(__has_feature) && defined(__has_attribute) */\n";
        s
    }

    /// `__V_X_Y` (V: `version_define_name`) for each version, then the `__V__NA` note and a blank line.
    fn version_defines(&self) -> String {
        let mut s = String::new();
        for p in &self.platforms {
            let vd = p.version_name();
            for v in &p.versions {
                s += &format!(
                    "#define {:<48}{:>6}\n",
                    format!("__{vd}_{}", v.name()),
                    v.decimal(p.short())
                );
            }
            s += &format!(
                "/* __{vd}__NA is not defined to a value but is used as a token by macros to indicate that the API is \
                 unavailable */\n\n"
            );
        }
        s
    }

    /// NEW_X_Y defined as OLD_X_Y for each version of PLATFORM whose dyld number is at least `min` and below `max`.
    fn alias_version_macros(
        &self,
        platform: &str,
        new: &str,
        old: &str,
        min: Option<i128>,
        max: Option<i128>,
    ) -> Result<String, Fail> {
        let p = self
            .platforms
            .iter()
            .find(|p| p.name == platform)
            .ok_or_else(|| Fail::error(format!("no platform \"{platform}\"")))?;
        let mut s = String::new();
        for v in &p.versions {
            let x = v.hex_value() as i128;
            if min.is_some_and(|m| x < m) || max.is_some_and(|m| x >= m) {
                continue;
            }
            s += &format!("#define {:<48} {old}{}\n", format!("{new}{}", v.name()), v.name());
        }
        Ok(s)
    }

    /// dyld's version numbers (`DYLD_D_VERSION_X_Y`, D: `dyld_version_define_name`), the version sets
    /// (`dyld_SET_os_versions`) and the platform versions (`dyld_platform_version_STYLIZED_X_Y`, with PLATFORM_P,
    /// P: `platform_define_name`); a blank line after each platform and each set.
    fn dyld_header_versions(&self) -> String {
        let mut s = String::new();
        for p in &self.platforms {
            let d = p.named("dyld_version_define_name");
            for v in &p.versions {
                s += &format!("#define {:<48}{}\n", format!("DYLD_{d}_VERSION_{}", v.name()), v.hex());
            }
            s.push('\n');
        }
        for set in &self.sets {
            let listed: Vec<String> = set.sorted().iter().map(|(p, v)| format!("{p} {}", v.text)).collect();
            s += &format!("// dyld_{}_os_versions => {}\n", set.name, listed.join(" / "));
            s += &format!(
                "#define {:<48}({{ (dyld_build_version_t){{0xffffffff, {}}}; }})\n\n",
                format!("dyld_{}_os_versions", set.name),
                set.version.hex()
            );
        }
        for p in &self.platforms {
            let (d, pd) = (p.named("dyld_version_define_name"), p.named("platform_define_name"));
            for v in &p.versions {
                s += &format!(
                    "#define {:<48}({{ (dyld_build_version_t){{PLATFORM_{pd}, DYLD_{d}_VERSION_{}}}; }})\n",
                    format!("dyld_platform_version_{}_{}", p.stylized, v.name()),
                    v.name()
                );
            }
            s.push('\n');
        }
        s
    }

    /// dyld's C++ table of the version sets.
    fn version_map(&self) -> String {
        let fields: Vec<String> = self
            .platforms
            .iter()
            .map(|p| format!("    uint32_t {} = 0;", p.name))
            .collect();
        let entries: Vec<String> = self
            .sets
            .iter()
            .map(|set| {
                let e: Vec<String> = set
                    .sorted()
                    .iter()
                    .map(|(p, v)| format!(".{p} = {}", v.hex()))
                    .collect();
                format!("\t{{ .set = {}, {} }}", set.version.hex(), e.join(", "))
            })
            .collect();
        format!(
            "\n#include <set>\n#include <array>\nnamespace dyld3 {{\n\
             struct __attribute__((visibility(\"hidden\"))) VersionSetEntry {{\n    uint32_t set = 0;\n{}\n    \
             bool operator<(const uint32_t& other) const {{\n        return set < other;\n    }}\n}};\n\n\
             static const std::array<VersionSetEntry, {}> sVersionMap = {{{{\n{}\n}}}};\n}};\n",
            fields.join("\n"),
            self.sets.len(),
            entries.join(",\n")
        )
    }

    /// NAME0 .. NAME(n-1) (n: platforms and variants), NAMEi applying IMPL to each of its i+1 arguments (after the
    /// argument A when given), and the macro that picks one by the argument count.
    fn macro_impl(&self, name: &str, imp: &str, extra: Option<&str>) -> String {
        let n = self.targets();
        let lead = extra.map(|a| format!("{a},")).unwrap_or_default();
        let mut s = String::new();
        for i in 0..n {
            let params: Vec<String> = (0..=i).map(|j| format!("arg{j}")).collect();
            let calls: Vec<String> = (0..=i).map(|j| format!("{imp}({lead}arg{j})")).collect();
            s += &format!(
                "    #define {name}{i}({lead}{}) {}\n",
                params.join(","),
                calls.join(" ")
            );
        }
        let picks: Vec<String> = (0..n + usize::from(extra.is_some())).map(|k| format!("_{k}")).collect();
        s += &format!(
            "    #define {name}_GET_MACRO_{GET_MACRO}({},NAME,...) NAME\n",
            picks.join(",")
        );
        s
    }

    /// NAME(...) calling MACRO's picker with MACRO(n-1) .. MACRO0 and 1 + argCount zeros; scoped: NAME_BEGIN with a
    /// `clang attribute push` and NAME_END.
    fn macro_interface(&self, name: &str, mac: &str, arg_count: i64, scoped: bool) -> String {
        let names: Vec<String> = (0..self.targets()).rev().map(|i| format!("{mac}{i}")).collect();
        let zeros = format!("0{}", ",0".repeat(arg_count.max(0) as usize));
        let call = format!(
            "{mac}_GET_MACRO_{GET_MACRO}(__VA_ARGS__,{},{zeros})(__VA_ARGS__)",
            names.join(",")
        );
        if scoped {
            format!(
                "    #define {name}_BEGIN(...) _Pragma(\"clang attribute push\") {call}\n    #define {name}_END \
                 _Pragma(\"clang attribute pop\")\n"
            )
        } else {
            format!("    #define {name}(...) {call}\n")
        }
    }

    /// `--NAME`: the platform's versions as written, on one line.
    pub fn versions(&self, platform: &str) -> Option<String> {
        let p = self.platforms.iter().find(|p| p.name == platform)?;
        let v: Vec<&str> = p.versions.iter().map(|v| v.text.as_str()).collect();
        Some(format!("{}\n", v.join(" ")))
    }

    /// `--sets`: the version sets as YAML.
    pub fn sets_yaml(&self) -> String {
        let mut s = String::from("---\n");
        for set in &self.sets {
            s += &format!("{}:\n", set.name);
            for (p, v) in set.sorted() {
                s += &format!(" {p}: \"{}\"\n", v.text);
            }
        }
        s
    }
}

fn bleach_open(s: &mut String, p: &Platform) {
    if p.bleached() {
        s.push_str("#ifndef __APPLE_BLEACH_SDK__\n");
    }
}

fn bleach_close(s: &mut String, p: &Platform) {
    if p.bleached() {
        s.push_str("#endif /* __APPLE_BLEACH_SDK__ */\n");
    }
}

/// A directive line's name and argument text: `//`, white space, `@@NAME(ARGS)@@` (the longest NAME that leaves a
/// match, then the longest ARGS), anything after.
pub fn directive(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("//")?;
    let body = rest.trim_start_matches(py_space);
    if body.len() == rest.len() {
        return None;
    }
    let body = body.strip_prefix("@@")?;
    let open: Vec<usize> = body.match_indices('(').map(|(i, _)| i).collect();
    for &p in open.iter().rev() {
        if let Some(q) = body[p + 1..].rfind(")@@") {
            return Some((body[..p].to_string(), body[p + 1..p + 1 + q].to_string()));
        }
    }
    None
}

/// A directive's arguments: split at `,` as they are; `KEY=VALUE` (at the first `=`) an option.
fn split_args(args: &str) -> (Vec<String>, Vec<(String, String)>) {
    let (mut pos, mut kw) = (Vec::new(), Vec::new());
    if args.is_empty() {
        return (pos, kw);
    }
    for a in args.split(',') {
        match a.split_once('=') {
            Some((k, v)) => kw.push((k.to_string(), v.to_string())),
            None => pos.push(a.to_string()),
        }
    }
    (pos, kw)
}

/// Python's `int(s)` for a decimal: white space around, a sign, `_` between digits.
pub fn py_int(s: &str) -> Result<i64, Fail> {
    let bad = || Fail::error(format!("not an integer: \"{s}\""));
    let t = s.trim_matches(py_space);
    let (neg, digits) = match t.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let n = digits_value(digits, 10).ok_or_else(bad)?;
    let n = i64::try_from(n).map_err(|_| bad())?;
    Ok(if neg { -n } else { n })
}

/// An integer as Python source writes it (what `ast.literal_eval` of `minVersion`/`maxVersion` accepts that is an
/// integer): white space before, unary `-`/`+`, `0x`/`0o`/`0b` or decimal, `_` between digits, `True`/`False`.
pub fn py_int_literal(s: &str) -> Result<i128, Fail> {
    let bad = || Fail::error(format!("not an integer: \"{s}\""));
    if !s.is_ascii() {
        return Err(bad());
    }
    let mut t = s.trim_matches(py_space);
    let mut neg = false;
    while let Some(c) = t.chars().next().filter(|c| *c == '-' || *c == '+') {
        neg ^= c == '-';
        t = t[1..].trim_start_matches(py_space);
    }
    let n: i128 = match t {
        "True" => 1,
        "False" => 0,
        _ => {
            let lower = t.get(..2).map(str::to_ascii_lowercase);
            let (radix, digits) = match lower.as_deref() {
                Some("0x") => (16, &t[2..]),
                Some("0o") => (8, &t[2..]),
                Some("0b") => (2, &t[2..]),
                _ => (10, t),
            };
            let digits = if radix != 10 {
                digits.strip_prefix('_').unwrap_or(digits)
            } else {
                digits
            };
            // decimal: no leading zeros but for 0 itself
            if radix == 10
                && digits.len() > 1
                && digits.starts_with('0')
                && digits.bytes().any(|b| b != b'0' && b != b'_')
            {
                return Err(bad());
            }
            i128::try_from(digits_value(digits, radix).ok_or_else(bad)?).map_err(|_| bad())?
        }
    };
    Ok(if neg { -n } else { n })
}

/// The value of a decimal digit of any script (Unicode's Nd: runs of ten, 0 to 9, one after another).
fn digit_value(c: char) -> Option<u32> {
    static ND: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let nd = ND.get_or_init(|| regex::Regex::new(r"^\d$").unwrap());
    let is = |c: char| nd.is_match(c.encode_utf8(&mut [0; 4]));
    if c.is_ascii_digit() {
        return c.to_digit(10);
    }
    if !is(c) {
        return None;
    }
    let mut run = 0;
    let mut p = c as u32;
    while let Some(q) = p.checked_sub(1).and_then(char::from_u32).filter(|q| is(*q)) {
        run += 1;
        p = q as u32;
    }
    Some(run % 10)
}

/// A decimal number of digits of any script.
fn decimal_value(d: &str) -> Option<u64> {
    d.chars()
        .try_fold(0u64, |n, c| n.checked_mul(10)?.checked_add(digit_value(c)? as u64))
}

/// Digits in a radix with single `_` between them.
fn digits_value(d: &str, radix: u32) -> Option<u128> {
    if d.is_empty() || d.starts_with('_') || d.ends_with('_') || d.contains("__") {
        return None;
    }
    let mut n: u128 = 0;
    for c in d.chars().filter(|c| *c != '_') {
        let v = if radix == 10 { digit_value(c) } else { c.to_digit(radix) };
        n = n.checked_mul(radix as u128)?.checked_add(v? as u128)?;
    }
    Some(n)
}

/// The templates the project makes (its CMakeLists.txt's TEMPLATE_SOURCES).
pub const TEMPLATES: [&str; 11] = [
    "Availability.h",
    "AvailabilityInternal.h",
    "AvailabilityInternalLegacy.h",
    "AvailabilityInternalPrivate.h",
    "AvailabilityMacros.h",
    "AvailabilityProhibitedInternal.h",
    "AvailabilityVersions.h",
    "VersionMap.h",
    "for_dyld_priv.inc",
    "dyld_version_defines.h",
    "os_availability.h",
];

/// Where `install` puts the headers in DSTROOT (made header, path), for a macOS root with kernel headers: what the
/// project's CMakeLists.txt installs when DRIVERKIT, CONFIG_KERNELKIT and SYSTEM_PREFIX are not set.
pub const INSTALLED: [(&str, &str); 11] = [
    ("Availability.h", "usr/include/Availability.h"),
    ("AvailabilityInternal.h", "usr/include/AvailabilityInternal.h"),
    (
        "AvailabilityInternalLegacy.h",
        "usr/include/AvailabilityInternalLegacy.h",
    ),
    ("AvailabilityMacros.h", "usr/include/AvailabilityMacros.h"),
    ("AvailabilityVersions.h", "usr/include/AvailabilityVersions.h"),
    ("os_availability.h", "usr/include/os/availability.h"),
    (
        "AvailabilityInternalPrivate.h",
        "usr/local/include/AvailabilityInternalPrivate.h",
    ),
    (
        "AvailabilityProhibitedInternal.h",
        "usr/local/include/AvailabilityProhibitedInternal.h",
    ),
    ("VersionMap.h", "usr/local/include/dyld/VersionMap.h"),
    ("for_dyld_priv.inc", "usr/local/include/dyld/for_dyld_priv.inc"),
    (
        "dyld_version_defines.h",
        "usr/local/include/mach-o/dyld_version_defines.h",
    ),
];

/// Kernel.framework's links to the installed headers (link, target), as the project makes them.
pub const KERNEL_LINKS: [(&str, &str); 8] = [
    (
        "PrivateHeaders/AvailabilityInternalPrivate.h",
        "../../../../../../../usr/local/include/AvailabilityInternalPrivate.h",
    ),
    (
        "PrivateHeaders/AvailabilityProhibitedInternal.h",
        "../../../../../../../usr/local/include/AvailabilityProhibitedInternal.h",
    ),
    (
        "Headers/os/availability.h",
        "../../../../../../../../usr/include/os/availability.h",
    ),
    (
        "Headers/Availability.h",
        "../../../../../../../usr/include/Availability.h",
    ),
    (
        "Headers/AvailabilityInternal.h",
        "../../../../../../../usr/include/AvailabilityInternal.h",
    ),
    (
        "Headers/AvailabilityInternalLegacy.h",
        "../../../../../../../usr/include/AvailabilityInternalLegacy.h",
    ),
    (
        "Headers/AvailabilityMacros.h",
        "../../../../../../../usr/include/AvailabilityMacros.h",
    ),
    (
        "Headers/AvailabilityVersions.h",
        "../../../../../../../usr/include/AvailabilityVersions.h",
    ),
];

/// The script's place in DSTROOT.
pub const SCRIPT: &str = "usr/local/libexec/availability.pl";

/// `make -C AvailabilityVersions install OBJROOT=obj DSTROOT=dst` without Python, CMake or Ninja: the templates of
/// `src` made into `obj` with `src`/availability.dsl, the headers installed into `dst` (mode 644) with the
/// Kernel.framework links and the `AppleInternal` directory; [`SCRIPT`] is `program` (this one: a link to it) with
/// the data beside it ([`link_script`]) where the project installed its script with the data built in. Directories
/// are made as the project's install makes them: with the process's umask, but for `AppleInternal` (755).
pub fn install(src: &Path, obj: &Path, dst: &Path, program: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let at = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let dsl_path = src.join(DSL);
    let text = fs::read_to_string(&dsl_path).map_err(|e| at(&dsl_path, e))?;
    let dsl = Dsl::parse(&text).map_err(|f| match f {
        Fail::Report(m) | Fail::Error(m) => format!("{}: {m}", dsl_path.display()),
    })?;
    fs::create_dir_all(obj).map_err(|e| at(obj, e))?;
    for t in TEMPLATES {
        preprocess_file(&dsl, &src.join("templates").join(t), &obj.join(t)).map_err(|f| match f {
            Fail::Report(m) | Fail::Error(m) => format!("{t}: {m}"),
        })?;
    }
    // the one directory the project installs itself, so with its own mode
    let internal = dst.join("AppleInternal");
    fs::create_dir_all(&internal).map_err(|e| at(&internal, e))?;
    fs::set_permissions(&internal, fs::Permissions::from_mode(0o755)).map_err(|e| at(&internal, e))?;
    for (made, to) in INSTALLED {
        let to = dst.join(to);
        fs::create_dir_all(to.parent().unwrap_or(dst)).map_err(|e| at(&to, e))?;
        let _ = fs::remove_file(&to);
        fs::copy(obj.join(made), &to).map_err(|e| at(&to, e))?;
        fs::set_permissions(&to, fs::Permissions::from_mode(0o644)).map_err(|e| at(&to, e))?;
    }
    let kernel = dst.join("System/Library/Frameworks/Kernel.framework/Versions/A");
    for (link, target) in KERNEL_LINKS {
        let link = kernel.join(link);
        fs::create_dir_all(link.parent().unwrap_or(&kernel)).map_err(|e| at(&link, e))?;
        if fs::symlink_metadata(&link).is_ok() {
            fs::remove_file(&link).map_err(|e| at(&link, e))?;
        }
        std::os::unix::fs::symlink(target, &link).map_err(|e| at(&link, e))?;
    }
    link_script(&dst.join(SCRIPT), program, &text)
}

/// `availability.pl` at `script`: a link to `program` and the data (`text`, mode 644) beside it, whatever was there
/// before.
pub fn link_script(script: &Path, program: &Path, text: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let at = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let dir = script.parent().ok_or("no directory for availability.pl")?;
    fs::create_dir_all(dir).map_err(|e| at(dir, e))?;
    if fs::symlink_metadata(script).is_ok() {
        fs::remove_file(script).map_err(|e| at(script, e))?;
    }
    std::os::unix::fs::symlink(program, script).map_err(|e| at(script, e))?;
    let data = dir.join(DSL);
    let _ = fs::remove_file(&data);
    fs::write(&data, text).map_err(|e| at(&data, e))?;
    fs::set_permissions(&data, fs::Permissions::from_mode(0o644)).map_err(|e| at(&data, e))
}

/// `availability.pl` (or `availability`) ARGS, with the data beside the program's link (`dir`/availability.dsl):
/// `--PLATFORM` (a platform's name or one of its `cmd_aliases`), `--sets`, `--preprocess TEMPLATE OUT`, and
/// `--av_version V` (accepted, not used: the reference embeds it in its own copy). Options are matched as argparse
/// does (a unique prefix will do); the actions exclude each other; none prints the usage, exit status 2.
pub fn main(prog: &str, dir: &Path, args: &[String]) -> ExitCode {
    let file = dir.join(DSL);
    let text = match fs::read(&file).map(String::from_utf8) {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return error(&format!("{}: {e}", file.display())),
        Err(e) => return error(&format!("{}: {e}", file.display())),
    };
    let dsl = match Dsl::parse(&text) {
        Ok(d) => d,
        Err(f) => return failed(f),
    };
    // the reference makes its options from the data first: one named twice fails whatever was asked
    let opts = options(&dsl);
    if let Some((o, _)) = opts
        .iter()
        .enumerate()
        .find_map(|(i, o)| opts[..i].iter().find(|p| p.0 == o.0))
    {
        return error(&format!("option {o} named twice"));
    }
    let action = match parse_args(&dsl, args) {
        Ok(a) => a,
        Err(Usage::Help) => {
            print!("{}", help(prog, &dsl));
            return ExitCode::SUCCESS;
        }
        Err(Usage::Error(m)) => {
            eprintln!("{}{prog}: error: {m}", usage(prog, &dsl));
            return ExitCode::from(2);
        }
    };
    match action {
        None => {
            print!("{}", help(prog, &dsl));
            ExitCode::from(2)
        }
        Some(Action::Platform(p)) => {
            print!("{}", dsl.versions(&p).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Some(Action::Sets) => {
            print!("{}", dsl.sets_yaml());
            ExitCode::SUCCESS
        }
        Some(Action::Preprocess(input, output)) => match preprocess_file(&dsl, Path::new(&input), Path::new(&output)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(f) => failed(f),
        },
    }
}

/// TEMPLATE made into OUT (nothing written when it fails).
pub fn preprocess_file(dsl: &Dsl, input: &Path, output: &Path) -> Result<(), Fail> {
    let bytes = fs::read(input).map_err(|e| Fail::error(format!("{}: {e}", input.display())))?;
    let text = String::from_utf8(bytes).map_err(|e| Fail::error(format!("{}: {e}", input.display())))?;
    let out = dsl.preprocess(&text)?;
    fs::write(output, out).map_err(|e| Fail::error(format!("{}: {e}", output.display())))
}

fn failed(f: Fail) -> ExitCode {
    match f {
        Fail::Report(m) => {
            println!("{m}");
            ExitCode::from(255)
        }
        Fail::Error(m) => error(&m),
    }
}

fn error(m: &str) -> ExitCode {
    eprintln!("availability: {m}");
    ExitCode::FAILURE
}

#[derive(Debug, PartialEq)]
enum Action {
    Platform(String),
    Sets,
    Preprocess(String, String),
}

#[derive(Debug, PartialEq)]
enum Usage {
    Help,
    Error(String),
}

/// The long options: (option, what it does); a platform's aliases do what the platform does.
fn options(dsl: &Dsl) -> Vec<(String, Option<Action>)> {
    let mut o = vec![("--help".to_string(), None)];
    for p in &dsl.platforms {
        o.push((format!("--{}", p.name), Some(Action::Platform(p.name.clone()))));
        for a in &p.cmd_aliases {
            o.push((format!("--{a}"), Some(Action::Platform(p.name.clone()))));
        }
    }
    o.push(("--sets".into(), Some(Action::Sets)));
    o.push(("--av_version".into(), None));
    o.push((
        "--preprocess".into(),
        Some(Action::Preprocess(String::new(), String::new())),
    ));
    o
}

fn parse_args(dsl: &Dsl, args: &[String]) -> Result<Option<Action>, Usage> {
    let opts = options(dsl);
    let mut action: Option<(String, Action)> = None;
    let mut extra = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a == "-h" {
            return Err(Usage::Help);
        }
        if !a.starts_with("--") || a == "--" {
            extra.push(a.clone());
            continue;
        }
        let (word, value) = match a.split_once('=') {
            Some((w, v)) => (w, Some(v.to_string())),
            None => (a.as_str(), None),
        };
        let found: Vec<&(String, Option<Action>)> = match opts.iter().find(|(o, _)| o == word) {
            Some(o) => vec![o],
            None => opts.iter().filter(|(o, _)| o.starts_with(word)).collect(),
        };
        let (name, act) = match found.as_slice() {
            [one] => (one.0.clone(), &one.1),
            [] => {
                extra.push(a.clone());
                continue;
            }
            many => {
                let names: Vec<&str> = many.iter().map(|(o, _)| o.as_str()).collect();
                return Err(Usage::Error(format!(
                    "ambiguous option: {word} could match {}",
                    names.join(", ")
                )));
            }
        };
        let take = |n: usize, i: &mut usize| -> Result<Vec<String>, Usage> {
            let mut v: Vec<String> = value.iter().cloned().collect();
            while v.len() < n && *i < args.len() && !args[*i].starts_with('-') {
                v.push(args[*i].clone());
                *i += 1;
            }
            if v.len() != n {
                let what = if n == 1 {
                    "1 argument".to_string()
                } else {
                    format!("{n} arguments")
                };
                return Err(Usage::Error(format!("argument {name}: expected {what}")));
            }
            Ok(v)
        };
        let this = match (name.as_str(), act) {
            ("--help", _) => return Err(Usage::Help),
            ("--av_version", _) => {
                take(1, &mut i)?;
                continue;
            }
            ("--preprocess", _) => {
                let v = take(2, &mut i)?;
                Action::Preprocess(v[0].clone(), v[1].clone())
            }
            (_, Some(Action::Platform(p))) => {
                if let Some(v) = value {
                    return Err(Usage::Error(format!(
                        "argument {name}: ignored explicit argument '{v}'"
                    )));
                }
                Action::Platform(p.clone())
            }
            _ => {
                if let Some(v) = value {
                    return Err(Usage::Error(format!(
                        "argument {name}: ignored explicit argument '{v}'"
                    )));
                }
                Action::Sets
            }
        };
        match &action {
            Some((first, _)) if *first != name => {
                return Err(Usage::Error(format!(
                    "argument {name}: not allowed with argument {first}"
                )));
            }
            _ => action = Some((name, this)),
        }
    }
    if !extra.is_empty() {
        return Err(Usage::Error(format!("unrecognized arguments: {}", extra.join(" "))));
    }
    Ok(action.map(|(_, a)| a))
}

fn usage(prog: &str, dsl: &Dsl) -> String {
    let names: Vec<String> = options(dsl)
        .into_iter()
        .filter(|(o, a)| a.is_some() && o != "--preprocess")
        .map(|(o, _)| o)
        .collect();
    format!("usage: {prog} [-h] [{}] [--av_version AV_VERSION]\n", names.join(" | "))
}

fn help(prog: &str, dsl: &Dsl) -> String {
    let mut s = usage(prog, dsl);
    s += "\noptions:\n  -h, --help            show this help message and exit\n";
    for p in &dsl.platforms {
        s += &format!(
            "  {:<22}Prints all SDK versions defined for {}\n",
            format!("--{}", p.name),
            p.name
        );
        for a in &p.cmd_aliases {
            s += &format!("  {:<22}Alias for --{}\n", format!("--{a}"), p.name);
        }
    }
    s += "  --sets                Prints all YAML for all defined version sets\n";
    s += "  --av_version AV_VERSION\n                        Version string to embed in preprocessed headers\n";
    s
}

#[cfg(test)]
mod tests;
