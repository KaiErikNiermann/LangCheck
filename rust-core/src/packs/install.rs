//! Fetching a dictionary pack, and refusing anything that is not the pack.
//!
//! The threat is not hypothetical for a tool of this shape: it downloads a
//! file from the internet and hands it to a parser, on a schedule the user
//! does not control. So the bytes are pinned. [`catalogue`] records a SHA-256
//! and a length for every file, and a download that differs in either is
//! discarded without ever reaching the parser or the destination directory.
//!
//! The checks run in the order that fails cheapest first: the URL before a
//! connection, the advertised length before the body, the length again while
//! reading, then the digest, then the dictionary's own structure, and only
//! then is anything moved into place.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::catalogue::{ALLOWED_HOSTS, CataloguePack, RemoteFile};
use super::{PackError, PackReport, PackSource, ResolvedPack, validate};

/// Room to leave free after writing, so an install does not fill a disk.
const HEADROOM_BYTES: u64 = 16 * 1024 * 1024;

/// The wait after a first failure, doubled after each one since.
const FIRST_WAIT: Duration = Duration::from_secs(1);

/// The longest single wait, whatever the server asks for.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// How much one install may lose to failed attempts and the waits after them.
const PATIENCE: Duration = Duration::from_secs(60);

/// Why an install did not happen.
#[derive(Debug)]
pub enum InstallError {
    /// The catalogue has no entry, so there is no pinned source to trust.
    NotInCatalogue { language: String },
    /// The URL is not one this build is willing to fetch from.
    UntrustedSource { url: String, detail: String },
    /// The transfer failed.
    Transport { url: String, detail: String },
    /// The server answered that it cannot serve now, or hung up.
    Busy { url: String, detail: String },
    /// The bytes are not the bytes that were pinned.
    ///
    /// Either the published dictionary changed or something served different
    /// content. Those are indistinguishable from here, so both stop.
    ContentMismatch {
        url: String,
        expected: String,
        actual: String,
    },
    /// The destination cannot hold it.
    NoRoom {
        path: PathBuf,
        needed: u64,
        available: u64,
    },
    /// The destination cannot be written.
    Destination { path: PathBuf, detail: String },
    /// It arrived intact and is not a usable dictionary.
    Unusable(PackError),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInCatalogue { language } => write!(
                f,
                "no download is published for \"{language}\"; install a pack yourself and name it \
                 under engines.hunspell.dictionary_paths"
            ),
            Self::UntrustedSource { url, detail } => {
                write!(f, "refusing to fetch {url}: {detail}")
            }
            Self::Transport { url, detail } => write!(f, "could not fetch {url}: {detail}"),
            Self::Busy { url, detail } => write!(
                f,
                "the server is busy, try again in a few minutes. Could not fetch {url}: {detail}"
            ),
            Self::ContentMismatch {
                url,
                expected,
                actual,
            } => write!(
                f,
                "{url} did not match what this version of lang-check expects \
                 (wanted {expected}, got {actual}). The published dictionary may have been \
                 updated, or the download may have been tampered with; nothing was installed"
            ),
            Self::NoRoom {
                path,
                needed,
                available,
            } => write!(
                f,
                "not enough room in {}: {needed} bytes needed, {available} free",
                path.display()
            ),
            Self::Destination { path, detail } => {
                write!(f, "cannot write to {}: {detail}", path.display())
            }
            Self::Unusable(e) => write!(f, "the downloaded pack is not usable: {e}"),
        }
    }
}

impl std::error::Error for InstallError {}

/// Check a URL before opening a connection to it.
fn vet(url: &str) -> Result<(), InstallError> {
    let Some(rest) = url.strip_prefix("https://") else {
        return Err(InstallError::UntrustedSource {
            url: url.to_string(),
            detail: "only https is allowed".to_string(),
        });
    };
    let host = rest.split('/').next().unwrap_or_default();
    if !ALLOWED_HOSTS.contains(&host) {
        return Err(InstallError::UntrustedSource {
            url: url.to_string(),
            detail: format!("{host} is not an allowed download host"),
        });
    }
    Ok(())
}

