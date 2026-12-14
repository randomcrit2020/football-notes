//! The AI models the app runs, and fetching them. They are not in the app's zip: they sit in a
//! release of their own on GitHub ([`RELEASE`]) and are downloaded the first time the app opens,
//! once. Each file is checked against its size and SHA-256 before it is used, so a broken or
//! tampered download is never loaded. A new set of models gets a new release tag and new sizes
//! and hashes here; files already in place that still match are kept.

use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// The GitHub release holding the model files.
pub const RELEASE: &str = "models-1";
const BASE: &str = "https://github.com/randomcrit2020/football-notes/releases/download";

/// What a download that was asked to stop returns.
pub const STOPPED: &str = "stopped";

/// One model file: where it goes under `models/`, its size and its SHA-256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelFile {
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

impl ModelFile {
    /// Its name on the release: the name in its folder.
    pub fn name(&self) -> &'static str {
        self.path.rsplit('/').next().unwrap_or(self.path)
    }
}

/// The files the app needs: pitch calibration (PnLCalib), players (YOLO26-seg) and their
/// outlines (SAM 2.1). Made by tools/export from the checkpoints in models.toml.
pub const FILES: &[ModelFile] = &[
    ModelFile { path: "pnlcalib/pnlcalib_kp.onnx", size: 264_060_301, sha256: "a9a9009b96af9d0b1a5b2b9e078a1a35a5bb9734a0055f0aa87338d9747f4950" },
    ModelFile { path: "pnlcalib/pnlcalib_lines.onnx", size: 263_953_526, sha256: "2aec695719908589ab17b33a68cfb58a2f85123e3495add9955dba896bee7149" },
    ModelFile { path: "yolo26/yolo26l-seg.onnx", size: 112_401_016, sha256: "a26aad5ec1ca222b5818c61fb67832a4c644619a8de316b5de16b4eef23ced81" },
    ModelFile { path: "sam2/sam2_encoder.onnx", size: 109_384_644, sha256: "18ed8435edb321c49a467e838357a7198ac8e81f76beb5ec853bed324485fe1d" },
    ModelFile { path: "sam2/sam2_decoder.onnx", size: 16_574_306, sha256: "16c8445f7e33ec37395fcdbd9e24ea6d03c14191284f654817afa4e50b72250a" },
];

/// The files `dir` still needs. In a folder this downloader filled (it leaves [`MARK`]) that is
/// any file absent or not the size of this release's; in one made by hand from the checkpoints
/// (tools/export, whose bytes vary with the PyTorch version) only an absent file.
pub fn missing(dir: &Path) -> Vec<ModelFile> {
    missing_of(dir, FILES)
}

/// The file a download leaves in `models/`, naming the release it came from.
pub const MARK: &str = "release.txt";

fn missing_of(dir: &Path, files: &[ModelFile]) -> Vec<ModelFile> {
    let downloaded = dir.join(MARK).is_file();
    files.iter().filter(|f| fs::metadata(dir.join(f.path)).map(|m| downloaded && m.len() != f.size).unwrap_or(true)).copied().collect()
}

/// Bytes to download for `files`.
pub fn bytes(files: &[ModelFile]) -> u64 {
    files.iter().map(|f| f.size).sum()
}

/// "731 MB".
pub fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes as f64 / 1e6).round() as u64)
}

/// Where the models are: `models` in the current folder, next to the program or in a folder
/// above it, or in the user's own app data; if none exists yet, where a download puts them.
pub fn find() -> PathBuf {
    let mut places = vec![PathBuf::from("models")];
    if let Ok(exe) = std::env::current_exe() {
        places.extend(exe.ancestors().skip(1).map(|d| d.join("models")));
    }
    places.extend(user_dir());
    places.into_iter().find(|d| d.is_dir()).unwrap_or_else(install_dir)
}

/// Where downloaded models go: `models` next to the program, or, when that folder can't be
/// written (Program Files), the user's own app data.
pub fn install_dir() -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("models")));
    match beside {
        Some(d) if writable(&d) => d,
        _ => user_dir().unwrap_or_else(|| PathBuf::from("models")),
    }
}

/// `%LOCALAPPDATA%\football-notes\models`, or `~/.local/share/football-notes/models`.
fn user_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("football-notes").join("models"))
}

/// Whether files can be made in `dir` (made if it isn't there).
fn writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-test");
    let ok = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

