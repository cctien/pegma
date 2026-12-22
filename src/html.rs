//! arXiv's HTML rendering of a revision, which LaTeXML makes from its TeX source:
//! its URL, fetching it, and the Markdown kept of it for reading and searching.
//! The Markdown keeps what the PDF prints and the TeX does not, such as section,
//! equation and theorem numbers and resolved references, with math as LaTeX
//! (`$…$`, `$$…$$`) and each section heading ending in its anchor on the page,
//! `{#S3.SS2}`, so a section links to `<url>#S3.SS2`.
use crate::{arxiv::Reference, local, text};
use anyhow::{Context, Result, ensure};
use serde_yaml::{Mapping, Value};
use std::{fs, io::Write, path::Path};

/// LaTeXML marks what it could not convert, such as an unknown macro, with
/// `ltx_ERROR`; a page with more is kept as a link but not as Markdown.
const TOLERATED_ERRORS: usize = 10;

pub fn url(reference: &Reference) -> String {
    format!("https://arxiv.org/html/{}", reference.identifier())
}

/// The name of a revision's Markdown, `arxiv-<id>v<n>.md`.
pub fn file_name(reference: &Reference) -> Result<String> {
    Ok(format!(
        "arxiv-{}v{}.md",
        reference.id.replace('/', "-"),
        reference.version.context("arXiv HTML needs a revision")?
    ))
}
/// Where a revision's Markdown is kept: `<directory>/html/<file_name>`.
pub fn relative_path(paper: &Value, reference: &Reference) -> Result<String> {
    Ok(format!(
        "{}/html/{}",
        text(&paper["directory"])?.trim_end_matches('/'),
        file_name(reference)?
    ))
}

