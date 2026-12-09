//! Transfer slip images for `POST /api/v2/orders/{orderId}/confirm`.

use std::path::Path;

use crate::{Error, Result};

/// Largest accepted slip image (5 MB).
pub const MAX_SLIP_BYTES: usize = 5 * 1024 * 1024;
/// Most slips accepted in one confirm call.
pub const MAX_SLIPS_PER_CONFIRM: usize = 5;

/// Image formats the server accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlipFormat {
    Jpeg,
    Png,
    Webp,
}

impl SlipFormat {
    pub fn mime(self) -> &'static str {
        match self {
            SlipFormat::Jpeg => "image/jpeg",
            SlipFormat::Png => "image/png",
            SlipFormat::Webp => "image/webp",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            SlipFormat::Jpeg => "jpg",
            SlipFormat::Png => "png",
            SlipFormat::Webp => "webp",
        }
    }

    /// Detects the format from the file's magic bytes.
    pub fn sniff(data: &[u8]) -> Option<Self> {
        if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(SlipFormat::Jpeg)
        } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(SlipFormat::Png)
        } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
            Some(SlipFormat::Webp)
        } else {
            None
        }
    }
}

/// A validated slip image, ready to upload.
#[derive(Clone)]
pub struct Slip {
    pub(crate) data: Vec<u8>,
    pub(crate) file_name: String,
    pub(crate) format: SlipFormat,
}

impl std::fmt::Debug for Slip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slip")
            .field("file_name", &self.file_name)
            .field("format", &self.format)
            .field("len", &self.data.len())
            .finish()
    }
}

impl Slip {
    /// Wraps image bytes. The format is detected from the content (JPG, PNG
    /// or WEBP); anything else, an empty file or one over 5 MB is rejected
    /// locally with [`Error::InvalidRequest`].
    pub fn from_bytes(data: impl Into<Vec<u8>>, file_name: impl Into<String>) -> Result<Self> {
        let data = data.into();
        let mut file_name = file_name.into();
        if data.is_empty() {
            return Err(Error::InvalidRequest("slip image is empty".into()));
        }
        if data.len() > MAX_SLIP_BYTES {
            return Err(Error::InvalidRequest(format!(
                "slip image is {} bytes; the limit is {MAX_SLIP_BYTES} (5MB)",
                data.len()
            )));
        }
        let format = SlipFormat::sniff(&data)
            .ok_or_else(|| Error::InvalidRequest("slip must be a JPG, PNG or WEBP image".into()))?;
        if file_name.trim().is_empty() {
            file_name = format!("slip.{}", format.extension());
        }
        Ok(Self {
            data,
            file_name,
            format,
        })
    }

    /// Reads and validates an image file.
    pub async fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let meta = tokio::fs::metadata(path).await?;
        if meta.len() > MAX_SLIP_BYTES as u64 {
            return Err(Error::InvalidRequest(format!(
                "{} is {} bytes; the limit is {MAX_SLIP_BYTES} (5MB)",
                path.display(),
                meta.len()
            )));
        }
        let data = tokio::fs::read(path).await?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self::from_bytes(data, name)
    }

    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    pub fn format(&self) -> SlipFormat {
        self.format
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub(crate) fn into_part(self) -> reqwest::multipart::Part {
        reqwest::multipart::Part::bytes(self.data)
            .file_name(self.file_name)
            .mime_str(self.format.mime())
            .expect("static mime types are valid")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_formats() {
        assert_eq!(
            SlipFormat::sniff(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(SlipFormat::Jpeg)
        );
        assert_eq!(
            SlipFormat::sniff(b"\x89PNG\r\n\x1a\n...."),
            Some(SlipFormat::Png)
        );
        assert_eq!(
            SlipFormat::sniff(b"RIFF\0\0\0\0WEBPVP8 "),
            Some(SlipFormat::Webp)
        );
        assert_eq!(SlipFormat::sniff(b"GIF89a"), None);
    }

    #[test]
    fn validates_slips() {
        assert!(Slip::from_bytes(Vec::new(), "a.jpg").is_err());
        assert!(Slip::from_bytes(b"%PDF-1.7".to_vec(), "a.pdf").is_err());
        let mut big = vec![0xFF, 0xD8, 0xFF];
        big.resize(MAX_SLIP_BYTES + 1, 0);
        assert!(Slip::from_bytes(big, "a.jpg").is_err());
        let s = Slip::from_bytes(vec![0xFF, 0xD8, 0xFF, 0], "").unwrap();
        assert_eq!(s.file_name(), "slip.jpg");
    }
}
