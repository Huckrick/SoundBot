// SPDX-License-Identifier: GPL-3.0-or-later

// SHA-1 is required by RFC 6455 and UUIDv5. This module is for those formats.
pub(crate) fn digest(mut input: Vec<u8>) -> [u8; 20] {
    let bits = (input.len() as u64) * 8;
    input.push(0x80);
    input.resize((input.len() + 8).div_ceil(64) * 64 - 8, 0);
    input.extend(bits.to_be_bytes());
    let mut state = [
        0x67452301_u32,
        0xefcdab89,
        0x98badcfe,
        0x10325476,
        0xc3d2e1f0,
    ];
    for block in input.as_chunks::<64>().0 {
        let mut words = [0_u32; 80];
        for (index, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            words[index] = u32::from_be_bytes(*chunk);
        }
        for index in 16..80 {
            words[index] =
                (words[index - 3] ^ words[index - 8] ^ words[index - 14] ^ words[index - 16])
                    .rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (index, word) in words.iter().enumerate() {
            let (f, k) = match index {
                0..=19 => ((b & c) | (!b & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
        }
        for (value, block) in state.iter_mut().zip([a, b, c, d, e]) {
            *value = value.wrapping_add(block);
        }
    }
    let mut digest = [0; 20];
    digest.copy_from_slice(state.map(u32::to_be_bytes).as_flattened());
    digest
}
