//! Which call paths of a program read its bytes, hold its memory and use its processor:
//! `attribute.c`, built beside the measurement and preloaded into one more execution, and its
//! stacks named from the program's own symbols.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use crate::profile::Outcome;

const SOURCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/host_history/attribute.c"
);

/// How many functions of a call path are printed, and how many paths of each list.
const DEPTH: usize = 6;
const PATHS: usize = 10;

pub struct Attribution {
    symbols: Vec<(u64, String)>,
    library: PathBuf,
    program: PathBuf,
    into: PathBuf,
}

impl Attribution {
    /// Refuses a program that kept no symbols: there would be no name to print.
    pub fn of(program: &Path, scratch: &Path) -> Outcome<Self> {
        let symbols = symbols(program)?;
        let (library, into) = (scratch.join("attribute.so"), scratch.join("stacks"));
        std::fs::create_dir_all(&into).map_err(|e| format!("{}: {e}", into.display()))?;
        let built = Command::new("cc")
            .args(["-O2", "-shared", "-fPIC", "-o"])
            .arg(&library)
            .args([SOURCE, "-ldl", "-lpthread"])
            .output()
            .map_err(|e| format!("cc did not start: {e}"))?;
        if !built.status.success() {
            let said = String::from_utf8_lossy(&built.stderr);
            return Err(format!("attribute.c did not build: {said}"));
        }
        let program =
            std::fs::canonicalize(program).map_err(|e| format!("{}: {e}", program.display()))?;
        Ok(Self {
            symbols,
            library,
            program,
            into,
        })
    }

    pub fn watch(&self, command: &mut Command) {
        command
            .env("LD_PRELOAD", &self.library)
            .env("HOST_HISTORY_ATTRIBUTE", &self.into)
            .env("HOST_HISTORY_PROGRAM", &self.program);
    }

    /// Count reads and processor time from here on. The program looks once a second.
    pub fn restart(&self) -> Outcome<()> {
        let mark = self.into.join("reset");
        std::fs::write(&mark, "").map_err(|e| format!("{}: {e}", mark.display()))?;
        std::thread::sleep(LOOKS);
        Ok(())
    }

    /// Wait until what a running program did so far is written.
    pub fn settle(&self) {
        std::thread::sleep(LOOKS);
    }

    /// The three lists, each call path outermost first and the largest share at the top.
    pub fn report(&self) -> Outcome<String> {
        let mut shares: [BTreeMap<String, u64>; 3] = Default::default();
        let restarted = std::fs::metadata(self.into.join("reset")).and_then(|m| m.modified());
        let restarted = restarted.unwrap_or(SystemTime::UNIX_EPOCH);
        let mut processes = 0;
        for entry in std::fs::read_dir(&self.into).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let text = || std::fs::read_to_string(&path).map_err(|e| e.to_string());
            if name.bytes().all(|byte| byte.is_ascii_digit()) {
                processes += 1;
                for line in text()?.lines() {
                    let (kind, amount, frames) = parts(line)?;
                    let list = ["R", "H", "C"].iter().position(|known| *known == kind);
                    let list = list.ok_or_else(|| format!("no list is named {kind:?}"))?;
                    *shares[list].entry(self.path(&frames)).or_default() += amount;
                }
            } else if name.ends_with(".children") {
                for line in text()?.lines() {
                    let (_, pid, frames) = parts(line)?;
                    // A child's child wrote a file too, and its parent's count holds it.
                    let ended = self.into.join(format!("{pid}.child"));
                    let since = std::fs::metadata(&ended).and_then(|m| m.modified());
                    if since.is_ok_and(|ended| ended >= restarted) {
                        let read = std::fs::read_to_string(&ended).map_err(|e| e.to_string())?;
                        let read: u64 = read.trim().parse().unwrap_or(0);
                        let path = format!("{} [a child it started]", self.path(&frames));
                        *shares[0].entry(path).or_default() += read;
                    }
                }
            }
        }
        if processes == 0 {
            return Err("the program left no stacks: it ended before it loaded, or refuses a preloaded library".into());
        }
        let titles = [
            ("bytes read", "MB"),
            ("memory held at its largest", "MB"),
            ("processor time", "s"),
        ];
        let lists = titles.iter().zip(&shares);
        Ok(lists
            .map(|((title, unit), list)| table(title, unit, list))
            .collect())
    }

    fn path(&self, frames: &[u64]) -> String {
        let mut named: Vec<&str> = Vec::new();
        for frame in frames {
            // A frame is the instruction after the call, which may be another function's first.
            let after = self.symbols.partition_point(|(at, _)| at < frame);
            let Some((_, name)) = after.checked_sub(1).and_then(|at| self.symbols.get(at)) else {
                continue;
            };
            if !runtime(name) && named.last() != Some(&name.as_str()) {
                named.push(name);
            }
        }
        named.truncate(DEPTH);
        named.reverse();
        if named.is_empty() {
            return "(no function of the program's own)".into();
        }
        named.join(" > ")
    }
}

