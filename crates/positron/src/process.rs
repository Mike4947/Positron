//! A snapshot of running processes with their memory counters.
//!
//! The documented path is a Toolhelp snapshot plus `GetProcessMemoryInfo`.
//! Without administrator rights it cannot open most system processes. For
//! those alone, Positron reads the system process list, whose private working
//! set field is not documented. It is used only when it agrees with the
//! documented counter for the processes that offer both, and is always marked.

use std::collections::HashMap;
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::io::{FromRawHandle, OwnedHandle};

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

use crate::win::{from_wide, open_process, raw};

/// Where a process's memory figures came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `GetProcessMemoryInfo`
    Documented,
    /// The system process list, cross-checked against the documented counter.
    SystemList,
    Missing,
}

#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    /// Creation time. With the PID it identifies a process even after PID reuse.
    pub created: Option<u64>,
    pub name: String,
    pub path: Option<String>,
    pub private_ws: Option<u64>,
    pub private_commit: Option<u64>,
    pub source: Source,
}

/// 100 ns units.
pub fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

fn now() -> u64 {
    let mut time = FILETIME::default();
    // SAFETY: `time` is a live output structure.
    unsafe { GetSystemTimePreciseAsFileTime(&mut time) };
    ticks(time)
}

/// Creation time of an open process.
pub fn created(handle: &OwnedHandle) -> Option<u64> {
    times(handle).map(|(created, _)| created)
}

/// Creation time and total CPU time, both in 100 ns units.
pub fn times(handle: &OwnedHandle) -> Option<(u64, u64)> {
    let mut t = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut t;
    // SAFETY: the handle is open and all four outputs are live.
    let ok = unsafe { GetProcessTimes(raw(handle), created, exited, kernel, user) };
    (ok != 0).then(|| (ticks(t[0]), ticks(t[2]) + ticks(t[3])))
}

/// Full path of an open process's executable.
pub fn image_path(handle: &OwnedHandle) -> Option<String> {
    let mut buffer = vec![0u16; 1024];
    loop {
        let mut length = buffer.len() as u32;
        // SAFETY: `length` holds the buffer's size in characters.
        let ok =
            unsafe { QueryFullProcessImageNameW(raw(handle), 0, buffer.as_mut_ptr(), &mut length) };
        if ok != 0 {
            return Some(String::from_utf16_lossy(&buffer[..length as usize]));
        }
        if buffer.len() >= 32768 {
            return None;
        }
        buffer.resize(32768, 0);
    }
}

/// Whether an open process is the one from the snapshot: same PID, same start
/// time, same program. While the handle is open it stays that way, because
/// Windows does not reuse a PID that still has one.
pub fn is_same(handle: &OwnedHandle, known: &Process) -> bool {
    known.created.is_some()
        && known.path.is_some()
        && created(handle) == known.created
        && image_path(handle) == known.path
}

/// Private working set and private commit of an open process.
pub fn counters(handle: &OwnedHandle) -> (Option<u64>, Option<u64>) {
    // Older Windows versions may accept the larger structure without filling
    // the new field, so start from a value that cannot occur.
    const UNSET: usize = usize::MAX;
    let mut info =
        PROCESS_MEMORY_COUNTERS_EX2 { PrivateWorkingSetSize: UNSET, ..Default::default() };
    for size in [size_of::<PROCESS_MEMORY_COUNTERS_EX2>(), size_of::<PROCESS_MEMORY_COUNTERS_EX>()]
    {
        info.cb = size as u32;
        let output = std::ptr::from_mut(&mut info).cast();
        // SAFETY: `info` is at least `size` bytes; the smaller structure is its prefix.
        if unsafe { K32GetProcessMemoryInfo(raw(handle), output, size as u32) } != 0 {
            let private =
                (info.PrivateWorkingSetSize != UNSET).then_some(info.PrivateWorkingSetSize as u64);
            return (private, Some(info.PrivateUsage as u64));
        }
    }
    (None, None)
}

struct Entry {
    pid: u32,
    parent: u32,
    name: String,
}

fn toolhelp() -> io::Result<Vec<Entry>> {
    // SAFETY: plain call; the result is checked before it becomes an owned handle.
    let snapshot = unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        OwnedHandle::from_raw_handle(handle)
    };
    let mut entry =
        PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut entries = Vec::with_capacity(256);
    // SAFETY: `entry` is live and its size field is set.
    let mut more = unsafe { Process32FirstW(raw(&snapshot), &mut entry) } != 0;
    while more {
        if entry.th32ProcessID != 0 {
            entries.push(Entry {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                name: from_wide(&entry.szExeFile),
            });
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(raw(&snapshot), &mut entry) } != 0;
    }
    if entries.is_empty() {
        return Err(io::Error::last_os_error());
    }
    Ok(entries)
}

#[derive(Clone, Copy, Debug)]
struct Listed {
    created: u64,
    private_ws: u64,
    private_commit: u64,
}

