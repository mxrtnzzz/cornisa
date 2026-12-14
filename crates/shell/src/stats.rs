//! Use of the processor, the graphics card and memory. Windows has no events for these, so the bar
//! asks every couple of seconds, and only while something shows them.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Performance::*;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    pub used: u64,
    pub total: u64,
}

pub fn memory() -> Memory {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { _ = GlobalMemoryStatusEx(&mut m) };
    Memory { used: m.ullTotalPhys - m.ullAvailPhys, total: m.ullTotalPhys }
}

/// Processor use between two readings.
#[derive(Default)]
pub struct Cpu {
    last: Option<(u64, u64)>,
}

impl Cpu {
    /// Percent since the previous call; `None` the first time.
    pub fn read(&mut self) -> Option<f32> {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
        let n = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
        // Kernel time includes idle time.
        let now = (n(idle), n(kernel) + n(user));
        let then = self.last.replace(now)?;
        share(now.0 - then.0, now.1 - then.1)
    }
}

fn share(idle: u64, total: u64) -> Option<f32> {
    (total > 0).then(|| (1.0 - idle as f32 / total as f32).clamp(0.0, 1.0) * 100.0)
}

/// Use of the graphics card, from Windows' performance counters: the same figures as Task Manager.
pub struct Gpu(Option<(PDH_HQUERY, PDH_HCOUNTER)>);

impl Gpu {
    pub fn new() -> Self {
        unsafe {
            let mut query = PDH_HQUERY::default();
            let mut counter = PDH_HCOUNTER::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return Self(None);
            }
            let path = w!("\\GPU Engine(*engtype_3D)\\Utilization Percentage");
            if PdhAddEnglishCounterW(query, path, 0, &mut counter) != 0 {
                PdhCloseQuery(query);
                return Self(None);
            }
            PdhCollectQueryData(query);
            Self(Some((query, counter)))
        }
    }

    /// Percent since the previous call, or `None` when this computer does not tell.
    pub fn read(&self) -> Option<f32> {
        let (query, counter) = self.0?;
        unsafe {
            PdhCollectQueryData(query);
            let (mut bytes, mut n) = (0u32, 0u32);
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut n, None);
            // The names follow the items in the same buffer, which must be aligned for them.
            let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut n, Some(items)) != 0 {
                return None;
            }
            // One item per program and engine.
            let all = std::slice::from_raw_parts(items, n as usize);
            let sum: f64 = all.iter().map(|i| i.FmtValue.Anonymous.doubleValue).sum();
            Some(sum.clamp(0.0, 100.0) as f32)
        }
    }
}

impl Default for Gpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        if let Some((query, _)) = self.0 {
            unsafe { PdhCloseQuery(query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_share() {
        assert_eq!(share(50, 100), Some(50.0));
        assert_eq!(share(100, 100), Some(0.0));
        assert_eq!(share(0, 0), None);
    }

    #[test]
    fn memory_makes_sense() {
        let m = memory();
        assert!(m.used > 0 && m.used < m.total);
    }
}
