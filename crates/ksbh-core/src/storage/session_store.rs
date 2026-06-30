use crate::storage::{module_session_key::ModuleSessionKey, redis_hashmap::RedisHashMap};

const GLOBAL_PREFIX: &str = "_ksbh_global";

#[derive(Clone)]
pub struct SessionStore {
    map: crate::KsbhArc<RedisHashMap<ModuleSessionKey, crate::KsbhVec<u8>>>,
}

impl SessionStore {
    pub fn new(map: crate::KsbhArc<RedisHashMap<ModuleSessionKey, crate::KsbhVec<u8>>>) -> Self {
        Self { map }
    }

    pub fn map(&self) -> crate::KsbhArc<RedisHashMap<ModuleSessionKey, crate::KsbhVec<u8>>> {
        self.map.clone()
    }

    fn session_key(module: &str, session_id: uuid::Uuid, key: &str) -> ModuleSessionKey {
        ModuleSessionKey::new(&format!("{module}:{key}"), session_id)
    }

    pub fn get(
        &self,
        module: &str,
        session_id: uuid::Uuid,
        key: &str,
    ) -> Option<crate::KsbhVec<u8>> {
        self.map
            .get_hot_or_cold_sync(&Self::session_key(module, session_id, key))
    }

    pub fn set(
        &self,
        module: &str,
        session_id: uuid::Uuid,
        key: &str,
        value: crate::KsbhVec<u8>,
        ttl_secs: Option<u64>,
    ) {
        let mk = Self::session_key(module, session_id, key);
        match ttl_secs {
            Some(ttl) => {
                self.map.set_with_ttl_sync(mk, value, ttl);
            }
            None => {
                self.map.set_sync(mk, value);
            }
        }
    }

    pub fn delete(&self, module: &str, session_id: uuid::Uuid, key: &str) {
        let mk = Self::session_key(module, session_id, key);
        self.map.remove_sync(&mk);
    }
}

#[derive(Clone)]
pub struct GlobalStore {
    map: crate::KsbhArc<RedisHashMap<ModuleSessionKey, crate::KsbhVec<u8>>>,
}

impl GlobalStore {
    pub fn new(map: crate::KsbhArc<RedisHashMap<ModuleSessionKey, crate::KsbhVec<u8>>>) -> Self {
        Self { map }
    }

    fn global_key(key: &str) -> ModuleSessionKey {
        ModuleSessionKey::new(&format!("{GLOBAL_PREFIX}:{key}"), uuid::Uuid::nil())
    }

    pub fn get(&self, key: &str) -> Option<crate::KsbhVec<u8>> {
        self.map.get_hot_or_cold_sync(&Self::global_key(key))
    }

    pub fn set(&self, key: &str, value: crate::KsbhVec<u8>, ttl_secs: Option<u64>) {
        let gk = Self::global_key(key);
        match ttl_secs {
            Some(ttl) => {
                self.map.set_with_ttl_sync(gk, value, ttl);
            }
            None => {
                self.map.set_sync(gk, value);
            }
        }
    }

    pub fn delete(&self, key: &str) {
        let gk = Self::global_key(key);
        self.map.remove_sync(&gk);
    }
}
