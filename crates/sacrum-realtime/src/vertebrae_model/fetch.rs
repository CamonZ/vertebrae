//! Streamed, resumable download of the pinned files into the cache.
//!
//! Each file streams into `<name>.part`. A retry asks for the bytes after the
//! ones already on disk; a server that ignores the range restarts the file.
//! A finished `.part` is hashed and renamed to its final name only when it
//! matches, which is the cache invariant `files` relies on. Cancellation is
//! cooperative: the transfer stops between chunks and keeps what it wrote.

use std::io::SeekFrom;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::ModelError;
use super::disk::sha256_file;
use super::files::{self, final_path, part_path};
use vertebrae_code_scoring::pinned::{ModelFile, total_size};

/// One pinned commit of a repository under `origin`, and the cache its files
/// are fetched into.
pub(crate) struct FetchContext<'a> {
    pub(crate) client: &'a reqwest::Client,
    pub(crate) origin: &'a Url,
    pub(crate) repository: &'a str,
    pub(crate) revision: &'a str,
    pub(crate) cache: &'a Path,
    pub(crate) cancel: &'a CancellationToken,
}

impl FetchContext<'_> {
    fn url(&self, file: &ModelFile) -> Url {
        let mut url = self.origin.clone();
        if let Ok(mut segments) = url.path_segments_mut() {
            segments
                .pop_if_empty()
                .extend(self.repository.split('/'))
                .extend(["resolve", self.revision, file.name]);
        }
        url
    }
}

/// The download client. Hugging Face redirects file downloads to its CDN;
/// a redirect that leaves https fails the attempt.
pub(crate) fn client() -> Result<reqwest::Client, ModelError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        // A stalled body fails the attempt; the bytes so far are kept.
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                attempt.error("too many redirects")
            } else if attempt.url().scheme() != "https" {
                attempt.error("redirect away from https")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|error| ModelError::Interrupted(describe(&error)))
}

/// Download every missing file into `cache`, reporting the model's bytes on
/// disk as they grow. Refuses before writing anything when `available` free
/// space cannot hold what is still missing.
pub(crate) async fn download_all(
    ctx: &FetchContext<'_>,
    model: &[ModelFile],
    available: u64,
    report: &mut (dyn FnMut(u64) + Send),
) -> Result<(), ModelError> {
    let on_disk = files::bytes_on_disk(ctx.cache, model);
    let needed = total_size(model) - on_disk;
    if needed > available {
        return Err(ModelError::NoSpace { needed, available });
    }
    tokio::fs::create_dir_all(ctx.cache).await?;
    report(on_disk);
    let mut completed = 0;
    for file in model {
        let mut progress = |have| report(completed + have);
        fetch_file(ctx, file, &mut progress).await?;
        completed += file.size;
    }
    Ok(())
}

pub(crate) async fn fetch_file(
    ctx: &FetchContext<'_>,
    file: &ModelFile,
    progress: &mut (dyn FnMut(u64) + Send),
) -> Result<(), ModelError> {
    if vertebrae_code_scoring::pinned::complete(ctx.cache, std::slice::from_ref(file)) {
        return Ok(());
    }
    let part = part_path(ctx.cache, file);
    let on_disk = tokio::fs::metadata(&part).await.map_or(0, |m| m.len());
    if on_disk < file.size {
        receive(ctx, file, &part, on_disk, progress).await?;
    }
    let hashed = part.clone();
    let digest = tokio::task::spawn_blocking(move || sha256_file(&hashed))
        .await
        .map_err(std::io::Error::other)??;
    if digest != file.sha256 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(ModelError::Discarded(file.name));
    }
    tokio::fs::rename(&part, final_path(ctx.cache, file)).await?;
    Ok(())
}

