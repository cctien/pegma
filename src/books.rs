//! Books: ISBNs, metadata from Open Library or Google Books, and the label and
//! citation that name a book's PDF and cite it.
use crate::curl;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::path::Path;

/// An ISBN-13 (or ISBN-10, converted) from `isbn:…` or bare digits with hyphens,
/// checked against its check digit.
pub fn parse(input: &str) -> Option<String> {
    let input = input.trim();
    let raw = input
        .strip_prefix("isbn:")
        .or_else(|| input.strip_prefix("ISBN:"))
        .unwrap_or(input);
    let digits: String = raw.chars().filter(|c| !matches!(c, '-' | ' ')).collect();
    match digits.len() {
        13 if digits.bytes().all(|b| b.is_ascii_digit()) => {
            let sum: u32 = digits
                .bytes()
                .enumerate()
                .map(|(i, b)| u32::from(b - b'0') * if i % 2 == 0 { 1 } else { 3 })
                .sum();
            sum.is_multiple_of(10).then_some(digits)
        }
        10 if digits[..9].bytes().all(|b| b.is_ascii_digit())
            && matches!(digits.as_bytes()[9], b'0'..=b'9' | b'X' | b'x') =>
        {
            let sum: u32 = digits
                .bytes()
                .enumerate()
                .map(|(i, b)| {
                    let v = if b == b'X' || b == b'x' {
                        10
                    } else {
                        u32::from(b - b'0')
                    };
                    v * (10 - i as u32)
                })
                .sum();
            sum.is_multiple_of(11).then(|| {
                let core = format!("978{}", &digits[..9]);
                let sum: u32 = core
                    .bytes()
                    .enumerate()
                    .map(|(i, b)| u32::from(b - b'0') * if i % 2 == 0 { 1 } else { 3 })
                    .sum();
                format!("{core}{}", (10 - sum % 10) % 10)
            })
        }
        _ => None,
    }
}

