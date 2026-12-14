//! A month as a grid, with the user's own language and first day of the week.

use windows::core::PCWSTR;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::*;
use windows::Win32::System::SystemInformation::GetLocalTime;

pub const ROWS: usize = 6;

pub struct Month {
    pub year: i32,
    /// 1..=12
    pub month: u32,
    pub title: String,
    /// Column headers, from the first day of the week.
    pub names: Vec<String>,
    /// 0 = Monday.
    first: u32,
    today: (i32, u32, u32),
}

pub struct Day {
    pub number: u32,
    /// Belongs to the month shown, not to the one before or after.
    pub inside: bool,
    pub today: bool,
}

fn leap(y: i32) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn length(y: i32, m: u32) -> u32 {
    match m {
        2 => 28 + leap(y) as u32,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 0 = Monday (Sakamoto's method).
fn weekday(y: i32, m: u32, d: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let sunday0 = (y + y / 4 - y / 100 + y / 400 + T[m as usize - 1] + d as i32).rem_euclid(7);
    (sunday0 as u32 + 6) % 7
}

fn locale_text(kind: u32) -> String {
    let mut b = [0u16; 80];
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut b)) };
    String::from_utf16_lossy(&b[..(n - 1).max(0) as usize])
}

/// A date in the user's language, with a Windows date picture such as `MMMM yyyy`.
pub fn format_date(y: i32, m: u32, d: u32, picture: PCWSTR) -> String {
    let t = SYSTEMTIME { wYear: y as u16, wMonth: m as u16, wDay: d as u16, ..Default::default() };
    let mut b = [0u16; 120];
    let f = ENUM_DATE_FORMATS_FLAGS(0);
    let n = unsafe { GetDateFormatEx(PCWSTR::null(), f, Some(&t), picture, Some(&mut b), PCWSTR::null()) };
    String::from_utf16_lossy(&b[..(n - 1).max(0) as usize])
}

pub fn today() -> (i32, u32, u32) {
    let t = unsafe { GetLocalTime() };
    (t.wYear as i32, t.wMonth as u32, t.wDay as u32)
}

impl Month {
    pub fn current() -> Self {
        let (y, m, _) = today();
        Self::new(y, m)
    }

    fn new(year: i32, month: u32) -> Self {
        let first = locale_text(LOCALE_IFIRSTDAYOFWEEK).trim().parse().unwrap_or(0);
        let names = (0..7).map(|i| locale_text(LOCALE_SSHORTESTDAYNAME1 + (first + i) % 7)).collect();
        let mut title = format_date(year, month, 1, windows::core::w!("MMMM yyyy"));
        // Spanish and others write months in lower case, but this is a heading.
        if let Some(c) = title.chars().next() {
            title.replace_range(..c.len_utf8(), &c.to_uppercase().to_string());
        }
        Self { year, month, title, names, first, today: today() }
    }

    /// `by` months later (or earlier).
    pub fn moved(&self, by: i32) -> Self {
        let n = (self.year * 12 + self.month as i32 - 1 + by).clamp(1601 * 12, 9999 * 12);
        Self::new(n.div_euclid(12), n.rem_euclid(12) as u32 + 1)
    }

    /// The day in cell `i` of the 7 x `ROWS` grid.
    pub fn day(&self, i: usize) -> Day {
        let lead = (weekday(self.year, self.month, 1) + 7 - self.first) % 7;
        let n = i as i32 - lead as i32 + 1;
        let len = length(self.year, self.month) as i32;
        let number = if n < 1 {
            let (y, m) = if self.month == 1 { (self.year - 1, 12) } else { (self.year, self.month - 1) };
            length(y, m) as i32 + n
        } else if n > len {
            n - len
        } else {
            n
        } as u32;
        let inside = (1..=len).contains(&n);
        Day { number, inside, today: inside && self.today == (self.year, self.month, number) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_weekdays() {
        assert_eq!(weekday(2026, 12, 12), 5); // Saturday
        assert_eq!(weekday(2024, 2, 29), 3); // Thursday
        assert_eq!(weekday(2000, 1, 1), 5); // Saturday
    }

    #[test]
    fn grid_is_continuous_across_months() {
        for first in 0..7 {
            for (year, month) in [(2026, 12), (2024, 2), (2027, 1), (2026, 2)] {
                let m = Month { year, month, title: String::new(), names: vec![], first, today: (year, month, 5) };
                let days: Vec<Day> = (0..7 * ROWS).map(|i| m.day(i)).collect();
                assert_eq!(days.iter().filter(|d| d.inside).count() as u32, length(year, month));
                assert_eq!(days.iter().filter(|d| d.today).count(), 1);
                assert!(days.windows(2).all(|w| w[1].number == w[0].number + 1 || w[1].number == 1));
            }
        }
    }
}