/// Downloads `files` into `dir` from the models release. `progress(done, total)` hears the bytes
/// as they arrive; returning false stops the download ([`STOPPED`]). Each file is written beside
/// its place as `.part` and only takes its name once its size and SHA-256 match, so a stopped or
/// failed download leaves nothing half-made behind.
pub fn download(dir: &Path, files: &[ModelFile], progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> {
    download_from(&format!("{BASE}/{RELEASE}"), dir, files, progress)
}

fn download_from(base: &str, dir: &Path, files: &[ModelFile], progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> {
    let total = bytes(files);
    let agent = agent();
    let mut done = 0;
    for f in files {
        let target = dir.join(f.path);
        let folder = target.parent().unwrap_or(dir);
        fs::create_dir_all(folder).map_err(|e| format!("can't make {}: {e}", folder.display()))?;
        let part = target.with_file_name(format!("{}.part", f.name()));
        let fetched = fetch_one(&agent, &format!("{base}/{}", f.name()), &part, f, &mut |n| progress(done + n, total));
        if let Err(e) = fetched.and_then(|_| fs::rename(&part, &target).map_err(|e| format!("can't put {} in place: {e}", target.display()))) {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
        done += f.size;
    }
    fs::write(dir.join(MARK), format!("{RELEASE}\n")).map_err(|e| format!("can't write {}: {e}", dir.join(MARK).display()))?;
    progress(total, total);
    Ok(())
}

fn fetch_one(agent: &ureq::Agent, url: &str, part: &Path, f: &ModelFile, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
    let resp = agent.get(url).call().map_err(|e| format!("couldn't download {}: {e}. Check the internet connection and try again", f.name()))?;
    if resp.status() != 200 {
        return Err(format!("couldn't download {}: the server answered {}", f.name(), resp.status()));
    }
    let mut body = resp.into_body().into_reader();
    let file = fs::File::create(part).map_err(|e| format!("can't write {}: {e}", part.display()))?;
    let mut out = BufWriter::with_capacity(1 << 20, file);
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut got = 0u64;
    loop {
        let n = body.read(&mut buf).map_err(|e| format!("the download of {} broke off: {e}. Try again", f.name()))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > f.size {
            return Err(format!("{} is bigger than it should be", f.name()));
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| format!("can't write {}: {e}", part.display()))?;
        if !progress(got) {
            return Err(STOPPED.into());
        }
    }
    out.flush().map_err(|e| format!("can't write {}: {e}", part.display()))?;
    if got != f.size {
        return Err(format!("the download of {} broke off ({} of {}). Try again", f.name(), megabytes(got), megabytes(f.size)));
    }
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum != f.sha256 {
        return Err(format!("{} arrived damaged (its SHA-256 doesn't match). Try again", f.name()));
    }
    Ok(())
}

/// Follows GitHub's redirect to its file storage; gives up on a connection silent for a minute.
fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .user_agent(concat!("football-notes/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn sha(bytes: &[u8]) -> &'static str {
        Box::leak(Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect::<String>().into_boxed_str())
    }

    /// A server that answers each GET with `body(path)` (404 when None), for `n` requests.
    fn serve(n: usize, body: fn(&str) -> Option<Vec<u8>>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().take(n) {
                let mut s = s.unwrap();
                let mut line = String::new();
                let mut r = BufReader::new(s.try_clone().unwrap());
                r.read_line(&mut line).unwrap();
                while {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    !h.trim().is_empty()
                } {}
                let path = line.split(' ').nth(1).unwrap_or("/").to_string();
                match body(&path) {
                    Some(b) => {
                        write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).unwrap();
                        s.write_all(&b).unwrap();
                    }
                    None => write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap(),
                }
            }
        });
        format!("http://{addr}/m")
    }

    fn a() -> Vec<u8> {
        (0..300_000u32).map(|i| (i % 251) as u8).collect()
    }

    fn b() -> Vec<u8> {
        b"second model".to_vec()
    }

    #[test]
    fn the_models_are_downloaded_checked_and_put_in_place() {
        let dir = std::env::temp_dir().join(format!("fn-fetch-ok-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let files = [ModelFile { path: "one/a.onnx", size: a().len() as u64, sha256: sha(&a()) }, ModelFile { path: "two/b.onnx", size: b().len() as u64, sha256: sha(&b()) }];
        assert_eq!(missing_of(&dir, &files).len(), 2);
        let base = serve(2, |p| match p {
            "/m/a.onnx" => Some(a()),
            "/m/b.onnx" => Some(b()),
            _ => None,
        });
        let mut seen = Vec::new();
        download_from(&base, &dir, &files, &mut |d, t| {
            seen.push((d, t));
            true
        })
        .unwrap();
        assert!(missing_of(&dir, &files).is_empty());
        assert!(dir.join(MARK).is_file());
        assert_eq!(fs::read(dir.join("one/a.onnx")).unwrap(), a());
        assert!(!dir.join("one/a.onnx.part").exists());
        let total = bytes(&files);
        assert_eq!(seen.last(), Some(&(total, total)));
        assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "progress only goes up");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_or_stopped_download_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("fn-fetch-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // Right size, wrong bytes.
        let files = [ModelFile { path: "one/a.onnx", size: a().len() as u64, sha256: sha(b"something else") }];
        let base = serve(1, |_| Some(a()));
        let e = download_from(&base, &dir, &files, &mut |_, _| true).unwrap_err();
        assert!(e.contains("damaged"), "{e}");
        assert!(!dir.join("one/a.onnx").exists() && !dir.join("one/a.onnx.part").exists());

        let files = [ModelFile { path: "one/a.onnx", size: a().len() as u64, sha256: sha(&a()) }];
        let base = serve(1, |_| Some(a()));
        let e = download_from(&base, &dir, &files, &mut |d, _| d < 100_000).unwrap_err();
        assert_eq!(e, STOPPED);
        assert!(!dir.join("one/a.onnx").exists() && !dir.join("one/a.onnx.part").exists());

        let base = serve(1, |_| None);
        let e = download_from(&base, &dir, &files, &mut |_, _| true).unwrap_err();
        assert!(e.contains("404"), "{e}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_of_the_wrong_size_is_fetched_again() {
        let dir = std::env::temp_dir().join(format!("fn-fetch-size-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("one")).unwrap();
        let files = [ModelFile { path: "one/a.onnx", size: 10, sha256: "x" }];
        fs::write(dir.join("one/a.onnx"), b"12345").unwrap();
        assert!(missing_of(&dir, &files).is_empty(), "made by hand: kept whatever its size");
        fs::write(dir.join(MARK), "models-1\n").unwrap();
        assert_eq!(missing_of(&dir, &files), files.to_vec(), "downloaded: the wrong size is fetched again");
        fs::write(dir.join("one/a.onnx"), b"1234567890").unwrap();
        assert!(missing_of(&dir, &files).is_empty());
        assert_eq!(FILES.len(), 5);
        assert_eq!(megabytes(bytes(FILES)), "766 MB");
        let _ = fs::remove_dir_all(&dir);
    }
}
