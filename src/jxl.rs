//! JPEG XL: metadata from the file's boxes and header, and decoding for previews with
//! jxl-rs, the decoder in Chrome and Firefox. Thumbnails of big photos only need the
//! file's low frequencies (a 1/8-scale image at the start of it): the rest isn't read.
//!
//! A JPEG XL file is either a bare codestream or an ISO-BMFF style container whose
//! boxes hold the codestream (`jxlc`, or `jxlp` parts), EXIF (`Exif`), XMP (`xml `)
//! and, for files transcoded losslessly from JPEG, the data to rebuild that JPEG
//! (`jbrd`). Metadata boxes may also be Brotli-compressed inside `brob` boxes.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use jxl::api::{
    AlphaMode, Event, JxlColorEncoding, JxlColorProfile, JxlColorType, JxlDataFormat, JxlDecoder,
    JxlDecoderOptions, JxlOutputBuffer, JxlParallelRunner, JxlParallelRunnerFun, JxlPixelFormat,
    ProfileLevel,
};
use rayon::prelude::*;

const CONTAINER_SIGNATURE: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n";
/// EXIF and XMP boxes are small; anything bigger is not worth reading.
const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;
/// The image header sits near the start of the codestream; give up after this much.
const MAX_HEADER_BYTES: usize = 4 * 1024 * 1024;

/// How much of the file is read at a time.
const CHUNK: usize = 128 * 1024;
/// Pixels × channels a preview may decode: about 170 megapixels. Beyond it, the file is
/// served as it is.
const MAX_SAMPLES: usize = 512 << 20;
/// Images with more pixels than this are decoded one at a time, to bound memory.
const BIG_PIXELS: usize = 50_000_000;
static BIG: Mutex<()> = Mutex::new(());

/// Whether animations get a still for the viewer too. Off on the server, where the
/// browser plays the original; PixelG turns it on, Android having no JPEG XL decoder.
static STILLS_ONLY: AtomicBool = AtomicBool::new(false);

pub fn show_stills_only() {
    STILLS_ONLY.store(true, Ordering::Relaxed);
}

pub fn is_jxl(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jxl"))
}

/// One box of a container: its type, where its body starts and how long it is
/// (`None`: to the end of the file).
struct BoxHeader {
    kind: [u8; 4],
    body: u64,
    len: Option<u64>,
}

/// Reads the box header at `pos`, or `None` at the end of the file.
fn box_at(reader: &mut (impl Read + Seek), pos: u64) -> Result<Option<BoxHeader>> {
    reader.seek(SeekFrom::Start(pos))?;
    let mut header = [0u8; 16];
    let mut got = 0;
    while got < 8 {
        let n = reader.read(&mut header[got..8])?;
        if n == 0 {
            return if got == 0 {
                Ok(None)
            } else {
                bail!("truncated box")
            };
        }
        got += n;
    }
    let size = u32::from_be_bytes(header[0..4].try_into().unwrap());
    let kind: [u8; 4] = header[4..8].try_into().unwrap();
    let (body, len) = match size {
        0 => (pos + 8, None),
        1 => {
            reader.read_exact(&mut header[8..16])?;
            let size = u64::from_be_bytes(header[8..16].try_into().unwrap());
            if size < 16 {
                bail!("bad box size");
            }
            (pos + 16, Some(size - 16))
        }
        s if s < 8 => bail!("bad box size"),
        s => (pos + 8, Some(u64::from(s) - 8)),
    };
    Ok(Some(BoxHeader { kind, body, len }))
}

/// The TIFF structure of the file's EXIF box, if it has one. Only box headers and the
/// EXIF box itself are read.
pub fn exif(path: &Path) -> Option<Vec<u8>> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut signature = [0u8; 12];
    file.read_exact(&mut signature).ok()?;
    if signature != CONTAINER_SIGNATURE {
        return None;
    }
    let mut pos = 12;
    while let Some(b) = box_at(&mut file, pos).ok()? {
        let len = b.len?;
        let body = match &b.kind {
            b"Exif" | b"brob" if len <= MAX_METADATA_BYTES => {
                let mut body = vec![0; len as usize];
                file.read_exact(&mut body).ok()?;
                body
            }
            _ => Vec::new(),
        };
        match &b.kind {
            b"Exif" => return tiff(&body).map(<[u8]>::to_vec),
            b"brob" if body.starts_with(b"Exif") => {
                return tiff(&unbrotli(&body[4..]).ok()?).map(<[u8]>::to_vec);
            }
            _ => {}
        }
        // A corrupt size could wrap around and send us back to the start forever.
        pos = b.body.checked_add(len)?;
    }
    None
}

