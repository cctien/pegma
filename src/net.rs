//! HTTPS downloads through curl, PDF validation and dates.
use crate::run;
use anyhow::{Context, Result, ensure};
use std::{
    cell::Cell,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

/// arXiv asks for at most one request every three seconds, over one connection.
const ARXIV_INTERVAL: Duration = Duration::from_secs(3);
static ARXIV_LAST: Mutex<Option<Instant>> = Mutex::new(None);
static SCHOLAR_LAST: Mutex<Option<Instant>> = Mutex::new(None);
static OPENREVIEW_LAST: Mutex<Option<Instant>> = Mutex::new(None);

thread_local! {
    static UPDATE_REQUESTS: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn update_requests<T>(operation: impl FnOnce() -> T) -> T {
    let previous = UPDATE_REQUESTS.replace(true);
    let result = operation();
    UPDATE_REQUESTS.set(previous);
    result
}

#[derive(Debug)]
pub(crate) struct RateLimited {
    pub retry_at: u64,
}

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP 429 (rate limited)")
    }
}

impl std::error::Error for RateLimited {}

pub(crate) fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn retry_at(headers: &str) -> Option<u64> {
    let mut limited = false;
    let mut retry_after = None;
    for line in headers.lines() {
        if line.starts_with("HTTP/") {
            limited = line.split_whitespace().nth(1) == Some("429");
            retry_after = None;
        } else if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("retry-after")
        {
            retry_after = Some(value.trim());
        }
    }
    limited.then(|| {
        let now = unix_seconds();
        retry_after
            .and_then(|value| {
                if let Ok(seconds) = value.parse::<u64>() {
                    return Some(now.saturating_add(seconds));
                }
                let format = time::format_description::parse_borrowed::<2>(
                    "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT",
                ).ok()?;
                let date = time::PrimitiveDateTime::parse(value, &format).ok()?;
                date.assume_utc().unix_timestamp().try_into().ok()
            })
            .unwrap_or_else(|| now.saturating_add(900))
            .max(now.saturating_add(3))
    })
}

/// Space arXiv requests three seconds apart and OpenReview update requests one second apart.
pub(crate) fn pace(url: &str) {
    let host = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split(['/', '?', '#', ':'])
        .next()
        .unwrap_or_default();
    let updating = UPDATE_REQUESTS.get();
    let (last, interval) = match host {
        "arxiv.org" | "www.arxiv.org" | "export.arxiv.org" => (&ARXIV_LAST, ARXIV_INTERVAL),
        "api.semanticscholar.org" => (&SCHOLAR_LAST, Duration::from_secs(1)),
        "api2.openreview.net" | "api.openreview.net" if updating => {
            (&OPENREVIEW_LAST, Duration::from_secs(1))
        }
        _ => return,
    };
    let mut last = last.lock().unwrap_or_else(|error| error.into_inner());
    let wait = match *last {
        Some(start) => interval.saturating_sub(start.elapsed()),
        None if updating => interval,
        None => Duration::ZERO,
    };
    thread::sleep(wait);
    *last = Some(Instant::now());
}

pub(crate) fn curl(root: &Path, url: &str, file: Option<&Path>) -> Result<String> {
    curl_with(root, url, file, &[])
}
/// HTTPS-only download; `extra` holds further curl arguments such as headers.
pub(crate) fn curl_with(
    root: &Path,
    url: &str,
    file: Option<&Path>,
    extra: &[&str],
) -> Result<String> {
    let path;
    let mut args = base_args();
    args.push(url);
    args.extend(extra);
    if let Some(p) = file {
        path = p.to_string_lossy().into_owned();
        args.extend(["--output", &path]);
    }
    request(root, url, args, None)
}
/// Download `url` into `file`: `true` when found, `false` for HTTP 404, and an
/// error for any other answer.
pub(crate) fn fetch(root: &Path, url: &str, file: &Path) -> Result<bool> {
    fetch_with(root, url, file, &[])
}

