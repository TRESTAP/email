//! `max_per_minute`: a cap per sandbox instance and wall-clock minute.
//!
//! The platform keeps an installation's instances in a pool
//! (`concurrency`, default 4) and a guest has no state shared between
//! them, so the cap holds per instance: the installation as a whole sends
//! at most `concurrency × max_per_minute` a minute. For an exact cap set
//! the installation's `concurrency` to 1, or use the platform's function
//! limits (`trestap_function_limits`), which hold for the installation.

use std::cell::Cell;
use std::time::Duration;

use trestap::ext::ExtError;

thread_local! {
    /// (minute since the epoch, messages started in it).
    static WINDOW: Cell<(i64, u32)> = const { Cell::new((i64::MIN, 0)) };
}

/// Take one message from this minute's allowance, or ask to be called
/// again when the next minute starts.
pub fn admit(max_per_minute: Option<u32>, now_micros: i64) -> Result<(), ExtError> {
    let Some(max) = max_per_minute else {
        return Ok(());
    };
    let secs = now_micros.div_euclid(1_000_000);
    let minute = secs.div_euclid(60);
    WINDOW.with(|w| {
        let (m, n) = w.get();
        let n = if m == minute { n } else { 0 };
        if n >= max {
            let wait = 60 - secs.rem_euclid(60) as u64;
            return Err(ExtError::new(format!(
                "settings.max_per_minute ({max}) reached for this minute"
            ))
            .retry_after(Duration::from_secs(wait.max(1))));
        }
        w.set((minute, n + 1));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use trestap::ext::Retry;

    #[test]
    fn caps_each_minute() {
        let t0 = 1_767_607_200_000_000 + 50_000_000; // :50 past the minute
        assert!(admit(None, t0).is_ok());
        assert!(admit(Some(2), t0).is_ok());
        assert!(admit(Some(2), t0).is_ok());
        let e = admit(Some(2), t0).unwrap_err();
        assert_eq!(e.retry, Retry::After(Duration::from_secs(10)));
        assert!(admit(Some(2), t0 + 10_000_000).is_ok(), "a new minute");
    }
}
