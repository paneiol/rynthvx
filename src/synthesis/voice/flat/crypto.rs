use super::super::{Result, VoiceError};
use aes::{
    Aes256,
    cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7},
};
use cbc::Decryptor;
use zeroize::Zeroize;

const MAX_ENCRYPTED_SIZE: usize = 512 * 1024 * 1024;
const FORMAT_KEY: [u8; 32] = [
    0x9a, 0xce, 0x85, 0xbf, 0x9f, 0x6e, 0x4c, 0xde, 0x2f, 0x5a, 0xd2, 0xff, 0xf3, 0x8b, 0xeb, 0xcf,
    0x8e, 0x85, 0x36, 0x87, 0x49, 0xf2, 0x94, 0xe9, 0xef, 0x99, 0xc1, 0xd7, 0x54, 0x28, 0x12, 0xfe,
];

fn validate(iv: &[u8], input: &[u8]) -> Result<()> {
    if iv.len() != 16
        || input.is_empty()
        || !input.len().is_multiple_of(16)
        || input.len() > MAX_ENCRYPTED_SIZE
    {
        return Err(VoiceError::new("Invalid encrypted Flat archive"));
    }
    Ok(())
}

fn decode_with_key(secret: &[u8; 32], iv: &[u8], input: &[u8]) -> Result<Vec<u8>> {
    validate(iv, input)?;
    let decryptor = Decryptor::<Aes256>::new_from_slices(secret, iv)
        .map_err(|_| VoiceError::new("Invalid encrypted Flat archive"))?;
    let mut output = input.to_vec();
    match decryptor.decrypt_padded::<Pkcs7>(&mut output) {
        Ok(plaintext) => {
            let length = plaintext.len();
            output.truncate(length);
            Ok(output)
        }
        Err(_) => {
            output.zeroize();
            Err(VoiceError::new(
                "Flat archive decryption failed (invalid padding)",
            ))
        }
    }
}

pub(super) fn decode(iv: &[u8], input: &[u8]) -> Result<Vec<u8>> {
    decode_with_key(&FORMAT_KEY, iv, input)
}

