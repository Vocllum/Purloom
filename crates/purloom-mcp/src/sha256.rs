use std::fmt::Write;

const INITIAL: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

const ROUND: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub(crate) struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    used: usize,
    bytes: u64,
}

impl Sha256 {
    pub(crate) fn new() -> Self {
        Self {
            state: INITIAL,
            block: [0; 64],
            used: 0,
            bytes: 0,
        }
    }

    pub(crate) fn update(&mut self, mut bytes: &[u8]) {
        self.bytes = self.bytes.wrapping_add(bytes.len() as u64);
        if self.used != 0 {
            let copied = (64 - self.used).min(bytes.len());
            self.block[self.used..self.used + copied].copy_from_slice(&bytes[..copied]);
            self.used += copied;
            if self.used != 64 {
                return;
            }
            compress(&mut self.state, &self.block);
            bytes = &bytes[copied..];
        }
        let mut chunks = bytes.chunks_exact(64);
        for block in &mut chunks {
            compress(&mut self.state, block.try_into().unwrap());
        }
        let rest = chunks.remainder();
        self.block[..rest.len()].copy_from_slice(rest);
        self.used = rest.len();
    }

    pub(crate) fn finish(mut self) -> String {
        let bit_length = self.bytes.wrapping_mul(8);
        let padding = if self.used < 56 {
            56 - self.used
        } else {
            120 - self.used
        };
        let mut marker = [0; 64];
        marker[0] = 0x80;
        self.update(&marker[..padding]);
        self.update(&bit_length.to_be_bytes());
        let mut hex = String::with_capacity(64);
        for word in self.state {
            write!(hex, "{word:08x}").unwrap();
        }
        hex
    }
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(bytes);
    hash.finish()
}

fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut words = [0u32; 64];
    for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
        *word = u32::from_be_bytes(bytes.try_into().unwrap());
    }
    for index in 16..64 {
        let near = words[index - 2];
        let far = words[index - 15];
        let high = near.rotate_right(17) ^ near.rotate_right(19) ^ (near >> 10);
        let low = far.rotate_right(7) ^ far.rotate_right(18) ^ (far >> 3);
        words[index] = high
            .wrapping_add(words[index - 7])
            .wrapping_add(low)
            .wrapping_add(words[index - 16]);
    }
    let mut work = *state;
    for (constant, word) in ROUND.into_iter().zip(words) {
        let [alpha, beta, gamma, delta, epsilon, zeta, eta, theta] = work;
        let high = epsilon.rotate_right(6) ^ epsilon.rotate_right(11) ^ epsilon.rotate_right(25);
        let choose = (epsilon & zeta) ^ (!epsilon & eta);
        let first = theta
            .wrapping_add(high)
            .wrapping_add(choose)
            .wrapping_add(constant)
            .wrapping_add(word);
        let low = alpha.rotate_right(2) ^ alpha.rotate_right(13) ^ alpha.rotate_right(22);
        let majority = (alpha & beta) ^ (alpha & gamma) ^ (beta & gamma);
        work = [
            first.wrapping_add(low).wrapping_add(majority),
            alpha,
            beta,
            gamma,
            delta.wrapping_add(first),
            epsilon,
            zeta,
            eta,
        ];
    }
    for (state, value) in state.iter_mut().zip(work) {
        *state = state.wrapping_add(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_and_fragmented_vectors() {
        assert_eq!(
            digest(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            digest(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        let mut hash = Sha256::new();
        for chunk in vec![b'a'; 1_000_000].chunks(97) {
            hash.update(chunk);
        }
        assert_eq!(
            hash.finish(),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }
}
