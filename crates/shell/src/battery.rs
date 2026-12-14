//! The battery of a laptop.

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub plugged: bool,
    pub charging: bool,
    /// Seconds until it runs out, once Windows has worked it out.
    pub left: Option<u32>,
}

/// `None` on a computer without one.
pub fn state() -> Option<Battery> {
    if crate::net::pretend() {
        return Some(Battery { percent: 78, plugged: false, charging: false, left: Some(12_000) });
    }
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    read(&s)
}

fn read(s: &SYSTEM_POWER_STATUS) -> Option<Battery> {
    const CHARGING: u8 = 8;
    const NONE: u8 = 128;
    const UNKNOWN: u8 = 255;
    if s.BatteryFlag == UNKNOWN || s.BatteryFlag & NONE != 0 || s.BatteryLifePercent == UNKNOWN {
        return None;
    }
    let plugged = s.ACLineStatus == 1;
    Some(Battery {
        percent: s.BatteryLifePercent.min(100),
        plugged,
        charging: s.BatteryFlag & CHARGING != 0,
        left: (!plugged && s.BatteryLifeTime != u32::MAX).then_some(s.BatteryLifeTime),
    })
}

impl Battery {
    pub fn text(&self) -> String {
        match (self.charging, self.plugged, self.left) {
            (true, ..) => "Cargando".into(),
            (_, true, _) if self.percent >= 95 => "Cargada".into(),
            (_, true, _) => "Enchufado, sin cargar".into(),
            (_, _, Some(s)) if s >= 3600 => format!("Quedan {} h {} min", s / 3600, s % 3600 / 60),
            (_, _, Some(s)) => format!("Quedan {} min", s / 60),
            _ => "Con batería".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(non_snake_case)]
    fn status(line: u8, flag: u8, percent: u8, left: u32) -> Option<Battery> {
        let (ACLineStatus, BatteryFlag, BatteryLifePercent, BatteryLifeTime) = (line, flag, percent, left);
        read(&SYSTEM_POWER_STATUS { ACLineStatus, BatteryFlag, BatteryLifePercent, BatteryLifeTime, ..Default::default() })
    }

    #[test]
    fn a_desktop_has_none() {
        assert_eq!(status(1, 128, 255, u32::MAX), None);
        assert_eq!(status(255, 255, 255, u32::MAX), None);
    }

    #[test]
    fn it_says_what_is_going_on() {
        let text = |b: Option<Battery>| b.unwrap().text();
        assert_eq!(text(status(0, 1, 78, 12_000)), "Quedan 3 h 20 min");
        assert_eq!(text(status(0, 4, 4, 600)), "Quedan 10 min");
        assert_eq!(text(status(0, 1, 78, u32::MAX)), "Con batería");
        assert_eq!(text(status(1, 8, 40, u32::MAX)), "Cargando");
        assert_eq!(text(status(1, 1, 100, u32::MAX)), "Cargada");
        assert_eq!(text(status(1, 1, 80, u32::MAX)), "Enchufado, sin cargar");
    }
}
