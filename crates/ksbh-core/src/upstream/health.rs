use std::sync::atomic::{AtomicU8, Ordering};

/// ksbh-side health bucket for an `Endpoint`.
///
/// `Suspect` is treated as acceptable for traffic (it's the fallback tier
/// behind `Healthy`); only `Unhealthy` is rejected. This matches the ingress-nginx
/// convention where a single failure drops a peer to a "soft" tier but does not
/// immediately remove it from rotation.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthState {
    Healthy   = 0,
    Suspect   = 1,
    Unhealthy = 2,
}

impl HealthState {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Healthy,
            1 => Self::Suspect,
            _ => Self::Unhealthy,
        }
    }

    pub fn is_acceptable(self) -> bool {
        !matches!(self, Self::Unhealthy)
    }
}

/// A single atomic byte cell that holds a `HealthState`.
#[derive(Debug)]
pub struct AtomicHealthState {
    cell: AtomicU8,
}

impl AtomicHealthState {
    pub const fn new(initial: HealthState) -> Self {
        Self { cell: AtomicU8::new(initial as u8) }
    }

    pub fn load(&self) -> HealthState {
        HealthState::from_u8(self.cell.load(Ordering::Acquire))
    }

    pub fn load_cell(&self) -> u8 {
        self.cell.load(Ordering::Acquire)
    }

    pub fn store(&self, state: HealthState) {
        self.cell.store(state as u8, Ordering::Release);
    }
}

impl Default for AtomicHealthState {
    fn default() -> Self { Self::new(HealthState::Healthy) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_u8_round_trips() {
        assert_eq!(HealthState::from_u8(0), HealthState::Healthy);
        assert_eq!(HealthState::from_u8(1), HealthState::Suspect);
        assert_eq!(HealthState::from_u8(2), HealthState::Unhealthy);
        assert_eq!(HealthState::from_u8(255), HealthState::Unhealthy);
    }

    #[test]
    fn is_acceptable_excludes_unhealthy() {
        assert!(HealthState::Healthy.is_acceptable());
        assert!(HealthState::Suspect.is_acceptable());
        assert!(!HealthState::Unhealthy.is_acceptable());
    }

    #[test]
    fn atomic_cell_round_trip() {
        let cell = AtomicHealthState::new(HealthState::Healthy);
        assert_eq!(cell.load(), HealthState::Healthy);
        cell.store(HealthState::Suspect);
        assert_eq!(cell.load(), HealthState::Suspect);
        cell.store(HealthState::Unhealthy);
        assert_eq!(cell.load(), HealthState::Unhealthy);
    }
}