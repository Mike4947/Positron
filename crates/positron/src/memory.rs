//! System-wide physical memory and commit charge.

use std::io;
use std::mem::size_of;

use windows_sys::Win32::System::ProcessStatus::{K32GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

pub const MIB: f64 = 1024.0 * 1024.0;
pub const GIB: f64 = 1024.0 * MIB;

/// Physical memory at one moment. `available` is what Windows can hand out
/// without writing to disk first: the standby, free and zero lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Physical {
    pub total: u64,
    pub available: u64,
}

impl Physical {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    /// `100 × (1 − available / total)`
    pub fn percent(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        100.0 * (1.0 - self.available as f64 / self.total as f64)
    }

    /// Bytes above the target; negative when there is room to spare.
    pub fn above(&self, target_percent: u8) -> i64 {
        self.used() as i64 - (self.total as f64 * f64::from(target_percent) / 100.0) as i64
    }
}

pub fn physical() -> io::Result<Physical> {
    let mut status =
        MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `status` is a live, correctly sized structure.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Physical { total: status.ullTotalPhys, available: status.ullAvailPhys })
}

/// System-wide commit charge and kernel pools, in bytes.
#[derive(Clone, Copy, Debug)]
pub struct Commit {
    pub total: u64,
    pub limit: u64,
    pub kernel_nonpaged: u64,
    pub kernel_paged: u64,
}

pub fn commit() -> io::Result<Commit> {
    let mut info = PERFORMANCE_INFORMATION::default();
    let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
    // SAFETY: `info` is a live structure and `size` is its length.
    if unsafe { K32GetPerformanceInfo(&mut info, size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let page = info.PageSize as u64;
    Ok(Commit {
        total: info.CommitTotal as u64 * page,
        limit: info.CommitLimit as u64 * page,
        kernel_nonpaged: info.KernelNonpaged as u64 * page,
        kernel_paged: info.KernelPaged as u64 * page,
    })
}

pub fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / GIB)
}

/// Whole MiB below 1 GiB, one decimal of GiB above it.
pub fn human(bytes: u64) -> String {
    if (bytes as f64) < GIB {
        format!("{:.0} MiB", bytes as f64 / MIB)
    } else {
        gib(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: u64 = 1 << 30;

    #[test]
    fn percent_uses_available_over_total() {
        let memory = Physical { total: 16 * G, available: 4 * G };
        assert_eq!(memory.percent(), 75.0);
        assert_eq!(memory.used(), 12 * G);
        assert_eq!(memory.above(75), 0);
        assert_eq!(memory.above(50), 4 * G as i64);
        assert_eq!(memory.above(100), -(4 * G as i64));
    }

    #[test]
    fn odd_readings_do_not_panic() {
        assert_eq!(Physical { total: 0, available: 0 }.percent(), 0.0);
        assert_eq!(Physical { total: 1, available: 2 }.used(), 0);
    }

    #[test]
    fn live_counters_are_plausible() {
        let memory = physical().unwrap();
        assert!(memory.total > G && memory.available < memory.total);
        let commit = commit().unwrap();
        assert!(commit.total > 0 && commit.total <= commit.limit);
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(human(300 << 20), "300 MiB");
        assert_eq!(human(3 * G / 2), "1.5 GiB");
    }
}
