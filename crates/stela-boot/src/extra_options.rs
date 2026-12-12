//! `\stela\options.txt` on the USB's data partition, added to the chosen
//! macOS line at each start ([`stela_boot_core::extra_options`]).
use crate::output;
use alloc::{string::String, vec::Vec};
use stela_boot_core::extra_options::{MAX_BYTES, PATH, merge};
use uefi::{
    CString16, boot,
    fs::{FileSystem, PathBuf},
    proto::media::fs::SimpleFileSystem,
};

/// The file's text on `volume`, `None` where it has none.
fn text(volume: &mut FileSystem, place: &str) -> Option<String> {
    let path = CString16::try_from(PATH).map(PathBuf::from).ok()?;
    if !matches!(volume.try_exists(&path), Ok(true)) {
        return None;
    }
    match volume.read(&path) {
        Ok(bytes) if bytes.len() <= MAX_BYTES => match String::from_utf8(bytes) {
            Ok(text) => Some(text),
            Err(_) => {
                output::arguments(format_args!(
                    "OPTIONS FILE refused on {place}: it is not UTF-8 text\n"
                ));
                None
            }
        },
        Ok(bytes) => {
            output::arguments(format_args!(
                "OPTIONS FILE refused on {place}: {} bytes, more than {MAX_BYTES}\n",
                bytes.len()
            ));
            None
        }
        Err(_) => {
            output::arguments(format_args!("OPTIONS FILE unreadable on {place}\n"));
            None
        }
    }
}

/// The first volume's file: the boot volume, then the others.
fn find(boot_volume: &mut FileSystem) -> Option<(String, String)> {
    if let Some(found) = text(boot_volume, "the boot volume") {
        return Some((String::from("the boot volume"), found));
    }
    boot::find_handles::<SimpleFileSystem>()
        .ok()?
        .into_iter()
        .enumerate()
        .find_map(|(index, handle)| {
            // The boot volume itself is held already and refuses this open.
            let protocol = boot::open_protocol_exclusive::<SimpleFileSystem>(handle).ok()?;
            let place = alloc::format!("volume {index}");
            let found = text(&mut FileSystem::new(protocol), &place)?;
            Some((place, found))
        })
}

/// `options` with the file's options added, or as they were.
pub fn apply(boot_volume: &mut FileSystem, options: Vec<u8>) -> Vec<u8> {
    let Ok(line) = core::str::from_utf8(&options) else {
        return options;
    };
    if !line.starts_with("--system") {
        return options;
    }
    let Some((place, text)) = find(boot_volume) else {
        return options;
    };
    match merge(line, &text) {
        None => {
            output::arguments(format_args!(
                "OPTIONS FILE on {place} not used: the chosen line installs macOS\n"
            ));
            options
        }
        Some(Err(why)) => {
            output::arguments(format_args!(
                "OPTIONS FILE refused on {place}, macOS starts with the chosen line alone: {why}\n"
            ));
            options
        }
        Some(Ok(merged)) => {
            output::arguments(format_args!(
                "OPTIONS FILE on {place} added [{}], kept the line's own [{}]\n",
                merged.added.join("] ["),
                merged.kept.join("] [")
            ));
            merged.line.into_bytes()
        }
    }
}
