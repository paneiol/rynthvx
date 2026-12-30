pub(super) const BYTE_LENGTH: usize = 8143;
pub(super) const SIGNATURE: [u8; 5] = [0xc7, 0x51, 0x9f, 0x3a, 1];

pub(super) const IDENTITY: &'static str =
    "2307db43cd330d2d386681aa71fecd8ac929532634db83ae5305d0b1b03e3be2";

pub(super) fn valid(bytes: &[u8]) -> bool {
    use sha2::{Digest, Sha256};
    bytes.len() == BYTE_LENGTH
        && bytes.starts_with(&SIGNATURE)
        && Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            == IDENTITY
}

pub(super) fn find(bytes: &[u8]) -> Option<Vec<u8>> {
    for (offset, _) in bytes
        .windows(SIGNATURE.len())
        .enumerate()
        .filter(|(_, window)| *window == SIGNATURE)
    {
        let Some(candidate) = bytes.get(offset..offset.checked_add(BYTE_LENGTH)?) else {
            continue;
        };
        if valid(candidate) {
            return Some(candidate.to_vec());
        }
    }
    None
}