/// The TIFF structure in an `Exif` box body, which starts with its offset.
fn tiff(body: &[u8]) -> Option<&[u8]> {
    let offset = u32::from_be_bytes(body.get(0..4)?.try_into().unwrap()) as usize;
    body.get(4 + offset..)
}

/// Decompresses a `brob` box's content (after its 4-byte inner type), up to
/// `MAX_METADATA_BYTES`.
fn unbrotli(compressed: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    brotli_decompressor::Decompressor::new(compressed, 4096)
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut out)?;
    if out.len() as u64 > MAX_METADATA_BYTES {
        bail!("metadata box too large");
    }
    Ok(out)
}

fn decoder() -> JxlDecoder {
    let mut options = JxlDecoderOptions::default();
    options.sample_limit = Some(MAX_SAMPLES);
    options.max_profile_level = ProfileLevel::Main10;
    options.alpha_mode = AlphaMode::Unpremultiplied;
    JxlDecoder::new(options)
}

/// The image's size, upright (after its orientation is applied), from its header.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut input = Input::open(path).ok()?;
    let mut decoder = decoder();
    loop {
        match input
            .feed(|bytes| decoder.process(bytes, None, None))
            .ok()?
        {
            Event::BasicInfo => {
                let (width, height) = decoder.basic_info()?.size;
                return Some((width.try_into().ok()?, height.try_into().ok()?));
            }
            Event::NeedMoreInput { .. } if input.data.len() < MAX_HEADER_BYTES => {
                if !input.read_more().ok()? {
                    return None;
                }
            }
            _ => return None,
        }
    }
}

/// A file read bit by bit, as the decoder asks for more.
struct Input {
    file: File,
    data: Vec<u8>,
    /// How much of `data` the decoder has taken.
    taken: usize,
}

impl Input {
    fn open(path: &Path) -> Result<Self> {
        let mut input = Self {
            file: File::open(path)?,
            data: Vec::new(),
            taken: 0,
        };
        input.read_more()?;
        Ok(input)
    }

    /// Reads the next chunk; false at the end of the file.
    fn read_more(&mut self) -> Result<bool> {
        Ok((&mut self.file)
            .take(CHUNK as u64)
            .read_to_end(&mut self.data)?
            > 0)
    }

    /// Reads the rest of the file.
    fn read_all(&mut self) -> Result<()> {
        self.file.read_to_end(&mut self.data)?;
        Ok(())
    }

    fn feed<T>(&mut self, f: impl FnOnce(&mut &[u8]) -> T) -> T {
        let mut rest = &self.data[self.taken..];
        let result = f(&mut rest);
        self.taken = self.data.len() - rest.len();
        result
    }
}

/// Spreads one image over all cores. On a rayon thread (the thumbnail warm-up, which
/// already makes several at once) it stays on that thread: waiting there could pick up
/// another whole image, piling up memory.
struct Runner(usize);

impl Runner {
    fn new() -> Self {
        // Fuzzing tells contained panics by thread (see `guard`), so it stays on one too.
        if cfg!(fuzzing) {
            return Self(1);
        }
        Self(match rayon::current_thread_index() {
            Some(_) => 1,
            None => rayon::current_num_threads(),
        })
    }
}

impl JxlParallelRunner for Runner {
    fn run(&mut self, num: usize, f: &JxlParallelRunnerFun<'_>) -> jxl::error::Result<()> {
        if self.0 == 1 {
            return (0..num).try_for_each(f);
        }
        (0..num).into_par_iter().with_max_len(1).try_for_each(f)
    }

    fn num_threads(&self) -> usize {
        self.0
    }
}

/// Upright pixels, transparency flattened onto white.
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// 1 (grey) or 3 (RGB).
    pub channels: usize,
    pub data: Vec<u8>,
    /// The pixels' colour profile, unless it's sRGB.
    pub icc: Option<Vec<u8>>,
}

