//! Web pages: blog posts, documentation, essays and other writing that has a URL
//! and no paper identifier. A page is fetched once and rendered by a headless
//! Chromium-family browser, since many pages are built by scripts and arrive empty
//! otherwise; without a browser, curl fetches it as served. Its article is
//! extracted as Firefox's Reader View does (`dom_smoothie`, a port of Mozilla's
//! Readability), with its title, author, site and date, and kept as Markdown
//! (`htmd`) for reading, searching and agents. A page's identity is its normalized
//! URL.
use crate::{add::bib_text, net::curl};
use anyhow::{Context, Result, bail, ensure};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Sites whose pages are papers' records: a URL there that names no arXiv ID, DOI
/// or OpenReview forum is more likely a paper given wrongly than a web page.
const PAPER_SITES: [&str; 20] = [
    "arxiv.org",
    "openreview.net",
    "doi.org",
    "proceedings.neurips.cc",
    "papers.nips.cc",
    "proceedings.mlr.press",
    "jmlr.org",
    "aclanthology.org",
    "openaccess.thecvf.com",
    "ojs.aaai.org",
    "ijcai.org",
    "dl.acm.org",
    "ieeexplore.ieee.org",
    "link.springer.com",
    "sciencedirect.com",
    "nature.com",
    "science.org",
    "semanticscholar.org",
    "scholar.google.com",
    "github.com",
];
/// Whether `add`'s URLs name a web page: one URL that names no paper, book, code,
/// PDF or .bib file. A paper site's URL that names nothing Pegma reads is refused.
pub(crate) fn names_page(urls: &[String]) -> Result<bool> {
    let [url] = urls else {
        return Ok(false);
    };
    let lower = url.to_ascii_lowercase();
    let named = crate::repository::Repository::parse(url).is_ok()
        || crate::openreview::forum_id(url).is_some()
        || crate::doi::reference(url).is_some()
        || crate::books::parse(url).is_some()
        || crate::books::google_id(url).is_some()
        || crate::arxiv::Reference::parse(url).is_ok();
    if named
        || !lower.starts_with("https://") && !lower.starts_with("http://")
        || lower.ends_with(".pdf")
        || lower.ends_with(".bib")
    {
        return Ok(false);
    }
    let host = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_default();
    if let Some(site) = PAPER_SITES
        .iter()
        .find(|site| host == **site || host.ends_with(&format!(".{site}")))
    {
        bail!(
            "{url} is on {site}, a paper site, but names no arXiv ID, DOI or OpenReview forum Pegma reads; add the paper by one of those, attach a proceedings page with `pegma attach`, or pass --web to add the page itself"
        );
    }
    Ok(true)
}
/// Browsers tried in order, by command name; `PEGMA_BROWSER` names another, or
/// `none` for curl alone.
const BROWSERS: [&str; 5] = [
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "chrome",
];
/// How long a browser may take to load and render a page.
const RENDER_LIMIT: Duration = Duration::from_secs(90);
/// Fewer words than this in the extracted article suggest a page that needs a
/// login or scripts curl does not run.
const THIN: usize = 100;

/// A web URL as Pegma records and compares it: HTTPS, the host in lowercase, and
/// no fragment, tracking parameters or trailing slash.
pub(crate) fn normalize(raw: &str) -> Result<String> {
    let mut url = url::Url::parse(raw.trim()).with_context(|| format!("Not a URL: {raw}"))?;
    ensure!(
        matches!(url.scheme(), "https" | "http"),
        "A web page's URL starts with https://: {raw}"
    );
    if url.scheme() == "http" {
        url.set_scheme("https")
            .map_err(|()| anyhow::anyhow!("Cannot use HTTPS for {raw}"))?;
    }
    url.set_fragment(None);
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| {
            !key.starts_with("utm_") && !matches!(key.as_ref(), "fbclid" | "gclid" | "ref_src")
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(kept);
    }
    let path = url.path().to_owned();
    if path.len() > 1 && path.ends_with('/') {
        url.set_path(path.trim_end_matches('/'));
    }
    Ok(url.to_string())
}