/// Reads the system process list. Any surprise yields an empty map, which
/// leaves the affected processes marked as missing.
fn system_list() -> HashMap<u32, Listed> {
    const LIMIT: usize = 16 << 20;
    let mut buffer: Vec<u64> = vec![0; (512 << 10) / 8];
    let filled = loop {
        let bytes = buffer.len() * 8;
        let mut needed = 0u32;
        // SAFETY: the buffer is live, 8-byte aligned and `bytes` long.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buffer.as_mut_ptr().cast(),
                bytes as u32,
                &mut needed,
            )
        };
        if status >= 0 {
            break bytes.min(needed as usize);
        }
        let next = (needed as usize).max(bytes) + (128 << 10);
        if status != STATUS_INFO_LENGTH_MISMATCH || next > LIMIT {
            return HashMap::new();
        }
        buffer = vec![0; next.div_ceil(8)];
    };

    let mut list = HashMap::new();
    let mut offset = 0usize;
    while offset + size_of::<SYSTEM_PROCESS_INFORMATION>() <= filled {
        // SAFETY: the range was just checked; the read tolerates any alignment
        // and the structure is plain data. Its pointers are never followed.
        let info = unsafe {
            buffer
                .as_ptr()
                .cast::<u8>()
                .add(offset)
                .cast::<SYSTEM_PROCESS_INFORMATION>()
                .read_unaligned()
        };
        // The first reserved field holds the private working set and, 24 bytes
        // in, the creation time.
        let field = |at: usize| {
            u64::from_le_bytes(info.Reserved1[at..at + 8].try_into().expect("eight bytes"))
        };
        const _: () = assert!(offset_of!(SYSTEM_PROCESS_INFORMATION, Reserved1) == 8);
        list.insert(
            info.UniqueProcessId as usize as u32,
            Listed {
                created: field(24),
                private_ws: field(0),
                private_commit: info.PagefileUsage as u64,
            },
        );
        if info.NextEntryOffset == 0 {
            break;
        }
        offset += info.NextEntryOffset as usize;
    }
    list
}

/// Decides whether the undocumented field can stand in for the documented one.
/// Each pair is (documented, undocumented) for the same process.
fn agrees(pairs: &[(u64, u64)]) -> bool {
    let close = pairs.iter().filter(|(a, b)| a.abs_diff(*b) <= (a / 10).max(4 << 20)).count();
    // Small processes agree under any reading, so also compare the totals.
    let (documented, listed) = pairs.iter().fold((0, 0), |t, p| (t.0 + p.0, t.1 + p.1));
    pairs.len() >= 10
        && close * 10 >= pairs.len() * 9
        && documented > 64 << 20
        && documented.abs_diff(listed) <= documented / 10
}

pub fn snapshot() -> io::Result<Vec<Process>> {
    let entries = toolhelp()?;
    let taken = now();
    let listed = system_list();

    let mut processes = Vec::with_capacity(entries.len());
    let mut pairs = Vec::new();
    for entry in entries {
        let mut process = Process {
            pid: entry.pid,
            parent: entry.parent,
            created: None,
            name: entry.name,
            path: None,
            private_ws: None,
            private_commit: None,
            source: Source::Missing,
        };
        if let Some(handle) = open_process(entry.pid, PROCESS_QUERY_LIMITED_INFORMATION) {
            process.created = created(&handle);
            if process.created.is_some_and(|c| c > taken) {
                // The original process ended and Windows gave its PID to a new one.
                continue;
            }
            process.path = image_path(&handle);
            (process.private_ws, process.private_commit) = counters(&handle);
            if process.private_ws.is_some() {
                process.source = Source::Documented;
            }
            if let (Some(documented), Some(other)) = (process.private_ws, listed.get(&entry.pid)) {
                if process.created == Some(other.created) {
                    pairs.push((documented, other.private_ws));
                }
            }
        }
        processes.push(process);
    }

    if agrees(&pairs) {
        for process in &mut processes {
            let Some(other) = listed.get(&process.pid) else {
                continue;
            };
            let same = process.created.is_none_or(|c| c == other.created) && other.created <= taken;
            if process.private_ws.is_none() && same {
                process.created = Some(other.created);
                process.private_ws = Some(other.private_ws);
                process.private_commit = process.private_commit.or(Some(other.private_commit));
                process.source = Source::SystemList;
            }
        }
    }
    Ok(processes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: u64 = 1 << 20;

    #[test]
    fn undocumented_field_needs_broad_agreement() {
        let good: Vec<_> = (1..=20).map(|i| (i * 10 * M, i * 10 * M + M / 2)).collect();
        assert!(agrees(&good));
        assert!(!agrees(&good[..5]), "too few processes to judge");
        let wrong: Vec<_> = good.iter().map(|&(a, _)| (a, a * 3)).collect();
        assert!(!agrees(&wrong), "a different field");
        let zero: Vec<_> = good.iter().map(|&(a, _)| (a, 0)).collect();
        assert!(!agrees(&zero), "an empty field");
        let tiny: Vec<_> = (0..50).map(|_| (M, 0)).collect();
        assert!(!agrees(&tiny), "small processes prove nothing");
    }

    #[test]
    fn snapshot_describes_this_process() {
        let processes = snapshot().unwrap();
        let own = processes.iter().find(|p| p.pid == std::process::id()).unwrap();
        assert!(own.created.is_some());
        let path = own.path.as_deref().unwrap();
        assert!(path.to_lowercase().ends_with(&own.name.to_lowercase()));
        assert!(own.private_commit.unwrap() > 0);
    }
}
