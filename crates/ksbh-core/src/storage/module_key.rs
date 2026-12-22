use uuid::Uuid;

use super::map::{EncodeKey, StorageMapError};

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum StorageKey {
    ModuleSession {
        module_name: String,
        session_id: Uuid,
        key: String,
    },
    ModuleShared {
        module_name: String,
        key: String,
    },
}

impl EncodeKey for StorageKey {
    /// Format: "ksbh", a format version byte, a variant byte, then the variant's
    /// values. String values are prefixed with their big-endian u32 length.
    fn encode(&self) -> Result<Vec<u8>, StorageMapError> {
        let mut out: Vec<u8> = b"ksbh".to_vec();

        out.push(1);

        match self {
            Self::ModuleSession {
                module_name,
                session_id,
                key,
            } => {
                out.push(1);
                push_str_with_u32_size_prefix(&mut out, module_name)?;
                out.extend_from_slice(session_id.as_bytes());
                push_str_with_u32_size_prefix(&mut out, key)?;
            }
            Self::ModuleShared { module_name, key } => {
                out.push(2);
                push_str_with_u32_size_prefix(&mut out, module_name)?;
                push_str_with_u32_size_prefix(&mut out, key)?;
            }
        };

        Ok(out)
    }
}

fn push_str_with_u32_size_prefix(out: &mut Vec<u8>, value: &str) -> Result<(), StorageMapError> {
    let length = u32::try_from(value.len()).map_err(|_error| StorageMapError::KeyTooLarge)?;

    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(value.as_bytes());

    Ok(())
}
