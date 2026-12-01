//! `Content-Encoding`. We never ask for compression, but some servers
//! compress anyway: Apple's developer services gzip their answers to a
//! signed-in client unasked.

use std::io::Read;

use crate::Error;

/// The body with its codings undone (gzip, deflate), at most `max` bytes:
/// `Content-Encoding`, after any `Transfer-Encoding` besides chunked (h1
/// already undid that), each list last to first. Returns what it undid.
pub(crate) fn decode(
    headers: &[(String, String)],
    body: Vec<u8>,
    max: usize,
) -> Result<(Vec<u8>, Option<String>), Error> {
    let list = |name: &str| -> Vec<String> {
        headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .flat_map(|(_, v)| {
                v.split(',')
                    .map(|c| c.trim().to_ascii_lowercase())
                    .collect::<Vec<_>>()
            })
            .filter(|c| !c.is_empty() && c != "identity" && c != "chunked")
            .collect()
    };
    let (content, transfer) = (list("Content-Encoding"), list("Transfer-Encoding"));
    if content.is_empty() && transfer.is_empty() {
        return Ok((body, None));
    }
    let coding = content
        .iter()
        .chain(&transfer)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let mut body = body;
    for c in transfer
        .iter()
        .rev()
        .chain(content.iter().rev())
        .map(String::as_str)
    {
        body = match c {
            "gzip" | "x-gzip" => gunzip(&body, max)?,
            "deflate" => inflate(&body, max)?,
            other => {
                return Err(Error::Protocol(format!(
                    "the answer is compressed with {other}, which this client can't read"
                )));
            }
        };
    }
    Ok((body, Some(coding)))
}

/// gzip, as RFC 1952 has it (several members are one stream).
pub fn gunzip(data: &[u8], max: usize) -> Result<Vec<u8>, Error> {
    read_limited(flate2::read::MultiGzDecoder::new(data), max)
}

/// HTTP's "deflate": zlib (RFC 1950), or raw deflate as some servers send it.
fn inflate(data: &[u8], max: usize) -> Result<Vec<u8>, Error> {
    let zlib = data.len() >= 2
        && data[0] & 0x0f == 8
        && (u16::from(data[0]) << 8 | u16::from(data[1])) % 31 == 0;
    if zlib {
        read_limited(flate2::read::ZlibDecoder::new(data), max)
    } else {
        read_limited(flate2::read::DeflateDecoder::new(data), max)
    }
}

fn read_limited(r: impl Read, max: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    r.take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| Error::Protocol(format!("compressed body: {e}")))?;
    if out.len() > max {
        return Err(Error::TooLarge);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gz(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    fn h(v: &str) -> Vec<(String, String)> {
        vec![("Content-Encoding".into(), v.into())]
    }

    #[test]
    fn undoes_gzip_and_deflate() {
        let plain = b"<plist><dict/></plist>".to_vec();
        assert_eq!(
            decode(&h("gzip"), gz(&plain), 1000).unwrap(),
            (plain.clone(), Some("gzip".into()))
        );
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&plain).unwrap();
        assert_eq!(
            decode(&h("deflate"), z.finish().unwrap(), 1000).unwrap().0,
            plain
        );
        let mut raw =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        raw.write_all(&plain).unwrap();
        assert_eq!(
            decode(&h("Deflate"), raw.finish().unwrap(), 1000)
                .unwrap()
                .0,
            plain
        );
        assert_eq!(
            decode(&[], plain.clone(), 1000).unwrap(),
            (plain.clone(), None)
        );
        assert_eq!(
            decode(&h("identity"), plain.clone(), 1000).unwrap(),
            (plain.clone(), None)
        );
        let te = vec![("Transfer-Encoding".to_string(), "gzip, chunked".to_string())];
        assert_eq!(
            decode(&te, gz(&plain), 1000).unwrap(),
            (plain.clone(), Some("gzip".into()))
        );
        let chunked = vec![("Transfer-Encoding".to_string(), "chunked".to_string())];
        assert_eq!(
            decode(&chunked, plain.clone(), 1000).unwrap(),
            (plain.clone(), None)
        );
    }

    #[test]
    fn refuses_what_it_cannot_read_or_too_much() {
        assert!(matches!(
            decode(&h("br"), vec![1, 2, 3], 1000),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            decode(&h("gzip"), b"not gzip".to_vec(), 1000),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            decode(&h("gzip"), gz(&[0u8; 5000]), 1000),
            Err(Error::TooLarge)
        ));
    }
}
