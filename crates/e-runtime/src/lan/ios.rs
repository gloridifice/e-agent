#![allow(unsafe_code)]

use std::ptr::{self, NonNull};

use anyhow::{ensure, Context, Result};
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFMutableDictionary, CFRetained, CFString, CFType,
};
use objc2_security::{
    errSecDuplicateItem, errSecItemNotFound, errSecSuccess, kSecAttrAccessible,
    kSecAttrAccessibleWhenUnlockedThisDeviceOnly, kSecAttrAccount, kSecAttrService,
    kSecAttrSynchronizable, kSecClass, kSecClassGenericPassword, kSecReturnAttributes,
    kSecReturnData, kSecValueData, SecItemAdd, SecItemCopyMatching,
};

use super::Identity;

fn item() -> CFRetained<CFMutableDictionary<CFString, CFType>> {
    let item = CFMutableDictionary::<CFString, CFType>::empty();
    // Security exports these immutable constants. Use the app's default access group.
    unsafe {
        item.add(kSecClass, kSecClassGenericPassword);
        item.add(kSecAttrService, &CFString::from_str("e.lan.visitor"));
        item.add(kSecAttrAccount, &CFString::from_str("identity-v1"));
        item.add(kSecAttrSynchronizable, CFBoolean::new(false));
    }
    item
}

pub(super) fn load_or_create() -> Result<Identity> {
    if let Some(identity) = load()? {
        return Ok(identity);
    }

    let der = Identity::generate()?;
    let attrs = item();
    // Add only: a concurrent creator may already have published its identity.
    let status = unsafe {
        attrs.add(
            kSecAttrAccessible,
            kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        );
        attrs.add(kSecValueData, &CFData::from_bytes(der.as_ref()));
        SecItemAdd(attrs.as_opaque(), ptr::null_mut())
    };
    ensure!(
        status == errSecSuccess || status == errSecDuplicateItem,
        "LAN identity Keychain add failed ({status})"
    );
    load()?.context("LAN identity missing after Keychain add")
}

fn load() -> Result<Option<Identity>> {
    let query = item();
    let mut result = ptr::null();
    // Request one attributes dictionary including data. Do not filter on
    // accessibility: an existing item with weaker protection is not absence.
    let status = unsafe {
        query.add(kSecReturnAttributes, CFBoolean::new(true));
        query.add(kSecReturnData, CFBoolean::new(true));
        SecItemCopyMatching(query.as_opaque(), &mut result)
    };
    if status == errSecItemNotFound {
        return Ok(None);
    }
    ensure!(
        status == errSecSuccess,
        "LAN identity Keychain read failed ({status})"
    );
    let result = NonNull::new(result.cast_mut()).context("missing Keychain result")?;
    // Copy returns an owned CF object; SecItem attribute keys are CFStrings.
    let result = unsafe { CFRetained::from_raw(result) };
    let attrs = result
        .downcast_ref::<CFDictionary>()
        .context("invalid Keychain result")?;
    let attrs = unsafe { attrs.cast_unchecked::<CFString, CFType>() };
    let protection = attrs
        .get(unsafe { kSecAttrAccessible })
        .context("missing Keychain protection")?;
    ensure!(
        protection.downcast_ref::<CFString>()
            == Some(unsafe { kSecAttrAccessibleWhenUnlockedThisDeviceOnly }),
        "unexpected LAN identity Keychain protection"
    );
    let value = attrs
        .get(unsafe { kSecValueData })
        .context("missing LAN identity")?;
    let data = value
        .downcast_ref::<CFData>()
        .context("invalid LAN identity data")?;
    // The private copy is retained and never mutated during decoding.
    Identity::from_der(unsafe { data.as_bytes_unchecked() }).map(Some)
}