async fn receive(
    ctx: &FetchContext<'_>,
    file: &ModelFile,
    part: &Path,
    have: u64,
    progress: &mut (dyn FnMut(u64) + Send),
) -> Result<(), ModelError> {
    let (start, mut response) = tokio::select! {
        biased;
        () = ctx.cancel.cancelled() => return Err(ModelError::Cancelled),
        opened = open(ctx, file, have) => opened?,
    };
    let mut out = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(part)
        .await?;
    out.set_len(start).await?;
    out.seek(SeekFrom::Start(start)).await?;
    let mut have = start;
    progress(have);

    let transfer = async {
        while have < file.size {
            let chunk = tokio::select! {
                biased;
                () = ctx.cancel.cancelled() => return Err(ModelError::Cancelled),
                chunk = response.chunk() => chunk.map_err(|error| ModelError::Interrupted(describe(&error)))?,
            };
            let Some(chunk) = chunk else {
                return Err(ModelError::Interrupted(format!(
                    "the connection closed before {} finished",
                    file.name
                )));
            };
            let wanted = chunk.len().min((file.size - have) as usize);
            out.write_all(&chunk[..wanted]).await?;
            have += wanted as u64;
            progress(have);
        }
        Ok(())
    }
    .await;
    let synced = out.sync_all().await;
    transfer?;
    Ok(synced?)
}

/// Request `file` from `offset`. Returns the offset the body starts at:
/// `offset` when the range was honoured, 0 when the whole file is sent.
async fn open(
    ctx: &FetchContext<'_>,
    file: &ModelFile,
    offset: u64,
) -> Result<(u64, reqwest::Response), ModelError> {
    let mut request = ctx.client.get(ctx.url(file));
    if offset > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
    }
    let response = request
        .send()
        .await
        .map_err(|error| ModelError::Interrupted(describe(&error)))?;
    let start = match response.status() {
        reqwest::StatusCode::OK => 0,
        reqwest::StatusCode::PARTIAL_CONTENT => {
            let range = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            if !range.starts_with(&format!("bytes {offset}-")) {
                return Err(ModelError::Interrupted(format!(
                    "the server resumed {} at {range:?} instead of byte {offset}",
                    file.name
                )));
            }
            offset
        }
        status => {
            return Err(ModelError::Interrupted(format!(
                "Hugging Face answered HTTP {status}"
            )));
        }
    };
    Ok((start, response))
}

