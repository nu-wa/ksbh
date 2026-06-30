use std::net::IpAddr;

use crate::metrics::runtime_signals::RuntimeSignalReader;
use crate::storage::{
    reputation_store::ReputationStore,
    session_store::{GlobalStore, SessionStore},
};

pub(crate) struct ActiveModuleCall {
    pub(crate) module_name: String,
    pub(crate) session_id: uuid::Uuid,
    pub(crate) reputation_key: [u8; 32],
    pub(crate) client_ip: Option<IpAddr>,
    pub(crate) session_store: SessionStore,
    pub(crate) global_store: GlobalStore,
    pub(crate) reputation_store: ReputationStore,
    pub(crate) signals: crate::KsbhArc<dyn RuntimeSignalReader>,
}

impl ActiveModuleCall {
    pub(crate) fn new(
        module_name: String,
        session_id: uuid::Uuid,
        reputation_key: [u8; 32],
        client_ip: Option<IpAddr>,
        session_store: SessionStore,
        global_store: GlobalStore,
        signals: crate::KsbhArc<dyn RuntimeSignalReader>,
    ) -> Self {
        let reputation_store = ReputationStore::new(session_store.map());
        Self {
            module_name,
            session_id,
            reputation_key,
            client_ip,
            session_store,
            global_store,
            reputation_store,
            signals,
        }
    }
}
