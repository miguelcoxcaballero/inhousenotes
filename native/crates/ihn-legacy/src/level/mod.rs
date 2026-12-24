//! LevelDB checksums cover type+data in the log, data+type in tables.
const TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut x = i as u32;
        let mut j = 0;
        while j < 8 {
            x = (x >> 1) ^ if x & 1 == 0 { 0 } else { 0x82f63b78 };
            j += 1;
        }
        table[i] = x;
        i += 1;
    }
    table
};

fn checksum(bytes: &[u8]) -> u32 {
    let crc = !bytes.iter().fold(!0u32, |acc, &b| {
        (acc >> 8) ^ TABLE[(acc as u8 ^ b) as usize]
    });
    crc.rotate_right(15).wrapping_add(0xa282ead8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32c_check_vector() {
        assert_eq!(
            checksum(b"123456789")
                .wrapping_sub(0xa282ead8)
                .rotate_left(15),
            0xe3069283
        );
    }
}
