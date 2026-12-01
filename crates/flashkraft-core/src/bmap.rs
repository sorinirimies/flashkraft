//! Block maps: write only the blocks of an image that hold data.
//!
//! Yocto, Tizen and others publish a `.bmap` file next to an image. It
//! lists which blocks of the image are in use ("mapped") and a checksum for
//! each run of them. The rest — typically most of a root file system image —
//! is unused space that need not be written at all. A 4 GiB image with
//! 600 MiB of data flashes in a fraction of the time.
//!
//! When a block map lies next to the image, the flash pipeline
//!
//! - writes only the mapped ranges, leaving the blocks between them as they
//!   are on the drive;
//! - checks every range against its checksum while it is read, so a damaged
//!   image is found out during the write;
//! - reads back and verifies exactly the ranges it wrote.
//!
//! The format is the one `bmaptool` writes (versions 1.3 – 2.0, SHA-256).

use std::path::{Path, PathBuf};

/// A run of blocks that hold data, `first..=last`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range {
    pub first: u64,
    pub last: u64,
    /// Lower-case hex SHA-256 of the range's bytes, when the map has one.
    pub sha256: Option<String>,
}

/// A parsed block map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bmap {
    /// Size of the (unpacked) image in bytes.
    pub image_size: u64,
    /// Size of a block in bytes.
    pub block_size: u64,
    /// The mapped ranges, ascending and not overlapping.
    pub ranges: Vec<Range>,
}

/// A stretch of the image to write: `len` bytes at `offset`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extent {
    pub offset: u64,
    pub len: u64,
    pub sha256: Option<String>,
}

/// Maps larger than this are not ours to read.
const MAX_BMAP_LEN: u64 = 64 * 1024 * 1024;

/// The text between `<tag …>` and `</tag>`, and what follows it.
fn element<'a>(text: &'a str, tag: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let open = format!("<{tag}");
    let mut from = 0;
    loop {
        let start = from + text[from..].find(&open)?;
        let after = &text[start + open.len()..];
        // `<Range` must not match `<RangeFoo`.
        let boundary = after.chars().next()?;
        if boundary != '>' && !boundary.is_whitespace() {
            from = start + open.len();
            continue;
        }
        let head_end = after.find('>')?;
        let attributes = &after[..head_end];
        let body = &after[head_end + 1..];
        let close = format!("</{tag}>");
        let end = body.find(&close)?;
        return Some((attributes, &body[..end], &body[end + close.len()..]));
    }
}

fn number(text: &str, tag: &str) -> Result<u64, String> {
    let (_, body, _) = element(text, tag).ok_or_else(|| format!("the block map has no <{tag}>"))?;
    body.trim()
        .parse()
        .map_err(|_| format!("the block map's <{tag}> is not a number"))
}

/// The value of `name="…"` among an element's attributes.
fn attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let start = attributes.find(&format!("{name}=\""))? + name.len() + 2;
    let end = attributes[start..].find('"')?;
    Some(&attributes[start..start + end])
}

impl Bmap {
    /// Parse the text of a `.bmap` file.
    pub fn parse(text: &str) -> Result<Self, String> {
        // Comments may contain anything, tags included.
        let mut clean = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("<!--") {
            clean.push_str(&rest[..start]);
            rest = match rest[start..].find("-->") {
                Some(end) => &rest[start + end + 3..],
                None => "",
            };
        }
        clean.push_str(rest);
        let text = clean.as_str();

        let image_size = number(text, "ImageSize")?;
        let block_size = number(text, "BlockSize")?;
        if block_size == 0 || block_size > 64 * 1024 * 1024 {
            return Err(format!(
                "the block map's block size {block_size} is not usable"
            ));
        }
        let blocks = image_size.div_ceil(block_size);

        // Only SHA-256 checksums are checked; others (SHA-1 in old maps) are
        // ignored — the read-back verification still covers what is written.
        let sha256 = element(text, "ChecksumType")
            .is_none_or(|(_, kind, _)| kind.trim().eq_ignore_ascii_case("sha256"));

        let (_, mut map, _) = element(text, "BlockMap").ok_or("the block map has no <BlockMap>")?;
        let mut ranges: Vec<Range> = Vec::new();
        while let Some((attributes, body, after)) = element(map, "Range") {
            map = after;
            let body = body.trim();
            let (first, last) = match body.split_once('-') {
                Some((first, last)) => (first.trim().parse(), last.trim().parse()),
                None => (body.parse(), body.parse()),
            };
            let (Ok(first), Ok(last)) = (first, last) else {
                return Err(format!(
                    "the block map has a range that is not numbers: {body:?}"
                ));
            };
            let (first, last): (u64, u64) = (first, last);
            if first > last || last >= blocks {
                return Err(format!(
                    "the block map's range {first}-{last} lies outside the image's {blocks} blocks"
                ));
            }
            if ranges.last().is_some_and(|previous| first <= previous.last) {
                return Err("the block map's ranges overlap or are out of order".to_string());
            }
            let checksum = attribute(attributes, "chksum")
                .or_else(|| attribute(attributes, "sha1"))
                .filter(|_| sha256)
                .and_then(crate::checksum::parse_sha256);
            ranges.push(Range {
                first,
                last,
                sha256: checksum,
            });
        }
        Ok(Self {
            image_size,
            block_size,
            ranges,
        })
    }

