//! Resolve a PMLR paper's primary PDF from its landing page, not its URL layout.
use crate::bib;
use anyhow::{Context, Result, ensure};
use scraper::{Html, Selector};
use url::Url;

pub(crate) fn pdf_url(page: &str, html: &str) -> Result<String> {
    let document = Html::parse_document(html);
    let meta = Selector::parse("meta[name][content]").expect("a constant selector parses");
    let citation = document.select(&meta).find_map(|element| {
        element
            .value()
            .attr("name")?
            .eq_ignore_ascii_case("citation_pdf_url")
            .then(|| element.value().attr("content"))
            .flatten()
    });
    let bibtex = Selector::parse("code#bibtex").expect("a constant selector parses");
    let bib_pdf = document.select(&bibtex).next().and_then(|element| {
        let text = element.text().collect::<String>();
        let entries = bib::entries(&text).ok()?;
        (entries.len() == 1)
            .then(|| entries[0].get("pdf"))
            .flatten()
    });
    let anchors = Selector::parse("a[href]").expect("a constant selector parses");
    let download = document.select(&anchors).find_map(|element| {
        let label = element.text().collect::<String>();
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        label
            .eq_ignore_ascii_case("Download PDF")
            .then(|| element.value().attr("href"))
            .flatten()
    });
    let target = citation
        .filter(|s| !s.trim().is_empty())
        .or(bib_pdf.as_deref().filter(|s| !s.trim().is_empty()))
        .or(download.filter(|s| !s.trim().is_empty()))
        .with_context(|| {
            format!("PMLR page {page} has no PDF link; pass a direct PDF URL with --page {page}")
        })?;
    let mut pdf = Url::parse(page)?
        .join(target.trim())
        .with_context(|| format!("Invalid PDF link on PMLR page {page}"))?;
    ensure!(
        pdf.scheme() == "https"
            && pdf.host_str().is_some()
            && pdf.username().is_empty()
            && pdf.password().is_none(),
        "PMLR page {page} has a PDF link that is not an HTTPS URL without credentials; pass a direct HTTPS PDF URL with --page {page}"
    );
    pdf.set_fragment(None);
    Ok(pdf.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: &str = "https://proceedings.mlr.press/v306/islam26a.html";
    const PDF: &str =
        "https://raw.githubusercontent.com/mlresearch/v306/main/assets/islam26a/islam26a.pdf";

    #[test]
    fn metadata_takes_precedence_over_other_pdfs() {
        let html = format!(
            r#"<META CONTENT='{PDF}' NAME='citation_pdf_url'>
            <a href='supplement.pdf'>Supplementary PDF</a>
            <code id='bibtex'>@inproceedings{{x, pdf={{old.pdf}}}}</code>
            <a href='old.pdf'>Download PDF</a>"#
        );
        assert_eq!(pdf_url(PAGE, &html).unwrap(), PDF);
    }

    #[test]
    fn current_pmlr_bibtex_and_download_link_support_external_hosts() {
        let html = format!(
            r#"<code class='citecode' id='bibtex'>@InProceedings{{pmlr-v306-islam26a,
            title={{Platonic Transformers}}, pdf={{{PDF}}}}}</code>"#
        );
        assert_eq!(pdf_url(PAGE, &html).unwrap(), PDF);
        let html = format!(
            r#"<a href='supplement.pdf'>Supplementary PDF</a>
            <a href='{PDF}'>Download <b>PDF</b></a>"#
        );
        assert_eq!(pdf_url(PAGE, &html).unwrap(), PDF);
    }

    #[test]
    fn relative_links_entities_queries_and_fragments() {
        for (target, expected) in [
            (
                "islam26a/islam26a.pdf",
                "https://proceedings.mlr.press/v306/islam26a/islam26a.pdf",
            ),
            (
                "../assets/paper.pdf",
                "https://proceedings.mlr.press/assets/paper.pdf",
            ),
            (
                "/assets/paper.pdf?x=1&amp;y=2#page=3",
                "https://proceedings.mlr.press/assets/paper.pdf?x=1&y=2",
            ),
            ("//example.org/paper.pdf", "https://example.org/paper.pdf"),
        ] {
            let html = format!(r#"<meta content='{target}' name='citation_pdf_url'>"#);
            assert_eq!(pdf_url(PAGE, &html).unwrap(), expected);
        }
    }

    #[test]
    fn missing_or_unsafe_links_fail_instead_of_guessing() {
        for html in [
            "<html>maintenance</html>",
            "<a href='supp.pdf'>Supplement</a>",
        ] {
            let error = pdf_url(PAGE, html).unwrap_err().to_string();
            assert!(error.contains("no PDF link"));
            assert!(error.contains("--page"));
        }
        for target in [
            "http://example.org/a.pdf",
            "file:///tmp/a.pdf",
            "javascript:alert(1)",
            "https://user:pass@example.org/a.pdf",
        ] {
            let html = format!(r#"<meta name='citation_pdf_url' content='{target}'>"#);
            assert!(pdf_url(PAGE, &html).is_err());
        }
    }
}
