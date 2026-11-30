//! Transfer speed and time left for copy progress.

use std::time::Instant;

/// Measures speed from the first progress report on, so time spent before
/// the first file (opening the device, reading the database) does not count.
#[derive(Default)]
pub struct Rate {
    first: Option<(Instant, u64)>,
}

impl Rate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed `(bytes_done, bytes_total)`; returns e.g. "780 kB/s, 0:46 left"
    /// once there is something to measure.
    pub fn update(&mut self, done: u64, total: u64) -> Option<String> {
        self.update_at(Instant::now(), done, total)
    }

    fn update_at(&mut self, now: Instant, done: u64, total: u64) -> Option<String> {
        let (t0, d0) = *self.first.get_or_insert((now, done));
        let secs = now.duration_since(t0).as_secs_f64();
        if done <= d0 || secs < 0.5 {
            return None;
        }
        let bps = (done - d0) as f64 / secs;
        let left = total.saturating_sub(done) as f64 / bps;
        Some(format!("{}, {} left", speed(bps), clock(left)))
    }
}

fn speed(bps: f64) -> String {
    if bps >= 1e6 { format!("{:.2} MB/s", bps / 1e6) } else { format!("{:.0} kB/s", bps / 1e3) }
}

fn clock(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn measures_from_first_report() {
        let t0 = Instant::now();
        let mut r = Rate::new();
        // 3 MB were already done before the first report: not counted.
        assert_eq!(r.update_at(t0, 3_000_000, 10_000_000), None);
        assert_eq!(r.update_at(t0 + Duration::from_millis(100), 3_100_000, 10_000_000), None);
        // 1 MB in 2 s = 500 kB/s; 6 MB left = 12 s
        let s = r.update_at(t0 + Duration::from_secs(2), 4_000_000, 10_000_000).unwrap();
        assert_eq!(s, "500 kB/s, 0:12 left");
        let s = r.update_at(t0 + Duration::from_secs(2), 10_000_000, 4_010_000_000).unwrap();
        assert_eq!(s, "3.50 MB/s, 19:03 left");
    }
}
