//! arXiv URL normalization and namespace-aware Atom metadata parsing.
use anyhow::{Context, Result, ensure};
use roxmltree::Node;

const ATOM: &str = "http://www.w3.org/2005/Atom";
const ARXIV: &str = "http://arxiv.org/schemas/atom";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub id: String,
    pub version: Option<u32>,
}
impl Reference {
    pub fn parse(url: &str) -> Result<Self> {
        let rest = url
            .trim()
            .strip_prefix("https://")
            .or_else(|| url.trim().strip_prefix("http://"))
            .context("Expected an arXiv URL, e.g. https://arxiv.org/abs/2305.17310")?;
        let (host, path) = rest
            .split_once('/')
            .context("arXiv URL has no paper path")?;
        ensure!(
            matches!(host, "arxiv.org" | "www.arxiv.org" | "export.arxiv.org"),
            "Only arxiv.org paper URLs are supported"
        );
        let path = path.split(['?', '#']).next().unwrap_or(path);
        let (kind, identifier) = path
            .split_once('/')
            .context("Expected /abs/, /pdf/, or /html/ followed by an arXiv ID")?;
        ensure!(
            matches!(kind, "abs" | "pdf" | "html"),
            "Expected an arXiv /abs/, /pdf/, or /html/ URL"
        );
        let identifier = if kind == "pdf" {
            identifier.strip_suffix(".pdf").unwrap_or(identifier)
        } else {
            identifier
        };
        let (id, version) = if let Some((base, v)) = identifier
            .rsplit_once('v')
            .filter(|(_, v)| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        {
            let version: u32 = v.parse().context("Invalid arXiv version")?;
            ensure!(version > 0, "arXiv versions start at v1");
            (base, Some(version))
        } else {
            (identifier, None)
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let valid = if let Some((category, number)) = id.split_once('/') {
            !category.is_empty()
                && category
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'.')
                && number.len() == 7
                && digits(number)
        } else if let Some((date, number)) = id.split_once('.') {
            date.len() == 4 && digits(date) && matches!(number.len(), 4 | 5) && digits(number)
        } else {
            false
        };
        ensure!(valid, "Invalid arXiv identifier: {id}");
        let date = id.rsplit('/').next().unwrap_or(id);
        let month: u8 = date[2..4].parse()?;
        ensure!(
            (1..=12).contains(&month),
            "Invalid month in arXiv identifier"
        );
        Ok(Self {
            id: id.to_owned(),
            version,
        })
    }
    pub fn identifier(&self) -> String {
        match self.version {
            Some(v) => format!("{}v{v}", self.id),
            None => self.id.clone(),
        }
    }
    pub fn url(&self) -> String {
        format!("https://arxiv.org/abs/{}", self.id)
    }
    pub fn pdf_url(&self) -> String {
        format!("https://arxiv.org/pdf/{}", self.identifier())
    }
}

/// Fetch the Atom feed for arXiv IDs (versioned or not) with one API request.
pub(crate) fn query_api(root: &std::path::Path, ids: &[String]) -> Result<String> {
    crate::curl(
        root,
        &format!(
            "https://export.arxiv.org/api/query?id_list={}&max_results={}",
            ids.join(","),
            ids.len()
        ),
        None,
    )
}
/// When the API fails (it answers 429 when overloaded), fetch each ID from
/// OAI-PMH instead and build the same feed from those records.
pub fn query(root: &std::path::Path, ids: &[String]) -> Result<String> {
    ensure!(!ids.is_empty(), "No arXiv IDs to query");
    let api = query_api(root, ids);
    let error = match api {
        Ok(feed) => return Ok(feed),
        // curl repeats its error for each retry; the last line says it all.
        Err(error) => format!("{error:#}")
            .trim()
            .lines()
            .last()
            .unwrap_or_default()
            .to_owned(),
    };
    eprintln!("arXiv API unavailable ({error}); using OAI-PMH");
    let records = ids
        .iter()
        .map(|id| {
            let unversioned = Reference::parse(&format!("https://arxiv.org/abs/{id}"))?.id;
            crate::curl(
                root,
                &format!(
                    "https://oaipmh.arxiv.org/oai?verb=GetRecord&metadataPrefix=arXivRaw&identifier=oai:arXiv.org:{unversioned}"
                ),
                None,
            )
        })
        .collect::<Result<Vec<_>>>()
        .with_context(|| format!("arXiv API failed ({error}), and so did OAI-PMH"))?;
    oai_feed(ids, &records)
}

const OAI: &str = "http://www.openarchives.org/OAI/2.0/";
const RAW: &str = "http://arxiv.org/OAI/arXivRaw/";

/// An Atom feed, as the API would return it, from OAI-PMH arXivRaw records
/// (one per requested ID, in order). A versioned ID gets that revision's date
/// as `updated`; title and abstract are always the latest revision's.
fn oai_feed(ids: &[String], records: &[String]) -> Result<String> {
    let mut feed = format!("<feed xmlns=\"{ATOM}\" xmlns:arxiv=\"{ARXIV}\">\n");
    for (id, record) in ids.iter().zip(records) {
        let requested = Reference::parse(&format!("https://arxiv.org/abs/{id}"))?;
        let doc = roxmltree::Document::parse(record).context("Invalid arXiv OAI-PMH response")?;
        if let Some(error) = doc.descendants().find(|n| n.has_tag_name((OAI, "error"))) {
            anyhow::bail!(
                "arXiv OAI-PMH has no record for {id}: {}",
                error
                    .text()
                    .unwrap_or_else(|| error.attribute("code").unwrap_or("error"))
            );
        }
        let raw = doc
            .descendants()
            .find(|n| n.has_tag_name((RAW, "arXivRaw")))
            .with_context(|| format!("arXiv OAI-PMH returned no arXivRaw record for {id}"))?;
        let text = |name| field(raw, RAW, name);
        let need = |name| {
            text(name).with_context(|| format!("arXiv OAI-PMH record for {id} is missing {name}"))
        };
        ensure!(
            need("id")? == requested.id,
            "arXiv OAI-PMH returned a different paper for {id}"
        );
        let mut dates = Vec::new();
        for version in raw.children().filter(|n| n.has_tag_name((RAW, "version"))) {
            let number: u32 = version
                .attribute("version")
                .and_then(|v| v.strip_prefix('v'))
                .and_then(|v| v.parse().ok())
                .context("Invalid version in arXiv OAI-PMH record")?;
            let date = field(version, RAW, "date").context("arXiv OAI-PMH version has no date")?;
            dates.push((number, iso_date(&date)?));
        }
        dates.sort();
        let (first, last) = match (dates.first(), dates.last()) {
            (Some(first), Some(last)) => (first, last),
            _ => anyhow::bail!("arXiv OAI-PMH record for {id} has no versions"),
        };
        let (version, updated) = match requested.version {
            Some(v) => dates
                .iter()
                .find(|(n, _)| *n == v)
                .with_context(|| format!("arXiv has no version v{v} of {}", requested.id))?,
            None => last,
        };
        let categories = need("categories")?;
        let primary = categories.split_whitespace().next().unwrap_or_default();
        let x = xml_escape;
        feed += &format!(
            "<entry>\n<id>http://arxiv.org/abs/{}v{version}</id>\n<published>{}</published><updated>{updated}</updated>\n<title>{}</title>\n<summary>{}</summary>\n",
            x(&requested.id),
            first.1,
            x(&detex(&need("title")?)),
            x(&detex(&need("abstract")?)),
        );
        for author in authors(&need("authors")?) {
            feed += &format!("<author><name>{}</name></author>", x(&author));
        }
        feed += &format!("\n<arxiv:primary_category term=\"{}\"/>", x(primary));
        for category in categories.split_whitespace() {
            feed += &format!("<category term=\"{}\"/>", x(category));
        }
        for (name, tag) in [
            ("doi", "doi"),
            ("journal-ref", "journal_ref"),
            ("comments", "comment"),
        ] {
            if let Some(value) = text(name) {
                feed += &format!("<arxiv:{tag}>{}</arxiv:{tag}>", x(&value));
            }
        }
        feed += "\n</entry>\n";
    }
    feed += "</feed>\n";
    Ok(feed)
}
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
/// "Thu, 10 Jun 2021 11:36:22 GMT" as "2021-06-10T11:36:22Z".
fn iso_date(date: &str) -> Result<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts: Vec<&str> = date.split_whitespace().collect();
    let parsed = match parts[..] {
        [_, day, month, year, time, "GMT"] => MONTHS
            .iter()
            .position(|m| *m == month)
            .zip(day.parse::<u8>().ok())
            .filter(|_| year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()))
            .filter(|_| time.len() == 8 && time.bytes().all(|b| b.is_ascii_digit() || b == b':'))
            .map(|(m, d)| format!("{year}-{:02}-{d:02}T{time}Z", m + 1)),
        _ => None,
    };
    parsed.with_context(|| format!("Invalid arXiv OAI-PMH date: {date}"))
}
/// arXivRaw's author line as names: "A, B (MIT) and C" gives A, B and C.
fn authors(line: &str) -> Vec<String> {
    let mut plain = String::new();
    let mut depth = 0usize;
    for c in line.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    detex(&plain)
        .split(',')
        .flat_map(|part| part.split(" and "))
        .map(|name| name.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|name| !name.is_empty())
        .collect()
}

