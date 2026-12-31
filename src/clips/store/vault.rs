//! Authenticated encryption for clipboard payloads, previews and search fields.
//! SQL stores only lengths, order, flags and presentation metadata in the clear.
use super::{Payload, db_error, payload};
use crate::platform::windows::clipboard::protection;
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload as Message},
};
use rusqlite::Connection;
use zeroize::Zeroizing;

const INVALID: &str = "历史记录密钥无效或内容损坏，已停止读取";
pub(super) struct Vault {
    cipher: Aes256Gcm,
    index: Zeroizing<[u8; 32]>,
}

impl Vault {
    pub fn create(db: &Connection) -> Result<Self, String> {
        let key = Zeroizing::new(protection::random::<32>()?);
        let wrapped = protection::wrap(&key)?;
        db.execute(
            "INSERT INTO vault(id,wrapped) VALUES(1,?)",
            [wrapped.as_slice()],
        )
        .map_err(db_error)?;
        let vault = Self::open(db)?;
        if vault.index.as_ref()
            != blake3::derive_key("MT clipboard v2 index", key.as_slice()).as_slice()
        {
            return Err(INVALID.into());
        }
        Ok(vault)
    }
    pub fn open(db: &Connection) -> Result<Self, String> {
        let wrapped: Vec<u8> = db
            .query_row("SELECT wrapped FROM vault WHERE id=1", [], |r| r.get(0))
            .map_err(|_| INVALID)?;
        let key = protection::unwrap(&wrapped)?;
        if key.len() != 32 {
            return Err(INVALID.into());
        }
        let cipher_key =
            Zeroizing::new(blake3::derive_key("MT clipboard v2 field encryption", &key));
        Ok(Self {
            cipher: Aes256Gcm::new_from_slice(cipher_key.as_slice()).map_err(|_| INVALID)?,
            index: Zeroizing::new(blake3::derive_key("MT clipboard v2 index", &key)),
        })
    }

    pub fn digest(&self, data: &Payload) -> [u8; 32] {
        *blake3::keyed_hash(&self.index, &payload::digest(data)).as_bytes()
    }

    // Each encrypted value is nonce || ciphertext || authentication tag.
    // Authenticate the record identity and the field to reject substitutions.
    pub fn seal(&self, id: &[u8], field: &str, plain: &[u8]) -> Result<Vec<u8>, String> {
        let nonce = protection::random::<12>()?;
        let aad = [id, field.as_bytes()].concat();
        let mut bytes = self
            .cipher
            .encrypt(
                &Nonce::from(nonce),
                Message {
                    msg: plain,
                    aad: &aad,
                },
            )
            .map_err(|_| "历史记录加密失败")?;
        bytes.extend_from_slice(&nonce);
        bytes.rotate_right(nonce.len());
        Ok(bytes)
    }
    pub fn read(&self, id: &[u8], field: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let (nonce, msg) = bytes.split_first_chunk::<12>().ok_or(INVALID)?;
        let aad = [id, field.as_bytes()].concat();
        self.cipher
            .decrypt(&Nonce::from(*nonce), Message { msg, aad: &aad })
            .map_err(|_| INVALID.into())
    }
    pub fn string(&self, id: &[u8], field: &str, bytes: &[u8]) -> Result<String, String> {
        String::from_utf8(self.read(id, field, bytes)?).map_err(|_| INVALID.into())
    }
}
