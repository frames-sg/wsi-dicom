//! Frame boundaries in fragmented Part 1 JPEG 2000 with an empty Basic Offset Table.

pub(super) fn frame_offsets(fragments: &[Vec<u8>], count: usize) -> Option<Vec<u64>> {
    let mut input = FragmentReader {
        fragments,
        index: 0,
        within: 0,
        consumed: 0,
    };
    let mut offsets = Vec::new();
    for _ in 0..count {
        offsets.push(input.consumed + 8 * input.index as u64);
        input.codestream()?;
        if input.within != 0 && (input.read::<1>()? != [0] || input.within != 0) {
            return None;
        }
    }
    (input.index == fragments.len()).then_some(offsets)
}

/// Read marker fields across Items. Skip marker segments and tile parts by length,
/// so binary comments and packet payloads cannot be mistaken for frame delimiters.
struct FragmentReader<'a> {
    fragments: &'a [Vec<u8>],
    index: usize,
    within: usize,
    consumed: u64,
}

impl FragmentReader<'_> {
    fn rest(&self) -> Option<&[u8]> {
        self.fragments.get(self.index)?.get(self.within..)
    }

    fn skip(&mut self, mut n: usize) -> Option<()> {
        while n != 0 {
            let left = self.rest()?.len();
            let step = n.min(left);
            self.within += step;
            self.consumed += step as u64;
            n -= step;
            if step == left {
                self.index += 1;
                self.within = 0;
            }
        }
        Some(())
    }

    fn read<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        let mut written = 0;
        while written < N {
            let rest = self.rest()?;
            let n = rest.len().min(N - written);
            if n == 0 {
                return None;
            }
            bytes[written..written + n].copy_from_slice(&rest[..n]);
            self.skip(n)?;
            written += n;
        }
        Some(bytes)
    }

    fn codestream(&mut self) -> Option<()> {
        if self.read::<2>()? != [0xff, 0x4f] {
            return None;
        }
        loop {
            if self.read::<1>()? != [0xff] {
                return None;
            }
            let code = loop {
                let [code] = self.read()?;
                if code != 0xff {
                    break code;
                }
            };
            match code {
                0xd9 => return Some(()),             // EOC
                0x93 => return self.open_tile_end(), // SOD after a zero-length SOT
                0x90 => {
                    // Lsot, Isot, Psot, TPsot and TNsot (T.800 A.4.2).
                    if u16::from_be_bytes(self.read()?) != 10 {
                        return None;
                    }
                    self.skip(2)?;
                    let psot = u32::from_be_bytes(self.read()?) as usize;
                    self.skip(2)?;
                    if psot != 0 {
                        if psot < 14 {
                            return None;
                        }
                        self.skip(psot - 12)?;
                    }
                }
                _ => {
                    let length = u16::from_be_bytes(self.read()?) as usize;
                    self.skip(length.checked_sub(2)?)?;
                }
            }
        }
    }

    /// Psot=0 extends the final tile part to EOC. Skip SOP segment contents,
    /// including the packet sequence number, when looking for EOC in packet data.
    fn open_tile_end(&mut self) -> Option<()> {
        loop {
            let rest = self.rest()?;
            let n = rest.iter().position(|&b| b == 0xff).unwrap_or(rest.len());
            if rest.is_empty() {
                return None;
            }
            self.skip(n)?;
            if self.rest()?.first() != Some(&0xff) {
                continue;
            }
            self.skip(1)?;
            match *self.rest()?.first()? {
                0xd9 => return self.skip(1),
                0x91 => self.skip(5)?,
                0xff => continue,
                _ => self.skip(1)?,
            }
        }
    }
}
