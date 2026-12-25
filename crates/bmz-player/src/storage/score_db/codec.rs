use super::*;
use bmz_core::judge::Judge;

/// Includes empty POOR events where the source records them (LR2).
pub(crate) const MAX_BATTLE_GHOST_EVENTS: usize = 2_000_000;

pub fn encode_beatoraja_ghost(ghost: &[u8]) -> Result<String> {
    if ghost.is_empty() {
        return Ok(String::new());
    }

    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(ghost)?;
    Ok(URL_SAFE.encode(encoder.finish()?))
}

pub fn decode_beatoraja_ghost(encoded: &str, total_notes: u32) -> Result<Vec<u8>> {
    let expected_len = total_notes as usize;
    if encoded.is_empty() {
        return Ok(vec![4; expected_len]);
    }

    let compressed = URL_SAFE.decode(encoded)?;
    let mut decoder = GzDecoder::new(compressed.as_slice());
    let mut decoded = Vec::with_capacity(expected_len);
    decoder.read_to_end(&mut decoded)?;
    if decoded.len() < expected_len {
        decoded.resize(expected_len, 4);
    } else if decoded.len() > expected_len {
        decoded.truncate(expected_len);
    }
    Ok(decoded)
}

/// Battle needs the actual event count. The pacemaker decoder above pads short
/// histories with POOR and truncates long ones, masking a chart mismatch.
pub(crate) fn decode_battle_ghost(encoded: &str) -> Result<Vec<Judge>> {
    battle_ghost_judges(&decode_ghost_events(encoded)?)
}

/// Keep the original event count when the final branch is not yet known.
pub(super) fn decode_ghost_events(encoded: &str) -> Result<Vec<u8>> {
    if encoded.is_empty() || encoded.len() > 4 * 1024 * 1024 {
        bail!("invalid encoded ghost size");
    }
    let compressed = URL_SAFE.decode(encoded)?;
    let mut decoder = flate2::bufread::GzDecoder::new(compressed.as_slice());
    let mut codes = Vec::new();
    (&mut decoder).take(MAX_BATTLE_GHOST_EVENTS as u64 + 1).read_to_end(&mut codes)?;
    if codes.len() > MAX_BATTLE_GHOST_EVENTS || !decoder.into_inner().is_empty() {
        bail!("oversized ghost or unexpected trailing data");
    }
    Ok(codes)
}

pub(crate) fn battle_ghost_judges(codes: &[u8]) -> Result<Vec<Judge>> {
    if codes.is_empty() || codes.len() > MAX_BATTLE_GHOST_EVENTS {
        bail!("invalid battle ghost event count");
    }
    codes
        .iter()
        .map(|code| match code {
            0 => Ok(Judge::PGreat),
            1 => Ok(Judge::Great),
            2 => Ok(Judge::Good),
            3 => Ok(Judge::Bad),
            4 => Ok(Judge::Poor),
            _ => bail!("invalid battle ghost judgement"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_ghost_preserves_exact_history_without_pacemaker_padding() {
        let encoded = encode_beatoraja_ghost(&[0, 1, 2, 3, 4]).unwrap();
        assert_eq!(
            decode_battle_ghost(&encoded).unwrap(),
            [Judge::PGreat, Judge::Great, Judge::Good, Judge::Bad, Judge::Poor]
        );
        assert_eq!(decode_beatoraja_ghost(&encoded, 6).unwrap(), [0, 1, 2, 3, 4, 4]);
        assert_eq!(decode_beatoraja_ghost(&encoded, 2).unwrap(), [0, 1]);
    }

    #[test]
    fn battle_ghost_rejects_corrupt_or_oversized_histories() {
        assert!(decode_battle_ghost("").is_err());
        assert!(decode_battle_ghost("invalid!").is_err());
        assert!(decode_battle_ghost(&encode_beatoraja_ghost(&[5]).unwrap()).is_err());
        let encoded = encode_beatoraja_ghost(&vec![0; MAX_BATTLE_GHOST_EVENTS + 1]).unwrap();
        assert!(decode_battle_ghost(&encoded).is_err());
        let mut bytes = URL_SAFE.decode(encode_beatoraja_ghost(&[0]).unwrap()).unwrap();
        bytes.push(0);
        assert!(decode_battle_ghost(&URL_SAFE.encode(&bytes)).is_err());
        bytes.truncate(bytes.len() - 2);
        assert!(decode_battle_ghost(&URL_SAFE.encode(&bytes)).is_err());
    }
}