/// An error with its causes, which carry the useful part for reqwest.
fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use hegel::{TestCase, generators as gs};
    use tokio::io::AsyncReadExt;
    use tokio::net::{TcpListener, TcpStream};

    use super::super::files::tests::{fixture_bytes, fixture_files};
    use super::*;
    use vertebrae_code_scoring::pinned::{COMMIT, FILES, HUGGING_FACE, REPOSITORY};

    #[test]
    fn urls_resolve_each_file_at_the_pinned_commit() {
        let ctx = FetchContext {
            client: &client().unwrap(),
            origin: &Url::parse(HUGGING_FACE).unwrap(),
            repository: REPOSITORY,
            revision: COMMIT,
            cache: Path::new(""),
            cancel: &CancellationToken::new(),
        };
        assert_eq!(
            ctx.url(&FILES[2]).as_str(),
            "https://huggingface.co/CamonZ/vertebrae/resolve/\
             412288c1a642cc2367ff901210cb06f85c086679/vertebrae-q4_k_m.gguf"
        );
        assert_eq!(total_size(FILES), 529_953_902);
    }

    /// How the test server answers one request.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Answer {
        /// 206 with the requested range (200 when none was asked for).
        Resume,
        /// 200 with the whole file, ignoring the range.
        Restart,
        /// Like `Resume`, but the connection closes after this many bytes.
        Drop(usize),
        /// Like `Resume`, with the first byte sent flipped.
        Corrupt,
        /// Like `Resume`, then one byte past the end of the file.
        Overrun,
        /// HTTP 503.
        Unavailable,
        /// Like `Resume`, but stalls after the first chunk until cancelled.
        Hold,
        /// 302 to a plain-http URL.
        Redirect,
    }

    /// A real HTTP/1.1 server on a local port serving files at their Hugging
    /// Face paths, the fixture files unless told otherwise. Each request takes the next scripted answer;
    /// once the script runs out it answers `Resume`.
    #[derive(Clone)]
    pub(crate) struct Server {
        pub origin: Url,
        pub script: Arc<Mutex<VecDeque<Answer>>>,
        /// The end of each served path, and its bytes.
        files: Arc<Vec<(String, Vec<u8>)>>,
        /// Each request's path and the range offset it asked for.
        pub opened: Arc<Mutex<Vec<(String, u64)>>>,
    }

    impl Server {
        pub(crate) async fn start() -> Self {
            let fixtures = fixture_files().iter().enumerate();
            Self::serving(
                fixtures
                    .map(|(index, file)| (file.name.to_owned(), fixture_bytes(index)))
                    .collect(),
            )
            .await
        }

        pub(crate) async fn serving(files: Vec<(String, Vec<u8>)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            let server = Server {
                origin,
                script: Arc::default(),
                files: Arc::new(files),
                opened: Arc::default(),
            };
            let serving = server.clone();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(serving.clone().answer(stream));
                }
            });
            server
        }

        pub(crate) fn script(&self, answers: &[Answer]) {
            self.script.lock().unwrap().extend(answers);
        }

        /// File names and offsets requested so far.
        pub(crate) fn requests(&self) -> Vec<(&'static str, u64)> {
            self.opened
                .lock()
                .unwrap()
                .iter()
                .filter_map(|(path, offset)| {
                    let file = fixture_files().iter().find(|f| path.ends_with(f.name))?;
                    Some((file.name, *offset))
                })
                .collect()
        }

        async fn answer(self, mut stream: TcpStream) {
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                match stream.read(&mut buffer).await {
                    Ok(0) | Err(_) => return,
                    Ok(read) => request.extend_from_slice(&buffer[..read]),
                }
            }
            let request = String::from_utf8_lossy(&request).to_string();
            let path = request.split(' ').nth(1).unwrap_or_default().to_string();
            let offset = request
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("range: bytes=")
                        .map(str::to_string)
                })
                .and_then(|range| range.trim_end_matches('-').parse::<usize>().ok());
            self.opened
                .lock()
                .unwrap()
                .push((path.clone(), offset.unwrap_or(0) as u64));
            let answer = self
                .script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Answer::Resume);
            let Some((_, bytes)) = self.files.iter().find(|(end, _)| path.ends_with(end)) else {
                return write(&mut stream, "404 Not Found", &[], &[]).await;
            };
            let start = match (answer, offset) {
                (Answer::Restart, _) | (_, None) => None,
                (_, Some(offset)) => Some(offset),
            };
            let mut body = bytes[start.unwrap_or(0)..].to_vec();
            let status = match start {
                Some(_) => "206 Partial Content",
                None => "200 OK",
            };
            let range = start.map(|start| {
                format!(
                    "content-range: bytes {start}-{}/{}",
                    bytes.len() - 1,
                    bytes.len()
                )
            });
            let headers: Vec<String> = range.into_iter().collect();
            match answer {
                Answer::Unavailable => {
                    write(&mut stream, "503 Service Unavailable", &[], &[]).await
                }
                Answer::Redirect => {
                    let location = format!("location: {}plain", self.origin);
                    write(&mut stream, "302 Found", &[location], &[]).await
                }
                Answer::Drop(after) if after < body.len() => {
                    let length = format!("content-length: {}", body.len());
                    head(&mut stream, status, &[headers, vec![length]].concat()).await;
                    let _ = stream.write_all(&body[..after]).await;
                }
                Answer::Hold => {
                    let length = format!("content-length: {}", body.len());
                    head(&mut stream, status, &[headers, vec![length]].concat()).await;
                    let _ = stream.write_all(&body[..97.min(body.len() - 1)]).await;
                    let _ = stream.flush().await;
                    std::future::pending::<()>().await;
                }
                _ => {
                    if answer == Answer::Corrupt && !body.is_empty() {
                        body[0] ^= 0xff;
                    }
                    if answer == Answer::Overrun {
                        body.push(0);
                    }
                    write(&mut stream, status, &headers, &body).await;
                }
            }
        }
    }

    async fn head(stream: &mut TcpStream, status: &str, headers: &[String]) {
        let mut text = format!("HTTP/1.1 {status}\r\nconnection: close\r\n");
        for header in headers {
            text.push_str(header);
            text.push_str("\r\n");
        }
        text.push_str("\r\n");
        let _ = stream.write_all(text.as_bytes()).await;
    }

    async fn write(stream: &mut TcpStream, status: &str, headers: &[String], body: &[u8]) {
        let length = format!("content-length: {}", body.len());
        head(stream, status, &[headers.to_vec(), vec![length]].concat()).await;
        let _ = stream.write_all(body).await;
        let _ = stream.shutdown().await;
    }

    fn draw_answer(tc: &TestCase) -> Answer {
        match tc.draw(gs::integers::<u8>().max_value(5)) {
            0 => Answer::Resume,
            1 => Answer::Restart,
            2 => Answer::Drop(tc.draw(gs::integers::<usize>().max_value(6_000))),
            3 => Answer::Corrupt,
            4 => Answer::Overrun,
            _ => Answer::Unavailable,
        }
    }

    /**
     * One file fetched through generated runs of server answers, retried
     * after each failure, checked against a model of the bytes on disk:
     * - every request starts at the bytes already on disk (resume);
     * - a dropped or refused transfer keeps what arrived;
     * - a checksum mismatch leaves nothing; bytes past the pinned size are
     *   ignored;
     * - the final file appears only with exactly the pinned bytes, and a
     *   complete file is never requested again.
     */
    #[hegel::test(test_cases = 100)]
    fn retries_resume_from_the_bytes_on_disk(tc: TestCase) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let cache = tempfile::tempdir().unwrap();
        let index = tc.draw(gs::integers::<usize>().max_value(2));
        let file = fixture_files()[index];
        let bytes = fixture_bytes(index);
        let script: Vec<Answer> = (0..tc.draw(gs::integers::<usize>().max_value(8)))
            .map(|_| draw_answer(&tc))
            .collect();
        let server = runtime.block_on(Server::start());
        server.script(&script);
        let client = client().unwrap();
        let cancel = CancellationToken::new();
        let size = file.size;
        let mut have = 0_u64;
        let mut done = false;
        for answer in script
            .iter()
            .copied()
            .chain([Answer::Resume, Answer::Resume])
        {
            let before = server.requests().len();
            let ctx = FetchContext {
                client: &client,
                origin: &server.origin,
                repository: REPOSITORY,
                revision: COMMIT,
                cache: cache.path(),
                cancel: &cancel,
            };
            let result = runtime.block_on(fetch_file(&ctx, &file, &mut |_| {}));
            let requests = server.requests();
            if done {
                assert!(result.is_ok(), "{result:?}");
                assert_eq!(requests.len(), before, "complete file requested again");
                continue;
            }
            assert_eq!(
                requests.last(),
                Some(&(file.name, have)),
                "request must resume"
            );
            let start = if answer == Answer::Restart { 0 } else { have };
            let expected = match answer {
                Answer::Unavailable => "interrupted",
                Answer::Drop(after) if start + (after as u64) < size => {
                    have = start + after as u64;
                    "interrupted"
                }
                Answer::Corrupt => {
                    have = 0;
                    "discarded"
                }
                _ => "ok",
            };
            match (expected, &result) {
                ("ok", Ok(())) => done = true,
                ("discarded", Err(ModelError::Discarded(name))) => assert_eq!(*name, file.name),
                ("interrupted", Err(ModelError::Interrupted(_))) => {}
                other => panic!("answer {answer:?}: expected/actual {other:?}"),
            }
            let part = std::fs::metadata(part_path(cache.path(), &file)).map_or(0, |m| m.len());
            if !done {
                assert_eq!(part, have, "bytes kept on disk after {answer:?}");
                assert!(!final_path(cache.path(), &file).exists());
            }
        }
        assert!(done, "a well-behaved retry finishes the file");
        assert_eq!(
            std::fs::read(final_path(cache.path(), &file)).unwrap(),
            bytes
        );
        assert!(!part_path(cache.path(), &file).exists());
    }

    #[tokio::test]
    async fn download_refuses_without_space_before_writing_anything() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("models").join("commit");
        let server = Server::start().await;
        let (client, cancel) = (client().unwrap(), CancellationToken::new());
        let needed = total_size(fixture_files());
        let ctx = FetchContext {
            client: &client,
            origin: &server.origin,
            repository: REPOSITORY,
            revision: COMMIT,
            cache: &cache,
            cancel: &cancel,
        };
        let error = download_all(&ctx, fixture_files(), needed - 1, &mut |_| {})
            .await
            .unwrap_err();
        assert!(error.to_string().contains("free disk space"), "{error}");
        assert!(!root.path().join("models").exists());
        assert!(server.requests().is_empty());

        let mut reported = Vec::new();
        download_all(&ctx, fixture_files(), needed, &mut |bytes| {
            reported.push(bytes)
        })
        .await
        .unwrap();
        assert_eq!(reported.last(), Some(&needed));
        assert!(reported.windows(2).all(|pair| pair[0] <= pair[1]));
        files::verify_directory(&cache, fixture_files()).unwrap();
        let path = server.opened.lock().unwrap()[0].0.clone();
        assert!(
            path.ends_with(&format!("/resolve/{COMMIT}/a.json")),
            "{path}"
        );
    }

    /// Cancelling stops the transfer between chunks and keeps what arrived;
    /// a redirect away from https is never followed.
    #[tokio::test]
    async fn cancellation_and_redirects() {
        let cache = tempfile::tempdir().unwrap();
        let server = Server::start().await;
        let (client, cancel) = (client().unwrap(), CancellationToken::new());
        let file = fixture_files()[2];
        server.script(&[Answer::Hold]);
        let mut first = None;
        let ctx = FetchContext {
            client: &client,
            origin: &server.origin,
            repository: REPOSITORY,
            revision: COMMIT,
            cache: cache.path(),
            cancel: &cancel,
        };
        let result = fetch_file(&ctx, &file, &mut |have| {
            if have > 0 {
                first.get_or_insert(have);
                cancel.cancel();
            }
        })
        .await;
        assert!(matches!(result, Err(ModelError::Cancelled)), "{result:?}");
        let part = std::fs::metadata(part_path(cache.path(), &file))
            .unwrap()
            .len();
        assert_eq!(Some(part), first);

        server.script(&[Answer::Redirect]);
        let fresh_cancel = CancellationToken::new();
        let redirect_ctx = FetchContext {
            client: &client,
            origin: &server.origin,
            repository: REPOSITORY,
            revision: COMMIT,
            cache: cache.path(),
            cancel: &fresh_cancel,
        };
        let result = fetch_file(&redirect_ctx, &file, &mut |_| {}).await;
        match result {
            Err(ModelError::Interrupted(reason)) => assert!(reason.contains("https"), "{reason}"),
            other => panic!("redirect was followed: {other:?}"),
        }
        let opened = server.opened.lock().unwrap().clone();
        assert!(
            opened.iter().all(|(path, _)| path != "/plain"),
            "{opened:?}"
        );
    }
}
