//! The `client` interface modules import.

use ::std::time::Instant;

use ksbh_modules_runtime::{ksbh::module::client as wit_client, prelude::Capability};

use crate::clients::Counts;

use super::ModuleStoreState;

impl wit_client::Host for ModuleStoreState {
    async fn get(
        &mut self,
        scope: wit_client::Scope,
    ) -> wasmtime::Result<Option<wit_client::Info>> {
        let keys = self.require_call(&[Capability::Client])?.client_keys;
        let key = match scope {
            wit_client::Scope::Session => keys.session,
            wit_client::Scope::Address => Some(keys.address),
            wit_client::Scope::Network => Some(keys.network),
        };
        let Some(key) = key else {
            return Ok(None);
        };
        let Some(info) = self.clients.get(&key, Instant::now()) else {
            return Ok(None);
        };
        let counts = |counts: Counts| wit_client::Counts {
            requests: counts.requests,
            success: counts.success,
            client_errors: counts.client_errors,
            missing_paths: counts.missing_paths,
            server_errors: counts.server_errors,
            blocked: counts.blocked,
        };

        Ok(Some(wit_client::Info {
            id: format!("{:032x}", u128::from_be_bytes(key)),
            recent: counts(info.recent),
            history: counts(info.history),
            age_seconds: info.age.as_secs(),
            distinct_addresses: info.distinct_addresses,
        }))
    }

    async fn fingerprints(&mut self) -> wasmtime::Result<wit_client::Fingerprint> {
        let keys = self.require_call(&[Capability::Client])?.client_keys;
        let asn = self.clients.signals.asn(keys.ip);

        Ok(wit_client::Fingerprint {
            ja4: keys
                .ja4
                .map(|ja4| String::from_utf8_lossy(&ja4).into_owned()),
            asn: asn.map(|(number, organization)| wit_client::Asn {
                number,
                organization,
            }),
        })
    }

    async fn add(
        &mut self,
        scope: wit_client::Scope,
        name: String,
        amount: f64,
    ) -> wasmtime::Result<()> {
        let keys = self.require_call(&[Capability::Client])?.client_keys;
        let key = match scope {
            wit_client::Scope::Session => keys.session,
            wit_client::Scope::Address => Some(keys.address),
            wit_client::Scope::Network => Some(keys.network),
        };
        if let Some(key) = key {
            self.clients.add_signal(&key, &name, amount, Instant::now());
        }

        Ok(())
    }

    async fn signal(&mut self, scope: wit_client::Scope, name: String) -> wasmtime::Result<f64> {
        let keys = self.require_call(&[Capability::Client])?.client_keys;
        let key = match scope {
            wit_client::Scope::Session => keys.session,
            wit_client::Scope::Address => Some(keys.address),
            wit_client::Scope::Network => Some(keys.network),
        };

        Ok(key.map_or(0.0, |key| self.clients.signal(&key, &name, Instant::now())))
    }
}