/// Decode TeX accents and special letters as Unicode, as the arXiv API does:
/// `Gr\'egoire`, `{\"o}`, `\v{c}`, `\'{\i}`, `\ss{}`, `{\o}`. Math, other
/// commands and ordinary braces are left as written.
pub(crate) fn detex(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        // A group holding only one accented letter, like {\'e}, loses its braces.
        if chars[i] == '{'
            && let Some((letter, next)) = escape(&chars, i + 1)
            && chars.get(next) == Some(&'}')
        {
            out.push_str(&letter);
            i = next + 1;
            continue;
        }
        if chars[i] == '\\'
            && let Some((letter, next)) = escape(&chars, i)
        {
            out.push_str(&letter);
            i = next;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out.nfc().collect()
}
/// The letter spelled by the TeX escape at `chars[i]`, and the index after it.
fn escape(chars: &[char], i: usize) -> Option<(String, usize)> {
    if chars.get(i) != Some(&'\\') {
        return None;
    }
    let name_end = if chars.get(i + 1)?.is_ascii_alphabetic() {
        (i + 1..chars.len())
            .find(|&j| !chars[j].is_ascii_alphabetic())
            .unwrap_or(chars.len())
    } else {
        i + 2
    };
    let name: String = chars[i + 1..name_end].iter().collect();
    let mark = match name.as_str() {
        "'" => '\u{301}',
        "`" => '\u{300}',
        "^" => '\u{302}',
        "\"" => '\u{308}',
        "~" => '\u{303}',
        "=" => '\u{304}',
        "." => '\u{307}',
        "u" => '\u{306}',
        "v" => '\u{30C}',
        "H" => '\u{30B}',
        "r" => '\u{30A}',
        "c" => '\u{327}',
        "k" => '\u{328}',
        _ => {
            let letter = match name.as_str() {
                "ss" => "ß",
                "o" => "ø",
                "O" => "Ø",
                "aa" => "å",
                "AA" => "Å",
                "ae" => "æ",
                "AE" => "Æ",
                "oe" => "œ",
                "OE" => "Œ",
                "l" => "ł",
                "L" => "Ł",
                "i" => "ı",
                "j" => "ȷ",
                _ => return None,
            };
            // `\ss{}` and `\o ` end with an empty group or a space.
            let next = match (chars.get(name_end), chars.get(name_end + 1)) {
                (Some('{'), Some('}')) => name_end + 2,
                (Some(' '), _) => name_end + 1,
                _ => name_end,
            };
            return Some((letter.into(), next));
        }
    };
    // The accented letter: `x`, `{x}` or `{\i}`, after a space for letter commands.
    let mut j = name_end;
    while name.chars().all(|c| c.is_ascii_alphabetic()) && chars.get(j) == Some(&' ') {
        j += 1;
    }
    let (base, next) = if chars.get(j) == Some(&'{') {
        match (chars.get(j + 1), chars.get(j + 2), chars.get(j + 3)) {
            (Some('\\'), Some(c @ ('i' | 'j')), Some('}')) => (*c, j + 4),
            (Some(c), Some('}'), _) if c.is_alphabetic() => (*c, j + 3),
            _ => return None,
        }
    } else if chars.get(j) == Some(&'\\')
        && matches!(chars.get(j + 1), Some('i' | 'j'))
        && !chars.get(j + 2).is_some_and(|c| c.is_ascii_alphabetic())
    {
        // TeX drops the space that ends a command name, as in `\'\i n`.
        let next = if chars.get(j + 2) == Some(&' ') {
            j + 3
        } else {
            j + 2
        };
        (chars[j + 1], next)
    } else {
        match chars.get(j) {
            Some(c) if c.is_alphabetic() => (*c, j + 1),
            _ => return None,
        }
    };
    Some((format!("{base}{mark}"), next))
}

#[derive(Debug)]
pub struct Metadata {
    pub reference: Reference,
    pub title: String,
    pub authors: Vec<String>,
    pub summary: String,
    pub published: String,
    pub updated: String,
    pub primary_category: String,
    pub categories: Vec<String>,
    pub doi: Option<String>,
    pub journal_ref: Option<String>,
    pub comment: Option<String>,
}
fn field(node: Node<'_, '_>, namespace: &str, name: &str) -> Option<String> {
    node.children()
        .find(|n| n.has_tag_name((namespace, name)))
        .and_then(|n| n.text())
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
}
fn required(node: Node<'_, '_>, name: &str) -> Result<String> {
    field(node, ATOM, name).with_context(|| format!("arXiv metadata is missing {name}"))
}
/// Extract one paper from a batched Atom response, retaining its namespaces.
pub(crate) fn metadata_for(feed: &str, requested: &Reference) -> Result<Metadata> {
    metadata(&entry_feed(feed, &requested.id)?, requested)
}

pub(crate) fn entry_feed(feed: &str, id: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(feed).context("Invalid arXiv Atom response")?;
    let root = doc.root_element();
    ensure!(
        root.has_tag_name((ATOM, "feed")),
        "Expected an arXiv Atom feed"
    );
    let matching: Vec<_> = root
        .children()
        .filter(|n| n.has_tag_name((ATOM, "entry")))
        .filter(|n| {
            required(*n, "id")
                .ok()
                .and_then(|u| Reference::parse(&u).ok())
                .is_some_and(|reference| reference.id == id)
        })
        .collect();
    ensure!(
        matching.len() == 1,
        "arXiv returned {} records for {}",
        matching.len(),
        id
    );
    let namespaces = root
        .namespaces()
        .map(|n| match n.name() {
            Some(name) => format!(" xmlns:{name}=\"{}\"", n.uri()),
            None => format!(" xmlns=\"{}\"", n.uri()),
        })
        .collect::<String>();
    Ok(format!(
        "<feed{namespaces}>{}</feed>",
        &feed[matching[0].range()]
    ))
}

pub fn metadata(feed: &str, requested: &Reference) -> Result<Metadata> {
    let doc = roxmltree::Document::parse(feed).context("Invalid arXiv Atom response")?;
    ensure!(
        doc.root_element().has_tag_name((ATOM, "feed")),
        "Expected an arXiv Atom feed"
    );
    let entries: Vec<_> = doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((ATOM, "entry")))
        .collect();
    ensure!(
        entries.len() == 1,
        "arXiv returned {} records; expected one paper (check the URL)",
        entries.len()
    );
    let entry = entries[0];
    let reference = Reference::parse(&required(entry, "id")?)
        .context("arXiv returned an error or invalid paper ID")?;
    ensure!(
        reference.id == requested.id && reference.version.is_some(),
        "arXiv returned a different or unversioned paper"
    );
    if let Some(version) = requested.version {
        ensure!(
            reference.version == Some(version),
            "arXiv did not return requested version v{version}"
        );
    }
    let authors = entry
        .children()
        .filter(|n| n.has_tag_name((ATOM, "author")))
        .map(|n| required(n, "name"))
        .collect::<Result<Vec<_>>>()?;
    ensure!(!authors.is_empty(), "arXiv metadata has no authors");
    let published = required(entry, "published")?;
    let updated = required(entry, "updated")?;
    for date in [&published, &updated] {
        ensure!(
            date.len() >= 10
                && date.is_ascii()
                && date.as_bytes()[4] == b'-'
                && date.as_bytes()[7] == b'-'
                && date[..4].bytes().all(|b| b.is_ascii_digit()),
            "Invalid arXiv metadata date"
        );
    }
    let primary_category = entry
        .children()
        .find(|n| n.has_tag_name((ARXIV, "primary_category")))
        .and_then(|n| n.attribute("term"))
        .filter(|s| !s.is_empty())
        .context("arXiv metadata has no primary category")?
        .to_owned();
    let categories = entry
        .children()
        .filter(|n| n.has_tag_name((ATOM, "category")))
        .filter_map(|n| n.attribute("term"))
        .map(str::to_owned)
        .collect();
    Ok(Metadata {
        reference,
        title: required(entry, "title")?,
        authors,
        summary: required(entry, "summary")?,
        published,
        updated,
        primary_category,
        categories,
        doi: field(entry, ARXIV, "doi"),
        journal_ref: field(entry, ARXIV, "journal_ref"),
        comment: field(entry, ARXIV, "comment"),
    })
}