/// Above the second between two looks of a program at its marks.
const LOOKS: Duration = Duration::from_millis(1_500);

/// `KIND NUMBER FRAME...`, each frame in hexadecimal.
fn parts(line: &str) -> Outcome<(&str, u64, Vec<u64>)> {
    let mut words = line.split(' ');
    let kind = words.next().unwrap_or_default();
    let number = words.next().and_then(|number| number.parse().ok());
    let frames = words.map(|frame| u64::from_str_radix(frame, 16)).collect();
    match (number, frames) {
        (Some(number), Ok(frames)) => Ok((kind, number, frames)),
        _ => Err(format!("a stack could not be read: {line:?}")),
    }
}

fn table(title: &str, unit: &str, list: &BTreeMap<String, u64>) -> String {
    let whole = list.values().sum::<u64>();
    let mut ranked: Vec<_> = list.iter().collect();
    ranked.sort_by_key(|(_, amount)| std::cmp::Reverse(**amount));
    let mut text = format!("{title}: {:.2} {unit}\n", whole as f64 / 1e6);
    for (path, amount) in ranked.into_iter().take(PATHS) {
        let share = 100.0 * *amount as f64 / whole as f64;
        text += &format!(
            "  {share:5.1}%  {:9.2} {unit}  {path}\n",
            *amount as f64 / 1e6
        );
    }
    text
}

/// Crates, primitive types and derived code that say how something was done and never what for.
const RUNTIME: [&str; 18] = [
    "core",
    "std",
    "alloc",
    "hashbrown",
    "indexmap",
    "serde",
    "serde_core",
    "serde_json",
    "serde_saphyr",
    "deserialize",
    "deserialize_map",
    "sha2",
    "digest",
    "str",
    "u8",
    "__rust_try",
    "__rustc",
    "_start",
];

fn runtime(name: &str) -> bool {
    let words = name.split(['<', '&', '*', '[', '(', ' ']);
    let name = words
        .into_iter()
        .find(|word| !["", "mut", "dyn", "const"].contains(word));
    let crate_name = name.unwrap_or_default().split([':', ']']).next();
    crate_name.is_none_or(|name| RUNTIME.contains(&name))
}

/// A symbol without what its generics were filled with, the trait it implements, the closure
/// of it that ran, or its hash: `<a::B<C> as D>::e::<F>::{closure#0}` is `a::B::e`.
fn short(symbol: &str) -> String {
    let (mut kept, mut depth, mut before) = (String::new(), 0, ' ');
    for (at, c) in symbol.char_indices() {
        match c {
            // The first bracket encloses the type a method is of; any other, type arguments.
            '<' if at > 0 => depth += 1,
            '>' if depth > 0 && before != '-' => depth -= 1,
            _ if depth == 0 => kept.push(c),
            _ => {}
        }
        before = c;
    }
    if let Some((of, method)) = kept
        .strip_prefix('<')
        .and_then(|kept| kept.split_once(">::"))
    {
        kept = format!("{}::{method}", of.split(" as ").next().unwrap_or(of));
    }
    let parts = kept.split("::").filter(|part| {
        let hash = part.strip_prefix('h');
        let hash =
            hash.is_some_and(|hash| hash.len() == 16 && u64::from_str_radix(hash, 16).is_ok());
        !part.is_empty() && !part.starts_with('{') && !hash
    });
    parts.collect::<Vec<_>>().join("::")
}

/// The program's functions by where each starts.
fn symbols(program: &Path) -> Outcome<Vec<(u64, String)>> {
    let listed = Command::new("nm")
        .args(["-C", "-n", "--defined-only"])
        .arg(program)
        .output()
        .map_err(|e| format!("nm did not start: {e}"))?;
    let listed = String::from_utf8_lossy(&listed.stdout);
    let functions: Vec<(u64, String)> = listed
        .lines()
        .filter_map(|line| {
            let mut words = line.splitn(3, ' ');
            let at = u64::from_str_radix(words.next()?, 16).ok()?;
            let kind = words.next()?;
            let name = short(words.next()?);
            matches!(kind, "t" | "T" | "w" | "W").then_some((at, name))
        })
        .collect();
    if functions.is_empty() {
        return Err(format!(
            "{} kept no symbols, so no call path can be named\nACTION: build it again with \
             CARGO_PROFILE_RELEASE_STRIP=none",
            program.display()
        ));
    }
    Ok(functions)
}