pub(crate) fn fetch_with(root: &Path, url: &str, file: &Path, extra: &[&str]) -> Result<bool> {
    let mut args: Vec<&str> = base_args().into_iter().filter(|a| *a != "--fail").collect();
    args.extend(extra);
    let path = file.to_string_lossy();
    args.extend(["--write-out", "%{http_code}", "--output", &path, url]);
    let status = request(root, url, args, None)?;
    match status.trim() {
        "200" => Ok(true),
        "404" => Ok(false),
        other => anyhow::bail!("{url} answered HTTP {other}"),
    }
}
/// Like `curl`, with secrets (headers, request bodies) passed as curl configuration
/// on stdin, so they never appear in the process list.
pub(crate) fn curl_secret(
    root: &Path,
    url: &str,
    file: Option<&Path>,
    config: &str,
) -> Result<String> {
    let path;
    let mut args = base_args();
    args.extend(["--config", "-", url]);
    if let Some(p) = file {
        path = p.to_string_lossy().into_owned();
        args.extend(["--output", &path]);
    }
    request(root, url, args, Some(config))
}

fn request(root: &Path, url: &str, args: Vec<&str>, config: Option<&str>) -> Result<String> {
    pace(url);
    if config.is_none() && !UPDATE_REQUESTS.get() {
        return run(root, &args);
    }
    let headers = UPDATE_REQUESTS
        .get()
        .then(tempfile::NamedTempFile::new)
        .transpose()?;
    let mut command = Command::new(args[0]);
    if let Some(headers) = &headers {
        command.arg("--dump-header").arg(headers.path());
    }
    command.args(&args[1..]);
    let mut child = command
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Cannot run curl")?;
    let mut stdin = child.stdin.take().context("No curl stdin")?;
    // A curl that exits before reading its configuration reports its own error.
    match stdin.write_all(config.unwrap_or_default().as_bytes()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => return Err(e.into()),
        _ => drop(stdin),
    }
    let output = child.wait_with_output()?;
    if let Some(headers) = headers
        && let Some(retry_at) = retry_at(&String::from_utf8_lossy(&fs::read(headers.path())?))
    {
        return Err(RateLimited { retry_at }.into());
    }
    ensure!(
        output.status.success(),
        "curl failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}
/// A quoted value for curl configuration.
pub(crate) fn config_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}
fn base_args() -> Vec<&'static str> {
    vec![
        "curl",
        "--fail",
        "--location",
        "--silent",
        "--show-error",
        "--connect-timeout",
        "15",
        "--max-time",
        "120",
        // Retries cover timeouts and HTTP 408, 429 and 5xx responses; the fixed
        // delay keeps retries to arXiv at its three-second interval (a server's
        // longer Retry-After still wins).
        "--retry",
        if UPDATE_REQUESTS.get() { "0" } else { "2" },
        "--retry-delay",
        "3",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--user-agent",
        concat!("pegma/", env!("CARGO_PKG_VERSION")),
    ]
}
pub(crate) fn validate_pdf(root: &Path, path: &Path) -> Result<()> {
    use std::io::Read;
    let mut header = [0; 5];
    fs::File::open(path)?
        .read_exact(&mut header)
        .context("Downloaded response is not a PDF")?;
    ensure!(&header == b"%PDF-", "Downloaded response is not a PDF");
    run(root, &["pdfinfo", path.to_str().context("Non-UTF8 path")?])?;
    Ok(())
}
/// Today's UTC date as YYYY-MM-DD, for `downloaded` document fields.
pub(crate) fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    civil_date(days)
}
// Howard Hinnant's days-to-civil conversion for the proleptic Gregorian calendar.
pub(crate) fn civil_date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cooldown_uses_the_final_http_response_and_retry_after() {
        assert!(retry_at("HTTP/2 429\r\n\r\nHTTP/2 200\r\n").is_none());
        let now = unix_seconds();
        assert!(retry_at("HTTP/2 429\r\nRetry-After: 3600\r\n").unwrap() >= now + 3600);
        assert_eq!(
            retry_at("HTTP/2 429\r\nretry-after: Sat, 01 Jan 2050 00:00:00 GMT\r\n"),
            Some(2_524_608_000)
        );
    }

    #[test]
    fn paces_only_arxiv() {
        let start = Instant::now();
        pace("https://api.crossref.org/works/10.1/x");
        pace("https://openreview.net/pdf?id=x");
        assert!(start.elapsed() < Duration::from_secs(1));
        pace("https://export.arxiv.org/api/query?id_list=2305.17310");
        pace("https://arxiv.org/pdf/2305.17310v1");
        assert!(start.elapsed() >= ARXIV_INTERVAL);
    }
}
