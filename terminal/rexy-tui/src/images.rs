//! Image snapshots come only from an explicit paste in the prompt editor.

use base64::{engine::general_purpose::STANDARD, Engine};
#[cfg(unix)]
use cap_fs_ext::OpenOptionsSyncExt;
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage};
use rexy_protocol::{MAX_IMAGES, MAX_IMAGE_BYTES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Cursor, Read},
    path::Path,
    rc::Rc,
};

const MAX_SOURCE: u64 = 24 * 1024 * 1024;
const MAX_PIXELS: u64 = 24_000_000;
pub(crate) const MARKER_LEN: usize = "[Image #1]".len();

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Attachment {
    pub(crate) start: usize,
    pub(crate) digest: String,
    #[serde(skip)]
    pub(crate) url: Rc<String>,
}

impl PartialEq for Attachment {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.digest == other.digest
    }
}

impl Attachment {
    pub(crate) fn new(start: usize, url: String) -> Self {
        Self {
            start,
            digest: format!("{:x}", Sha256::digest(url.as_bytes())),
            url: Rc::new(url),
        }
    }

    pub(crate) fn end(&self) -> usize {
        self.start + MARKER_LEN
    }
}

#[derive(Default)]
pub(crate) struct Paste {
    pub(crate) text: String,
    pub(crate) images: Vec<Attachment>,
}

impl Paste {
    pub(crate) fn push_image(&mut self, url: String) -> io::Result<()> {
        if self.images.len() >= MAX_IMAGES
            || self.images.iter().map(|a| a.url.len()).sum::<usize>() + url.len() > MAX_IMAGE_BYTES
        {
            return Err(io::Error::other(
                "Too many images or too much image data. Send fewer images.",
            ));
        }
        self.images.push(Attachment::new(self.text.len(), url));
        self.text.push_str("[Image #1]");
        Ok(())
    }
}

pub(crate) fn clipboard() -> io::Result<Paste> {
    if crate::clipboard::remote() {
        return Err(io::Error::other(
            "Paste an image path on the SSH host instead.",
        ));
    }
    let pixels = arboard::Clipboard::new()
        .and_then(|mut board| board.get_image())
        .map_err(|_| {
            io::Error::other("No clipboard image available. Paste an image path instead.")
        })?;
    let width = u32::try_from(pixels.width).map_err(io::Error::other)?;
    let height = u32::try_from(pixels.height).map_err(io::Error::other)?;
    check_dimensions(width, height)?;
    let rgba = RgbaImage::from_raw(width, height, pixels.bytes.into_owned())
        .ok_or_else(|| io::Error::other("Invalid clipboard image."))?;
    let mut paste = Paste::default();
    paste.push_image(encode(&DynamicImage::ImageRgba8(rgba))?)?;
    Ok(paste)
}

pub(crate) fn supported(path: &Path) -> bool {
    matches!(
        ImageFormat::from_path(path),
        Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    )
}

/// Do not follow links or open a named pipe on behalf of pasted text.
pub(crate) fn file(root: &Path, relative: &Path) -> io::Result<String> {
    let mut directory = Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    let mut parts = relative.components();
    let name = parts
        .next_back()
        .ok_or_else(|| io::Error::other("Missing file name"))?;
    for part in parts {
        directory = directory.open_dir_nofollow(part)?;
    }
    let info = directory.symlink_metadata(name)?;
    if !info.is_file() || info.nlink() != 1 || info.len() > MAX_SOURCE {
        return Err(io::Error::other(
            "Choose a regular image file up to 24 MiB.",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    options.nonblock(true);
    let file = directory.open_with(name, &options)?;
    let info = file.metadata()?;
    if !info.is_file() || info.nlink() != 1 {
        return Err(io::Error::other("Invalid image file."));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SOURCE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SOURCE {
        return Err(io::Error::other("Image exceeds 24 MiB."));
    }
    let format = ImageFormat::from_path(relative).map_err(io::Error::other)?;
    let (width, height) = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(io::Error::other)?;
    check_dimensions(width, height)?;
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(io::Error::other)?;
    if bytes.len() <= 2 * 1024 * 1024 {
        return Ok(data_url(format, &bytes));
    }
    encode(&image)
}

fn check_dimensions(width: u32, height: u32) -> io::Result<()> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(io::Error::other("Choose an image up to 24 megapixels."));
    }
    Ok(())
}

fn encode(image: &DynamicImage) -> io::Result<String> {
    let mut data = Cursor::new(Vec::new());
    image
        .write_to(&mut data, ImageFormat::Png)
        .map_err(io::Error::other)?;
    if data.position() <= 2 * 1024 * 1024 {
        return Ok(data_url(ImageFormat::Png, data.get_ref()));
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 88)
        .encode_image(&image.thumbnail(2048, 2048).to_rgb8())
        .map_err(io::Error::other)?;
    Ok(data_url(ImageFormat::Jpeg, &jpeg))
}

fn data_url(format: ImageFormat, data: &[u8]) -> String {
    format!(
        "data:{};base64,{}",
        format.to_mime_type(),
        STANDARD.encode(data)
    )
}
