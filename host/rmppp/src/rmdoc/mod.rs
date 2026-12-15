//! Native Rust port of the rmdocs renderer (MIT, by Sébastien Kerbourch),
//! producing an annotated PDF from a reMarkable `.rmdoc` archive without
//! Python, cairo or external converters.
//!
//! The format knowledge comes from rmdocs and rmscene (MIT, Rick Lupton).
//! rmdocs' brush/SVG files derive from maxio/rmc (LGPL); the pen formulas and
//! layout here were written from the observed behaviour, not line-copied.
//!
//! The pipeline follows rmdocs:
//! 1. `content` reads the zip: metadata, content page order, background PDF
//!    and each page's `.rm` file;
//! 2. `rm` parses the V6 page format into a scene tree (groups, strokes,
//!    text);
//! 3. `brush` turns each stroke into short polylines with per-segment width,
//!    colour and opacity;
//! 4. `render` places the strokes on the background PDF page (or on a
//!    bounding-box sized page for document pages rMarkable added) and writes
//!    the result with `lopdf`.

pub mod brush;
pub mod content;
pub mod render;
pub mod rm;
pub mod text;

use std::path::Path;

/// Convert an rmdoc file into PDF bytes.  Multi-document archives are
/// rendered document by document; the normal tablet export holds one.
pub fn convert_file(path: &Path) -> Result<Vec<u8>, String> {
    let documents = content::read_file(path)?;
    convert_documents(documents)
}

/// The original PDF stored inside an rmdoc archive, if any.
pub fn extract_pdf(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let documents = content::read_file(path)?;
    Ok(documents.into_iter().next().and_then(|doc| doc.pdf))
}

fn convert_documents(documents: Vec<content::RmdocDocument>) -> Result<Vec<u8>, String> {
    let document = documents
        .into_iter()
        .next()
        .ok_or_else(|| "the rmdoc contains no document".to_owned())?;
    render::render_document(&document)
}
