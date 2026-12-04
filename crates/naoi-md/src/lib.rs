pub mod diff;
pub mod export;
pub mod frontmatter;
pub mod parser;

pub use diff::{
    DiffChangeKind, GutterHunk, GutterHunkKind, InlineDiffKind, InlineDiffSpan, ParagraphDiff,
    compute_gutter_diff, diff_paragraphs, revert_hunk,
};
pub use export::{export_html, export_rich_html};
pub use frontmatter::{
    ArticleMeta, DateSource, ExtractContext, FilenameConvention, FrontMatterEdits,
    FrontMatterFormat, FrontMatterSpan, LineEnding, NewArticleDraft, TitleSource,
    detect_line_ending, extract_meta, extract_meta_from_doc, sanitize_filename_stem,
    scaffold_new_article, scaffold_new_article_with_filenames, split_front_matter,
    update_front_matter,
};
pub use parser::{
    AlertKind, Block, HeadingOutline, Inline, ParsedDocument, TableAlignment, TableCellSpan,
    TableRowSpan, naoi_cmark_options, parse_body_with_offset, parse_document,
};

/// Returns the crate identifier.
pub fn crate_name() -> &'static str {
    "naoi-md"
}
