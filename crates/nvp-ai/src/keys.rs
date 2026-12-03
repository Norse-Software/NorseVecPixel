//! Where API keys are kept. The real store is the system keyring (added when the keyring
//! library is approved); `MemoryKeys` keeps them for the session only and is used in tests.

use std::collections::HashMap;
use std::sync::Mutex;

/// Storage for API keys, one per provider id.
pub trait KeyStore: Send + Sync {
    /// The saved key, `None` when there is none.
    fn get(&self, provider_id: &str) -> Result<Option<String>, String>;
    fn set(&self, provider_id: &str, key: &str) -> Result<(), String>;
    fn delete(&self, provider_id: &str) -> Result<(), String>;
    /// Where the keys really are, for the settings window ("System keyring", "This session only").
    fn describe(&self) -> &'static str;
}

/// Keys kept in memory until the program ends.
#[derive(Default)]
pub struct MemoryKeys {
    keys: Mutex<HashMap<String, String>>,
}

impl KeyStore for MemoryKeys {
    fn get(&self, provider_id: &str) -> Result<Option<String>, String> {
        Ok(self
            .keys
            .lock()
            .map_err(|_| "key store is locked".to_string())?
            .get(provider_id)
            .cloned())
    }

    fn set(&self, provider_id: &str, key: &str) -> Result<(), String> {
        let key = key.trim();
        if key.is_empty() {
            return Err("the key is empty".into());
        }
        self.keys
            .lock()
            .map_err(|_| "key store is locked".to_string())?
            .insert(provider_id.to_string(), key.to_string());
        Ok(())
    }

    fn delete(&self, provider_id: &str) -> Result<(), String> {
        self.keys
            .lock()
            .map_err(|_| "key store is locked".to_string())?
            .remove(provider_id);
        Ok(())
    }

    fn describe(&self) -> &'static str {
        "This session only"
    }
}

/// Keys in the system keyring (Secret Service: GNOME Keyring, KWallet, ...).
pub struct KeyringKeys;

const SERVICE: &str = "norsevecpixel";

impl KeyringKeys {
    /// The store, or why the system has none (no Secret Service running).
    pub fn open() -> Result<Self, String> {
        match keyring::Entry::store_status() {
            Ok(()) => Ok(Self),
            Err(e) => Err(e.to_string()),
        }
    }

    fn entry(provider_id: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, provider_id).map_err(|e| e.to_string())
    }
}

impl KeyStore for KeyringKeys {
    fn get(&self, provider_id: &str) -> Result<Option<String>, String> {
        match Self::entry(provider_id)?.get_password() {
            Ok(k) => Ok(Some(k)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, provider_id: &str, key: &str) -> Result<(), String> {
        let key = key.trim();
        if key.is_empty() {
            return Err("the key is empty".into());
        }
        Self::entry(provider_id)?
            .set_password(key)
            .map_err(|e| e.to_string())
    }

    fn delete(&self, provider_id: &str) -> Result<(), String> {
        match Self::entry(provider_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn describe(&self) -> &'static str {
        "System keyring"
    }
}

/// The system keyring when there is one, else keys kept for this session only. The keyring is
/// first contacted when a key is first read or written, not when the program starts.
pub struct LazyKeys {
    store: std::sync::OnceLock<Box<dyn KeyStore>>,
}

impl LazyKeys {
    fn store(&self) -> &dyn KeyStore {
        self.store
            .get_or_init(|| match KeyringKeys::open() {
                Ok(k) => Box::new(k),
                Err(_) => Box::new(MemoryKeys::default()),
            })
            .as_ref()
    }
}

impl KeyStore for LazyKeys {
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        self.store().get(id)
    }
    fn set(&self, id: &str, key: &str) -> Result<(), String> {
        self.store().set(id, key)
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.store().delete(id)
    }
    fn describe(&self) -> &'static str {
        self.store().describe()
    }
}

pub fn system_keys() -> std::sync::Arc<dyn KeyStore> {
    std::sync::Arc::new(LazyKeys {
        store: std::sync::OnceLock::new(),
    })
}

#[cfg(test)]
mod tests {
    /// Writes to and removes from the real keyring of the user running the test, so it only
    /// runs when asked: `cargo test -p nvp-ai -- --ignored keyring`.
    #[test]
    #[ignore]
    fn keyring_round_trip() {
        use super::*;
        let store = KeyringKeys::open().expect("a keyring must be running");
        let id = format!("test-{}", std::process::id());
        assert_eq!(store.get(&id).unwrap(), None);
        store.set(&id, " s3cret ").unwrap();
        assert_eq!(store.get(&id).unwrap().as_deref(), Some("s3cret"));
        store.delete(&id).unwrap();
        assert_eq!(store.get(&id).unwrap(), None);
        store.delete(&id).unwrap();
    }

    use super::*;

    #[test]
    fn keys_are_set_read_and_deleted_per_provider() {
        let s = MemoryKeys::default();
        assert_eq!(s.get("a").unwrap(), None);
        s.set("a", "  secret ").unwrap();
        assert_eq!(s.get("a").unwrap().as_deref(), Some("secret"));
        assert_eq!(s.get("b").unwrap(), None);
        assert!(s.set("a", "   ").is_err());
        s.delete("a").unwrap();
        assert_eq!(s.get("a").unwrap(), None);
    }
}
