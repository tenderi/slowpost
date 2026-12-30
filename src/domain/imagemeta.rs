//! Recognising image formats and removing their metadata without
//! re-encoding, for uploads kept at full quality. A phone photo's EXIF can
//! carry the GPS position of someone's home, so it never survives an upload.
//!
//! Kept: the picture, and what decoding needs to show the right colours (JPEG
//! JFIF/Adobe segments and ICC profiles, PNG colour chunks). Everything else
//! goes, known or not: EXIF, XMP, IPTC, comments, text, small previews, and
//! whatever follows the picture's end, where phones put a second picture or a
//! video with a position of its own. The EXIF orientation is put back as a
//! minimal EXIF block holding nothing else, so a portrait photo stays upright.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Jpeg,
    Png,
    Webp,
}

impl Format {
    pub fn mime(self) -> &'static str {
        match self {
            Format::Jpeg => "image/jpeg",
            Format::Png => "image/png",
            Format::Webp => "image/webp",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png => "png",
            Format::Webp => "webp",
        }
    }
}

/// What the bytes are, whatever the browser claimed.
pub fn sniff(b: &[u8]) -> Option<Format> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(Format::Jpeg)
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(Format::Png)
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(Format::Webp)
    } else {
        None
    }
}

/// HEIC/HEIF (iPhone photos), recognised only to give a helpful error.
pub fn is_heic(b: &[u8]) -> bool {
    b.len() >= 12
        && &b[4..8] == b"ftyp"
        && matches!(
            &b[8..12],
            b"heic" | b"heix" | b"mif1" | b"msf1" | b"heim" | b"heis"
        )
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("the image file is damaged or truncated")]
pub struct Malformed;

pub fn strip(b: &[u8]) -> Result<Vec<u8>, Malformed> {
    match sniff(b).ok_or(Malformed)? {
        Format::Jpeg => strip_jpeg(b),
        Format::Png => strip_png(b),
        Format::Webp => strip_webp(b),
    }
}

// ------------------------------------------------------------------ JPEG