/// The volume ID in a Google Books URL: `books.google.<tld>/books?id=…` (also
/// `/books/about/….html?id=…`), `www.google.com/books/edition/<title>/<id>` or
/// `play.google.com/store/books/details?id=…`.
pub fn google_id(input: &str) -> Option<String> {
    let url = url::Url::parse(input.trim()).ok()?;
    let host = url.host_str()?;
    let path = url.path();
    let id = if host.starts_with("books.google.")
        || (host == "play.google.com" && path.starts_with("/store/books/"))
    {
        url.query_pairs()
            .find(|(k, _)| k == "id")
            .map(|(_, v)| v.into_owned())
    } else if matches!(host, "www.google.com" | "google.com") {
        path.strip_prefix("/books/edition/")?
            .split('/')
            .nth(1)
            .map(str::to_owned)
    } else {
        None
    }?;
    (!id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    .then_some(id)
}
/// The canonical page of a Google Books volume.
pub fn google_url(id: &str) -> String {
    format!("https://books.google.com/books?id={id}")
}

#[derive(Debug, Default, Clone)]
pub struct Book {
    pub title: String,
    pub authors: Vec<String>,
    pub publisher: Option<String>,
    pub year: Option<String>,
    pub edition: Option<String>,
    pub isbn: Option<String>,
}
impl Book {
    /// What names the PDF and the catalogue's venue: "2nd edition, Springer 2006".
    pub fn label(&self) -> Option<String> {
        let published = [self.publisher.as_deref(), self.year.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        let parts: Vec<&str> = [self.edition.as_deref(), Some(published.as_str())]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
    /// A `@book` citation keyed `key`.
    pub fn citation(&self, key: &str) -> String {
        let text = crate::add::bib_text;
        let mut fields = vec![("title", format!("{{{}}}", text(&self.title)))];
        if !self.authors.is_empty() {
            fields.push(("author", text(&self.authors.join(" and "))));
        }
        for (name, value) in [
            ("publisher", &self.publisher),
            ("year", &self.year),
            ("edition", &self.edition),
            ("isbn", &self.isbn),
        ] {
            if let Some(value) = value {
                fields.push((name, text(value)));
            }
        }
        let body: Vec<String> = fields
            .into_iter()
            .map(|(k, v)| format!("  {k} = {{{v}}},"))
            .collect();
        format!("@book{{{key},\n{}\n}}\n", body.join("\n"))
    }
}

/// A year in a date such as "January 5, 2008" or "2023".
pub(crate) fn year(date: &str) -> Option<String> {
    date.split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 4)
        .map(str::to_owned)
}

/// Open Library's record of an ISBN, with author names resolved.
pub fn lookup(root: &Path, isbn: &str) -> Result<Book> {
    let body = curl(
        root,
        &format!("https://openlibrary.org/isbn/{isbn}.json"),
        None,
    )
    .with_context(|| format!("Open Library has no book with ISBN {isbn}"))?;
    let record: Value = serde_json::from_str(&body)?;
    let mut title = record["title"]
        .as_str()
        .context("Open Library record has no title")?
        .trim()
        .to_owned();
    // Series often trail the title in parentheses: "… (Information Science and Statistics)".
    if title.ends_with(')')
        && let Some(open) = title.rfind(" (")
    {
        title.truncate(open);
    }
    if let Some(subtitle) = record["subtitle"].as_str().filter(|s| !s.is_empty()) {
        title = format!("{title}: {subtitle}");
    }
    let mut authors = Vec::new();
    for author in record["authors"].as_array().into_iter().flatten() {
        if let Some(key) = author["key"]
            .as_str()
            .filter(|k| k.starts_with("/authors/"))
        {
            let body = curl(root, &format!("https://openlibrary.org{key}.json"), None)?;
            let person: Value = serde_json::from_str(&body)?;
            if let Some(name) = person["name"].as_str() {
                authors.push(name.to_owned());
            }
        }
    }
    Ok(Book {
        title,
        authors,
        publisher: record["publishers"][0].as_str().map(str::to_owned),
        year: record["publish_date"].as_str().and_then(year),
        edition: record["edition_name"].as_str().map(str::to_owned),
        isbn: Some(isbn.to_owned()),
    })
}

/// Google Books' record of a volume, from the "Bibliographic information" table
/// of its page (its API refuses requests without a key).
pub fn google_lookup(root: &Path, id: &str) -> Result<Book> {
    let body = curl(root, &format!("{}&hl=en&oe=UTF-8", google_url(id)), None)
        .with_context(|| format!("Google Books has no volume {id}"))?;
    google_book(&body).with_context(|| format!("Cannot read Google Books volume {id}"))
}
/// A book from a Google Books page's bibliographic table: its title (without its
/// series), authors, edition when numbered, "Publisher, Year" and ISBNs.
fn google_book(html: &str) -> Result<Book> {
    use scraper::{Html, Selector};
    let document = Html::parse_document(html);
    let rows = Selector::parse("#metadata_content_table tr").expect("a constant selector parses");
    let label = Selector::parse("td.metadata_label").expect("a constant selector parses");
    let value = Selector::parse("td.metadata_value").expect("a constant selector parses");
    let title_span = Selector::parse(":scope > span").expect("a constant selector parses");
    let link = Selector::parse("a").expect("a constant selector parses");
    let words = |e: scraper::ElementRef| e.text().collect::<String>().trim().to_owned();
    let mut book = Book::default();
    for row in document.select(&rows) {
        let (Some(name), Some(cell)) = (row.select(&label).next(), row.select(&value).next())
        else {
            continue;
        };
        match words(name).as_str() {
            // A series follows the title as a link.
            "Title" => {
                book.title = cell
                    .select(&title_span)
                    .next()
                    .map(words)
                    .unwrap_or_default()
            }
            "Author" | "Authors" | "Editor" | "Editors" => {
                book.authors = cell.select(&link).map(words).collect();
                if book.authors.is_empty() {
                    book.authors = words(cell).split(", ").map(str::to_owned).collect();
                }
            }
            // "2", "2, illustrated"; descriptions alone ("illustrated", "reprint") are no edition.
            "Edition" => {
                book.edition = numbered_edition(&words(cell))
                    .filter(|n| *n > 1)
                    .map(edition_name)
            }
            // "MIT Press, 2016"
            "Publisher" => {
                let text = words(cell);
                match text.rsplit_once(", ").filter(|(_, y)| year(y).is_some()) {
                    Some((publisher, y)) => {
                        book.publisher = Some(publisher.to_owned());
                        book.year = year(y);
                    }
                    None => book.publisher = Some(text).filter(|t| !t.is_empty()),
                }
            }
            "ISBN" => book.isbn = words(cell).split(", ").find_map(parse),
            _ => {}
        }
    }
    ensure!(
        !book.title.is_empty(),
        "The page has no bibliographic title"
    );
    Ok(book)
}
/// The number an edition starts with: 2 in "2", "2nd" or "2, illustrated".
fn numbered_edition(text: &str) -> Option<u32> {
    text.split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}
fn edition_name(n: u32) -> String {
    format!("{} edition", ordinal(n))
}
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// What a BibTeX entry's type says it is, as far as the catalogue's two kinds go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `@book` and whole volumes: `@collection`, `@proceedings`, `@reference` and
    /// their biblatex multi-volume forms.
    Book,
    /// `@article`, `@inproceedings`, `@conference`.
    Paper,
    /// A part of a book: `@inbook`, `@incollection`, `@inreference`, ….
    Chapter,
    /// `@misc`, `@techreport`, `@phdthesis`, `@online`, …: could be either.
    Unknown,
}
pub fn shape(entry: &crate::bib::Entry) -> Shape {
    match entry.kind.to_ascii_lowercase().as_str() {
        "book" | "mvbook" | "collection" | "mvcollection" | "proceedings" | "mvproceedings"
        | "reference" | "mvreference" => Shape::Book,
        "article" | "inproceedings" | "conference" => Shape::Paper,
        "inbook" | "incollection" | "inreference" | "bookinbook" | "suppbook"
        | "suppcollection" => Shape::Chapter,
        _ => Shape::Unknown,
    }
}
/// A BibTeX value as text: TeX accents decoded, braces and escapes dropped.
fn bib_plain(value: &str) -> String {
    let text = crate::arxiv::detex(value)
        .replace(['{', '}'], "")
        .replace('~', " ");
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|n| "&%_$#".contains(*n)) {
            continue;
        }
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// "Bishop, Christopher M." as "Christopher M. Bishop"; "Last, Jr., First" as
/// "First Last Jr.".
fn display_name(name: &str) -> String {
    let parts: Vec<&str> = name.split(',').map(str::trim).collect();
    match parts.as_slice() {
        [last, first] => format!("{first} {last}"),
        [last, suffix, first] => format!("{first} {last} {suffix}"),
        _ => name.to_owned(),
    }
}
/// The book details a BibTeX entry gives; missing ones stay empty. A publisher
/// falls back to the organization, institution or school, as reports and theses
/// name them.
pub fn from_bib(entry: &crate::bib::Entry) -> Book {
    let field = |name: &str| {
        entry
            .get(name)
            .map(|v| bib_plain(&v))
            .filter(|v| !v.is_empty())
    };
    let people = field("author").or_else(|| field("editor"));
    let authors = people
        .map(|p| {
            p.split(" and ")
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(display_name)
                .collect()
        })
        .unwrap_or_default();
    // "2", "2nd" or "Second", as "2nd edition" or "Second edition".
    let edition = field("edition").map(|e| match numbered_edition(&e) {
        Some(n) => edition_name(n),
        None if e.to_lowercase().contains("edition") => e,
        None => format!("{e} edition"),
    });
    Book {
        title: [field("title"), field("subtitle")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(": "),
        authors,
        publisher: ["publisher", "organization", "institution", "school"]
            .into_iter()
            .find_map(field),
        year: field("year")
            .or_else(|| field("date"))
            .as_deref()
            .and_then(year),
        edition,
        isbn: field("isbn").as_deref().and_then(parse),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isbns_labels_and_citations() {
        assert_eq!(
            parse("isbn:978-0-387-31073-2").as_deref(),
            Some("9780387310732")
        );
        assert_eq!(parse("0387310738").as_deref(), Some("9780387310732"));
        assert_eq!(parse("9780387310733"), None);
        assert_eq!(parse("2305.17310"), None);
        assert_eq!(year("January 5, 2008").as_deref(), Some("2008"));
        assert_eq!(year("2006-08-17").as_deref(), Some("2006"));
        for url in [
            "https://books.google.com/books?id=kOXDtAEACAAJ",
            "https://books.google.co.uk/books?id=kOXDtAEACAAJ&printsec=frontcover",
            "https://books.google.com/books/about/Pattern_Recognition.html?id=kOXDtAEACAAJ",
            "https://www.google.com/books/edition/Pattern_Recognition/kOXDtAEACAAJ?hl=en",
            "https://play.google.com/store/books/details?id=kOXDtAEACAAJ",
        ] {
            assert_eq!(google_id(url).as_deref(), Some("kOXDtAEACAAJ"), "{url}");
        }
        assert_eq!(google_id("https://www.google.com/search?q=books"), None);
        assert_eq!(google_id("https://example.com/books?id=x"), None);
        let page = r#"<table id="metadata_content_table"><tr class="metadata_row"><td class="metadata_label">Title</td><td class="metadata_value"><span dir=ltr>Deep Learning</span><br><a class="primary" href="x"><i><span dir=ltr>Adaptive Computation and Machine Learning series</span></i></a></td></tr><tr class="metadata_row"><td class="metadata_label"><span dir=ltr>Authors</span></td><td class="metadata_value"><a class="primary" href="x"><span dir=ltr>Ian Goodfellow</span></a>, <a class="primary" href="x"><span dir=ltr>Yoshua Bengio</span></a></td></tr><tr class="metadata_row"><td class="metadata_label"><span dir=ltr>Edition</span></td><td class="metadata_value"><span dir=ltr>2, illustrated</span></td></tr><tr class="metadata_row"><td class="metadata_label"><span dir=ltr>Publisher</span></td><td class="metadata_value"><span dir=ltr>MIT Press, 2016</span></td></tr><tr class="metadata_row"><td class="metadata_label"><span dir=ltr>ISBN</span></td><td class="metadata_value"><span dir=ltr>0262337371, 9780262337373</span></td></tr></table>"#;
        let book = google_book(page).unwrap();
        assert_eq!(book.title, "Deep Learning");
        assert_eq!(book.authors, ["Ian Goodfellow", "Yoshua Bengio"]);
        assert_eq!(book.label().as_deref(), Some("2nd edition, MIT Press 2016"));
        assert_eq!(book.isbn.as_deref(), Some("9780262337373"));
        assert!(google_book("<html></html>").is_err());
    }
    #[test]
    fn books_from_bibtex_entries() {
        let entry = crate::bib::single(
            r#"@Book{bishop, title = {{Pattern Recognition} and {Machine Learning}},
                author = {Bishop, Christopher M. and G{\"o}del, Kurt}, publisher = "Springer \& Sons",
                year = 2006, edition = {Second}, isbn = {978-0-387-31073-2}}"#,
            "test",
        )
        .unwrap();
        assert_eq!(shape(&entry), Shape::Book);
        let book = from_bib(&entry);
        assert_eq!(book.title, "Pattern Recognition and Machine Learning");
        assert_eq!(book.authors, ["Christopher M. Bishop", "Kurt Gödel"]);
        assert_eq!(
            book.label().as_deref(),
            Some("Second edition, Springer & Sons 2006")
        );
        assert_eq!(book.isbn.as_deref(), Some("9780387310732"));
        let notes = crate::bib::single(
            "@techreport{n, title={Notes}, editor={Ada Lovelace}, institution={MIT}, date={2024-03-01}, edition={2}}",
            "test",
        )
        .unwrap();
        assert_eq!(shape(&notes), Shape::Unknown);
        let notes = from_bib(&notes);
        assert_eq!(notes.authors, ["Ada Lovelace"]);
        assert_eq!(notes.label().as_deref(), Some("2nd edition, MIT 2024"));
        for (kind, expected) in [
            ("article", Shape::Paper),
            ("InProceedings", Shape::Paper),
            ("incollection", Shape::Chapter),
            ("mvbook", Shape::Book),
            ("misc", Shape::Unknown),
        ] {
            let entry = crate::bib::single(&format!("@{kind}{{k, title={{T}}}}"), "test").unwrap();
            assert_eq!(shape(&entry), expected, "{kind}");
        }
        let book = Book {
            title: "Pattern Recognition & Machine Learning".into(),
            authors: vec!["Christopher M. Bishop".into()],
            publisher: Some("Springer".into()),
            year: Some("2006".into()),
            edition: None,
            isbn: Some("9780387310732".into()),
        };
        assert_eq!(book.label().as_deref(), Some("Springer 2006"));
        let bib = book.citation("bishop-prml");
        assert!(
            bib.starts_with(
                "@book{bishop-prml,\n  title = {{Pattern Recognition \\& Machine Learning}},"
            ),
            "{bib}"
        );
        assert!(crate::bib::entries(&bib).is_ok());
        let second = Book {
            edition: Some("2nd edition".into()),
            ..book
        };
        assert_eq!(
            second.label().as_deref(),
            Some("2nd edition, Springer 2006")
        );
    }
}
