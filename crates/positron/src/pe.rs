//! Reads the export directory of a Windows executable.
//!
//! Electron apps are renamed and rebranded copies of `electron.exe`. Tools such
//! as rcedit change the file name, icon and version details, but not the export
//! directory written by the linker. It still holds the original module name and
//! the Node.js functions that native add-ons need.

use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exports {
    /// Module name recorded by the linker, in lower case.
    pub module: Option<String>,
    /// True when the file exports Node.js's native add-on interface.
    pub node: bool,
}

const NODE_SYMBOL: &[u8] = b"napi_create_function";

trait Source {
    fn read(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()>;
}

impl Source for File {
    fn read(&self, mut offset: u64, mut buffer: &mut [u8]) -> io::Result<()> {
        while !buffer.is_empty() {
            match self.seek_read(buffer, offset)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => {
                    buffer = &mut buffer[n..];
                    offset += n as u64;
                }
            }
        }
        Ok(())
    }
}

fn u16_at(source: &impl Source, offset: u64) -> io::Result<u16> {
    let mut b = [0; 2];
    source.read(offset, &mut b)?;
    Ok(u16::from_le_bytes(b))
}

fn u32_at(source: &impl Source, offset: u64) -> io::Result<u32> {
    let mut b = [0; 4];
    source.read(offset, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn bad(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct Section {
    address: u32,
    size: u32,
    file_offset: u32,
}

fn to_offset(sections: &[Section], address: u32) -> io::Result<u64> {
    sections
        .iter()
        .find(|s| address >= s.address && address - s.address < s.size)
        .map(|s| u64::from(address - s.address) + u64::from(s.file_offset))
        .ok_or_else(|| bad("address outside every section"))
}

/// Reads up to 63 bytes of a null-terminated name. Longer names are cut, which
/// is enough to compare them with the short ones we look for.
fn name_at(source: &impl Source, offset: u64) -> io::Result<Vec<u8>> {
    let mut name = Vec::with_capacity(64);
    let mut chunk = [0u8; 16];
    while name.len() < 63 {
        if source.read(offset + name.len() as u64, &mut chunk).is_err() {
            // The name may sit at the very end of the file.
            let mut one = [0u8; 1];
            source.read(offset + name.len() as u64, &mut one)?;
            if one[0] == 0 {
                break;
            }
            name.push(one[0]);
            continue;
        }
        match chunk.iter().position(|&b| b == 0) {
            Some(end) => {
                name.extend_from_slice(&chunk[..end]);
                break;
            }
            None => name.extend_from_slice(&chunk),
        }
    }
    name.truncate(63);
    Ok(name)
}

fn parse(source: &impl Source) -> io::Result<Exports> {
    if u16_at(source, 0)? != 0x5a4d {
        return Err(bad("not an executable"));
    }
    let pe = u64::from(u32_at(source, 0x3c)?);
    if u32_at(source, pe)? != 0x4550 {
        return Err(bad("not a Windows executable"));
    }
    let section_count = u16_at(source, pe + 6)?;
    let optional_size = u64::from(u16_at(source, pe + 20)?);
    let optional = pe + 24;
    let directories = match u16_at(source, optional)? {
        0x20b => optional + 112,
        0x10b => optional + 96,
        _ => return Err(bad("unknown optional header")),
    };
    // The count of directory entries precedes the entries themselves.
    let export_address = match u32_at(source, directories - 4)? {
        0 => 0,
        _ => u32_at(source, directories)?,
    };
    if export_address == 0 {
        return Ok(Exports::default());
    }

    let mut sections = Vec::new();
    for index in 0..u64::from(section_count.min(96)) {
        let header = optional + optional_size + index * 40;
        sections.push(Section {
            address: u32_at(source, header + 12)?,
            // Only the part stored in the file can be read.
            size: u32_at(source, header + 16)?,
            file_offset: u32_at(source, header + 20)?,
        });
    }

    let directory = to_offset(&sections, export_address)?;
    let module = name_at(source, to_offset(&sections, u32_at(source, directory + 12)?)?)?;
    let name_count = u32_at(source, directory + 24)?;
    let node = name_count > 0 && {
        let names = to_offset(&sections, u32_at(source, directory + 32)?)?;
        // Export names are sorted, so a binary search touches few pages of a
        // file that can exceed 200 MB.
        let (mut low, mut high) = (0u32, name_count);
        let mut found = false;
        while low < high && !found {
            let middle = low + (high - low) / 2;
            let address = u32_at(source, names + u64::from(middle) * 4)?;
            match name_at(source, to_offset(&sections, address)?)?.as_slice().cmp(NODE_SYMBOL) {
                std::cmp::Ordering::Equal => found = true,
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
            }
        }
        found
    };
    Ok(Exports { module: String::from_utf8(module).ok().map(|m| m.to_ascii_lowercase()), node })
}

pub fn exports(path: &str) -> io::Result<Exports> {
    parse(&File::open(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Source for Vec<u8> {
        fn read(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
            let start = usize::try_from(offset).map_err(|_| bad("offset"))?;
            let end = start.checked_add(buffer.len()).ok_or_else(|| bad("offset"))?;
            buffer.copy_from_slice(self.get(start..end).ok_or_else(|| bad("end of data"))?);
            Ok(())
        }
    }

    /// Builds a one-section PE32+ file with the given export names.
    fn image(module: &str, names: &[&str]) -> Vec<u8> {
        const VA: u32 = 0x1000;
        const RAW: usize = 0x400;
        let mut file = vec![0u8; RAW];
        let mut put = |at: usize, bytes: &[u8]| file[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, b"MZ");
        put(0x3c, &0x80u32.to_le_bytes());
        put(0x80, b"PE\0\0");
        put(0x86, &1u16.to_le_bytes());
        put(0x94, &240u16.to_le_bytes());
        put(0x98, &0x20bu16.to_le_bytes());
        put(0x98 + 108, &16u32.to_le_bytes());
        put(0x98 + 112, &VA.to_le_bytes());

        let mut data = vec![0u8; 40 + names.len() * 4];
        let mut pointers = Vec::new();
        for name in std::iter::once(&module).chain(names) {
            pointers.push(VA + data.len() as u32);
            data.extend_from_slice(name.as_bytes());
            data.push(0);
        }
        data[12..16].copy_from_slice(&pointers[0].to_le_bytes());
        data[24..28].copy_from_slice(&(names.len() as u32).to_le_bytes());
        data[32..36].copy_from_slice(&(VA + 40).to_le_bytes());
        for (i, pointer) in pointers[1..].iter().enumerate() {
            data[40 + i * 4..44 + i * 4].copy_from_slice(&pointer.to_le_bytes());
        }
        let section = 0x98 + 240;
        put(section + 12, &VA.to_le_bytes());
        put(section + 16, &(data.len() as u32).to_le_bytes());
        put(section + 20, &(RAW as u32).to_le_bytes());
        file.extend_from_slice(&data);
        file
    }

    #[test]
    fn finds_the_link_time_name_and_node_exports() {
        let file = image("Electron.exe", &["GetHandleVerifier", "napi_create_function", "uv_run"]);
        let exports = parse(&file).unwrap();
        assert_eq!(exports.module.as_deref(), Some("electron.exe"));
        assert!(exports.node);
    }

    #[test]
    fn ordinary_executables_have_no_node_exports() {
        let exports = parse(&image("chrome.exe", &["GetHandleVerifier", "IsSandboxedProcess"]));
        assert_eq!(exports.unwrap(), Exports { module: Some("chrome.exe".into()), node: false });
        assert!(!parse(&image("a.exe", &[])).unwrap().node);
        let own = exports_of_this_test();
        assert!(!own.node);
    }

    fn exports_of_this_test() -> Exports {
        super::exports(std::env::current_exe().unwrap().to_str().unwrap()).unwrap()
    }

    #[test]
    fn damaged_files_return_errors() {
        assert!(parse(&Vec::new()).is_err());
        assert!(parse(&b"not a program at all".to_vec()).is_err());
        let good = image("electron.exe", &["napi_create_function"]);
        for length in 0..good.len() {
            let _ = parse(&good[..length].to_vec());
        }
        for at in 0..good.len() {
            let mut damaged = good.clone();
            damaged[at] ^= 0xff;
            let _ = parse(&damaged);
        }
    }
}
