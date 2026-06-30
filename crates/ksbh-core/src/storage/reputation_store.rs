use std::net::IpAddr;

use blake3::Hasher as Blake3Hasher;

use crate::storage::{module_session_key::ModuleSessionKey, redis_hashmap::RedisHashMap};

const REPUTATION_MODULE_NAME: &str = "_ksbh_internal:reputation";
const REPUTATION_GOOD_BOY_DELTA: u64 = 50;

#[derive(Clone)]
pub struct ReputationStore {
    map: crate::KsbhArc<RedisHashMap<ModuleSessionKey, crate::KsbhVec<u8>>>,
}

impl ReputationStore {
    pub fn new(map: crate::KsbhArc<RedisHashMap<ModuleSessionKey, crate::KsbhVec<u8>>>) -> Self {
        Self { map }
    }

    fn bucket_session_id(kind: &str, bytes: &[u8]) -> uuid::Uuid {
        let mut hasher = Blake3Hasher::new();
        hasher.update(b"ksbh:reputation:");
        hasher.update(kind.as_bytes());
        hasher.update(&[0]);
        hasher.update(bytes);

        let mut session_id = [0u8; 16];
        session_id.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
        uuid::Uuid::from_bytes(session_id)
    }

    fn bucket_key(kind: &str, bytes: &[u8]) -> ModuleSessionKey {
        ModuleSessionKey::new(REPUTATION_MODULE_NAME, Self::bucket_session_id(kind, bytes))
    }

    fn identity_key(reputation_key: [u8; 32]) -> ModuleSessionKey {
        Self::bucket_key("identity", &reputation_key)
    }

    fn ip_key(client_ip: IpAddr) -> ModuleSessionKey {
        let ip_bytes = match client_ip {
            IpAddr::V4(ipv4) => ipv4.octets().to_vec(),
            IpAddr::V6(ipv6) => ipv6.octets().to_vec(),
        };
        Self::bucket_key("ip", &ip_bytes)
    }

    fn encode_score(score: u64) -> crate::KsbhVec<u8> {
        score.to_le_bytes().to_vec().into()
    }

    fn decode_score(bytes: &[u8]) -> Option<u64> {
        let array: [u8; 8] = bytes.try_into().ok()?;
        Some(u64::from_le_bytes(array))
    }

    fn get_bucket_score(&self, key: &ModuleSessionKey) -> u64 {
        self.map
            .get_hot_or_cold_sync(key)
            .and_then(|bytes| Self::decode_score(bytes.as_slice()))
            .unwrap_or(0)
    }

    fn set_bucket_score(&self, key: ModuleSessionKey, score: u64) {
        let encoded = Self::encode_score(score);
        let _ = self.map.set_redis(&key, &encoded);
        let _ = self.map.set_sync(key, encoded);
    }

    fn update_bucket_score(&self, key: ModuleSessionKey, delta: u64) {
        let current = self.get_bucket_score(&key);
        let updated = current.saturating_add(delta);
        self.set_bucket_score(key, updated);
    }

    fn lower_bucket_score(&self, key: ModuleSessionKey, delta: u64) {
        let current = self.get_bucket_score(&key);
        let updated = current.saturating_sub(delta);
        self.set_bucket_score(key, updated);
    }

    pub fn observe(&self, reputation_key: [u8; 32], client_ip: Option<IpAddr>, delta: u64) {
        self.update_bucket_score(Self::identity_key(reputation_key), delta);
        if let Some(client_ip) = client_ip {
            self.update_bucket_score(Self::ip_key(client_ip), delta);
        }
    }

    pub fn good_boy(&self, reputation_key: [u8; 32]) {
        self.lower_bucket_score(
            Self::identity_key(reputation_key),
            REPUTATION_GOOD_BOY_DELTA,
        );
    }

    pub fn get_score(&self, reputation_key: [u8; 32], client_ip: Option<IpAddr>) -> u64 {
        let identity_score = self.get_bucket_score(&Self::identity_key(reputation_key));
        let ip_score = client_ip
            .map(Self::ip_key)
            .map(|key| self.get_bucket_score(&key))
            .unwrap_or(0);
        identity_score.max(ip_score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::redis_hashmap::RedisHashMap;

    fn make_store() -> ReputationStore {
        let map: RedisHashMap<ModuleSessionKey, crate::KsbhVec<u8>> =
            RedisHashMap::new(None, None, None);
        ReputationStore::new(crate::KsbhArc::new(map))
    }

    #[test]
    fn reputation_score_uses_max_of_identity_and_ip_buckets() {
        let store = make_store();
        let reputation_key = [7u8; 32];
        let client_ip = Some(IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 10)));

        store.observe(reputation_key, None, 10);
        store.observe(reputation_key, client_ip, 5);

        assert_eq!(store.get_score(reputation_key, client_ip), 15);
    }

    #[test]
    fn reputation_good_boy_only_lowers_identity_bucket() {
        let store = make_store();
        let reputation_key = [9u8; 32];
        let client_ip = Some(IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 11)));

        store.observe(reputation_key, client_ip, 20);
        store.good_boy(reputation_key);

        assert_eq!(store.get_score(reputation_key, client_ip), 20);
    }
}
