use ksbh_modules_abi::types::{
    KSBHBytes, KSBHKVString, KSBHModuleDecision, KSBHSliceKVStrings, KSBHSliceStrings, KSBHString,
    ModuleResponse,
};

#[derive(Debug, Default)]
pub struct RequestModifications {
    pub headers: Vec<(String, Option<String>)>,
    pub body: Option<Vec<u8>>,
}

#[repr(C)]
pub struct SdkOwnedModuleResponse {
    // Important for abi to be first field so it can be converted back into abi type.
    abi: ksbh_modules_abi::types::ModuleResponse,
    body_owner: Option<Box<[u8]>>,
    header_entries: Box<[ksbh_modules_abi::types::KSBHKVString]>,
    header_key_owners: Vec<Box<[u8]>>,
    header_value_owners: Vec<Box<[u8]>>,
    modified_header_entries: Box<[KSBHKVString]>,
    modified_header_key_owners: Vec<Box<[u8]>>,
    modified_header_value_owners: Vec<Box<[u8]>>,
    removed_header_entries: Box<[KSBHString]>,
    removed_header_key_owners: Vec<Box<[u8]>>,
    modified_body_owner: Option<Box<[u8]>>,
}

impl SdkOwnedModuleResponse {
    fn new(
        decision: KSBHModuleDecision,
        header_map: Option<http::HeaderMap>,
        body_owner: Option<Vec<u8>>,
        status_code: Option<http::StatusCode>,
    ) -> Self {
        let mut header_entries = vec![];
        let mut header_key_owners = vec![];
        let mut header_value_owners = vec![];

        if let Some(headers) = header_map {
            let mut last_name: Option<http::HeaderName> = None;

            for (maybe_name, value) in headers {
                let name = match maybe_name {
                    Some(name) => {
                        last_name = Some(name.clone());
                        name
                    }
                    None => match last_name.as_ref() {
                        Some(name) => name.clone(),
                        None => continue,
                    },
                };

                let key_box = name.as_str().as_bytes().to_vec().into_boxed_slice();
                let value_box = value.as_bytes().to_vec().into_boxed_slice();

                header_entries.push(KSBHKVString {
                    key: KSBHString {
                        inner: KSBHBytes {
                            ptr: key_box.as_ptr(),
                            len: key_box.len(),
                        },
                    },
                    value: KSBHString {
                        inner: KSBHBytes {
                            ptr: value_box.as_ptr(),
                            len: value_box.len(),
                        },
                    },
                });

                header_key_owners.push(key_box);
                header_value_owners.push(value_box);
            }
        }

        let header_entries = header_entries.into_boxed_slice();

        Self {
            abi: ModuleResponse {
                body: KSBHBytes {
                    ptr: body_owner.as_ref().map_or(std::ptr::null(), |b| b.as_ptr()),
                    len: body_owner.as_ref().map_or(0, |b| b.len()),
                },
                decision,
                headers: KSBHSliceKVStrings {
                    ptr: header_entries.as_ptr(),
                    len: header_entries.len(),
                },
                status_code: status_code.unwrap_or(http::StatusCode::OK).as_u16(),
                modified_headers: KSBHSliceKVStrings {
                    ptr: std::ptr::null(),
                    len: 0,
                },
                removed_headers: KSBHSliceStrings {
                    ptr: std::ptr::null(),
                    len: 0,
                },
                modified_body: KSBHBytes {
                    ptr: std::ptr::null(),
                    len: 0,
                },
            },
            body_owner: body_owner.map(|b| b.into_boxed_slice()),
            header_entries,
            header_key_owners,
            header_value_owners,
            modified_header_entries: Box::new([]),
            modified_header_key_owners: vec![],
            modified_header_value_owners: vec![],
            removed_header_entries: Box::new([]),
            removed_header_key_owners: vec![],
            modified_body_owner: None,
        }
    }

    pub fn new_empty(decision: Option<KSBHModuleDecision>) -> Self {
        Self::new(
            decision.unwrap_or(KSBHModuleDecision::Pass),
            None,
            None,
            None,
        )
    }

    pub fn from_http_response(
        decision: Option<KSBHModuleDecision>,
        http_response: Option<http::Response<bytes::Bytes>>,
    ) -> Self {
        if let Some(http_response) = http_response {
            Self::new(
                decision.unwrap_or(KSBHModuleDecision::Pass),
                Some(http_response.headers().to_owned()),
                Some(http_response.body().to_owned().to_vec()),
                Some(http_response.status()),
            )
        } else {
            Self::new_empty(decision)
        }
    }