    /// The stretches of the image to write, in order. The last block of the
    /// image may be shorter than a block.
    pub fn extents(&self) -> Vec<Extent> {
        self.ranges
            .iter()
            .map(|range| {
                // Saturating: an absurd image size must not overflow.
                let offset = range.first.saturating_mul(self.block_size);
                let end = range
                    .last
                    .saturating_add(1)
                    .saturating_mul(self.block_size)
                    .min(self.image_size);
                Extent {
                    offset,
                    len: end - offset,
                    sha256: range.sha256.clone(),
                }
            })
            .collect()
    }

    /// Bytes that will be written.
    pub fn mapped_bytes(&self) -> u64 {
        self.extents().iter().map(|e| e.len).sum()
    }
}

/// Names a block map of `image_name` may have: `a.wic.xz.bmap`,
/// `a.wic.bmap`, `a.bmap` — the map describes the unpacked image, so
/// compression suffixes do not count.
pub fn candidate_names(image_name: &str) -> Vec<String> {
    let mut names = vec![format!("{image_name}.bmap")];
    let mut stem = image_name;
    while let Some((shorter, _)) = stem.rsplit_once('.') {
        if shorter.is_empty() {
            break;
        }
        names.push(format!("{shorter}.bmap"));
        stem = shorter;
    }
    names
}

/// The block map file next to `image`, if there is one.
pub fn find(image: &Path) -> Option<PathBuf> {
    let dir = image.parent()?;
    let name = image.file_name()?.to_str()?;
    candidate_names(name)
        .into_iter()
        .map(|candidate| dir.join(candidate))
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= MAX_BMAP_LEN)
        })
}

