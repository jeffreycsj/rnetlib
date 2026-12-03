use crate::metrics::AdmissionRejectReason;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum IpKey {
    V4([u8; 4]),
    V6([u8; 16]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AdmissionReject {
    Active,
    Rate,
    Table,
}

impl AdmissionReject {
    pub(crate) const fn metric_reason(self) -> AdmissionRejectReason {
        match self {
            Self::Active => AdmissionRejectReason::IpActiveLimit,
            Self::Rate => AdmissionRejectReason::IpRateLimit,
            Self::Table => AdmissionRejectReason::IpTableLimit,
        }
    }
}

#[derive(Debug)]
struct Entry {
    active: usize,
    tokens: f64,
    updated_at: Instant,
}

#[derive(Debug)]
struct AdmissionInner {
    entries: Mutex<std::collections::HashMap<IpKey, Entry>>,
    max_active: usize,
    refill_per_second: u32,
    burst: u32,
    max_entries: usize,
    ipv6_prefix_bits: u8,
}

#[derive(Clone, Debug)]
pub(crate) struct AdmissionController(Arc<AdmissionInner>);

#[derive(Debug)]
pub(crate) struct AdmissionPermit {
    owner: Weak<AdmissionInner>,
    key: IpKey,
}

impl AdmissionController {
    pub(crate) fn new(
        max_active: usize,
        refill_per_second: u32,
        burst: u32,
        max_entries: usize,
        ipv6_prefix_bits: u8,
    ) -> Self {
        Self(Arc::new(AdmissionInner {
            entries: Mutex::new(std::collections::HashMap::new()),
            max_active,
            refill_per_second,
            burst,
            max_entries,
            ipv6_prefix_bits,
        }))
    }

    pub(crate) fn try_acquire(&self, ip: IpAddr) -> Result<AdmissionPermit, AdmissionReject> {
        self.try_acquire_at(ip, Instant::now())
    }

    fn try_acquire_at(&self, ip: IpAddr, now: Instant) -> Result<AdmissionPermit, AdmissionReject> {
        let key = ip_key(ip, self.0.ipv6_prefix_bits);
        let mut entries = self.0.entries.lock().expect("IP admission table poisoned");
        if !entries.contains_key(&key) && entries.len() >= self.0.max_entries {
            entries.retain(|_, entry| {
                // Idle entries retain their rate-limit debt until enough monotonic time has
                // passed. Reclaiming them earlier would let IP churn bypass the token bucket.
                if entry.active != 0 {
                    return true;
                }
                refill(entry, now, self.0.refill_per_second, self.0.burst);
                entry.tokens < f64::from(self.0.burst)
            });
            if entries.len() >= self.0.max_entries {
                return Err(AdmissionReject::Table);
            }
        }
        let entry = entries.entry(key).or_insert(Entry {
            active: 0,
            tokens: f64::from(self.0.burst),
            updated_at: now,
        });
        refill(entry, now, self.0.refill_per_second, self.0.burst);
        if entry.active >= self.0.max_active {
            return Err(AdmissionReject::Active);
        }
        if entry.tokens < 1.0 {
            return Err(AdmissionReject::Rate);
        }
        entry.tokens -= 1.0;
        entry.active += 1;
        Ok(AdmissionPermit {
            owner: Arc::downgrade(&self.0),
            key,
        })
    }
}

impl Drop for AdmissionPermit {
    fn drop(&mut self) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut entries = owner.entries.lock().expect("IP admission table poisoned");
        if let Some(entry) = entries.get_mut(&self.key) {
            entry.active = entry.active.saturating_sub(1);
        }
    }
}

fn refill(entry: &mut Entry, now: Instant, rate: u32, burst: u32) {
    let elapsed = now
        .saturating_duration_since(entry.updated_at)
        .as_secs_f64();
    entry.tokens = (entry.tokens + elapsed * f64::from(rate)).min(f64::from(burst));
    entry.updated_at = entry.updated_at.max(now);
}

fn ip_key(ip: IpAddr, ipv6_prefix_bits: u8) -> IpKey {
    match ip.to_canonical() {
        IpAddr::V4(ip) => IpKey::V4(ip.octets()),
        IpAddr::V6(ip) => {
            let mut octets = ip.octets();
            let prefix = ipv6_prefix_bits.min(128);
            let whole = usize::from(prefix / 8);
            let remainder = prefix % 8;
            if remainder != 0 && whole < octets.len() {
                octets[whole] &= u8::MAX << (8 - remainder);
            }
            let clear_from = whole + usize::from(remainder != 0);
            octets[clear_from..].fill(0);
            IpKey::V6(octets)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AdmissionController, AdmissionReject};
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::{Duration, Instant};

    #[test]
    fn admission_enforces_active_and_rate_limits_and_recovers() {
        let controller = AdmissionController::new(1, 1, 2, 16, 64);
        let ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        let now = Instant::now();

        let first = controller.try_acquire_at(ip, now).unwrap();
        assert_eq!(
            controller.try_acquire_at(ip, now).unwrap_err(),
            AdmissionReject::Active
        );
        drop(first);
        let second = controller.try_acquire_at(ip, now).unwrap();
        drop(second);
        assert_eq!(
            controller.try_acquire_at(ip, now).unwrap_err(),
            AdmissionReject::Rate
        );
        assert!(controller
            .try_acquire_at(ip, now + Duration::from_secs(1))
            .is_ok());
    }
    #[test]
    fn full_table_reclaims_only_idle_refilled_buckets() {
        let controller = AdmissionController::new(1, 1, 1, 1, 64);
        let now = Instant::now();
        let first = controller
            .try_acquire_at("192.0.2.1".parse().unwrap(), now)
            .unwrap();
        let other = "192.0.2.2".parse().unwrap();
        assert_eq!(
            controller
                .try_acquire_at(other, now + Duration::from_secs(2))
                .unwrap_err(),
            AdmissionReject::Table
        );
        drop(first);
        assert_eq!(
            controller.try_acquire_at(other, now).unwrap_err(),
            AdmissionReject::Table
        );
        assert!(controller
            .try_acquire_at(other, now + Duration::from_secs(2))
            .is_ok());
    }

    #[test]
    fn mapped_ipv4_uses_ipv4_identity_not_the_shared_ipv6_prefix() {
        let controller = AdmissionController::new(1, 100, 100, 8, 64);
        let now = Instant::now();
        let _first = controller
            .try_acquire_at("::ffff:192.0.2.1".parse().unwrap(), now)
            .unwrap();
        let _second = controller
            .try_acquire_at("::ffff:192.0.2.2".parse().unwrap(), now)
            .unwrap();
        assert_eq!(
            controller
                .try_acquire_at("192.0.2.1".parse().unwrap(), now)
                .unwrap_err(),
            AdmissionReject::Active
        );
        let _native = controller
            .try_acquire_at("2001:db8::1".parse().unwrap(), now)
            .unwrap();
        assert_eq!(
            controller
                .try_acquire_at("2001:db8::2".parse().unwrap(), now)
                .unwrap_err(),
            AdmissionReject::Active
        );
    }
}