    pub fn new_pass(_module_name: &str) -> Self {
        Self::new_empty(Some(KSBHModuleDecision::Pass))
    }

    pub fn new_stop(_module_name: &str, response: Option<http::Response<bytes::Bytes>>) -> Self {
        Self::from_http_response(Some(KSBHModuleDecision::Stop), response)
    }

    pub fn new_error(_module_name: &str, response: Option<http::Response<bytes::Bytes>>) -> Self {
        Self::from_http_response(Some(KSBHModuleDecision::Error), response)
    }

    pub fn new_pass_modified(_module_name: &str, modifications: RequestModifications) -> Self {
        let mut set_entries: Vec<KSBHKVString> = vec![];
        let mut set_key_owners: Vec<Box<[u8]>> = vec![];
        let mut set_value_owners: Vec<Box<[u8]>> = vec![];
        let mut remove_entries: Vec<KSBHString> = vec![];
        let mut remove_key_owners: Vec<Box<[u8]>> = vec![];

        for (name, value) in modifications.headers {
            match value {
                Some(v) => {
                    let key_box = name.into_bytes().into_boxed_slice();
                    let value_box = v.into_bytes().into_boxed_slice();

                    set_entries.push(KSBHKVString {
                        key: KSBHString {
                            inner: KSBHBytes {
                                ptr: key_box.as_ptr(),
                                len: key_box.len(),
                            },
                        },
                        value: KSBHString {
                            inner: KSBHBytes {
                                ptr: value_box.as_ptr(),
                                len: value_box.len(),
                            },
                        },
                    });

                    set_key_owners.push(key_box);
                    set_value_owners.push(value_box);
                }
                None => {
                    let key_box = name.into_bytes().into_boxed_slice();

                    remove_entries.push(KSBHString {
                        inner: KSBHBytes {
                            ptr: key_box.as_ptr(),
                            len: key_box.len(),
                        },
                    });

                    remove_key_owners.push(key_box);
                }
            }
        }

        let set_slice = set_entries.into_boxed_slice();
        let remove_slice = remove_entries.into_boxed_slice();

        let modified_headers_ptr = set_slice.as_ptr();
        let modified_headers_len = set_slice.len();
        let removed_headers_ptr = remove_slice.as_ptr();
        let removed_headers_len = remove_slice.len();

        let modified_body_owner = modifications.body.map(|b| b.into_boxed_slice());
        let modified_body = match &modified_body_owner {
            Some(body) => KSBHBytes {
                ptr: body.as_ptr(),
                len: body.len(),
            },
            None => KSBHBytes {
                ptr: std::ptr::null(),
                len: 0,
            },
        };

        Self {
            abi: ModuleResponse {
                body: KSBHBytes {
                    ptr: std::ptr::null(),
                    len: 0,
                },
                decision: KSBHModuleDecision::PassModified,
                headers: KSBHSliceKVStrings {
                    ptr: modified_headers_ptr,
                    len: modified_headers_len,
                },
                status_code: 0,
                modified_headers: KSBHSliceKVStrings {
                    ptr: modified_headers_ptr,
                    len: modified_headers_len,
                },
                removed_headers: KSBHSliceStrings {
                    ptr: removed_headers_ptr,
                    len: removed_headers_len,
                },
                modified_body,
            },
            body_owner: None,
            header_entries: Box::new([]),
            header_key_owners: vec![],
            header_value_owners: vec![],
            modified_header_entries: set_slice,
            modified_header_key_owners: set_key_owners,
            modified_header_value_owners: set_value_owners,
            removed_header_entries: remove_slice,
            removed_header_key_owners: remove_key_owners,
            modified_body_owner,
        }
    }

    pub fn to_abi(self) -> *mut ModuleResponse {
        let owned_ptr = Box::into_raw(Box::new(self));
        owned_ptr as *mut ModuleResponse
    }
}

pub unsafe fn free_module_response_owned(ptr: *mut ModuleResponse) {
    if ptr.is_null() {
        return;
    }

    unsafe {
        let owned_ptr = ptr as *mut SdkOwnedModuleResponse;
        drop(Box::from_raw(owned_ptr));
    }
}