/// Decodes the first frame for a preview. `target` gives the preview's size for an
/// image's: when a 1/8-scale image covers it, only that much detail is decoded (the
/// pixels still come out at full size). `None`: an animation for the browser to play.
pub fn decode(
    path: &Path,
    play_animations: bool,
    target: impl Fn(u32, u32) -> (u32, u32),
) -> Result<Option<Decoded>> {
    let error = |e| anyhow::anyhow!("decoding {}: {e}", path.display());
    let mut input = Input::open(path)?;
    let mut decoder = decoder();
    let mut runner = Runner::new();
    loop {
        match input
            .feed(|bytes| decoder.process(bytes, None, Some(&mut runner)))
            .map_err(error)?
        {
            Event::BasicInfo => break,
            Event::NeedMoreInput { .. } if input.read_more()? => {}
            _ => bail!("{} has no image header", path.display()),
        }
    }
    let info = decoder.basic_info().context("no image info")?;
    let animated = info.animation.is_some();
    if animated && play_animations && !STILLS_ONLY.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let (w, h) = info.size;
    if w.saturating_mul(h).saturating_mul(3) > MAX_SAMPLES {
        bail!("{} is too large: {w}×{h}", path.display());
    }
    let (width, height) = (u32::try_from(w)?, u32::try_from(h)?);
    let extra = info.extra_channels.len();
    let xyb = !info.uses_original_profile;
    let profile = decoder.embedded_color_profile().context("no profile")?;
    if profile.is_cmyk() {
        bail!("{} is CMYK", path.display());
    }
    let gray = profile.channels() == 1;
    // Images without transparency but with other extra channels get opaque alpha.
    let color_type = match (gray, extra > 0) {
        (true, false) => JxlColorType::Grayscale,
        (true, true) => JxlColorType::GrayscaleAlpha,
        (false, false) => JxlColorType::Rgb,
        (false, true) => JxlColorType::Rgba,
    };
    decoder
        .set_pixel_format(JxlPixelFormat {
            color_type,
            color_data_format: Some(JxlDataFormat::U8 { bit_depth: 8 }),
            extra_channel_format: vec![None; extra],
        })
        .map_err(error)?;
    let srgb = JxlColorProfile::Simple(JxlColorEncoding::srgb(gray));
    let icc = decoder
        .output_color_profile()
        .filter(|p| !p.same_color_encoding(&srgb))
        .and_then(|p| p.try_as_icc())
        .map(|icc| icc.into_owned());

    let _one_at_a_time =
        (w * h > BIG_PIXELS).then(|| BIG.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    let samples = color_type.samples_per_pixel();
    let mut data = vec![0u8; w * h * samples];
    // Whether the low frequencies are enough: known once the frame's header is.
    let mut low = None;
    loop {
        let mut out = [JxlOutputBuffer::new(&mut data, h, w * samples)];
        let event = input
            .feed(|bytes| decoder.process(bytes, Some(&mut out), Some(&mut runner)))
            .map_err(error)?;
        match event {
            Event::FrameHeader => {
                let scale = decoder
                    .scanned_frames()
                    .last()
                    .and_then(|f| input.data.get(usize::try_from(f.file_offset).ok()?..))
                    .and_then(|header| low_frequency_scale(header, xyb));
                let (tw, th) = target(width, height);
                let enough = !animated
                    && extra == 0
                    && scale.is_some_and(|s| width / s >= tw && height / s >= th);
                low = Some(enough);
            }
            Event::NeedMoreInput { .. } => {
                // Draws what's there once all low frequencies are, and nothing before.
                if low == Some(true)
                    && decoder
                        .flush_pixels(&mut out, Some(&mut runner))
                        .map_err(error)?
                {
                    break;
                }
                let before = input.data.len();
                if low == Some(false) {
                    input.read_all()?;
                } else {
                    input.read_more()?;
                }
                if input.data.len() == before {
                    bail!("{} is cut short", path.display());
                }
            }
            Event::FrameComplete { .. } => break,
            Event::BasicInfo | Event::Complete => bail!("{} has no image", path.display()),
        }
    }
    let (channels, data) = match samples {
        2 => (1, flatten::<2, 1>(&data)),
        4 => (3, flatten::<4, 3>(&data)),
        n => (n, data),
    };
    Ok(Some(Decoded {
        width,
        height,
        channels,
        data,
        icc,
    }))
}

/// How much smaller than the image the low frequencies of the frame starting at
/// `header` are, or `None` for losslessly coded frames, which have none. The decoder
/// doesn't tell, so this reads the start of the frame header (ISO/IEC 18181-1, F.2).
fn low_frequency_scale(header: &[u8], xyb: bool) -> Option<u32> {
    const USE_LF_FRAME: u64 = 0x20;
    let mut pos = 0;
    let mut bits = |n: usize| -> Option<u64> {
        let mut value = 0;
        for i in 0..n {
            value |= u64::from(header.get(pos / 8)? >> (pos % 8) & 1) << i;
            pos += 1;
        }
        Some(value)
    };
    if bits(1)? == 1 {
        return Some(8); // all defaults
    }
    bits(2)?; // frame type
    if bits(1)? == 1 {
        return None; // modular (lossless)
    }
    let flags = match bits(2)? {
        0 => 0,
        1 => 1 + bits(4)?,
        2 => 17 + bits(8)?,
        _ => return None,
    };
    let ycbcr = !xyb && bits(1)? == 1;
    if flags & USE_LF_FRAME != 0 {
        return Some(8);
    }
    if ycbcr {
        bits(6)?; // chroma subsampling
    }
    Some(8 << bits(2)?)
}

/// Puts pixels whose last sample is alpha on white, dropping the alpha.
fn flatten<const IN: usize, const OUT: usize>(samples: &[u8]) -> Vec<u8> {
    samples
        .as_chunks::<IN>()
        .0
        .iter()
        .flat_map(|p| -> [u8; OUT] { std::array::from_fn(|i| over_white(p[i], p[IN - 1])) })
        .collect()
}

fn over_white(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 255 * (255 - u16::from(a))) / 255) as u8
}

