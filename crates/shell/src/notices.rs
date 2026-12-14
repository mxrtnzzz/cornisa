//! The notifications Windows keeps. To call from a worker thread: some of it waits.

use windows::core::Result;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus as Access};
use windows::UI::Notifications::{NotificationKinds, UserNotification};

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub id: u32,
    pub app: String,
    /// Opens the application.
    pub target: String,
    pub title: String,
    pub text: String,
    /// When it arrived, in tenths of a microsecond since 1601.
    pub when: i64,
}

fn read(n: &UserNotification) -> Result<Notice> {
    let app = n.AppInfo()?;
    let mut lines = Vec::new();
    for b in n.Notification()?.Visual()?.Bindings()? {
        for t in b.GetTextElements()? {
            lines.push(t.Text()?.to_string().trim().to_owned());
        }
    }
    lines.retain(|l| !l.is_empty());
    let title = if lines.is_empty() { String::new() } else { lines.remove(0) };
    Ok(Notice {
        id: n.Id()?,
        app: app.DisplayInfo()?.DisplayName()?.to_string(),
        target: format!("shell:AppsFolder\\{}", app.AppUserModelId()?),
        title,
        text: lines.join("\n"),
        when: n.CreationTime()?.UniversalTime,
    })
}

/// Newest first. `None` when the user does not allow reading them.
pub fn list() -> Option<Vec<Notice>> {
    let listener = UserNotificationListener::Current().ok()?;
    if listener.GetAccessStatus().ok()? == Access::Unspecified {
        let _ = listener.RequestAccessAsync().and_then(|o| o.join());
    }
    if listener.GetAccessStatus().ok()? != Access::Allowed {
        return None;
    }
    let all = listener.GetNotificationsAsync(NotificationKinds::Toast).and_then(|o| o.join()).ok()?;
    // One that cannot be read, as of an application just removed, must not hide the rest.
    let mut out: Vec<Notice> = all.into_iter().filter_map(|n| read(&n).ok()).collect();
    out.sort_by_key(|n| std::cmp::Reverse(n.when));
    Some(out)
}

pub fn remove(ids: &[u32]) {
    if let Ok(l) = UserNotificationListener::Current() {
        ids.iter().for_each(|id| _ = l.RemoveNotification(*id));
    }
}

/// Now, in the same units as `Notice::when`.
pub fn now() -> i64 {
    let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    ((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64
}

/// "ahora", "hace 5 min", "hace 3 h", "ayer"…
pub fn ago(when: i64, now: i64) -> String {
    let minutes = (now - when).max(0) / 600_000_000;
    match minutes {
        0 => "ahora".into(),
        1..60 => format!("hace {minutes} min"),
        60..1440 => format!("hace {} h", minutes / 60),
        1440..2880 => "hace 1 día".into(),
        _ => format!("hace {} días", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_naturally() {
        let m = 600_000_000;
        let text = |minutes: i64| ago(0, minutes * m);
        assert_eq!([text(0), text(5), text(60), text(1500), text(4320)], ["ahora", "hace 5 min", "hace 1 h", "hace 1 día", "hace 3 días"]);
    }
}