pub fn strip_jpeg(b: &[u8]) -> Result<Vec<u8>, Malformed> {
    let mut out = Vec::with_capacity(b.len());
    out.extend_from_slice(&[0xFF, 0xD8]);
    match copy_jpeg(b, &mut out) {
        Ok(()) => {}
        // Damaged or cut short, but there is a picture to show.
        Err(_) if out.windows(2).any(|w| w == [0xFF, 0xDA]) => {}
        Err(e) => return Err(e),
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

/// Copies the parts to keep, from after the first marker to the end marker.
fn copy_jpeg(b: &[u8], out: &mut Vec<u8>) -> Result<(), Malformed> {
    let mut i = 2;
    let mut orientation = None;
    let mut inserted = false;
    loop {
        // Fill bytes (0xFF padding) may precede a marker.
        while i < b.len() && b[i] == 0xFF && i + 1 < b.len() && b[i + 1] == 0xFF {
            i += 1;
        }
        if i + 1 >= b.len() || b[i] != 0xFF {
            return Err(Malformed);
        }
        let marker = b[i + 1];
        // Markers without a length.
        if marker == 0xD9 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            if marker == 0xD9 {
                return Ok(());
            }
            out.extend_from_slice(&b[i..i + 2]);
            i += 2;
            continue;
        }
        if i + 4 > b.len() {
            return Err(Malformed);
        }
        let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
        if len < 2 || i + 2 + len > b.len() {
            return Err(Malformed);
        }
        let seg = &b[i..i + 2 + len];
        let payload = &seg[4..];
        let keep = match marker {
            0xE0 | 0xEE | 0xE2 => {
                payload.starts_with(b"JFIF\0")
                    || payload.starts_with(b"Adobe")
                    || payload.starts_with(b"ICC_PROFILE\0")
            }
            0xE1 => {
                if payload.starts_with(b"Exif\0\0") {
                    orientation = orientation.or_else(|| exif_orientation(&payload[6..]));
                }
                false
            }
            // Frames, tables, scans and restart intervals.
            0xC0..=0xCF | 0xDA..=0xDD => true,
            _ => false,
        };
        // A minimal EXIF holding only the orientation goes right before the
        // first segment that isn't an APPn, so JFIF stays first.
        if !inserted && !(0xE0..=0xEF).contains(&marker) {
            if let Some(o) = orientation.filter(|o| (2..=8).contains(o)) {
                out.extend_from_slice(&orientation_segment(o));
            }
            inserted = true;
        }
        if keep && marker == 0xE0 && payload.len() >= 14 {
            // Without the small preview it may hold: that can show what was
            // cropped away.
            out.extend_from_slice(&[0xFF, 0xE0, 0, 16]);
            out.extend_from_slice(&payload[..12]);
            out.extend_from_slice(&[0, 0]);
        } else if keep {
            out.extend_from_slice(seg);
        }
        i += 2 + len;
        if marker == 0xDA {
            // The scan's data goes on to the next real marker. More scans
            // may follow, with segments between them.
            let end = scan_end(b, i);
            out.extend_from_slice(&b[i..end]);
            i = end;
        }
    }
}

/// Where a scan's data that begins at `from` ends: at a marker other than the
/// restarts (`FF D0` to `FF D7`) and the zero after a data byte of `FF`, which
/// belong to the data.
fn scan_end(b: &[u8], from: usize) -> usize {
    let mut i = from;
    while let Some(ff) = b[i..].iter().position(|&x| x == 0xFF) {
        let at = i + ff;
        // Any number of FF may stand for one.
        let Some(more) = b[at..].iter().position(|&x| x != 0xFF) else {
            break;
        };
        if !matches!(b[at + more], 0x00 | 0xD0..=0xD7) {
            return at;
        }
        i = at + more + 1;
    }
    b.len()
}

/// The orientation tag (0x0112) of IFD0 in a TIFF-structured EXIF block.
pub fn exif_orientation(tiff: &[u8]) -> Option<u16> {
    let le = match tiff.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        let s = tiff.get(o..o + 2)?;
        Some(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let s = tiff.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let count = usize::from(u16_at(ifd)?);
    for n in 0..count.min(512) {
        let e = ifd + 2 + n * 12;
        if u16_at(e)? == 0x0112 {
            return u16_at(e + 8);
        }
    }
    None
}

/// An EXIF block in TIFF structure that says nothing but the orientation.
fn orientation_tiff(o: u16) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM\0\x2a\0\0\0\x08"); // big-endian, IFD0 at 8
    tiff.extend_from_slice(&1u16.to_be_bytes()); // one entry
    tiff.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation
    tiff.extend_from_slice(&3u16.to_be_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_be_bytes()); // count
    tiff.extend_from_slice(&o.to_be_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&0u32.to_be_bytes()); // no next IFD
    tiff
}

fn orientation_segment(o: u16) -> Vec<u8> {
    let tiff = orientation_tiff(o);
    let len = (2 + 6 + tiff.len()) as u16;
    let mut seg = vec![0xFF, 0xE1];
    seg.extend_from_slice(&len.to_be_bytes());
    seg.extend_from_slice(b"Exif\0\0");
    seg.extend_from_slice(&tiff);
    seg
}

// ------------------------------------------------------------------ PNG

pub fn strip_png(b: &[u8]) -> Result<Vec<u8>, Malformed> {
    let mut out = Vec::with_capacity(b.len());
    out.extend_from_slice(&b[..8]);
    let mut i = 8;
    let mut orientation = None;
    let mut pixels = None; // where they begin in `out`
    while i + 12 <= b.len() {
        let len = u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize;
        let end = i
            .checked_add(12)
            .and_then(|x| x.checked_add(len))
            .ok_or(Malformed)?;
        if end > b.len() {
            return Err(Malformed);
        }
        match &b[i + 4..i + 8] {
            b"eXIf" => {
                orientation = orientation.or_else(|| exif_orientation(&b[i + 8..end - 4]));
            }
            b"IEND" => {
                out.extend_from_slice(&b[i..end]);
                // Chromium heeds it only before the pixels.
                if let Some(o) = orientation.filter(|o| (2..=8).contains(o)) {
                    let at = pixels.ok_or(Malformed)?;
                    out.splice(at..at, png_chunk(b"eXIf", &orientation_tiff(o)));
                }
                return Ok(out);
            }
            b"IDAT" => {
                pixels = pixels.or(Some(out.len()));
                out.extend_from_slice(&b[i..end]);
            }
            // The picture, its frames if it moves, and its colours.
            b"IHDR" | b"PLTE" | b"tRNS" | b"acTL" | b"fcTL" | b"fdAT" | b"gAMA" | b"cHRM"
            | b"sRGB" | b"iCCP" | b"cICP" | b"mDCV" | b"cLLI" | b"sBIT" | b"bKGD" | b"pHYs" => {
                out.extend_from_slice(&b[i..end])
            }
            _ => {}
        }
        i = end;
    }
    Err(Malformed)
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(kind);
    chunk.extend_from_slice(data);
    let crc = crc32(&chunk[4..]);
    chunk.extend_from_slice(&crc.to_be_bytes());
    chunk
}

fn crc32(b: &[u8]) -> u32 {
    !b.iter().fold(!0, |crc: u32, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
        })
    })
}