/// Write Markdown at `destination`, never over an existing file.
pub fn install(destination: &Path, markdown: &str) -> Result<()> {
    let parent = destination.parent().context("HTML has no parent")?;
    fs::create_dir_all(parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(markdown.as_bytes())?;
    staged
        .persist_noclobber(destination)
        .with_context(|| format!("Cannot write {}", destination.display()))?;
    Ok(())
}
/// Undo `install`: remove the file, and its directory if that leaves it empty.
pub fn uninstall(destination: &Path) -> Result<()> {
    fs::remove_file(destination)?;
    if let Some(parent) = destination.parent() {
        fs::remove_dir(parent).ok();
    }
    Ok(())
}

/// A revision's page, fetched: `None` when arXiv has none, else its Markdown,
/// `None` when the page is not one LaTeXML converted well.
pub fn fetch(root: &Path, reference: &Reference) -> Result<Option<Option<String>>> {
    let page = tempfile::NamedTempFile::new_in(root)?;
    let address = url(reference);
    if !crate::net::fetch(root, &address, page.path())? {
        return Ok(None);
    }
    let body = std::fs::read(page.path())?;
    Ok(Some(markdown(&String::from_utf8_lossy(&body), &address)?))
}

/// The `html` field of an arXiv document: the page, and the kept Markdown if any.
pub fn metadata(reference: &Reference, path: Option<&str>) -> Value {
    let mut m = Mapping::new();
    m.insert("url".into(), url(reference).into());
    if let Some(path) = path {
        m.insert("path".into(), path.into());
    }
    Value::Mapping(m)
}

pub fn validate(root: &Path, paper: &Value, document: &Value, reference: &Reference) -> Result<()> {
    let html = &document["html"];
    if html.is_null() {
        return Ok(());
    }
    ensure!(
        text(&html["url"])? == url(reference),
        "HTML URL and PDF revision disagree"
    );
    if !html["path"].is_null() {
        let path = text(&html["path"])?;
        ensure!(
            path == relative_path(paper, reference)?,
            "HTML path and PDF revision disagree"
        );
        ensure!(
            local(root, path)?.is_file(),
            "HTML Markdown is not a file: {path}"
        );
    }
    Ok(())
}

/// A token for text that htmd would otherwise escape, such as LaTeX, put back
/// after conversion.
fn token(kept: &mut Vec<String>, text: String) -> String {
    kept.push(text);
    format!("PEGMAKEPT{}X", kept.len() - 1)
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The Markdown of a LaTeXML page served at `address`; `None` when it is not one,
/// or LaTeXML marked more than it tolerates as unconverted.
pub fn markdown(html: &str, address: &str) -> Result<Option<String>> {
    let page = dom_query::Document::from(html);
    let article = page.select("article.ltx_document");
    if article.is_empty() || page.select(".ltx_ERROR").length() > TOLERATED_ERRORS {
        return Ok(None);
    }
    let document = dom_query::Document::from(article.html().as_ref());
    let mut kept = Vec::new();
    // Backlinks from the bibliography and page furniture are not the paper's text.
    for noise in [
        ".ltx_bib_cited",
        ".ltx_page_logo",
        "button",
        "nav",
        "script",
        "style",
    ] {
        document.select(noise).remove();
    }
    for table in document
        .select("table.ltx_equation, table.ltx_equationgroup")
        .iter()
    {
        let rows: Vec<String> = table
            .select("tr")
            .iter()
            .filter_map(|row| {
                let math: Vec<String> = row
                    .select("math")
                    .iter()
                    .filter_map(|m| m.attr("alttext").map(|a| a.to_string()))
                    .collect();
                if math.is_empty() {
                    return None;
                }
                let number = row.select(".ltx_eqn_eqno").text();
                let number = number.trim();
                let line = format!("$${}$$", math.join(" "));
                Some(format!(
                    "<p>{}</p>",
                    token(
                        &mut kept,
                        if number.is_empty() {
                            line
                        } else {
                            format!("{line} {number}")
                        }
                    )
                ))
            })
            .collect();
        table.replace_with_html(rows.concat());
    }
    for math in document.select("math").iter() {
        let latex = math
            .attr("alttext")
            .map(|a| a.to_string())
            .unwrap_or_default();
        let latex = latex.trim();
        let shown = if math.attr("display").as_deref() == Some("block") {
            format!("$${latex}$$")
        } else {
            format!("${latex}$")
        };
        math.replace_with_html(token(&mut kept, shown));
    }
    // A theorem's or a paragraph's title runs into its text; only sectioning
    // headings stay headings, as in the TeX.
    // htmd lays out only simple tables; LaTeX's become one row per line, each
    // cell as LaTeXML shows it.
    for table in document.select("table.ltx_tabular").iter() {
        let rows: Vec<String> = table
            .select("tr")
            .iter()
            .map(|row| {
                let cells: Vec<String> = row
                    .select("th, td")
                    .iter()
                    .map(|cell| {
                        cell.text()
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .replace('|', "\\|")
                    })
                    .collect();
                format!("| {} |", cells.join(" | "))
            })
            .collect();
        let Some(columns) = rows.iter().map(|r| r.matches(" | ").count() + 1).max() else {
            continue;
        };
        let rule = format!("|{}", " --- |".repeat(columns));
        let lines: Vec<&str> = rows
            .iter()
            .take(1)
            .map(String::as_str)
            .chain([rule.as_str()])
            .chain(rows.iter().skip(1).map(String::as_str))
            .collect();
        table.replace_with_html(format!("<p>{}</p>", token(&mut kept, lines.join("\n"))));
    }
    for title in document
        .select("h4.ltx_title_paragraph, h5.ltx_title_paragraph, h6:not(.ltx_title_abstract)")
        .iter()
    {
        title.replace_with_html(format!("<p><strong>{}</strong></p>", title.inner_html()));
    }
    for title in document.select("h6.ltx_title_abstract").iter() {
        title.replace_with_html(format!("<h2>{}</h2>", title.inner_html()));
    }
    for tag in document.select(".ltx_tag_appendix").iter() {
        let label = tag.text();
        tag.set_html(escape(label.trim_start_matches("Appendix ")));
    }
    for title in document
        .select(".ltx_title_section, .ltx_title_subsection, .ltx_title_subsubsection, .ltx_title_appendix, .ltx_title_bibliography")
        .iter()
    {
        if let Some(id) = title.parent().attr("id") {
            title.append_html(token(&mut kept, format!(" {{#{id}}}")));
        }
    }
    // A link within the page is a citation or a cross-reference; its text says it.
    for link in document.select("a[href^='#']").iter() {
        link.replace_with_html(link.inner_html());
    }
    let base = url::Url::parse(address).context("Invalid arXiv HTML URL")?;
    for image in document.select("img[src]").iter() {
        if let Some(src) = image.attr("src")
            && let Ok(absolute) = base.join(&src)
        {
            image.set_attr("src", absolute.as_str());
        }
    }
    let converted = htmd::convert(document.html().as_ref())
        .map_err(|e| anyhow::anyhow!("Cannot convert {address} to Markdown: {e}"))?;
    // A table's token holds the tokens of its cells' math, one level deep.
    let tokens = regex::Regex::new(r"PEGMAKEPT(\d+)X").expect("valid regular expression");
    let mut restored = converted;
    for _ in 0..2 {
        restored = tokens
            .replace_all(&restored, |c: &regex::Captures| {
                c[1].parse::<usize>()
                    .ok()
                    .and_then(|i| kept.get(i))
                    .cloned()
                    .unwrap_or_default()
            })
            .into_owned();
    }
    let blank = regex::Regex::new(r"\n{3,}").expect("valid regular expression");
    Ok(Some(format!(
        "{}\n",
        blank.replace_all(restored.trim(), "\n\n")
    )))
}

/// A Markdown heading's anchor on the page, `## 3 Method {#S3}` → `S3`, and the
/// heading without it.
pub fn anchor(heading: &str) -> (&str, Option<&str>) {
    match heading.strip_suffix('}').and_then(|h| h.rsplit_once(" {#")) {
        Some((title, anchor)) if !anchor.contains(char::is_whitespace) => (title, Some(anchor)),
        _ => (heading, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: &str = r##"<html><body><nav>Back to arXiv</nav><article class="ltx_document">
<h1 class="ltx_title ltx_title_document">A <span>Title</span></h1>
<div class="ltx_abstract"><h6 class="ltx_title ltx_title_abstract">Abstract</h6><p>We use <math alttext="x_{i}^{2}" display="inline"><mi>x</mi></math> keys.</p></div>
<section id="S1" class="ltx_section"><h2 class="ltx_title ltx_title_section"><span class="ltx_tag ltx_tag_section">1 </span>Introduction</h2>
<p>As <cite>(<a href="#bib.bib1">Doe, 2020</a>)</cite> shows, see <a href="https://example.org">here</a>:</p>
<table id="S1.E1" class="ltx_equation ltx_eqn_table"><tbody><tr><td><math alttext="a&amp;=b*c" display="block"><mi>a</mi></math></td><td class="ltx_eqn_cell ltx_eqn_eqno"><span>(1)</span></td></tr></tbody></table>
<div class="ltx_theorem"><h6 class="ltx_title ltx_title_theorem"><span>Theorem 1.1</span></h6><p>It holds.</p></div>
<figure><img src="2305.17310v2/x1.png" alt="Refer to caption"></figure>
<table class="ltx_tabular"><tr><td>Model</td><td>MAE <math alttext="\downarrow" display="inline"></math></td></tr><tr><td>a|b</td><td>0.1</td></tr></table>
<h6 class="ltx_title ltx_title_keywords">Keywords:</h6>
</section>
<section id="A1" class="ltx_appendix"><h2 class="ltx_title ltx_title_appendix"><span class="ltx_tag ltx_tag_appendix">Appendix A </span>Proofs</h2><p>Done.</p></section>
<section id="bib" class="ltx_bibliography"><h2 class="ltx_title ltx_title_bibliography">References</h2>
<ul><li class="ltx_bibitem">J. Doe. A paper. <span class="ltx_bib_cited">Cited by: §1.</span></li></ul></section>
</article></body></html>"##;
    #[test]
    fn pages_become_markdown_with_latex_and_anchors() {
        let md = markdown(PAGE, "https://arxiv.org/html/2305.17310v2")
            .unwrap()
            .unwrap();
        for expected in [
            "# A Title\n",
            "## Abstract\n",
            "We use $x_{i}^{2}$ keys.",
            "## 1 Introduction {#S1}\n",
            "As (Doe, 2020) shows, see [here](https://example.org):",
            "$$a&=b*c$$ (1)",
            "**Theorem 1.1**",
            "![Refer to caption](https://arxiv.org/html/2305.17310v2/x1.png)",
            "## A Proofs {#A1}\n",
            "| Model | MAE $\\downarrow$ |\n| --- | --- |\n| a\\|b | 0.1 |\n",
            "**Keywords:**",
            "## References {#bib}\n",
        ] {
            assert!(md.contains(expected), "{expected:?} in\n{md}");
        }
        assert!(!md.contains("Back to arXiv"));
        assert!(!md.contains("Cited by"));
        assert!(!md.contains("PEGMAKEPT"));
        assert!(!md.contains("\n\n\n"));
    }
    #[test]
    fn other_pages_and_poor_conversions_are_not_kept() {
        assert_eq!(
            markdown("<html><p>No HTML</p></html>", "https://arxiv.org/html/1").unwrap(),
            None
        );
        let errors = PAGE.replace(
            "<p>Done.</p>",
            &"<span class=\"ltx_ERROR\">\\x</span>".repeat(TOLERATED_ERRORS + 1),
        );
        assert_eq!(markdown(&errors, "https://arxiv.org/html/1").unwrap(), None);
    }
    #[test]
    fn anchors_end_headings() {
        assert_eq!(
            anchor("3.2 Method {#S3.SS2}"),
            ("3.2 Method", Some("S3.SS2"))
        );
        assert_eq!(anchor("Sets {#a b}"), ("Sets {#a b}", None));
        assert_eq!(anchor("Plain"), ("Plain", None));
    }
}