/// A metadata box of a JPEG XL file held in memory, for finding location data.
pub enum MetadataBox {
    /// An uncompressed `Exif` box: where its TIFF structure starts in the file.
    Exif {
        tiff: usize,
    },
    /// A Brotli-compressed EXIF (TIFF structure) or XMP box: `type_at` is where the
    /// box's `brob` type is in the file.
    CompressedExif {
        type_at: usize,
        tiff: Vec<u8>,
    },
    CompressedXmp {
        type_at: usize,
        xml: Vec<u8>,
    },
}

/// The EXIF and XMP boxes of a JPEG XL file (none for a bare codestream or other files).
/// Uncompressed XMP needs no special handling: it's plain text in the file.
pub fn metadata_boxes(data: &[u8]) -> Result<Vec<MetadataBox>> {
    if !data.starts_with(CONTAINER_SIGNATURE) {
        return Ok(Vec::new());
    }
    let mut reader = std::io::Cursor::new(data);
    let mut found = Vec::new();
    let mut pos = 12;
    while let Some(b) = box_at(&mut reader, pos)? {
        let end = match b.len {
            None => data.len() as u64,
            Some(len) => b.body.checked_add(len).context("bad JPEG XL box size")?,
        };
        if end > data.len() as u64 {
            bail!("truncated JPEG XL box");
        }
        let body = &data[b.body as usize..end as usize];
        let type_at = pos as usize + 4;
        match &b.kind {
            b"Exif" if body.len() >= 4 => {
                let offset = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
                found.push(MetadataBox::Exif {
                    tiff: b.body as usize + 4 + offset,
                });
            }
            b"brob" if body.starts_with(b"Exif") => {
                let exif = unbrotli(&body[4..])?;
                let tiff = tiff(&exif).context("bad Exif box")?.to_vec();
                found.push(MetadataBox::CompressedExif { type_at, tiff });
            }
            b"brob" if body.starts_with(b"xml ") => {
                let xml = unbrotli(&body[4..])?;
                found.push(MetadataBox::CompressedXmp { type_at, xml });
            }
            _ => {}
        }
        if b.len.is_none() {
            break;
        }
        pos = end;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{self, MediaKind};

    const TRANSCODED: &[u8] = include_bytes!("../tests/fixtures/transcoded.jxl");
    const ALPHA: &[u8] = include_bytes!("../tests/fixtures/alpha.jxl");

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// A container whose second box claims a 64-bit size that overflows the file
    /// offset (found by fuzzing): an error, not a panic or an endless loop.
    #[test]
    fn huge_box_size_is_rejected() {
        let mut data = CONTAINER_SIGNATURE.to_vec();
        data.extend_from_slice(&[0, 0, 0, 1]);
        data.extend_from_slice(b"Exif");
        data.extend_from_slice(&(u64::MAX - 8).to_be_bytes());
        data.extend_from_slice(&[0; 8]);
        assert!(metadata_boxes(&data).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "a.jxl", &data);
        assert!(exif(&path).is_none());
    }

    /// A crafted file that made the decoder used before (jxl-oxide) panic, found by
    /// fuzzing.
    #[test]
    fn crafted_file_does_not_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "a.jxl",
            include_bytes!("../tests/fixtures/decoder-panic.jxl"),
        );
        let _ = decode(&path, false, |w, h| (w, h));
    }

    /// A 64×48 JPEG with EXIF (camera, date, GPS, orientation 6) transcoded losslessly.
    #[test]
    fn metadata_from_exif_box_and_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "a.jxl", TRANSCODED);
        let info = metadata::read(&mut nom_exif::MediaParser::new(), &path, MediaKind::Image);
        assert_eq!(info.camera_make.as_deref(), Some("TestCam"));
        assert_eq!(info.camera_model.as_deref(), Some("JXL-1"));
        assert!(info.taken_at.is_some());
        assert!((info.latitude.unwrap() - 48.8583).abs() < 1e-3);
        assert!((info.longitude.unwrap() - 2.2944).abs() < 1e-3);
        // Upright size; the header's orientation is applied by the decoder.
        assert_eq!((info.width, info.height), (Some(48), Some(64)));
        assert_eq!(info.orientation, None);
    }

    #[test]
    fn transcoded_jpeg_preview_is_upright() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "a.jxl", TRANSCODED);
        let jpeg = crate::preview::render(&path, crate::preview::Variant::Thumb, 1)
            .unwrap()
            .expect("always converted");
        let size = imagesize::blob_size(&jpeg).unwrap();
        assert_eq!((size.width, size.height), (48, 64));
    }

    /// The first 20 of 164 KB of a 2880×2880 photo: four coloured quarters. That's all
    /// of its low frequencies, so enough for a thumbnail but not for the viewer.
    #[test]
    fn thumbnails_need_only_the_low_frequencies() {
        let dir = tempfile::tempdir().unwrap();
        let start = include_bytes!("../tests/fixtures/low-frequencies.jxl");
        let path = write(dir.path(), "a.jxl", start);
        let image = decode(&path, false, |_, _| (360, 360)).unwrap().unwrap();
        assert_eq!((image.width, image.height, image.channels), (2880, 2880, 3));
        assert!(image.icc.is_none(), "sRGB needs no profile");
        for (x, y, colour) in [
            (700, 700, [200, 40, 40]),
            (2100, 700, [40, 180, 40]),
            (700, 2100, [40, 40, 200]),
            (2100, 2100, [220, 220, 220]),
        ] {
            let px = &image.data[(y * 2880 + x) * 3..][..3];
            let near = px.iter().zip(colour).all(|(&a, b)| a.abs_diff(b) < 30);
            assert!(near, "{px:?} at {x},{y}, not {colour:?}");
        }
        assert!(decode(&path, false, |_, _| (2048, 2048)).is_err());
    }

    #[test]
    fn low_frequency_scale_from_frame_header() {
        assert_eq!(low_frequency_scale(&[0b1], true), Some(8), "all defaults");
        assert_eq!(low_frequency_scale(&[0b1000], true), None, "lossless");
        // Flags 0, then 2× upsampling.
        assert_eq!(low_frequency_scale(&[0b0100_0000], true), Some(16));
        // YCbCr with chroma subsampling bits, no upsampling.
        assert_eq!(
            low_frequency_scale(&[0b1100_0000, 0b1_1111], false),
            Some(8)
        );
        assert_eq!(low_frequency_scale(&[0], true), Some(8));
        assert_eq!(low_frequency_scale(&[], true), None, "cut short");
    }

    #[test]
    fn transparency_is_flattened() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "b.jxl", ALPHA);
        let Decoded {
            width,
            height,
            channels,
            data,
            ..
        } = decode(&path, false, |w, h| (w, h)).unwrap().unwrap();
        assert_eq!((width, height, channels), (40, 30, 3));
        // Left half opaque blue, right half transparent: white.
        let px = |x: usize| &data[(15 * 40 + x) * 3..][..3];
        assert!(px(5)[2] > 200 && px(5)[0] < 60, "{:?}", px(5));
        assert!(px(35).iter().all(|&c| c > 230), "{:?}", px(35));
        assert_eq!(
            metadata::read(&mut nom_exif::MediaParser::new(), &path, MediaKind::Image).width,
            Some(40)
        );
    }

    #[test]
    fn metadata_boxes_are_found() {
        // cjxl compresses the EXIF box.
        let boxes = metadata_boxes(TRANSCODED).unwrap();
        assert!(
            matches!(&boxes[..], [MetadataBox::CompressedExif { tiff, .. }] if tiff.starts_with(b"II*\0") || tiff.starts_with(b"MM\0*"))
        );
        assert!(metadata_boxes(ALPHA).unwrap().is_empty());
        // Compressed data that isn't Brotli: an error, so nothing is shared unchecked.
        let mut bad = TRANSCODED[..12].to_vec();
        bad.extend_from_slice(&[0, 0, 0, 16]);
        bad.extend_from_slice(b"brobExif\xff\xff\xff\xff");
        assert!(metadata_boxes(&bad).is_err());
    }
}