/// Read and parse the block map at `path`.
pub fn load(path: &Path) -> Result<Bmap, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read the block map {}: {e}", path.display()))?;
    Bmap::parse(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// A map as bmaptool 3 writes it.
    fn sample() -> String {
        format!(
            r#"<?xml version="1.0" ?>
<!-- This file contains the block map for an image file, <Range> 0-99 </Range> -->
<bmap version="2.0">
    <!-- Image size in bytes: 4.0 MiB -->
    <ImageSize> 4194304 </ImageSize>
    <BlockSize> 4096 </BlockSize>
    <BlocksCount> 1024 </BlocksCount>
    <MappedBlocksCount> 20 </MappedBlocksCount>
    <ChecksumType> sha256 </ChecksumType>
    <BmapFileChecksum> {SHA_A} </BmapFileChecksum>
    <BlockMap>
        <Range chksum="{SHA_A}"> 0-9 </Range>
        <Range chksum="{SHA_B}"> 500 </Range>
        <Range chksum="{SHA_A}"> 1015-1023 </Range>
    </BlockMap>
</bmap>
"#
        )
    }

    #[test]
    fn a_bmaptool_map_is_read() {
        let map = Bmap::parse(&sample()).unwrap();
        assert_eq!((map.image_size, map.block_size), (4_194_304, 4096));
        assert_eq!(map.ranges.len(), 3, "the range in the comment is not one");
        assert_eq!(
            map.ranges[1],
            Range {
                first: 500,
                last: 500,
                sha256: Some(SHA_B.into())
            }
        );
        let extents = map.extents();
        assert_eq!((extents[0].offset, extents[0].len), (0, 40_960));
        assert_eq!((extents[1].offset, extents[1].len), (500 * 4096, 4096));
        assert_eq!(map.mapped_bytes(), 20 * 4096);
    }

    #[test]
    fn the_last_block_may_be_short() {
        let map = Bmap::parse(
            "<bmap><ImageSize>10000</ImageSize><BlockSize>4096</BlockSize>\
             <BlockMap><Range>0</Range><Range>2</Range></BlockMap></bmap>",
        )
        .unwrap();
        let extents = map.extents();
        assert_eq!((extents[1].offset, extents[1].len), (8192, 10_000 - 8192));
        assert_eq!(extents[1].sha256, None, "no checksum, nothing to check");
        assert_eq!(map.mapped_bytes(), 4096 + 1808);
    }

    #[test]
    fn checksums_that_are_not_sha256_are_left_out() {
        let sha1 = "da39a3ee5e6b4b0d3255bfef95601890afd80709";
        let map = Bmap::parse(&format!(
            "<bmap version=\"1.2\"><ImageSize>8192</ImageSize><BlockSize>4096</BlockSize>\
             <BlockMap><Range sha1=\"{sha1}\">0-1</Range></BlockMap></bmap>"
        ))
        .unwrap();
        assert_eq!(map.ranges[0].sha256, None);

        let typed = Bmap::parse(&format!(
            "<bmap><ImageSize>8192</ImageSize><BlockSize>4096</BlockSize>\
             <ChecksumType>sha1</ChecksumType>\
             <BlockMap><Range chksum=\"{SHA_A}\">0-1</Range></BlockMap></bmap>"
        ))
        .unwrap();
        assert_eq!(
            typed.ranges[0].sha256, None,
            "the map says these are not SHA-256"
        );
    }

    #[test]
    fn an_absurdly_large_image_does_not_overflow() {
        let map = Bmap::parse(
            "<bmap><ImageSize>18446744073709551615</ImageSize><BlockSize>4096</BlockSize>\
             <BlockMap><Range>4503599627370495</Range></BlockMap></bmap>",
        )
        .unwrap();
        let extents = map.extents();
        assert_eq!(extents[0].offset + extents[0].len, u64::MAX);
    }

    #[test]
    fn an_empty_map_writes_nothing() {
        let map = Bmap::parse(
            "<bmap><ImageSize>8192</ImageSize><BlockSize>4096</BlockSize><BlockMap></BlockMap></bmap>",
        )
        .unwrap();
        assert!(map.ranges.is_empty());
        assert_eq!(map.mapped_bytes(), 0);
    }

    #[test]
    fn maps_that_do_not_add_up_are_refused() {
        let map = |body: &str| {
            Bmap::parse(&format!(
                "<bmap><ImageSize>40960</ImageSize><BlockSize>4096</BlockSize>\
                 <BlockMap>{body}</BlockMap></bmap>"
            ))
        };
        for (body, reason) in [
            ("<Range>5-3</Range>", "outside"),
            ("<Range>0-10</Range>", "outside"),
            ("<Range>10</Range>", "outside"),
            ("<Range>0-4</Range><Range>4-6</Range>", "overlap"),
            ("<Range>5</Range><Range>2</Range>", "out of order"),
            ("<Range>a-b</Range>", "not numbers"),
            ("<Range></Range>", "not numbers"),
            ("<Range>-1</Range>", "not numbers"),
        ] {
            let error = map(body).unwrap_err();
            assert!(error.contains(reason), "{body}: {error}");
        }
        for (text, reason) in [
            ("", "<ImageSize>"),
            ("<bmap><ImageSize>1</ImageSize></bmap>", "<BlockSize>"),
            (
                "<bmap><ImageSize>x</ImageSize><BlockSize>1</BlockSize></bmap>",
                "not a number",
            ),
            (
                "<bmap><ImageSize>1</ImageSize><BlockSize>0</BlockSize></bmap>",
                "not usable",
            ),
            (
                "<bmap><ImageSize>1</ImageSize><BlockSize>4096</BlockSize></bmap>",
                "<BlockMap>",
            ),
            (
                "<bmap><ImageSize>1</ImageSize><BlockSize>99999999999</BlockSize></bmap>",
                "not usable",
            ),
        ] {
            let error = Bmap::parse(text).unwrap_err();
            assert!(error.contains(reason), "{text}: {error}");
        }
    }

    #[test]
    fn the_map_of_a_compressed_image_is_named_after_the_unpacked_one() {
        assert_eq!(
            candidate_names("core.wic.xz"),
            ["core.wic.xz.bmap", "core.wic.bmap", "core.bmap"]
        );
        assert_eq!(candidate_names("image"), ["image.bmap"]);
        assert_eq!(candidate_names(".hidden"), [".hidden.bmap"]);
    }

    #[test]
    fn a_map_next_to_the_image_is_found_and_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("core.wic.xz");
        std::fs::write(&image, b"x").unwrap();
        assert_eq!(find(&image), None);

        std::fs::write(dir.path().join("core.wic.bmap"), sample()).unwrap();
        let found = find(&image).unwrap();
        assert_eq!(found, dir.path().join("core.wic.bmap"));
        assert_eq!(load(&found).unwrap().ranges.len(), 3);

        // The most specific name wins.
        std::fs::write(dir.path().join("core.wic.xz.bmap"), "broken").unwrap();
        let specific = find(&image).unwrap();
        assert!(specific.ends_with("core.wic.xz.bmap"));
        assert!(load(&specific).is_err());
        assert!(
            load(&dir.path().join("nope.bmap"))
                .unwrap_err()
                .contains("cannot read")
        );
    }
}