// The original Windows implementation is retained as a test oracle, not a runtime dependency.
#[cfg(all(test, windows))]
fn decode_windows(secret: &[u8; 32], iv: &[u8], input: &[u8]) -> Result<Vec<u8>> {
    use std::{
        ffi::c_void,
        ptr::{null, null_mut},
    };
    type Handle = *mut c_void;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptOpenAlgorithmProvider(
            out: *mut Handle,
            id: *const u16,
            provider: *const u16,
            flags: u32,
        ) -> i32;
        fn BCryptSetProperty(
            handle: Handle,
            name: *const u16,
            value: *const u8,
            size: u32,
            flags: u32,
        ) -> i32;
        fn BCryptGenerateSymmetricKey(
            handle: Handle,
            key: *mut Handle,
            object: *mut u8,
            object_size: u32,
            secret: *const u8,
            secret_size: u32,
            flags: u32,
        ) -> i32;
        fn BCryptDecrypt(
            handle: Handle,
            input: *const u8,
            size: u32,
            padding: *const c_void,
            iv: *mut u8,
            iv_size: u32,
            output: *mut u8,
            capacity: u32,
            written: *mut u32,
            flags: u32,
        ) -> i32;
        fn BCryptDestroyKey(key: Handle) -> i32;
        fn BCryptCloseAlgorithmProvider(handle: Handle, flags: u32) -> i32;
    }
    struct Key(Handle);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                BCryptDestroyKey(self.0);
            }
        }
    }
    struct Provider(Handle);
    impl Drop for Provider {
        fn drop(&mut self) {
            unsafe {
                BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
    fn check(status: i32) -> Result<()> {
        if status < 0 {
            Err(VoiceError::new(format!(
                "Flat archive decryption failed ({status:#x})"
            )))
        } else {
            Ok(())
        }
    }
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
    validate(iv, input)?;
    let mut handle = null_mut();
    unsafe {
        check(BCryptOpenAlgorithmProvider(
            &mut handle,
            wide("AES").as_ptr(),
            null(),
            0,
        ))?;
    }
    let provider = Provider(handle);
    let mode = wide("ChainingModeCBC");
    unsafe {
        check(BCryptSetProperty(
            provider.0,
            wide("ChainingMode").as_ptr(),
            mode.as_ptr().cast(),
            (mode.len() * 2) as u32,
            0,
        ))?;
    }

    let mut key = null_mut();
    unsafe {
        check(BCryptGenerateSymmetricKey(
            provider.0,
            &mut key,
            null_mut(),
            0,
            secret.as_ptr(),
            32,
            0,
        ))?;
    }
    let key = Key(key);
    let mut output = vec![0; input.len()];
    let mut iv = iv.to_vec();
    let mut written = 0;
    unsafe {
        check(BCryptDecrypt(
            key.0,
            input.as_ptr(),
            input.len() as u32,
            null(),
            iv.as_mut_ptr(),
            16,
            output.as_mut_ptr(),
            output.len() as u32,
            &mut written,
            1,
        ))?;
    }
    output.truncate(written as usize);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockModeEncrypt;

    const FIXTURE_KEY: [u8; 32] = [0x42; 32];
    const FIXTURE_IV: [u8; 16] = [0x24; 16];

    fn encrypt_fixture(secret: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
        let padded_length = (plaintext.len() / 16 + 1) * 16;
        let mut buffer = vec![0; padded_length];
        buffer[..plaintext.len()].copy_from_slice(plaintext);
        cbc::Encryptor::<Aes256>::new_from_slices(secret, &FIXTURE_IV)
            .unwrap()
            .encrypt_padded::<Pkcs7>(&mut buffer, plaintext.len())
            .unwrap();
        buffer
    }

    #[test]
    fn portable_flat_decode_reads_encrypted_profile() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("voice.101.nofs");
        let json = br#"{"name":"Synthetic fixture","version":"101","vendor":"Fixture","language":"Japanese"}"#;
        let ciphertext = encrypt_fixture(&FORMAT_KEY, json);
        let mut archive = vec![0; 192];
        archive.extend_from_slice(b"SVDB");
        archive.extend_from_slice(&FIXTURE_IV);
        archive.extend_from_slice(&ciphertext);
        archive.extend_from_slice(&[0; 4]);
        std::fs::write(&path, &archive).unwrap();

        assert!(super::super::is_profile(&path));
        let profile = super::super::Profile::open(&path).unwrap();
        assert_eq!(profile.json["name"], "Synthetic fixture");
        assert_eq!(profile.configuration.default_language, "japanese");

        // Removing a ciphertext byte must be rejected, rather than ignoring trailing
        // bytes or reading a malformed padded record.
        archive.remove(archive.len() - 5);
        std::fs::write(&path, &archive).unwrap();
        assert!(super::super::Profile::open(&path).is_err());
    }

    #[test]
    fn portable_flat_decode_handles_padding_boundaries() {
        for length in 0..=257 {
            let plaintext: Vec<_> = (0..length).map(|i| (i * 17) as u8).collect();
            let ciphertext = encrypt_fixture(&FIXTURE_KEY, &plaintext);
            let portable = decode_with_key(&FIXTURE_KEY, &FIXTURE_IV, &ciphertext).unwrap();
            assert_eq!(portable, plaintext);
            #[cfg(windows)]
            assert_eq!(
                portable,
                decode_windows(&FIXTURE_KEY, &FIXTURE_IV, &ciphertext).unwrap()
            );
        }
    }

    #[test]
    fn portable_flat_decode_rejects_invalid_iv_length_ciphertext_and_padding() {
        assert!(decode_with_key(&FIXTURE_KEY, &FIXTURE_IV[..15], &[0; 16]).is_err());
        assert!(decode_with_key(&FIXTURE_KEY, &FIXTURE_IV, &[]).is_err());
        assert!(decode_with_key(&FIXTURE_KEY, &FIXTURE_IV, &[0; 15]).is_err());

        // An empty plaintext has a complete block of padding. Changing the
        // final IV byte to cancel the last padding byte makes it deterministically invalid.
        let ciphertext = encrypt_fixture(&FIXTURE_KEY, &[]);
        let mut bad_iv = FIXTURE_IV;
        bad_iv[15] ^= 16;
        assert!(decode_with_key(&FIXTURE_KEY, &bad_iv, &ciphertext).is_err());
        #[cfg(windows)]
        assert!(decode_windows(&FIXTURE_KEY, &bad_iv, &ciphertext).is_err());
    }
}
