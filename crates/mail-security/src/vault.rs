//! Encrypted profile vault. One process owns the file, and every mutation
//! replaces a complete authenticated snapshot, including version pointers.
use crate::{
    secrets::PreviousSecret, KeychainStore, MemoryStore, PutReceipt, Secret, SecretStore,
    SecurityError as Error, SecurityResult as Result,
};
use chacha20poly1305::{
    aead::{rand_core::RngCore, Aead, OsRng, Payload},
    KeyInit, XChaCha20Poly1305 as Cipher, XNonce,
};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use zeroize::Zeroizing;
type Key = Zeroizing<[u8; 32]>;
type Slots = HashMap<String, String>;
type Data = HashMap<String, Slots>;
static PROFILE: OnceLock<Mutex<Vault>> = OnceLock::new();
const MAGIC: &[u8] = b"EMAYL01";
const HEADER: usize = 7 + 1 + 16;
fn failed<T>(_: T) -> Error {
    Error::KeychainUnavailable("Credential vault unavailable".into())
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    OsRng.try_fill_bytes(&mut b).map_err(failed)?;
    Ok(b)
}
fn derive(password: &str, salt: &[u8]) -> Result<Key> {
    let params = argon2::Params::new(65536, 3, 1, Some(32)).map_err(failed)?;
    let mut key = Zeroizing::new([0; 32]);
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut *key)
        .map_err(failed)?;
    Ok(key)
}
#[cfg(windows)]
fn protect(data: &[u8], seal: bool) -> Result<Zeroizing<Vec<u8>>> {
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().map_err(failed)?,
        pbData: data.as_ptr() as *mut _,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // DPAPI allocates the output with LocalAlloc. No machine-wide flag.
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(failed(()));
        }
        let buf = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = Zeroizing::new(buf.to_vec());
        zeroize::Zeroize::zeroize(buf);
        LocalFree(output.pbData.cast());
        Ok(copy)
    }
}
#[cfg(not(windows))]
fn protect(data: &[u8], _: bool) -> Result<Zeroizing<Vec<u8>>> {
    Ok(Zeroizing::new(data.to_vec()))
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| failed(()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(failed)?;
    tmp.write_all(bytes).map_err(failed)?;
    tmp.as_file().sync_all().map_err(failed)?;
    if fs::read(tmp.path()).map_err(failed)? != bytes {
        return Err(Error::CorruptEntry);
    }
    tmp.persist(path).map_err(failed)?;
    #[cfg(unix)]
    File::open(dir).and_then(|d| d.sync_all()).map_err(failed)?;
    Ok(())
}
fn decrypt(bytes: &[u8], key: &Key) -> Result<Data> {
    if bytes.len() < HEADER + 24 + 16 || !bytes.starts_with(MAGIC) {
        return Err(Error::CorruptEntry);
    }
    let (header, rest) = bytes.split_at(HEADER);
    let (nonce, msg) = rest.split_at(24);
    let plain = Zeroizing::new(
        Cipher::new((&**key).into())
            .decrypt(XNonce::from_slice(nonce), Payload { msg, aad: header })
            .map_err(|_| Error::CorruptEntry)?,
    );
    serde_json::from_slice(&plain).map_err(|_| Error::CorruptEntry)
}
struct Vault {
    dir: PathBuf,
    _lock: File,
    key: Option<Key>,
    header: Vec<u8>,
}
impl Vault {
    fn open(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir).map_err(failed)?;
        if fs::symlink_metadata(&dir)
            .map_err(failed)?
            .file_type()
            .is_symlink()
        {
            return Err(failed(()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(failed)?;
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("lock"))
            .map_err(failed)?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(failed)?;
        let mut v = Self {
            dir,
            _lock: lock,
            key: None,
            header: vec![],
        };
        let path = v.dir.join("credentials");
        if path.try_exists().map_err(failed)? {
            let bytes = fs::read(path).map_err(failed)?;
            if bytes.len() < HEADER + 40 || !bytes.starts_with(MAGIC) || bytes[7] > 1 {
                return Err(Error::CorruptEntry);
            }
            v.header = bytes[..HEADER].to_vec();
            if !v.protected() {
                let raw = protect(&fs::read(v.dir.join("device")).map_err(failed)?, false)?;
                let key = Zeroizing::new(raw.as_slice().try_into().map_err(failed)?);
                decrypt(&bytes, &key)?;
                v.key = Some(key);
            }
        } else {
            // Recover only an interrupted first initialization. Once initialized,
            // a missing vault must never silently create an empty replacement.
            if v.dir.join("initialized").try_exists().map_err(failed)? {
                return Err(Error::CorruptEntry);
            }
            v.rekey("", &Data::new())?;
        }
        if !v.dir.join("initialized").try_exists().map_err(failed)? {
            atomic(&v.dir.join("initialized"), MAGIC)?;
        }
        Ok(v)
    }
    fn protected(&self) -> bool {
        self.header.get(7) == Some(&1)
    }
    fn verify(&self, password: &str) -> Result<Key> {
        let k = derive(password, &self.header[8..])?;
        decrypt(&fs::read(self.dir.join("credentials")).map_err(failed)?, &k)?;
        Ok(k)
    }
    fn read(&self) -> Result<Data> {
        let bytes = fs::read(self.dir.join("credentials")).map_err(failed)?;
        decrypt(&bytes, self.key.as_ref().ok_or_else(|| failed(()))?)
    }
    fn write(&self, data: &Data, key: &Key, header: &[u8]) -> Result<()> {
        let nonce = random::<24>()?;
        let plain = Zeroizing::new(serde_json::to_vec(data).map_err(failed)?);
        let msg = Cipher::new((&**key).into())
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &plain,
                    aad: header,
                },
            )
            .map_err(failed)?;
        let blob = [header, &nonce, &msg].concat();
        if decrypt(&blob, key)? != *data {
            return Err(Error::CorruptEntry);
        }
        atomic(&self.dir.join("credentials"), &blob)
    }
    fn rekey(&mut self, password: &str, data: &Data) -> Result<()> {
        let salt = random::<16>()?;
        let header = [MAGIC, &[u8::from(!password.is_empty())], &salt].concat();
        let device = self.dir.join("device");
        let key = if password.is_empty() {
            if !self.protected() && self.key.is_some() {
                return Ok(());
            }
            let key = Zeroizing::new(random::<32>()?);
            atomic(&device, &protect(&*key, true)?)?;
            key
        } else {
            derive(password, &salt)?
        };
        self.write(data, &key, &header)?;
        self.header = header;
        self.key = Some(key);
        if self.protected() && device.try_exists().map_err(failed)? {
            fs::remove_file(device).map_err(failed)?
        }
        Ok(())
    }
    fn update<T>(&self, op: impl FnOnce(&mut Data) -> Result<T>) -> Result<T> {
        let mut data = self.read()?;
        let before = data.clone();
        let result = op(&mut data)?;
        if data != before {
            self.write(
                &data,
                self.key.as_ref().ok_or_else(|| failed(()))?,
                &self.header,
            )?
        }
        Ok(result)
    }
}
pub fn init(dir: PathBuf) -> Result<()> {
    PROFILE.set(Mutex::new(Vault::open(dir)?)).map_err(failed)
}
fn profile() -> Result<std::sync::MutexGuard<'static, Vault>> {
    PROFILE
        .get()
        .ok_or_else(|| failed(()))?
        .lock()
        .map_err(failed)
}
pub fn status() -> Result<(bool, bool)> {
    let v = profile()?;
    Ok((v.protected(), v.key.is_none()))
}
pub fn unlock(password: &str) -> Result<()> {
    let mut v = profile()?;
    if v.key.is_none() {
        v.key = Some(v.verify(password)?);
    }
    Ok(())
}
pub fn change(current: &str, next: &str) -> Result<()> {
    let mut v = profile()?;
    if v.key.is_none() {
        return Err(failed(()));
    }
    if v.protected() {
        v.verify(current)?;
    }
    if !next.is_empty() && next.chars().count() < 12 {
        return Err(Error::InvalidInput("Use at least 12 characters".into()));
    }
    let data = v.read()?;
    v.rekey(next, &data)
}
fn account<T>(
    v: &Vault,
    legacy: &dyn SecretStore,
    id: &str,
    op: impl FnOnce(&MemoryStore) -> Result<T>,
) -> Result<T> {
    v.update(|data| {
        let key = format!("account/{id}");
        let store = MemoryStore::new();
        if let Some(slots) = data.get(&key) {
            *store.slots.lock().map_err(failed)? = slots.clone();
        } else if let Some(secret) = legacy.get(id)? {
            store.put(id, &secret)?;
        }
        let result = op(&store)?;
        data.insert(key, store.slots.into_inner().map_err(failed)?);
        Ok(result)
    })
}
#[derive(Default)]
pub struct VaultStore(KeychainStore);
impl SecretStore for VaultStore {
    fn get(&self, id: &str) -> Result<Option<Secret>> {
        account(&*profile()?, &self.0, id, |s| s.get(id))
    }
    fn put(&self, id: &str, secret: &Secret) -> Result<PutReceipt> {
        // Fresh accounts have no legacy credential. Avoid opening an OS keyring for them.
        account(&*profile()?, &MemoryStore::new(), id, |s| s.put(id, secret))
    }
    fn replace(&self, id: &str, secret: &Secret) -> Result<PutReceipt> {
        account(&*profile()?, &self.0, id, |s| s.put(id, secret))
    }
    fn restore_version(&self, id: &str, previous: PreviousSecret) -> Result<()> {
        account(&*profile()?, &self.0, id, |s| {
            s.restore_version(id, previous)
        })
    }
    fn delete(&self, id: &str) -> Result<()> {
        profile()?.update(|d| {
            d.insert(format!("account/{id}"), Slots::new());
            Ok(())
        })?;
        self.0.delete(id)
    }
}
pub fn grant_read(id: &str, legacy: impl FnOnce() -> Result<String>) -> Result<String> {
    profile()?.update(|d| {
        let name = format!("grant/{id}");
        if !d.contains_key(&name) {
            d.insert(name.clone(), Slots::from([("value".into(), legacy()?)]));
        }
        d[&name].get("value").cloned().ok_or(Error::CorruptEntry)
    })
}
pub fn grant_write(id: &str, value: Option<String>) -> Result<()> {
    profile()?.update(|d| {
        d.insert(
            format!("grant/{id}"),
            value
                .map(|s| Slots::from([("value".into(), s)]))
                .unwrap_or_default(),
        );
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_survives_restart_and_never_resurrects_deleted_accounts() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("vault");
        let v = Vault::open(dir.clone()).unwrap();
        let old = MemoryStore::new();
        let secret = Secret::Password("fixture-mail-credential".into());
        old.put("one", &secret).unwrap();
        assert_eq!(
            account(&v, &old, "one", |s| s.get("one")).unwrap(),
            Some(secret.clone())
        );
        assert_eq!(old.get("one").unwrap(), Some(secret.clone()));
        assert!(
            !String::from_utf8_lossy(&fs::read(dir.join("credentials")).unwrap())
                .contains("fixture-mail-credential")
        );
        drop(v);
        let v = Vault::open(dir.clone()).unwrap();
        let empty = MemoryStore::new();
        assert_eq!(
            account(&v, &empty, "one", |s| s.get("one")).unwrap(),
            Some(secret.clone())
        );
        let receipt = account(&v, &empty, "one", |s| {
            s.put("one", &Secret::Password("replacement".into()))
        })
        .unwrap();
        account(&v, &empty, "one", |s| {
            s.restore_version("one", receipt.previous_version)
        })
        .unwrap();
        assert_eq!(
            account(&v, &empty, "one", |s| s.get("one")).unwrap(),
            Some(secret)
        );
        account(&v, &old, "one", |s| s.delete("one")).unwrap();
        drop(v);
        let v = Vault::open(dir).unwrap();
        assert_eq!(account(&v, &old, "one", |s| s.get("one")).unwrap(), None);
    }
    #[test]
    fn failed_import_does_not_commit_a_missing_credential() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("vault");
        let v = Vault::open(dir.clone()).unwrap();
        let old = MemoryStore::new();
        old.put("one", &Secret::Password("fixture".into())).unwrap();
        let before = fs::read(dir.join("credentials")).unwrap();
        let result: Result<()> = account(&v, &old, "one", |_| Err(Error::CorruptEntry));
        assert!(result.is_err());
        assert_eq!(fs::read(dir.join("credentials")).unwrap(), before);
        assert_eq!(
            account(&v, &old, "one", |s| s.get("one")).unwrap(),
            old.get("one").unwrap()
        );
        assert!(Vault::open(dir.clone()).is_err());
        drop(v);
        fs::remove_file(dir.join("device")).unwrap();
        assert!(Vault::open(dir).is_err());
    }
    #[test]
    fn protected_restart_rejects_wrong_password_and_tampering() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("vault");
        let mut v = Vault::open(dir.clone()).unwrap();
        let data = Data::from([(
            "grant/shared".into(),
            Slots::from([("value".into(), "refresh-fixture".into())]),
        )]);
        v.rekey("a long fixture password", &data).unwrap();
        assert!(!dir.join("device").exists());
        drop(v);
        let mut v = Vault::open(dir.clone()).unwrap();
        assert!(v.read().is_err());
        assert!(v.verify("wrong password").is_err());
        v.key = Some(v.verify("a long fixture password").unwrap());
        assert_eq!(v.read().unwrap(), data);
        v.rekey("", &data).unwrap();
        drop(v);
        let v = Vault::open(dir.clone()).unwrap();
        assert_eq!(v.read().unwrap(), data);
        let file = dir.join("credentials");
        let mut b = fs::read(&file).unwrap();
        *b.last_mut().unwrap() ^= 1;
        fs::write(&file, &b).unwrap();
        assert!(v.read().is_err());
        drop(v);
        assert!(Vault::open(dir).is_err());
        assert_eq!(fs::read(file).unwrap(), b);
    }
}