/// Free bytes on the filesystem that holds `path`.
///
/// Measured rather than guessed: `available_space` is what the OS reports, so
/// there is no heuristic here to produce a false refusal. Unavailable on some
/// filesystems, and then the check is skipped rather than failing the install.
fn room_for(path: &Path, needed: u64) -> Result<(), InstallError> {
    let Ok(available) = fs4::available_space(path) else {
        return Ok(());
    };
    if available < needed.saturating_add(HEADROOM_BYTES) {
        return Err(InstallError::NoRoom {
            path: path.to_path_buf(),
            needed,
            available,
        });
    }
    Ok(())
}

/// A wait before trying a transfer again, for whoever is watching the install.
#[derive(Debug)]
pub struct Waiting<'a> {
    pub error: &'a InstallError,
    pub wait: Duration,
}

impl std::fmt::Display for Waiting<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = if matches!(self.error, InstallError::Busy { .. }) {
            "the server is busy"
        } else {
            "could not reach the server"
        };
        write!(f, "{what}, trying again in {} s", self.wait.as_secs())
    }
}

/// Time as the retries see it, so that tests need not live through the waits.
trait Clock: Sync {
    /// Since an arbitrary start.
    fn now(&self) -> Duration;
    fn sleep(&self, wait: Duration) -> impl Future<Output = ()> + Send;
}

struct RealClock(tokio::time::Instant);

impl Clock for RealClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    async fn sleep(&self, wait: Duration) {
        tokio::time::sleep(wait).await;
    }
}

/// The retries of one install, whose files share what patience there is.
struct Retries<'a, C: Clock> {
    clock: &'a C,
    lost: Duration,
    watching: &'a mut (dyn FnMut(&Waiting<'_>) + Send),
}

/// A transfer that did not work.
struct Failure {
    error: InstallError,
    /// Whether another attempt may work.
    passing: bool,
    /// How long the server asked to be left alone.
    asked: Option<Duration>,
}

impl Failure {
    const fn lasting(error: InstallError) -> Self {
        Self {
            error,
            passing: false,
            asked: None,
        }
    }
}

/// Whether an answer with this status may be different in a moment.
fn is_passing(status: reqwest::StatusCode) -> bool {
    status.is_server_error()
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::REQUEST_TIMEOUT
}

/// The wait a `Retry-After` header asks for, in either of its two forms.
fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = httpdate::parse_http_date(value).ok()?;
    Some(date.duration_since(now).unwrap_or_default())
}

impl<C: Clock> Retries<'_, C> {
    /// Transfer one file, trying again while the failure is one that may pass
    /// and there is patience left. Bytes that do not match the pin are not:
    /// they are refused at once.
    async fn transfer(
        &mut self,
        client: &reqwest::Client,
        file: &RemoteFile,
    ) -> Result<Vec<u8>, InstallError> {
        let mut backoff = FIRST_WAIT;
        loop {
            let started = self.clock.now();
            let failure = match attempt(client, file).await {
                Ok(body) => return Ok(body),
                Err(failure) => failure,
            };
            self.lost += self.clock.now().saturating_sub(started);
            let left = PATIENCE.saturating_sub(self.lost);
            if !failure.passing || left.is_zero() {
                return Err(failure.error);
            }
            // Never at once: a server asking for that would be asked forever.
            let wait = failure
                .asked
                .unwrap_or(backoff)
                .clamp(FIRST_WAIT, LONGEST_WAIT)
                .min(left);
            backoff = (backoff * 2).min(LONGEST_WAIT);
            tracing::debug!(error = %failure.error, ?wait, "Trying the download again");
            (self.watching)(&Waiting {
                error: &failure.error,
                wait,
            });
            self.clock.sleep(wait).await;
            self.lost += wait;
        }
    }
}

