//! Machine idle detection for quiet automatic updates.

pub const IDLE_THRESHOLD_SECS: u64 = 15 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenState {
    Absent,
    Busy,
    Normal,
}

/// Pure decision function: locked/absent screen is immediately idle; busy/fullscreen/presentation
/// or a query error is never idle; a normal screen requires at least 15 minutes without input.
pub fn is_idle(screen: Option<ScreenState>, idle_secs: Option<u64>) -> bool {
    match screen {
        Some(ScreenState::Absent) => true,
        Some(ScreenState::Normal) => idle_secs.is_some_and(|s| s >= IDLE_THRESHOLD_SECS),
        Some(ScreenState::Busy) | None => false,
    }
}

/// Computes elapsed seconds from 32-bit `GetTickCount` values, handling wraparound.
pub fn idle_secs_from_ticks(now_tick: u32, last_input_tick: u32) -> u64 {
    u64::from(now_tick.wrapping_sub(last_input_tick)) / 1000
}

#[cfg(windows)]
fn query_screen_state() -> Option<ScreenState> {
    use windows::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE,
        QUNS_RUNNING_D3D_FULL_SCREEN,
    };

    // SAFETY: `SHQueryUserNotificationState` takes no borrowed pointers.
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) if state == QUNS_NOT_PRESENT => Some(ScreenState::Absent),
        Ok(state)
            if state == QUNS_BUSY
                || state == QUNS_RUNNING_D3D_FULL_SCREEN
                || state == QUNS_PRESENTATION_MODE =>
        {
            Some(ScreenState::Busy)
        }
        Ok(_) => Some(ScreenState::Normal),
        Err(_) => None,
    }
}

#[cfg(windows)]
fn query_idle_secs() -> Option<u64> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info.cbSize` is initialized as required by `GetLastInputInfo`.
    // Read `GetLastInputInfo` before `GetTickCount` so `now_tick` never precedes `info.dwTime`.
    let ok = unsafe { GetLastInputInfo(&mut info).as_bool() };
    if !ok {
        return None;
    }
    let now_tick = unsafe { GetTickCount() };
    Some(idle_secs_from_ticks(now_tick, info.dwTime))
}

#[cfg(windows)]
pub fn is_machine_idle() -> bool {
    let screen = query_screen_state();
    let idle_secs = if screen == Some(ScreenState::Normal) {
        query_idle_secs()
    } else {
        None
    };
    is_idle(screen, idle_secs)
}

#[cfg(not(windows))]
pub fn is_machine_idle() -> bool {
    false
}

#[tauri::command]
pub fn get_machine_idle() -> bool {
    is_machine_idle()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_idle_covers_all_screen_states_and_threshold() {
        // Locked / absent screen is idle immediately regardless of input age.
        assert!(is_idle(Some(ScreenState::Absent), None));
        assert!(is_idle(Some(ScreenState::Absent), Some(0)));

        // Busy / fullscreen / presentation is never idle even after hours.
        assert!(!is_idle(Some(ScreenState::Busy), Some(0)));
        assert!(!is_idle(Some(ScreenState::Busy), Some(IDLE_THRESHOLD_SECS)));
        assert!(!is_idle(Some(ScreenState::Busy), Some(24 * 3600)));

        // Query error is never idle.
        assert!(!is_idle(None, Some(IDLE_THRESHOLD_SECS)));
        assert!(!is_idle(None, None));

        // Normal screen requires >= 15 minutes without input.
        assert!(!is_idle(Some(ScreenState::Normal), None));
        assert!(!is_idle(Some(ScreenState::Normal), Some(0)));
        assert!(!is_idle(
            Some(ScreenState::Normal),
            Some(IDLE_THRESHOLD_SECS - 1)
        ));
        assert!(is_idle(
            Some(ScreenState::Normal),
            Some(IDLE_THRESHOLD_SECS)
        ));
        assert!(is_idle(
            Some(ScreenState::Normal),
            Some(IDLE_THRESHOLD_SECS + 600)
        ));
    }

    #[test]
    fn idle_secs_from_ticks_handles_normal_and_32bit_wrap() {
        assert_eq!(idle_secs_from_ticks(10_000, 10_000), 0);
        assert_eq!(idle_secs_from_ticks(910_000, 10_000), 900);
        assert_eq!(idle_secs_from_ticks(909_999, 10_000), 899);

        // 32-bit GetTickCount wraparound (~49.7 days): 500s before wrap + 400s after wrap = 900s.
        let before_wrap = u32::MAX - 500_000;
        let after_wrap = 400_000;
        assert_eq!(idle_secs_from_ticks(after_wrap, before_wrap), 900);

        // Short span across wraparound: 10s before + 5s after = 15s (not idle).
        assert_eq!(idle_secs_from_ticks(5_000, u32::MAX - 10_000), 15);
    }
}