/// The browser to render pages with: `PEGMA_BROWSER`, else the first of `BROWSERS`
/// on `PATH`; `None` for curl.
fn browser() -> Option<PathBuf> {
    let on_path = |name: &str| {
        let path = Path::new(name);
        if path.is_absolute() {
            return path.is_file().then(|| path.to_path_buf());
        }
        std::env::split_paths(&std::env::var_os("PATH")?)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    };
    match std::env::var("PEGMA_BROWSER") {
        Ok(name) if name == "none" => None,
        Ok(name) => on_path(&name),
        Err(_) => BROWSERS.iter().find_map(|name| on_path(name)),
    }
}
/// The page as the browser renders it, in a throwaway profile so the user's own
/// browser, open or not, is never touched.
fn render(browser: &Path, url: &str) -> Result<String> {
    let profile = tempfile::tempdir()?;
    let mut child = Command::new(browser)
        .args([
            "--headless",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
        ])
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .args(["--dump-dom", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Cannot run {}", browser.display()))?;
    // Read output while waiting, so a large page cannot fill the pipe and stall.
    let mut stdout = child.stdout.take().context("No browser output")?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut stdout, &mut out).map(|_| out)
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > RENDER_LIMIT {
            child.kill().ok();
            child.wait().ok();
            bail!(
                "{} took over {} s to render {url}",
                browser.display(),
                RENDER_LIMIT.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let html = reader
        .join()
        .map_err(|_| anyhow::anyhow!("Cannot read the browser's output"))??;
    if !status.success() || html.is_empty() {
        let mut stderr = String::new();
        if let Some(mut err) = child.stderr.take() {
            std::io::Read::read_to_string(&mut err, &mut stderr).ok();
        }
        bail!(
            "{} could not render {url}: {}",
            browser.display(),
            stderr.trim()
        );
    }
    Ok(String::from_utf8_lossy(&html).into_owned())
}
/// The page's HTML, rendered by a browser where one is installed, else as served.
fn fetch(root: &Path, url: &str) -> Result<String> {
    if let Some(browser) = browser() {
        match render(&browser, url) {
            Ok(html) => return Ok(html),
            Err(error) => println!("{error:#}; fetching it with curl instead"),
        }
    } else {
        println!(
            "No Chromium or Chrome found; fetching {url} with curl, without running its scripts"
        );
    }
    curl(root, url, None)
}

/// What a page says about itself, and its article as Markdown.
pub(crate) struct Page {
    pub title: String,
    pub authors: Vec<String>,
    pub site: Option<String>,
    /// As YYYY-MM-DD, when the page gives a date that reads as one.
    pub published: Option<String>,
    pub markdown: String,
    pub words: usize,
}
/// A date as YYYY-MM-DD from the start of an ISO 8601 date or time, if it is one.
pub(crate) fn iso_date(value: &str) -> Option<String> {
    let date = value.get(..10)?;
    let mut parts = date.split('-');
    let ok = [4, 2, 2].iter().all(|&n| {
        parts
            .next()
            .is_some_and(|p| p.len() == n && p.bytes().all(|b| b.is_ascii_digit()))
    });
    ok.then(|| date.to_owned())
}
/// Read a page's HTML: its metadata and its article as Markdown.
pub(crate) fn read(html: &str, url: &str) -> Result<Page> {
    let mut readability = dom_smoothie::Readability::new(html, Some(url), None)
        .map_err(|e| anyhow::anyhow!("Cannot read {url}: {e}"))?;
    let article = readability
        .parse()
        .map_err(|e| anyhow::anyhow!("No article found at {url}: {e}"))?;
    // htmd fences only <pre><code>; Sphinx and others write code as a bare <pre>.
    let document = dom_query::Document::from(article.content.as_ref());
    for pre in document.select("pre").iter() {
        if pre.select("code").is_empty() {
            let inner = pre.inner_html();
            pre.set_html(format!("<code>{inner}</code>"));
        }
    }
    let markdown = htmd::convert(document.html().as_ref())
        .map_err(|e| anyhow::anyhow!("Cannot convert {url} to Markdown: {e}"))?;
    let byline = article
        .byline
        .as_deref()
        .map(|b| {
            b.trim()
                .trim_start_matches("By ")
                .trim_start_matches("by ")
                .trim()
        })
        .filter(|b| !b.is_empty());
    let site = article
        .site_name
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    // Readability keeps "Title | Site" when the title alone is short.
    let mut title = article.title.trim().to_owned();
    if let Some(site) = &site {
        for separator in [" | ", " - ", " — ", " – ", " · "] {
            if let Some(rest) = title.strip_suffix(&format!("{separator}{site}")) {
                title = rest.trim().to_owned();
                break;
            }
        }
    }
    Ok(Page {
        title,
        authors: byline.map(|b| vec![b.to_owned()]).unwrap_or_default(),
        site,
        published: article.published_time.as_deref().and_then(iso_date),
        words: markdown.split_whitespace().count(),
        markdown: markdown.trim().to_owned(),
    })
}
/// Fetch and read a page.
pub(crate) fn page(root: &Path, url: &str) -> Result<Page> {
    let page = read(&fetch(root, url)?, url)?;
    if page.words < THIN {
        println!(
            "Only {} words were found at {url}; the page may need a login, or scripts to run",
            page.words
        );
    }
    Ok(page)
}
/// The saved copy: the article under its title, with where and when it came from.
pub(crate) fn copy(page: &Page, url: &str, accessed: &str) -> String {
    format!(
        "# {}\n\nSaved by Pegma from <{url}> on {accessed}.\n\n{}\n",
        page.title, page.markdown
    )
}
/// The page's citation, as biblatex's @online.
pub(crate) fn citation(id: &str, page: &Page, url: &str, accessed: &str) -> String {
    let mut fields = vec![("title", format!("{{{}}}", bib_text(&page.title)))];
    if !page.authors.is_empty() {
        let authors: Vec<String> = page.authors.iter().map(|a| bib_text(a)).collect();
        fields.push(("author", authors.join(" and ")));
    }
    if let Some(site) = &page.site {
        fields.push(("organization", bib_text(site)));
    }
    if let Some(date) = &page.published {
        fields.push(("date", date.clone()));
    }
    fields.push(("url", url.to_owned()));
    fields.push(("urldate", accessed.to_owned()));
    let body: Vec<String> = fields
        .into_iter()
        .map(|(k, v)| format!("  {k} = {{{v}}},"))
        .collect();
    format!("@online{{{id},\n{}\n}}\n", body.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_url_alone_names_a_page_unless_it_names_something_else() {
        let names =
            |urls: &[&str]| names_page(&urls.iter().map(|u| u.to_string()).collect::<Vec<_>>());
        assert!(names(&["https://lilianweng.github.io/posts/2023-06-23-agent/"]).unwrap());
        for other in [
            "https://arxiv.org/abs/2305.17310",
            "https://github.com/owner/repo",
            "https://doi.org/10.1234/kt",
            "https://example.org/book.pdf",
            "https://example.org/refs.bib",
            "9780387310732",
        ] {
            assert!(!names(&[other]).unwrap(), "{other}");
        }
        assert!(!names(&["https://a.org/x", "https://b.org/y"]).unwrap());
        // A mistyped paper URL is refused, not filed as a page.
        let error = names(&["https://arxiv.org/abs/garbage"])
            .unwrap_err()
            .to_string();
        assert!(error.contains("a paper site"), "{error}");
        assert!(names(&["https://proceedings.mlr.press/v1/a.html"]).is_err());
    }
    #[test]
    fn urls_are_normalized() {
        let n = |u| normalize(u).unwrap();
        assert_eq!(
            n("http://Example.ORG/post/?utm_source=x&page=2#intro"),
            "https://example.org/post?page=2"
        );
        assert_eq!(n("https://example.org/"), "https://example.org/");
        assert_eq!(
            n("https://example.org/a/?fbclid=1"),
            "https://example.org/a"
        );
        assert!(normalize("ftp://example.org/a").is_err());
        assert!(normalize("not a url").is_err());
    }
    #[test]
    fn articles_become_markdown_with_their_metadata() {
        let html = format!(
            r#"<html><head><title>A Post | Blog</title>
            <meta property="og:site_name" content="Blog">
            <meta property="article:published_time" content="2023-06-23T00:00:00Z">
            <meta name="author" content="Ada Lovelace"></head>
            <body><nav>Home</nav><article><h1>A Post</h1>{}
            <pre><span>x</span> <span>=</span> 1</pre>
            <p>See <a href="/other">another post</a>, e.g. (this one).</p></article></body></html>"#,
            "<p>Words about engines and the notes on them, at some length. </p>".repeat(30)
        );
        let page = read(&html, "https://example.org/a-post").unwrap();
        assert_eq!(page.title, "A Post");
        assert_eq!(page.authors, ["Ada Lovelace"]);
        assert_eq!(page.site.as_deref(), Some("Blog"));
        assert_eq!(page.published.as_deref(), Some("2023-06-23"));
        // Code stays fenced, links absolute, and punctuation unescaped for grep.
        assert!(
            page.markdown.contains("```\nx = 1\n```"),
            "{}",
            page.markdown
        );
        assert!(
            page.markdown
                .contains("[another post](https://example.org/other)"),
            "{}",
            page.markdown
        );
        assert!(
            page.markdown.contains("e.g. (this one)."),
            "{}",
            page.markdown
        );
        assert!(!page.markdown.contains("Home"));
        let bib = citation("a-post", &page, "https://example.org/a-post", "2026-10-14");
        assert_eq!(
            bib,
            "@online{a-post,\n  title = {{A Post}},\n  author = {Ada Lovelace},\n  organization = {Blog},\n  date = {2023-06-23},\n  url = {https://example.org/a-post},\n  urldate = {2026-10-14},\n}\n"
        );
        assert_eq!(iso_date("Jan 16, 2017T00:00:00Z"), None);
    }
}
