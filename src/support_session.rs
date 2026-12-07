use hbb_common::sodiumoxide::{crypto::auth, randombytes};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

pub const FILE: u8 = 1;
pub const CAMERA: u8 = 2;
pub const TERMINAL: u8 = 4;
pub const TUNNEL: u8 = 8;
pub const NONCE_LEN: usize = 32;

pub type Key = auth::Key;
pub type HostKey = [u8; 32];
type ClientKeys = HashMap<(String, u64), (HostKey, Weak<Key>)>;

// Only the live desktop connection owns the key. The toolbar passes its session ID
// through the existing connection token so Dart never receives the key.
lazy_static::lazy_static! {
    static ref CLIENT_KEYS: Mutex<ClientKeys> = Default::default();
}

pub fn new_key() -> Key {
    auth::gen_key()
}

pub fn nonce() -> Vec<u8> {
    randombytes::randombytes(NONCE_LEN)
}

pub fn remember_key(id: &str, session: u64, host: HostKey, bytes: &[u8]) -> Option<Arc<Key>> {
    let key = Arc::new(Key::from_slice(bytes)?);
    let mut keys = CLIENT_KEYS.lock().unwrap();
    keys.retain(|_, (_, key)| key.strong_count() != 0);
    keys.insert((id.to_owned(), session), (host, Arc::downgrade(&key)));
    Some(key)
}

pub fn client_key(id: &str, session: u64, host: Option<HostKey>) -> Option<Arc<Key>> {
    CLIENT_KEYS
        .lock()
        .unwrap()
        .get(&(id.to_owned(), session))
        .filter(|(original, _)| host.is_none() || host.as_ref() == Some(original))
        .and_then(|(_, key)| key.upgrade())
}

fn signed_message(nonce: &[u8], resource: u8) -> [u8; NONCE_LEN + 1] {
    let mut message = [0; NONCE_LEN + 1];
    message[..NONCE_LEN].copy_from_slice(nonce);
    message[NONCE_LEN] = resource;
    message
}

pub fn proof(key: &Key, nonce: &[u8], resource: u8) -> Option<Vec<u8>> {
    if nonce.len() != NONCE_LEN || resource == 0 {
        return None;
    }
    Some(auth::authenticate(&signed_message(nonce, resource), key).0.to_vec())
}

pub fn verify(key: &Key, nonce: &[u8], resource: u8, proof: &[u8]) -> bool {
    if nonce.len() != NONCE_LEN || resource == 0 {
        return false;
    }
    let Some(tag) = auth::Tag::from_slice(proof) else {
        return false;
    };
    auth::verify(&tag, &signed_message(nonce, resource), key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proofs_only_authorize_the_bound_connection_and_resource() {
        let key = new_key();
        let nonce = [1; NONCE_LEN];
        for resource in [FILE, CAMERA, TERMINAL, TUNNEL] {
            let proof = proof(&key, &nonce, resource).unwrap();
            assert!(verify(&key, &nonce, resource, &proof));
            assert!(!verify(&key, &[2; NONCE_LEN], resource, &proof));
            assert!(!verify(&key, &nonce, 0, &proof));
            assert!(!verify(&key, &nonce, resource, &proof[..1]));
            assert!(!verify(&new_key(), &nonce, resource, &proof));
            for other in [FILE, CAMERA, TERMINAL, TUNNEL] {
                assert_eq!(verify(&key, &nonce, other, &proof), other == resource);
            }
        }
    }

    #[test]
    fn client_key_follows_the_live_remote_connection_and_exact_peer() {
        let key = new_key();
        let host = [3; 32];
        let live = remember_key("peer", 42, host, &key.0).unwrap();
        assert!(client_key("peer", 42, None).is_some());
        assert!(client_key("peer", 42, Some(host)).is_some());
        assert!(client_key("peer", 42, Some([4; 32])).is_none());
        assert!(client_key("another-peer", 42, Some(host)).is_none());
        assert!(client_key("peer", 43, Some(host)).is_none());
        drop(live);
        assert!(client_key("peer", 42, Some(host)).is_none());
    }
}
