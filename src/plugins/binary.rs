use anyhow::{Result, bail, ensure};
use std::{fs::File, io::{Read, Seek, SeekFrom}, path::Path};

// Read only bounded headers; never map, load, or duplicate the whole library.
pub(super) fn validate(path: &Path) -> Result<()> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let architecture = std::env::consts::ARCH;
    #[cfg(target_os = "macos")]
    {
        let mut header = [0u8; 32];
        file.read_exact(&mut header)?;
        let magic = u32at(&header, 0, true)?;
        if magic != 0xcafe_babe && magic != 0xcafe_babf {
            return macho(&header, architecture);
        }
        let count = u32at(&header, 4, true)? as usize;
        ensure!((1..=32).contains(&count), "Invalid universal binary architecture table");
        let stride = if magic == 0xcafe_babf { 32 } else { 20 };
        let mut table = vec![0u8; 8 + count * stride];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut table)?;
        let cpu = match architecture {
            "aarch64" => 0x0100_000c,
            "x86_64" => 0x0100_0007,
            _ => bail!("Unsupported plugin architecture: {architecture}"),
        };
        for index in 0..count {
            let offset = 8 + index * stride;
            if u32at(&table, offset, true)? != cpu { continue; }
            let (start, size) = if stride == 32 {
                (u64be(&table, offset + 8)?, u64be(&table, offset + 16)?)
            } else {
                (u32at(&table, offset + 8, true)? as u64, u32at(&table, offset + 12, true)? as u64)
            };
            ensure!(start >= table.len() as u64 && size >= 32 && start.checked_add(size).is_some_and(|end| end <= length), "Invalid universal binary slice");
            file.seek(SeekFrom::Start(start))?;
            file.read_exact(&mut header)?;
            ensure!(u32at(&header, 0, true)? == 0xcffa_edfe, "Universal binary slices must contain thin native Mach-O libraries");
            return macho(&header, architecture);
        }
        bail!("Plugin architecture does not match this application ({architecture})");
    }
    #[cfg(target_os = "windows")]
    {
        let mut dos = [0u8; 64];
        file.read_exact(&mut dos)?;
        ensure!(dos.starts_with(b"MZ"), "Expected a native Windows DLL; .NET plugins are incompatible");
        let offset = u32at(&dos, 0x3c, false)? as u64;
        ensure!(offset >= 64 && offset + 24 <= length, "Invalid PE header offset");
        file.seek(SeekFrom::Start(offset))?;
        let mut coff = [0u8; 24];
        file.read_exact(&mut coff)?;
        let optional_size = u16le(&coff, 20)? as usize;
        ensure!(optional_size <= 4096 && offset + 24 + optional_size as u64 <= length, "Invalid PE optional header size");
        // Normalize the PE offset for the shared byte-header parser.
        let mut header = vec![0u8; 64 + 24 + optional_size];
        header[..64].copy_from_slice(&dos);
        header[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        header[64..88].copy_from_slice(&coff);
        file.read_exact(&mut header[88..])?;
        return pe(&header, architecture);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (&mut file, length, architecture);
        bail!("Native plugins are supported only on macOS and Windows");
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn u16le(bytes: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(bytes.get(offset..offset + 2).ok_or_else(|| anyhow::anyhow!("Truncated native binary"))?.try_into()?))
}

fn u32at(bytes: &[u8], offset: usize, big: bool) -> Result<u32> {
    let word = bytes.get(offset..offset + 4).ok_or_else(|| anyhow::anyhow!("Truncated native binary"))?.try_into()?;
    Ok(if big { u32::from_be_bytes(word) } else { u32::from_le_bytes(word) })
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn u64be(bytes: &[u8], offset: usize) -> Result<u64> {
    Ok(u64::from_be_bytes(bytes.get(offset..offset + 8).ok_or_else(|| anyhow::anyhow!("Truncated native binary"))?.try_into()?))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macho(bytes: &[u8], architecture: &str) -> Result<()> {
    let cpu = match architecture {
        "aarch64" => 0x0100_000c,
        "x86_64" => 0x0100_0007,
        _ => bail!("Unsupported plugin architecture: {architecture}"),
    };
    let magic = u32at(bytes, 0, true)?;
    ensure!(magic == 0xcffa_edfe, "Expected a native 64-bit macOS dylib; .NET plugins are incompatible");
    ensure!(bytes.len() >= 32, "Truncated Mach-O header");
    ensure!(u32at(bytes, 4, false)? == cpu, "Plugin architecture does not match this application ({architecture})");
    ensure!(u32at(bytes, 12, false)? == 6, "Plugin binary is not a Mach-O dynamic library");
    Ok(())
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn pe(bytes: &[u8], architecture: &str) -> Result<()> {
    ensure!(bytes.starts_with(b"MZ"), "Expected a native Windows DLL; .NET plugins are incompatible");
    let header = u32at(bytes, 0x3c, false)? as usize;
    ensure!(bytes.get(header..header + 4) == Some(b"PE\0\0"), "Invalid PE header");
    let expected = match architecture {
        "x86_64" => 0x8664,
        "aarch64" => 0xaa64,
        _ => bail!("Unsupported plugin architecture: {architecture}"),
    };
    ensure!(u16le(bytes, header + 4)? == expected, "Plugin architecture does not match this application ({architecture})");
    ensure!(u16le(bytes, header + 22)? & 0x2000 != 0, "Plugin binary is not a DLL");
    let optional = header + 24;
    let optional_size = u16le(bytes, header + 20)? as usize;
    ensure!(u16le(bytes, optional)? == 0x20b, "Expected a 64-bit native DLL");
    ensure!(optional_size >= 112 && optional.checked_add(optional_size).is_some_and(|end| end <= bytes.len()), "Truncated PE optional header");
    let directories = u32at(bytes, optional + 108, false)? as usize;
    ensure!(directories <= 16 && 112 + directories * 8 <= optional_size, "Invalid PE data directory");
    if directories > 14 {
        ensure!(u32at(bytes, optional + 112 + 14 * 8, false)? == 0, ".NET/CLR plugins are incompatible; rebuild with the StarPie Rust ABI");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_architecture_without_loading() {
        let mut header = vec![0; 32];
        header[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        header[4..8].copy_from_slice(&0x0100_000cu32.to_le_bytes());
        header[12..16].copy_from_slice(&6u32.to_le_bytes());
        assert!(macho(&header, "aarch64").is_ok());
        assert!(macho(&header, "x86_64").is_err());
        assert!(macho(b"MZ", "aarch64").is_err());
    }

    #[test]
    fn rejects_managed_windows_libraries() {
        let mut header = vec![0; 512];
        header[..2].copy_from_slice(b"MZ");
        header[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        header[64..68].copy_from_slice(b"PE\0\0");
        header[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        header[84..86].copy_from_slice(&240u16.to_le_bytes());
        header[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
        header[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        header[196..200].copy_from_slice(&16u32.to_le_bytes());
        assert!(pe(&header, "x86_64").is_ok());
        header[312..316].copy_from_slice(&1u32.to_le_bytes());
        assert!(pe(&header, "x86_64").is_err());
        assert!(pe(&header, "aarch64").is_err());
    }
}