/// One transfer.
async fn attempt(client: &reqwest::Client, file: &RemoteFile) -> Result<Vec<u8>, Failure> {
    let url = || file.url.to_string();
    let broken = |e: reqwest::Error| {
        let detail = e.to_string();
        Failure {
            // One that never connected may as well be this machine's network.
            error: if e.is_connect() || e.is_timeout() {
                InstallError::Transport { url: url(), detail }
            } else {
                InstallError::Busy { url: url(), detail }
            },
            // One that used up the whole time allowed would only do so again.
            passing: e.is_connect() || !e.is_timeout(),
            asked: None,
        }
    };
    let response = client.get(file.url).send().await.map_err(broken)?;

    let status = response.status();
    if !status.is_success() {
        let detail = format!("HTTP {status}");
        if !is_passing(status) {
            return Err(Failure::lasting(InstallError::Transport {
                url: url(),
                detail,
            }));
        }
        let asked = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| retry_after(value, SystemTime::now()));
        return Err(Failure {
            error: InstallError::Busy { url: url(), detail },
            passing: true,
            asked,
        });
    }
    // The server's own claim about the size, checked before the body is read
    // so an enormous response is refused rather than buffered.
    if let Some(advertised) = response.content_length() {
        refuse_length(file, advertised).map_err(Failure::lasting)?;
    }
    let body = response.bytes().await.map_err(broken)?;
    refuse_other(file, &body).map_err(Failure::lasting)?;
    Ok(body.to_vec())
}

/// Refuse a length other than the pinned one.
fn refuse_length(file: &RemoteFile, length: u64) -> Result<(), InstallError> {
    if length == file.bytes {
        return Ok(());
    }
    Err(InstallError::ContentMismatch {
        url: file.url.to_string(),
        expected: format!("{} bytes", file.bytes),
        actual: format!("{length} bytes"),
    })
}

/// Refuse bytes other than the pinned ones.
fn refuse_other(file: &RemoteFile, body: &[u8]) -> Result<(), InstallError> {
    refuse_length(file, body.len() as u64)?;
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(body) {
        use std::fmt::Write as _;
        let _ = write!(digest, "{byte:02x}");
    }
    if digest == file.sha256 {
        return Ok(());
    }
    Err(InstallError::ContentMismatch {
        url: file.url.to_string(),
        expected: file.sha256.to_string(),
        actual: digest,
    })
}

/// Install `pack` into `dir`, or leave the directory untouched.
///
/// Nothing is written where the engine would find it until both files have
/// matched their pins and the pair has passed [`validate`]. A failure at any
/// point leaves no partial pack behind, because a half-installed dictionary
/// reads as a broken one forever after.
///
/// A server that cannot serve for a moment is tried again, and `watching` is
/// told of each wait before it starts.
///
/// # Errors
///
/// [`InstallError`] for an untrusted URL, a failed transfer, bytes that do not
/// match the pin, a destination that cannot hold or accept the files, or a
/// download that turns out not to be a usable dictionary.
pub async fn install(
    pack: &CataloguePack,
    dir: &Path,
    mut watching: impl FnMut(&Waiting<'_>) + Send,
) -> Result<PackReport, InstallError> {
    std::fs::create_dir_all(dir).map_err(|e| InstallError::Destination {
        path: dir.to_path_buf(),
        detail: e.to_string(),
    })?;
    room_for(dir, pack.aff.bytes + pack.dic.bytes)?;

    // Staged beside the destination, so the rename that publishes them is on
    // the same filesystem and therefore atomic. Before the download, which is
    // wasted when nothing can be written here.
    let staging = dir.join(format!(".{}.incoming", pack.stem));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| InstallError::Destination {
        path: staging.clone(),
        detail: e.to_string(),
    })?;
    let staged = Staged(staging.clone());

    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| InstallError::Transport {
            url: pack.aff.url.to_string(),
            detail: e.to_string(),
        })?;

    vet(pack.aff.url)?;
    vet(pack.dic.url)?;
    let clock = RealClock(tokio::time::Instant::now());
    let mut retries = Retries {
        clock: &clock,
        lost: Duration::ZERO,
        watching: &mut watching,
    };
    let aff = retries.transfer(&client, &pack.aff).await?;
    let dic = retries.transfer(&client, &pack.dic).await?;

    let staged_aff = staging.join(format!("{}.aff", pack.stem));
    let staged_dic = staging.join(format!("{}.dic", pack.stem));
    write_file(&staged_aff, &aff)?;
    write_file(&staged_dic, &dic)?;

    // Parsed before it is published, so a pack that cannot be read fails here
    // rather than three keystrokes into a paragraph.
    let report = validate(&ResolvedPack {
        language: pack.language.to_string(),
        stem: pack.stem.to_string(),
        aff: staged_aff.clone(),
        dic: staged_dic.clone(),
        source: PackSource::Managed,
    })
    .map_err(InstallError::Unusable)?;

    let final_aff = dir.join(format!("{}.aff", pack.stem));
    let final_dic = dir.join(format!("{}.dic", pack.stem));
    for (from, to) in [(&staged_aff, &final_aff), (&staged_dic, &final_dic)] {
        std::fs::rename(from, to).map_err(|e| InstallError::Destination {
            path: to.clone(),
            detail: e.to_string(),
        })?;
    }
    drop(staged);

    Ok(PackReport {
        pack: ResolvedPack {
            language: pack.language.to_string(),
            stem: pack.stem.to_string(),
            aff: final_aff,
            dic: final_dic,
            source: PackSource::Managed,
        },
        ..report
    })
}