/// Author-supplied publication details for each entry of a multi-paper feed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Publication {
    pub doi: Option<String>,
    pub journal_ref: Option<String>,
}
pub fn publications(feed: &str) -> Result<std::collections::BTreeMap<String, Publication>> {
    let doc = roxmltree::Document::parse(feed).context("Invalid arXiv Atom response")?;
    ensure!(
        doc.root_element().has_tag_name((ATOM, "feed")),
        "Expected an arXiv Atom feed"
    );
    let mut out = std::collections::BTreeMap::new();
    for entry in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((ATOM, "entry")))
    {
        let reference = Reference::parse(&required(entry, "id")?)
            .context("arXiv returned an error or invalid paper ID")?;
        out.insert(
            reference.id,
            Publication {
                doi: field(entry, ARXIV, "doi"),
                journal_ref: field(entry, ARXIV, "journal_ref"),
            },
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    const FEED: &str = include_str!("../tests/fixtures/arxiv.xml");
    #[test]
    fn extracts_version_metadata_from_batched_feed() {
        let single = include_str!("../tests/fixtures/arxiv.xml");
        let entry = single
            .split_once("<entry>")
            .unwrap()
            .1
            .split_once("</entry>")
            .unwrap()
            .0;
        let batch = single.replace(
            "</feed>",
            &format!(
                "<entry>{}</entry></feed>",
                entry.replace("2305.17310", "2510.03511")
            ),
        );
        let requested = Reference::parse("https://arxiv.org/abs/2510.03511v2").unwrap();
        let meta = metadata_for(&batch, &requested).unwrap();
        assert_eq!(meta.reference, requested);
        assert_eq!(meta.authors.len(), 2);
        assert!(metadata_for(&batch.replace("2510.03511", "2305.17310"), &requested).is_err());
    }

    #[test]
    fn normalize_modern_legacy_and_versioned_urls() {
        for url in [
            "https://arxiv.org/abs/2305.17310v2",
            "http://www.arxiv.org/pdf/2305.17310v2.pdf?download=1",
            "https://arxiv.org/html/2305.17310v2#S1",
        ] {
            assert_eq!(
                Reference::parse(url).unwrap(),
                Reference {
                    id: "2305.17310".into(),
                    version: Some(2)
                }
            );
        }
        assert_eq!(
            Reference::parse("https://arxiv.org/abs/solv-int/9901001")
                .unwrap()
                .id,
            "solv-int/9901001"
        );
        assert_eq!(
            Reference::parse("https://arxiv.org/pdf/hep-th/9901001v12.pdf")
                .unwrap()
                .version,
            Some(12)
        );
        for url in [
            "2305.17310",
            "https://arxiv.org.evil/abs/2305.17310",
            "https://arxiv.org@evil/abs/2305.17310",
            "file:///abs/2305.17310",
            "https://arxiv.org/abs/../../../tmp/x",
            "https://arxiv.org/abs/2313.12345",
            "https://arxiv.org/abs/2305.17310v0",
            "https://arxiv.org/abs/2305.17310vfoo",
            "https://arxiv.org/abs/2305.17310%0a",
        ] {
            assert!(Reference::parse(url).is_err(), "{url}");
        }
    }
    #[test]
    fn parse_metadata_and_reject_wrong_missing_or_error_records() {
        let requested = Reference::parse("https://arxiv.org/abs/2305.17310").unwrap();
        let meta = metadata(FEED, &requested).unwrap();
        assert_eq!(meta.title, "A & B: {Random} $Features$");
        assert_eq!(meta.authors, ["Alice Example", "Pere Vergés"]);
        assert_eq!(meta.reference.version, Some(2));
        assert_eq!(meta.doi.as_deref(), Some("10.1234/a_b"));
        assert!(
            metadata(
                FEED,
                &Reference {
                    version: Some(1),
                    ..requested.clone()
                }
            )
            .is_err()
        );
        assert!(metadata(&FEED.replace("2305.17310", "2305.17311"), &requested).is_err());
        assert!(
            metadata(
                &FEED
                    .replace("<title>", "<other>")
                    .replace("</title>", "</other>"),
                &requested
            )
            .is_err()
        );
        assert!(
            metadata(
                &FEED.replace(
                    "http://arxiv.org/abs/2305.17310v2",
                    "http://arxiv.org/api/errors#incorrect_id_format"
                ),
                &requested
            )
            .is_err()
        );
        assert!(metadata("<feed xmlns='http://www.w3.org/2005/Atom'/>", &requested).is_err());
        assert!(metadata("<html>maintenance</html>", &requested).is_err());
        let found = publications(FEED).unwrap();
        assert_eq!(found["2305.17310"].doi.as_deref(), Some("10.1234/a_b"));
        assert_eq!(
            found["2305.17310"].journal_ref.as_deref(),
            Some("A Journal 42 (2024)")
        );
        assert!(publications("<html/>").is_err());
    }
    const OAI_RECORD: &str = include_str!("../tests/fixtures/oai.xml");
    #[test]
    fn oai_records_become_the_api_feed() {
        let feed = oai_feed(&["2106.05667".into()], &[OAI_RECORD.into()]).unwrap();
        let requested = Reference::parse("https://arxiv.org/abs/2106.05667").unwrap();
        let meta = metadata(&feed, &requested).unwrap();
        assert_eq!(meta.reference.version, Some(2));
        assert_eq!(
            meta.title,
            "GraphiT: Encoding Graph Structure in Transformers & $\\alpha$"
        );
        assert_eq!(
            meta.authors,
            [
                "Grégoire Mialon",
                "Dexiong Chen",
                "Margot Šelosse",
                "Jürgen Müller"
            ]
        );
        assert_eq!(
            meta.summary,
            "We show that graphs < sets, with Erdős kernels."
        );
        assert_eq!(meta.published, "2021-06-10T11:36:22Z");
        assert_eq!(meta.updated, "2021-07-02T09:00:00Z");
        assert_eq!(meta.primary_category, "cs.LG");
        assert_eq!(meta.categories, ["cs.LG", "stat.ML"]);
        assert_eq!(meta.doi.as_deref(), Some("10.1234/graphit"));
        assert_eq!(meta.journal_ref.as_deref(), Some("A Journal 1 (2022)"));
        assert_eq!(
            meta.comment.as_deref(),
            Some("Code: https://github.com/inria-thoth/GraphiT")
        );
        assert_eq!(
            publications(&feed).unwrap()["2106.05667"].doi.as_deref(),
            Some("10.1234/graphit")
        );
        assert_eq!(crate::papers::latest(&feed).unwrap()["2106.05667"], 2);
        // A requested revision keeps its own number and date.
        let v1 = oai_feed(&["2106.05667v1".into()], &[OAI_RECORD.into()]).unwrap();
        let meta = metadata(
            &v1,
            &Reference::parse("https://arxiv.org/abs/2106.05667v1").unwrap(),
        )
        .unwrap();
        assert_eq!(meta.reference.version, Some(1));
        assert_eq!(meta.updated, "2021-06-10T11:36:22Z");
        assert!(oai_feed(&["2106.05667v3".into()], &[OAI_RECORD.into()]).is_err());
        assert!(oai_feed(&["2106.05668".into()], &[OAI_RECORD.into()]).is_err());
        let missing = "<OAI-PMH xmlns='http://www.openarchives.org/OAI/2.0/'><error code='idDoesNotExist'>No such record</error></OAI-PMH>";
        let error = oai_feed(&["2106.05667".into()], &[missing.into()]).unwrap_err();
        assert!(error.to_string().contains("No such record"), "{error}");
        assert!(oai_feed(&["2106.05667".into()], &["<html>maintenance</html>".into()]).is_err());
    }
    #[test]
    fn detex_decodes_accents_and_leaves_the_rest() {
        for (tex, text) in [
            ("Gr\\'egoire", "Grégoire"),
            ("J{\\\"u}rgen", "Jürgen"),
            ("M\\\"{u}ller", "Müller"),
            ("{\\v S}elosse", "Šelosse"),
            ("Erd\\H{o}s", "Erdős"),
            ("\\c{C}a\\u{g}lar", "Çağlar"),
            ("Mart\\'{\\i}n and Mart\\'\\i n", "Martín and Martín"),
            (
                "Stra\\ss{}e, {\\o}ster, \\AA ngstr\\\"om",
                "Straße, øster, Ångström",
            ),
            ("\\L{}ukasz Kaiser", "Łukasz Kaiser"),
            (
                "$\\omega^{2}$ \\cite{x} {Graph} \\left(",
                "$\\omega^{2}$ \\cite{x} {Graph} \\left(",
            ),
            ("a \\' b and trailing \\", "a \\' b and trailing \\"),
        ] {
            assert_eq!(detex(tex), text, "{tex}");
        }
    }
    #[test]
    fn oai_author_lines_split_into_names() {
        assert_eq!(
            authors("A. One (MIT, (1) CMU), B Two, and C  Three\n and D Four"),
            ["A. One", "B Two", "C Three", "D Four"]
        );
    }
    #[test]
    fn oai_dates_become_iso() {
        assert_eq!(
            iso_date("Thu, 10 Jun 2021 11:36:22 GMT").unwrap(),
            "2021-06-10T11:36:22Z"
        );
        assert!(iso_date("10 Jun 2021").is_err());
        assert!(iso_date("Thu, 10 Foo 2021 11:36:22 GMT").is_err());
    }
}
