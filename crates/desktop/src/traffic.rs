//! Physical-link counters: do not count VPN, bridges or veth traffic a second time.
use std::{collections::BTreeMap, fs, path::Path};
pub type Counters = BTreeMap<String, (u64, u64)>;
#[derive(Default)]
pub struct Sampler {
    previous: Option<(f64, Counters)>,
}
impl Sampler {
    pub fn sample(&mut self, now: f64, counters: Counters) -> Option<(f64, f64)> {
        let previous = self.previous.replace((now, counters.clone()))?;
        let elapsed = now - previous.0;
        if elapsed <= 0. || elapsed > 10. {
            return None;
        }
        let mut delta = (0u64, 0u64);
        let mut observed = false;
        for (name, (rx, tx)) in counters {
            if let Some((old_rx, old_tx)) = previous.1.get(&name)
                && let (Some(rx), Some(tx)) = (rx.checked_sub(*old_rx), tx.checked_sub(*old_tx))
            {
                delta.0 = delta.0.saturating_add(rx);
                delta.1 = delta.1.saturating_add(tx);
                observed = true;
            }
        }
        observed.then_some((delta.0 as f64 / elapsed, delta.1 as f64 / elapsed))
    }
}
pub fn read(root: &Path) -> Counters {
    let mut result = BTreeMap::new();
    let Ok(entries) = fs::read_dir(root) else {
        return result;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.join("device").exists() {
            continue;
        }
        let counter = |name| {
            fs::read_to_string(path.join("statistics").join(name))
                .ok()?
                .trim()
                .parse::<u64>()
                .ok()
        };
        if let (Some(rx), Some(tx)) = (counter("rx_bytes"), counter("tx_bytes")) {
            result.insert(entry.file_name().to_string_lossy().into_owned(), (rx, tx));
        }
    }
    result
}
pub fn format_rate(rate: Option<f64>) -> String {
    let Some(rate) = rate.filter(|n| n.is_finite() && *n >= 0.) else {
        return "—".into();
    };
    let (value, unit) = if rate >= 1_000_000_000. {
        (rate / 1_000_000_000., "GB/s")
    } else if rate >= 1_000_000. {
        (rate / 1_000_000., "MB/s")
    } else if rate >= 1_000. {
        (rate / 1_000., "kB/s")
    } else {
        (rate, "B/s")
    };
    if value < 10. && unit != "B/s" {
        format!("{value:.1} {unit}")
    } else {
        format!("{value:.0} {unit}")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rates_handle_reset_and_new_interfaces() {
        let mut s = Sampler::default();
        assert_eq!(
            s.sample(1., BTreeMap::from([("eth0".into(), (100, 50))])),
            None
        );
        assert_eq!(
            s.sample(
                3.,
                BTreeMap::from([
                    ("eth0".into(), (500, 150)),
                    ("wifi".into(), (999999, 999999))
                ])
            ),
            Some((200., 50.))
        );
        assert_eq!(
            s.sample(4., BTreeMap::from([("eth0".into(), (1, 1))])),
            None
        );
        assert_eq!(
            s.sample(20., BTreeMap::from([("eth0".into(), (100, 100))])),
            None
        );
        assert_eq!(s.sample(21., BTreeMap::new()), None);
    }
    #[test]
    fn physical_links_only_and_missing_counters_are_unknown() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["eth0", "wlan0", "tun0", "broken"] {
            let p = dir.path().join(name);
            fs::create_dir_all(p.join("statistics")).unwrap();
            if name != "tun0" {
                fs::create_dir(p.join("device")).unwrap();
            }
            fs::write(p.join("statistics/rx_bytes"), "123\n").unwrap();
            if name != "broken" {
                fs::write(p.join("statistics/tx_bytes"), "456\n").unwrap();
            }
        }
        assert_eq!(
            read(dir.path()),
            BTreeMap::from([("eth0".into(), (123, 456)), ("wlan0".into(), (123, 456))])
        );
    }
    #[test]
    fn decimal_units_and_unknown_are_explicit() {
        assert_eq!(format_rate(None), "—");
        assert_eq!(format_rate(Some(0.)), "0 B/s");
        assert_eq!(format_rate(Some(1_500_000.)), "1.5 MB/s");
        assert_eq!(format_rate(Some(f64::NAN)), "—");
    }
}
