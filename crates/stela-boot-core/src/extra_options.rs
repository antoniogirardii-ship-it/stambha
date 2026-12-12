//! Options a person adds by hand that every update keeps: `stela/options.txt`
//! on the USB's data partition (the FAT32 volume Windows mounts as a drive
//! letter, unlike the EFI partition), read at each start and added to the
//! chosen macOS line. `stambha update` writes `choices.cfg` from its record
//! and drops anything added there by hand; this file it never touches.
//!
//! The file's text is options as a line takes them, on one line or many;
//! `#` starts a comment to the end of its line. An option the chosen line
//! names already is left as the line has it, so the file cannot change what
//! setup wrote (`--storage`, `--ecid`). The merged line must parse as the
//! line itself does, or it is not used and the start goes on with the line
//! alone ([`merge`] refuses it): an option mistyped in the file never stops
//! macOS from starting. An Install macOS line takes nothing from the file.
use crate::options::System;
use alloc::{format, string::String, vec::Vec};

/// Where the file is, from the data partition's root.
pub const PATH: &str = "\\stela\\options.txt";
/// The longest file read.
pub const MAX_BYTES: usize = 16 << 10;

/// A chosen line with the file's options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub line: String,
    /// The options added, each with its values.
    pub added: Vec<String>,
    /// The options the line names already, left as the line has them.
    pub kept: Vec<String>,
}

/// The file's options, each with the values after it.
fn groups(text: &str) -> Result<Vec<Vec<&str>>, String> {
    let mut groups: Vec<Vec<&str>> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default();
        for word in line.split_ascii_whitespace() {
            if word.starts_with("--") {
                groups.push(alloc::vec![word]);
            } else if let Some(group) = groups.last_mut() {
                group.push(word);
            } else {
                return Err(format!("{word:?} comes before any option"));
            }
        }
    }
    Ok(groups)
}

/// `line` with `text`'s options added; `None` where the line takes none
/// (not a macOS start, or an install), `Err` where the result would not
/// parse, with the reason.
pub fn merge(line: &str, text: &str) -> Option<Result<Merged, String>> {
    let mut words = line.split_ascii_whitespace();
    if words.next() != Some("--system") || line.split_ascii_whitespace().any(|w| w == "--install") {
        return None;
    }
    let groups = match groups(text) {
        Ok(groups) => groups,
        Err(why) => return Some(Err(why)),
    };
    let named: Vec<&str> = line
        .split_ascii_whitespace()
        .filter(|w| w.starts_with("--"))
        .collect();
    let mut merged = String::from(line.trim_end());
    let (mut added, mut kept) = (Vec::new(), Vec::new());
    for group in groups {
        let joined = group.join(" ");
        if named.contains(&group[0]) {
            kept.push(joined);
            continue;
        }
        merged.push(' ');
        merged.push_str(&joined);
        added.push(joined);
    }
    if added.is_empty() {
        return Some(Ok(Merged {
            line: String::from(line),
            added,
            kept,
        }));
    }
    Some(
        System::parse(&merged)
            .and_then(|system| system.check())
            .map(|()| Merged {
                line: merged,
                added,
                kept,
            })
            .map_err(|error| format!("{}", error.message())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const MAC: &str = "--system --storage @disk --nor @disk --preboot @disk \
                       --ecid 0x2467cd3cfc50fcfb --external-disks --guest-network --input --guest-pes 8";

    #[test]
    fn the_files_options_follow_the_line() {
        let text = "# Antonio's PC\n--bluetooth-trace --host-core on\n--hle  # memmove, bzero\n";
        let merged = merge(MAC, text).unwrap().unwrap();
        assert_eq!(
            merged.line,
            format!("{MAC} --bluetooth-trace --host-core on --hle")
        );
        assert_eq!(
            merged.added,
            vec!["--bluetooth-trace", "--host-core on", "--hle"]
        );
        assert!(merged.kept.is_empty());
    }

    #[test]
    fn an_option_the_line_names_stays_the_lines() {
        let merged = merge(MAC, "--guest-pes 4 --hle").unwrap().unwrap();
        assert_eq!(merged.line, format!("{MAC} --hle"));
        assert_eq!(merged.kept, vec!["--guest-pes 4"]);
    }

    #[test]
    fn a_mistyped_option_leaves_the_line_alone() {
        let refused = merge(MAC, "--hle --host-core maybe").unwrap();
        assert!(refused.is_err(), "{refused:?}");
        assert!(merge(MAC, "on --hle").unwrap().is_err());
    }

    #[test]
    fn an_install_and_a_tool_take_nothing() {
        let install = "--system --storage @disk --install \\stela\\install\\payload.json";
        assert_eq!(merge(install, "--hle"), None);
        assert_eq!(merge("--host-check", "--hle"), None);
    }

    #[test]
    fn an_empty_file_changes_nothing() {
        let merged = merge(MAC, "# nothing yet\n\n").unwrap().unwrap();
        assert_eq!(merged.line, MAC);
        assert!(merged.added.is_empty());
    }

    #[test]
    fn the_keyboard_option_reaches_the_line() {
        let merged = merge(MAC, "--usb-forward 046d:c336").unwrap().unwrap();
        assert_eq!(
            System::parse(&merged.line).unwrap().usb_forward,
            vec![(0x046d, 0xc336)]
        );
    }
}
