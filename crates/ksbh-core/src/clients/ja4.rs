//! JA4, the TLS client fingerprint (FoxIO, BSD 3-Clause): a summary of what a client put in its
//! ClientHello. It identifies client software, not a person.

use ::std::fmt::Write as _;

/// Length of a JA4 string, such as `t13d1516h2_8daaf6152771_e5627efa2ab1`.
pub const JA4_LEN: usize = 36;

pub type Ja4 = [u8; JA4_LEN];

/// What to do with the bytes read so far from a new connection.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// The ClientHello is not complete yet.
    NeedMore,
    /// This is not a TLS ClientHello.
    NotTls,
    Fingerprint(Ja4),
}

/// A ClientHello larger than this is not fingerprinted. Real ones are under 4 KiB, including
/// post-quantum key shares.
const MAX_HELLO: usize = 16 * 1024;

/// The most bytes read while waiting for a ClientHello: the largest one plus its record headers.
/// Without this, a client sending tiny records is buffered and parsed again for as long as it likes.
const MAX_READ: usize = MAX_HELLO + 1024;

pub fn parse(bytes: &[u8]) -> Parsed {
    if bytes.len() > MAX_READ {
        return Parsed::NotTls;
    }

    // A handshake message can be split over several TLS records, so join their payloads first.
    let mut message = Vec::new();
    let mut rest = bytes;
    loop {
        match rest.first() {
            None => return Parsed::NeedMore,
            Some(0x16) => {}
            Some(_) => return Parsed::NotTls,
        }
        let Some([_, _, _, high, low]) = rest.first_chunk::<5>().copied() else {
            return Parsed::NeedMore;
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        // TLS forbids empty handshake records.
        if length == 0 {
            return Parsed::NotTls;
        }
        let Some(payload) = rest.get(5..5 + length) else {
            return Parsed::NeedMore;
        };
        message.extend_from_slice(payload);
        rest = rest.get(5 + length..).unwrap_or_default();

        let Some([kind, a, b, c]) = message.first_chunk::<4>().copied() else {
            continue;
        };
        let size = usize::from(a) << 16 | usize::from(b) << 8 | usize::from(c);
        if kind != 1 || size > MAX_HELLO {
            return Parsed::NotTls;
        }
        if let Some(hello) = message.get(4..4 + size) {
            return match fingerprint(hello) {
                Some(ja4) => Parsed::Fingerprint(ja4),
                None => Parsed::NotTls,
            };
        }
    }
}

/// `None` when the ClientHello is malformed.
fn fingerprint(hello: &[u8]) -> Option<Ja4> {
    let mut rest = hello;
    let mut take = |length: usize| {
        let (head, tail) = rest.split_at_checked(length)?;
        rest = tail;
        Some(head)
    };
    let number = |bytes: &[u8]| {
        bytes
            .iter()
            .fold(0usize, |n, byte| n << 8 | usize::from(*byte))
    };
    // GREASE values are random filler of the form 0x?a?a, which JA4 ignores.
    let values = |bytes: &[u8]| -> Vec<u16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .filter(|value| value & 0x0f0f != 0x0a0a || value >> 8 != value & 0xff)
            .collect()
    };

    let mut version = number(take(2)?) as u16;
    take(32)?;
    let session_id = number(take(1)?);
    take(session_id)?;
    let ciphers_length = number(take(2)?);
    let mut ciphers = values(take(ciphers_length)?);
    let compression = number(take(1)?);
    take(compression)?;

    let mut extensions = Vec::new();
    let mut signature_algorithms = Vec::new();
    let mut alpn = *b"00";
    let mut remaining = take(2).map_or(0, number);
    while remaining >= 4 {
        let kind = number(take(2)?) as u16;
        let length = number(take(2)?);
        let body = take(length)?;
        remaining = remaining.checked_sub(4 + length)?;
        extensions.extend(values(&kind.to_be_bytes()));
        match kind {
            0x000d => signature_algorithms = values(body.get(2..)?),
            0x002b => version = values(body.get(1..)?).into_iter().max().unwrap_or(version),
            0x0010 => {
                let name = body.get(3..3 + usize::from(*body.get(2)?))?;
                if let (Some(first), Some(last)) = (name.first(), name.last()) {
                    alpn = if first.is_ascii_alphanumeric() && last.is_ascii_alphanumeric() {
                        [*first, *last]
                    } else {
                        let hex = b"0123456789abcdef";
                        #[expect(
                            clippy::indexing_slicing,
                            reason = "both indexes are four bits and hex has 16 entries"
                        )]
                        [hex[usize::from(first >> 4)], hex[usize::from(last & 0xf)]]
                    };
                }
            }
            _ => {}
        }
    }

    let version = match version {
        0x0304 => "13",
        0x0303 => "12",
        0x0302 => "11",
        0x0301 => "10",
        0x0300 => "s3",
        _ => "00",
    };
    let sni = if extensions.contains(&0) { 'd' } else { 'i' };
    let mut ja4 = format!(
        "t{version}{sni}{:02}{:02}{}{}_",
        ciphers.len().min(99),
        extensions.len().min(99),
        char::from(alpn[0]),
        char::from(alpn[1]),
    );

    let list = |values: &[u16]| {
        let hex: Vec<String> = values.iter().map(|value| format!("{value:04x}")).collect();
        hex.join(",")
    };
    ciphers.sort_unstable();
    // SNI and ALPN are already in the first part, so they stay out of the extension hash.
    extensions.retain(|kind| *kind != 0 && *kind != 0x0010);
    extensions.sort_unstable();
    let mut extension_input = list(&extensions);
    if !signature_algorithms.is_empty() {
        extension_input.push('_');
        extension_input.push_str(&list(&signature_algorithms));
    }
    for (index, input) in [list(&ciphers), extension_input].into_iter().enumerate() {
        if index == 1 {
            ja4.push('_');
        }
        if input.is_empty() {
            ja4.push_str("000000000000");
            continue;
        }
        for byte in &openssl::sha::sha256(input.as_bytes())[..6] {
            write!(ja4, "{byte:02x}").ok()?;
        }
    }

    ja4.into_bytes().try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ClientHello with the ciphers, extensions and signature algorithms of the Chrome example
    /// in the JA4 specification, shuffled and with GREASE values added.
    fn chrome() -> Vec<u8> {
        let words =
            |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_be_bytes()).collect() };
        let ciphers = words(&[
            0x2a2a, 0x1301, 0x1302, 0x1303, 0xc02b, 0xc02f, 0xc02c, 0xc030, 0xcca9, 0xcca8, 0xc013,
            0xc014, 0x009c, 0x009d, 0x002f, 0x0035,
        ]);
        let mut extensions = Vec::new();
        for kind in [
            0x3a3au16, 0x0000, 0x0017, 0xff01, 0x000a, 0x000b, 0x0023, 0x0010, 0x0005, 0x000d,
            0x0012, 0x0033, 0x002d, 0x002b, 0x001b, 0x4469, 0x0015,
        ] {
            let body = match kind {
                0x0010 => b"\x00\x0c\x02h2\x08http/1.1".to_vec(),
                0x002b => [vec![6], words(&[0x4a4a, 0x0304, 0x0303])].concat(),
                0x000d => [
                    words(&[16]),
                    words(&[
                        0x0403, 0x0804, 0x0401, 0x0503, 0x0805, 0x0501, 0x0806, 0x0601,
                    ]),
                ]
                .concat(),
                _ => Vec::new(),
            };
            extensions.extend(kind.to_be_bytes());
            extensions.extend((body.len() as u16).to_be_bytes());
            extensions.extend(body);
        }
        let mut hello = [words(&[0x0303]), vec![0; 32], vec![0]].concat();
        hello.extend((ciphers.len() as u16).to_be_bytes());
        hello.extend(ciphers);
        hello.extend([1, 0]);
        hello.extend((extensions.len() as u16).to_be_bytes());
        hello.extend(extensions);
        [
            vec![1, 0],
            (hello.len() as u16).to_be_bytes().to_vec(),
            hello,
        ]
        .concat()
    }

    fn record(payload: &[u8]) -> Vec<u8> {
        [
            vec![0x16, 3, 1],
            (payload.len() as u16).to_be_bytes().to_vec(),
            payload.to_vec(),
        ]
        .concat()
    }

    #[test]
    fn matches_the_chrome_example_from_the_specification() {
        assert_eq!(
            parse(&record(&chrome())),
            Parsed::Fingerprint(*b"t13d1516h2_8daaf6152771_e5627efa2ab1")
        );
    }

    #[test]
    fn a_hello_split_over_two_records_is_the_same() {
        let hello = chrome();
        let split = [record(&hello[..40]), record(&hello[40..])].concat();
        assert_eq!(parse(&split), parse(&record(&hello)));
    }

    #[test]
    fn every_incomplete_prefix_asks_for_more() {
        let bytes = record(&chrome());
        for end in 0..bytes.len() {
            assert_eq!(parse(&bytes[..end]), Parsed::NeedMore, "at {end}");
        }
    }

    /// Empty records never complete a message, so accepting them would mean reading forever.
    #[test]
    fn an_empty_record_is_refused() {
        assert_eq!(parse(&record(&[])), Parsed::NotTls);
    }

    #[test]
    fn a_hello_that_never_completes_is_given_up_on() {
        let start = [1, 0, 0x3f, 0];
        let bytes: Vec<u8> = start
            .iter()
            .cycle()
            .take(4000)
            .flat_map(|b| record(&[*b]))
            .collect();
        assert_eq!(parse(&bytes[..600]), Parsed::NeedMore);
        assert_eq!(parse(&bytes), Parsed::NotTls);
    }

    #[test]
    fn plain_http_is_not_tls() {
        assert_eq!(parse(b"GET / HTTP/1.1\r\n"), Parsed::NotTls);
    }

    #[test]
    fn a_corrupted_hello_does_not_panic() {
        let bytes = record(&chrome());
        for position in 5..bytes.len() {
            for value in [0x00, 0x7f, 0xff] {
                let mut corrupted = bytes.clone();
                corrupted[position] = value;
                let _ = parse(&corrupted);
            }
        }
    }
}
