//! Confine an extracted VMDK to its verified disk file before Thot opens it with QEMU.
//! Author: Codex; created and last edited 2026-12-16.

use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use crate::ova::{OvaError, invalid, safe_name};

/// Prepare a verified OVA member at `path` for QEMU under the private `scratch` tree.
///
/// A standalone stream-optimized disk may declare a different simple filename.
/// Place that same file under the declared name in an otherwise empty directory.
/// Never resolve the declared name against other archive files or host storage.
pub(crate) fn prepare(path: &Path, scratch: &Path) -> Result<PathBuf, OvaError> {
    let descriptor = embedded_descriptor(path)?;
    let mut extent = None;
    let mut create_type = None;
    let mut parentless = false;
    for line in descriptor.lines().map(str::trim) {
        if let Some((key, value)) = line
            .split_once('=')
            .map(|(key, value)| (key.trim(), value.trim()))
        {
            if key.eq_ignore_ascii_case("parentFileNameHint") {
                return Err(invalid("VMDK references a parent image"));
            }
            if key.eq_ignore_ascii_case("parentCID") {
                if !value.eq_ignore_ascii_case("ffffffff") {
                    return Err(invalid("VMDK references a parent image"));
                }
                parentless = true;
            }
            if key.eq_ignore_ascii_case("createType") && create_type.replace(value).is_some() {
                return Err(invalid("duplicate VMDK createType"));
            }
        }
        let access = line.split_whitespace().next();
        if matches!(access, Some("RW" | "RDONLY" | "NOACCESS")) {
            let fields: Vec<_> = line.split('"').collect();
            if fields.len() != 3
                || !fields[2].trim().is_empty()
                || fields[0].split_whitespace().nth(2) != Some("SPARSE")
            {
                return Err(invalid("VMDK references an unsupported or external extent"));
            }
            if extent.replace((fields[1], access)).is_some() {
                return Err(invalid("VMDK must contain a single extent"));
            }
        }
    }
    let (name, access) = extent.ok_or_else(|| invalid("VMDK must contain a single extent"))?;
    if path.file_name().and_then(|value| value.to_str()) == Some(name) {
        return Ok(path.to_owned());
    }
    if !parentless
        || create_type != Some("\"streamOptimized\"")
        || !matches!(access, Some("RW" | "RDONLY"))
        || !safe_name(name)
        || !name.to_ascii_lowercase().ends_with(".vmdk")
    {
        return Err(invalid("VMDK references an unsupported or external extent"));
    }
    let directory = tempfile::Builder::new()
        .prefix("self-vmdk-")
        .tempdir_in(scratch)?;
    fs::rename(path, directory.path().join(name))?;
    Ok(directory.keep().join(name))
}

/// Read the size-limited descriptor embedded in the sparse VMDK at `path`.
fn embedded_descriptor(path: &Path) -> Result<String, OvaError> {
    let mut file = File::open(path)?;
    let mut header = [0; 44];
    file.read_exact(&mut header)
        .map_err(|error| invalid(format!("invalid VMDK header: {error}")))?;
    let offset = u64::from_le_bytes(header[28..36].try_into().unwrap());
    let sectors = u64::from_le_bytes(header[36..44].try_into().unwrap());
    if &header[..4] != b"KDMV" || offset == 0 || !(1..=2048).contains(&sectors) {
        return Err(invalid("VMDK must have a bounded embedded descriptor"));
    }
    let start = offset
        .checked_mul(512)
        .ok_or_else(|| invalid("invalid VMDK descriptor offset"))?;
    file.seek(SeekFrom::Start(start))?;
    let mut data = vec![0; sectors as usize * 512];
    file.read_exact(&mut data)
        .map_err(|error| invalid(format!("invalid VMDK descriptor: {error}")))?;
    data.truncate(
        data.iter()
            .position(|byte| *byte == 0)
            .unwrap_or(data.len()),
    );
    String::from_utf8(data).map_err(|_| invalid("invalid VMDK descriptor encoding"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    /// Write a minimal embedded-descriptor test image at `image` using `text`.
    fn write_image(image: &Path, text: &str) {
        let mut data = vec![0; 1024];
        data[..4].copy_from_slice(b"KDMV");
        data[28..36].copy_from_slice(&1u64.to_le_bytes());
        data[36..44].copy_from_slice(&1u64.to_le_bytes());
        data[512..512 + text.len()].copy_from_slice(text.as_bytes());
        fs::write(image, data).unwrap();
    }

    /// Keep a normal disk in place and place a renamed disk in a private directory.
    #[test]
    fn stream_alias_remains_the_same_verified_file() {
        let scratch = tempfile::tempdir().unwrap();
        let image = scratch.path().join("archive-name.vmdk");
        write_image(
            &image,
            "parentCID=ffffffff\nRW 128 SPARSE \"archive-name.vmdk\"\n",
        );
        assert_eq!(prepare(&image, scratch.path()).unwrap(), image);

        let other_member = scratch.path().join("generated-stream.vmdk");
        fs::write(&other_member, b"unrelated archive file").unwrap();
        write_image(
            &image,
            "parentCID=ffffffff\ncreateType=\"streamOptimized\"\nRDONLY 128 SPARSE \"generated-stream.vmdk\"\n",
        );
        let metadata = fs::metadata(&image).unwrap();
        let prepared = prepare(&image, scratch.path()).unwrap();
        assert_eq!(metadata.ino(), fs::metadata(&prepared).unwrap().ino());
        assert_eq!(prepared.file_name().unwrap(), "generated-stream.vmdk");
        assert_ne!(prepared, other_member);
        assert_eq!(fs::read(other_member).unwrap(), b"unrelated archive file");
        assert_eq!(fs::read_dir(prepared.parent().unwrap()).unwrap().count(), 1);
    }

    /// Reject alternate extents that could access another file or disk.
    #[test]
    fn rejects_external_vmdk_extents_and_parents() {
        let scratch = tempfile::tempdir().unwrap();
        let image = scratch.path().join("disk.vmdk");
        for text in [
            "parentCID=ffffffff\ncreateType=\"streamOptimized\"\nRDONLY 128 SPARSE \"../external.vmdk\"\n",
            "parentCID=01234567\nRW 128 SPARSE \"disk.vmdk\"\n",
            "parentCID=ffffffff\nparentFileNameHint=\"other.vmdk\"\nRW 128 SPARSE \"disk.vmdk\"\n",
            "parentCID=ffffffff\ncreateType=\"streamOptimized\"\nRW 128 FLAT \"other.vmdk\"\n",
            "parentCID=ffffffff\ncreateType=\"streamOptimized\"\nRW 128 SPARSE \"first.vmdk\"\nRW 128 SPARSE \"other.vmdk\"\n",
        ] {
            write_image(&image, text);
            assert!(prepare(&image, scratch.path()).is_err());
        }
    }
}