/// Removes the staging directory however the install ends.
struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), InstallError> {
    let mut file = std::fs::File::create(path).map_err(|e| InstallError::Destination {
        path: path.to_path_buf(),
        detail: e.to_string(),
    })?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| InstallError::Destination {
            path: path.to_path_buf(),
            detail: if e.kind() == std::io::ErrorKind::StorageFull {
                "the disk is full".to_string()
            } else {
                e.to_string()
            },
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packs::catalogue::CATALOGUE;

    fn file(url: &'static str) -> RemoteFile {
        RemoteFile {
            url,
            sha256: "0".repeat(64).leak(),
            bytes: 1,
        }
    }

    /// Serves `answers`, one per connection (`None` hangs up without one),
    /// and says how many connections there were.
    async fn serve(
        answers: Vec<Option<&'static str>>,
    ) -> (&'static str, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind an ephemeral port");
        let url = format!("http://{}/x", listener.local_addr().expect("local addr"));
        let served = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = served.clone();
        tokio::spawn(async move {
            for answer in answers {
                let (mut socket, _) = listener.accept().await.expect("accept");
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = socket.read(&mut [0u8; 2048]).await;
                if let Some(answer) = answer {
                    let _ = socket.write_all(answer.as_bytes()).await;
                }
                let _ = socket.shutdown().await;
            }
        });
        (url.leak(), served)
    }

    const BUSY: &str =
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const MISSING: &str =
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const CUT_OFF: &str = "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\na";
    const ABC: &str = "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc";
    const ABD: &str = "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabd";

    /// A clock that moves only when slept on, and keeps what was slept.
    #[derive(Default)]
    struct FakeClock(std::sync::Mutex<Vec<Duration>>);

    impl FakeClock {
        fn slept(&self) -> Vec<u64> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(Duration::as_secs)
                .collect()
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            self.0.lock().unwrap().iter().sum()
        }

        async fn sleep(&self, wait: Duration) {
            self.0.lock().unwrap().push(wait);
        }
    }

    /// What became of transferring a file pinned to `abc`.
    struct Transfer {
        result: Result<Vec<u8>, InstallError>,
        served: usize,
        slept: Vec<u64>,
        told: Vec<String>,
    }

    async fn transfer_abc(answers: Vec<Option<&'static str>>) -> Transfer {
        let (url, served) = serve(answers).await;
        let file = RemoteFile {
            url,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            bytes: 3,
        };
        let clock = FakeClock::default();
        let mut told = Vec::new();
        let result = Retries {
            clock: &clock,
            lost: Duration::ZERO,
            watching: &mut |waiting| told.push(waiting.to_string()),
        }
        .transfer(&reqwest::Client::new(), &file)
        .await;
        Transfer {
            result,
            served: served.load(std::sync::atomic::Ordering::SeqCst),
            slept: clock.slept(),
            told,
        }
    }

    /// A 503 that says when to come back.
    fn busy_until(retry_after: &str) -> &'static str {
        format!(
            "HTTP/1.1 503 Service Unavailable\r\nRetry-After: {retry_after}\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .leak()
    }

    #[tokio::test]
    async fn a_server_that_fails_for_half_a_minute_is_waited_out() {
        for failure in [None, Some(BUSY), Some(CUT_OFF)] {
            let mut answers = vec![failure; 5];
            answers.push(Some(ABC));
            let transfer = transfer_abc(answers).await;
            assert_eq!(
                transfer.result.expect("the sixth attempt works"),
                b"abc",
                "{failure:?}"
            );
            assert_eq!(transfer.served, 6, "{failure:?}");
            assert_eq!(transfer.slept, [1, 2, 4, 8, 16], "{failure:?}");
            assert_eq!(
                transfer.told.last().map(String::as_str),
                Some("the server is busy, trying again in 16 s"),
                "{failure:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_server_that_stays_busy_is_given_up_on_after_a_minute() {
        let transfer = transfer_abc(vec![Some(BUSY); 8]).await;
        assert_eq!(transfer.slept, [1, 2, 4, 8, 16, 29]);
        assert_eq!(transfer.served, 7);
        let error = transfer.result.unwrap_err().to_string();
        for said in ["busy", "try again in a few minutes", "/x", "503"] {
            assert!(error.contains(said), "{error}");
        }
    }

    #[tokio::test]
    async fn the_server_is_asked_again_when_it_says_within_bounds() {
        for (header, waits) in [
            ("7", vec![7]),
            ("0", vec![1]),
            ("3600", vec![30]),
            ("Wed, 21 Oct 2015 07:28:00 GMT", vec![1]),
            ("Fri, 31 Dec 9999 23:59:59 GMT", vec![30]),
            ("soon", vec![1]),
        ] {
            let transfer = transfer_abc(vec![Some(busy_until(header)), Some(ABC)]).await;
            assert!(transfer.result.is_ok(), "{header}");
            assert_eq!(transfer.slept, waits, "{header}");
        }
        // Long waits asked for use the patience up sooner.
        let transfer = transfer_abc(vec![Some(busy_until("3600")); 4]).await;
        assert_eq!(transfer.slept, [30, 30]);
        assert!(transfer.result.is_err());
    }

    #[test]
    fn a_date_to_retry_after_is_counted_from_now() {
        let now = httpdate::parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT").unwrap();
        assert_eq!(
            retry_after("Wed, 21 Oct 2015 07:28:20 GMT", now),
            Some(Duration::from_secs(20))
        );
        assert_eq!(retry_after(" 5 ", now), Some(Duration::from_secs(5)));
        assert_eq!(retry_after("-5", now), None);
    }

    #[tokio::test]
    async fn every_answer_that_may_pass_is_asked_for_again() {
        for status in [
            "429 Too Many Requests",
            "502 Bad Gateway",
            "504 Gateway Timeout",
        ] {
            let answer: &str =
                format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .leak();
            let transfer = transfer_abc(vec![Some(answer), Some(ABC)]).await;
            assert!(transfer.result.is_ok(), "{status}");
        }
    }

    #[tokio::test]
    async fn an_answer_that_will_not_change_is_not_asked_for_again() {
        for answer in [MISSING, ABD] {
            let transfer = transfer_abc(vec![Some(answer), Some(ABC)]).await;
            let error = transfer.result.unwrap_err().to_string();
            assert!(!error.contains("busy"), "{error}");
            assert_eq!(transfer.served, 1, "{answer}");
            assert!(transfer.slept.is_empty(), "{answer}");
        }
    }

    #[test]
    fn plain_http_is_refused_before_a_connection_is_opened() {
        let err = vet("http://raw.githubusercontent.com/x").unwrap_err();
        assert!(matches!(err, InstallError::UntrustedSource { .. }), "{err}");
        assert!(err.to_string().contains("only https"), "{err}");
    }

    #[test]
    fn a_host_off_the_allowlist_is_refused() {
        // The digest already stops altered content; this stops a catalogue
        // entry pointing somewhere nobody reviewed.
        let err = vet("https://example.invalid/he_IL.dic").unwrap_err();
        assert!(matches!(err, InstallError::UntrustedSource { .. }), "{err}");
        assert!(err.to_string().contains("example.invalid"), "{err}");
    }

    #[test]
    fn a_lookalike_host_does_not_pass() {
        for url in [
            "https://raw.githubusercontent.com.evil.test/x",
            "https://evil.test/raw.githubusercontent.com/x",
            "https://notraw.githubusercontent.com/x",
        ] {
            assert!(vet(url).is_err(), "{url} was accepted");
        }
    }

    #[test]
    fn every_catalogue_url_passes_its_own_vetting() {
        for pack in CATALOGUE {
            vet(pack.aff.url).unwrap_or_else(|e| panic!("{}: {e}", pack.language));
            vet(pack.dic.url).unwrap_or_else(|e| panic!("{}: {e}", pack.language));
        }
    }

    #[test]
    fn a_full_disk_is_reported_before_anything_is_fetched() {
        let dir = tempfile::tempdir().unwrap();
        // More than any real filesystem has free.
        let err = room_for(dir.path(), u64::MAX / 2).unwrap_err();
        assert!(matches!(err, InstallError::NoRoom { .. }), "{err}");
        assert!(err.to_string().contains("not enough room"), "{err}");
    }

    #[test]
    fn a_pack_that_fits_is_not_refused() {
        let dir = tempfile::tempdir().unwrap();
        // The real Hebrew pack, which any machine running the tests can hold.
        room_for(dir.path(), 7_875_142).expect("8 MB should fit");
    }

    #[test]
    fn an_unwritable_destination_says_so() {
        let err = InstallError::Destination {
            path: PathBuf::from("/proc/nope/he_IL.dic"),
            detail: "Read-only file system".to_string(),
        };
        assert!(err.to_string().contains("cannot write to"), "{err}");
    }

    #[test]
    fn a_content_mismatch_says_what_it_wanted_and_what_it_got() {
        // The message has to leave the user able to tell an upstream update
        // from an attack, because this code cannot.
        let err = InstallError::ContentMismatch {
            url: "https://raw.githubusercontent.com/x".to_string(),
            expected: "abc".to_string(),
            actual: "def".to_string(),
        };
        let message = err.to_string();
        assert!(
            message.contains("abc") && message.contains("def"),
            "{message}"
        );
        assert!(message.contains("tampered"), "{message}");
        assert!(message.contains("nothing was installed"), "{message}");
    }

    #[test]
    fn a_language_with_no_published_download_points_at_the_override() {
        let err = InstallError::NotInCatalogue {
            language: "la".to_string(),
        };
        assert!(err.to_string().contains("dictionary_paths"), "{err}");
    }

    #[tokio::test]
    async fn a_folder_that_takes_no_files_is_told_before_the_download() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the staging folder goes. The address would be refused later.
        std::fs::write(dir.path().join(".xx.incoming"), "").unwrap();
        let pack = CataloguePack {
            language: "xx",
            stem: "xx",
            aff: file("http://example.com/xx.aff"),
            dic: file("http://example.com/xx.dic"),
            licence: "",
            provenance: "",
        };
        let error = install(&pack, dir.path(), |_| {}).await.unwrap_err();
        assert!(matches!(error, InstallError::Destination { .. }), "{error}");
    }

    #[tokio::test]
    async fn a_refused_url_never_touches_the_destination() {
        let dir = tempfile::tempdir().unwrap();
        let bogus = CataloguePack {
            language: "xx",
            stem: "xx",
            aff: file("https://example.invalid/xx.aff"),
            dic: file("https://example.invalid/xx.dic"),
            licence: "test",
            provenance: "test",
        };
        let err = install(&bogus, dir.path(), |_| {}).await.unwrap_err();
        assert!(matches!(err, InstallError::UntrustedSource { .. }), "{err}");
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(left.is_empty(), "a refused install left {left:?} behind");
    }
}