// ------------------------------------------------------------------ WebP

pub fn strip_webp(b: &[u8]) -> Result<Vec<u8>, Malformed> {
    if b.len() < 12 {
        return Err(Malformed);
    }
    let mut body = Vec::with_capacity(b.len());
    body.extend_from_slice(b"WEBP");
    let mut i = 12;
    let mut flags = None; // where the byte that says what else there is went
    let mut orientation = None;
    while i + 8 <= b.len() {
        let kind = &b[i..i + 4];
        let len = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        let padded = len + (len & 1);
        let end = (i + 8).checked_add(padded).ok_or(Malformed)?;
        // The last chunk's pad byte is sometimes missing; accept that.
        let end = if end == b.len() + 1 && len & 1 == 1 {
            b.len()
        } else {
            end
        };
        if end > b.len() {
            return Err(Malformed);
        }
        match kind {
            b"EXIF" => {
                let exif = &b[i + 8..end];
                let tiff = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
                orientation = orientation.or_else(|| exif_orientation(tiff));
            }
            b"VP8X" if len >= 4 => {
                flags = Some(body.len() + 8);
                body.extend_from_slice(&b[i..end]);
                // Clear the "has EXIF" (0x08) and "has XMP" (0x04) flags.
                body[flags.expect("set above")] &= !0x0C;
            }
            // The picture, its transparency, its frames and its colours.
            b"VP8 " | b"VP8L" | b"ALPH" | b"ANIM" | b"ANMF" | b"ICCP" => {
                body.extend_from_slice(&b[i..end]);
            }
            _ => {}
        }
        i = end;
    }
    if let Some(at) = flags
        && let Some(o) = orientation.filter(|o| (2..=8).contains(o))
    {
        let tiff = orientation_tiff(o); // an even length: no padding
        body[at] |= 0x08;
        if body.len() % 2 == 1 {
            body.push(0); // the last chunk's, if it was missing
        }
        body.extend_from_slice(b"EXIF");
        body.extend_from_slice(&(tiff.len() as u32).to_le_bytes());
        body.extend_from_slice(&tiff);
    }
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, marker];
        v.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(payload);
        v
    }

    fn exif_with(orientation: u16, gps: bool) -> Vec<u8> {
        // Little-endian TIFF: IFD0 with orientation and (optionally) a GPS pointer.
        let mut t = b"II\x2a\0\x08\0\0\0".to_vec();
        let n: u16 = if gps { 2 } else { 1 };
        t.extend_from_slice(&n.to_le_bytes());
        t.extend_from_slice(&0x0112u16.to_le_bytes());
        t.extend_from_slice(&3u16.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&orientation.to_le_bytes());
        t.extend_from_slice(&[0, 0]);
        if gps {
            t.extend_from_slice(&0x8825u16.to_le_bytes());
            t.extend_from_slice(&4u16.to_le_bytes());
            t.extend_from_slice(&1u32.to_le_bytes());
            t.extend_from_slice(&26u32.to_le_bytes());
        }
        t.extend_from_slice(&0u32.to_le_bytes());
        t.extend_from_slice(b"GPS 60.1699N 24.9384E");
        let mut p = b"Exif\0\0".to_vec();
        p.extend_from_slice(&t);
        p
    }

    fn jpeg(orientation: u16) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8];
        v.extend(seg(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        v.extend(seg(0xE1, &exif_with(orientation, true)));
        v.extend(seg(
            0xE1,
            b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>secret</x:xmpmeta>",
        ));
        v.extend(seg(0xE2, b"ICC_PROFILE\0\x01\x01profile"));
        v.extend(seg(0xED, b"Photoshop 3.0\0IPTC city"));
        v.extend(seg(0xFE, b"a comment"));
        v.extend(seg(0xDB, &[0u8; 65]));
        v.extend(seg(0xDA, &[1, 2, 3]));
        v.extend_from_slice(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD9]);
        v
    }

    fn contains(h: &[u8], n: &[u8]) -> bool {
        h.windows(n.len()).any(|w| w == n)
    }

    #[test]
    fn sniffing() {
        assert_eq!(sniff(&jpeg(1)), Some(Format::Jpeg));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nxxxx"), Some(Format::Png));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(Format::Webp));
        assert_eq!(sniff(b"GIF89a"), None);
        assert!(is_heic(b"\0\0\0\x18ftypheic\0\0\0\0"));
        assert!(!is_heic(b"\0\0\0\x18ftypisom"));
        assert_eq!(Format::Webp.mime(), "image/webp");
        assert_eq!(Format::Jpeg.ext(), "jpg");
    }

    #[test]
    fn jpeg_loses_metadata_keeps_orientation_and_colour() {
        let src = jpeg(6);
        assert!(contains(&src, b"GPS 60.1699N"));
        let out = strip(&src).unwrap();
        assert!(!contains(&out, b"GPS"));
        assert!(!contains(&out, b"xmpmeta"));
        assert!(!contains(&out, b"IPTC"));
        assert!(!contains(&out, b"a comment"));
        assert!(contains(&out, b"JFIF"));
        assert!(contains(&out, b"ICC_PROFILE"));
        // The scan data is untouched, including stuffed bytes and EOI.
        assert!(out.ends_with(&[1, 2, 3, 0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD9]));
        // Orientation survives as a minimal EXIF right after the APPn run.
        let at = out.windows(6).position(|w| w == b"Exif\0\0").unwrap();
        assert_eq!(exif_orientation(&out[at + 6..]), Some(6));
        assert!(at > out.windows(4).position(|w| w == b"JFIF").unwrap());
    }

    #[test]
    fn nothing_hides_in_a_jpeg() {
        let mut src = jpeg(6);
        src.truncate(src.len() - 2); // without its end
        // A progressive JPEG has more scans, with tables between them.
        src.extend(seg(0xE1, &exif_with(1, true)));
        src.extend(seg(0xFE, b"a late comment"));
        src.extend(seg(0xC4, b"table"));
        src.extend(seg(0xDA, &[4, 5, 6]));
        src.extend_from_slice(&[0x56, 0xFF, 0xD0, 0x78, 0xFF, 0xFF, 0x00, 0x9A]);
        let picture = [&src[..], &[0xFF, 0xD9]].concat();
        let out = strip(&picture).unwrap();
        for gone in [&b"GPS"[..], b"late comment"] {
            assert!(!contains(&out, gone), "{out:x?}");
        }
        assert!(contains(&out, b"table"));
        assert!(out.ends_with(&[
            4, 5, 6, 0x56, 0xFF, 0xD0, 0x78, 0xFF, 0xFF, 0x00, 0x9A, 0xFF, 0xD9
        ]));
        // Another picture or a video after the end.
        assert_eq!(strip(&[&picture[..], &jpeg(1)].concat()).unwrap(), out);
        assert_eq!(
            strip(&[&picture[..], b"\0\0ftypmp42 GPS"].concat()),
            Ok(out.clone())
        );
        // Cut short, or damaged after the first scan.
        assert_eq!(strip(&src).unwrap(), out);
        assert_eq!(
            strip(&[&src[..], b"\xff\xe1\xff\xffGPS"].concat()),
            Ok(out.clone())
        );
        // What is clean stays as it is.
        assert_eq!(strip(&out).unwrap(), out);

        // The preview in a JFIF segment, and an APP0 of another kind.
        let mut p = vec![0xFF, 0xD8];
        p.extend(seg(0xE0, b"JFIF\0\x01\x02\x01\0\x48\0\x48\x02\x01preview"));
        p.extend(seg(0xE0, b"JFXX\0\x10preview"));
        p.extend(seg(0xEE, b"Adobe\0\x64\0\0\0\0\x01"));
        p.extend(seg(0xEE, b"Other"));
        p.extend(seg(0xF7, b"unknown"));
        p.extend(seg(0xDA, &[1]));
        p.extend_from_slice(&[0x12, 0xFF, 0xD9]);
        let mut clean = vec![0xFF, 0xD8];
        clean.extend(seg(0xE0, b"JFIF\0\x01\x02\x01\0\x48\0\x48\0\0"));
        clean.extend(seg(0xEE, b"Adobe\0\x64\0\0\0\0\x01"));
        clean.extend(seg(0xDA, &[1]));
        clean.extend_from_slice(&[0x12, 0xFF, 0xD9]);
        assert_eq!(strip(&p).unwrap(), clean);
    }

    #[test]
    fn upright_jpeg_gets_no_exif_at_all() {
        let out = strip(&jpeg(1)).unwrap();
        assert!(!contains(&out, b"Exif"));
    }

    #[test]
    fn truncated_jpeg_is_rejected() {
        let src = jpeg(1);
        assert_eq!(strip(&src[..20]), Err(Malformed));
        assert_eq!(strip_jpeg(&[0xFF, 0xD8, 0x00]), Err(Malformed));
    }

    #[test]
    fn orientation_parsing() {
        assert_eq!(exif_orientation(&exif_with(8, false)[6..]), Some(8));
        assert_eq!(exif_orientation(b"XX"), None);
        let seg = orientation_segment(3);
        assert_eq!(exif_orientation(&seg[10..]), Some(3));
    }

    #[test]
    fn png_text_and_exif_chunks_go() {
        let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
        p.extend(png_chunk(b"IHDR", &[0; 13]));
        p.extend(png_chunk(b"iCCP", b"icc"));
        p.extend(png_chunk(b"eXIf", b"GPS here"));
        p.extend(png_chunk(b"tEXt", b"Author\0Me"));
        p.extend(png_chunk(
            b"caBX",
            b"Author, in a kind of chunk we don't know",
        ));
        p.extend(png_chunk(b"IDAT", b"pixels"));
        p.extend(png_chunk(b"IEND", b""));
        let out = strip(&p).unwrap();
        assert!(!contains(&out, b"GPS here"));
        assert!(!contains(&out, b"Author"));
        assert!(contains(&out, b"iCCP"));
        assert!(contains(&out, b"pixels"));
        assert!(contains(&out, b"IEND"));
        assert_eq!(strip_png(&p[..p.len() - 5]), Err(Malformed));
        // The checksum every PNG ends with.
        assert!(png_chunk(b"IEND", b"").ends_with(&[0xAE, 0x42, 0x60, 0x82]));
    }

    fn webp_chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
        let mut v = kind.to_vec();
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(data);
        if data.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    #[test]
    fn webp_exif_and_xmp_go_and_flags_clear() {
        let mut body = b"WEBP".to_vec();
        body.extend(webp_chunk(
            b"VP8X",
            &[0x0C | 0x10, 0, 0, 0, 1, 0, 0, 1, 0, 0],
        ));
        body.extend(webp_chunk(b"VP8 ", b"frame"));
        body.extend(webp_chunk(b"EXIF", b"GPS!"));
        body.extend(webp_chunk(b"XMP ", b"<xmp/>"));
        body.extend(webp_chunk(
            b"C2PA",
            b"GPS! in a kind of chunk we don't know",
        ));
        let mut w = b"RIFF".to_vec();
        w.extend_from_slice(&(body.len() as u32).to_le_bytes());
        w.extend(body);
        let out = strip(&w).unwrap();
        assert!(!contains(&out, b"GPS!"));
        assert!(!contains(&out, b"<xmp/>"));
        assert!(contains(&out, b"frame"));
        assert_eq!(out[20] & 0x0C, 0, "EXIF/XMP flags cleared");
        assert_eq!(out[20] & 0x10, 0x10, "alpha flag kept");
        let size = u32::from_le_bytes([out[4], out[5], out[6], out[7]]) as usize;
        assert_eq!(size + 8, out.len());
        assert_eq!(strip_webp(b"RIFF"), Err(Malformed));
    }

    #[test]
    fn png_and_webp_keep_their_orientation() {
        let tiff = exif_with(6, true)[6..].to_vec();
        let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
        p.extend(png_chunk(b"IHDR", &[0; 13]));
        p.extend(png_chunk(b"eXIf", &tiff));
        p.extend(png_chunk(b"IDAT", b"pixels"));
        p.extend(png_chunk(b"IEND", b""));
        let mut w = b"RIFF\0\0\0\0WEBP".to_vec();
        w.extend(webp_chunk(b"VP8X", &[0x08, 0, 0, 0, 1, 0, 0, 1, 0, 0]));
        w.extend(webp_chunk(b"VP8 ", b"frame"));
        for exif in [tiff.clone(), exif_with(6, true)] {
            let w = [&w[..], &webp_chunk(b"EXIF", &exif)].concat();
            for src in [&p, &w] {
                let out = strip(src).unwrap();
                assert!(!contains(&out, b"GPS"));
                let at = out.windows(4).position(|w| w == b"MM\0\x2a").unwrap();
                assert_eq!(exif_orientation(&out[at..]), Some(6));
                assert_eq!(strip(&out).unwrap(), out, "clean already");
            }
            assert_eq!(strip(&w).unwrap()[20] & 0x0C, 0x08, "EXIF flag set");
            // Wherever it was, it comes before a PNG's pixels.
            let mut late = p[..8 + 25].to_vec();
            late.extend(png_chunk(b"IDAT", b"pixels"));
            late.extend(png_chunk(b"eXIf", &tiff));
            late.extend(png_chunk(b"IEND", b""));
            assert_eq!(strip(&late).unwrap(), strip(&p).unwrap());
        }
    }
}
