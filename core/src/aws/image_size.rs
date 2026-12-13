use snafu::Snafu;
use std::str::FromStr;
use strum::IntoEnumIterator;
use strum_macros::{AsRefStr, Display, EnumIter};

#[derive(Debug, AsRefStr, Display, EnumIter, Clone, PartialEq)]
pub enum ImageSize {
    HdPlus,
    Hd,
    Md,
    Sm,
}

impl FromStr for ImageSize {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::iter()
            .find(|size| size.as_ref().eq_ignore_ascii_case(s))
            .ok_or(Error::Invalid)
    }
}

#[derive(Debug, AsRefStr, Display, EnumIter, Clone, PartialEq)]
pub enum ImageType {
    Jpeg,
    Webp,
}

impl FromStr for ImageType {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.eq_ignore_ascii_case("jpg") {
            return Ok(Self::Jpeg);
        }
        Self::iter()
            .find(|kind| kind.as_ref().eq_ignore_ascii_case(s))
            .ok_or(Error::Invalid)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageVariant {
    pub size: ImageSize,
    pub kind: ImageType,
}

impl ImageVariant {
    pub const SM_JPEG: Self = Self {
        size: ImageSize::Sm,
        kind: ImageType::Jpeg,
    };

    pub fn expected() -> impl Iterator<Item = Self> {
        ImageSize::iter().flat_map(Self::for_size)
    }

    pub fn for_size(size: ImageSize) -> impl Iterator<Item = Self> {
        ImageType::iter().map(move |kind| Self {
            size: size.clone(),
            kind,
        })
    }
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Invalid string"))]
    Invalid,
}
