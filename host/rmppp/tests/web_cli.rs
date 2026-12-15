//! End-to-end tests for `rmppp`'s web verbs against a mock USB web interface.
//!
//! The mock is a tiny HTTP/1.1 server on 127.0.0.1 so the real binary, the real
//! curl invocation, multipart uploads and downloads are exercised.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug)]
struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

struct Mock {
    port: u16,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Mock {
    fn start<F>(handler: F) -> Mock
    where
        F: Fn(&Request, usize) -> (u16, String, Vec<u8>) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a mock port");
        let port = listener.local_addr().expect("mock address").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = match stream {
                    Ok(stream) => stream,
                    Err(_) => continue,
                };
                let request = match read_request(&mut stream) {
                    Some(request) => request,
                    None => continue,
                };
                let index = {
                    let mut log = log.lock().expect("mock request log");
                    log.push(request.clone());
                    log.len() - 1
                };
                let (status, content_type, body) = handler(&request, index);
                if write_response(&mut stream, status, &content_type, &body).is_err() {
                    break;
                }
            }
        });
        Mock { port, requests }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().expect("mock request log").clone()
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).ok()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().ok()?;
            }
            assert!(
                !name.eq_ignore_ascii_case("transfer-encoding"),
                "the tool must send a Content-Length body, got: {line:?}"
            );
        }
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).ok()?;
    }
    Some(Request { method, path, body })
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Status",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rmppp"))
        .args(args)
        .output()
        .expect("the rmppp binary must run")
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rmppp"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("the rmppp binary must run")
}

fn run_with_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rmppp"));
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("the rmppp binary must run")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

const DOC_ID: &str = "0f386ed6-709b-4375-90e4-521e1857ec96";
const FOLDER_ID: &str = "0f386ed6-709b-4375-90e4-521e1857ec97";

fn doc(id: &str, name: &str, kind: &str) -> String {
    format!(r#"{{"ID":"{id}","VisibleName":"{name}","Type":"{kind}"}}"#)
}

fn doc_with_modified(id: &str, name: &str, modified: &str) -> String {
    doc_kind_modified(id, name, "DocumentType", modified)
}

fn doc_kind_modified(id: &str, name: &str, kind: &str, modified: &str) -> String {
    format!(
        r#"{{"ID":"{id}","VisibleName":"{name}","Type":"{kind}","ModifiedClient":"{modified}"}}"#
    )
}

fn docs(items: &[String]) -> Vec<u8> {
    format!("[{}]", items.join(",")).into_bytes()
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rmppp-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("create the test directory");
    dir
}

#[test]
fn list_root_shows_the_name_and_modified_date() {
    let modified = "2026-12-15T04:30:00Z";
    let milliseconds = 1_797_309_000_000;
    let expected = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(milliseconds)
        .unwrap()
        .with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M")
        .to_string();
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[doc_with_modified(DOC_ID, "七杀简史", modified)]),
        ),
        other => panic!("unexpected path {other}"),
    });

    let out = run(&["list", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("MODIFIED"), "{text}");
    assert!(
        text.contains(&expected),
        "expected {expected:?} in:\n{text}"
    );
    assert!(text.contains("七杀简史"), "{text}");
}

#[test]
fn list_json_is_the_device_payload() {
    let mock = Mock::start(|_, _| {
        (
            200,
            "application/json".to_owned(),
            br#"[{"ID":"id-1","VisibleName":"A","Type":"DocumentType"}]"#.to_vec(),
        )
    });

    let out = run(&["list", "--json", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(
        value,
        serde_json::json!([{"ID": "id-1", "VisibleName": "A", "Type": "DocumentType"}])
    );
}

#[test]
fn list_sorts_by_modified_by_default_and_by_name_on_request() {
    let mock = Mock::start(|_, _| {
        (
            200,
            "application/json".to_owned(),
            docs(&[
                doc_with_modified("id-a", "Alpha", "2026-12-10T00:00:00Z"),
                doc_with_modified("id-b", "Beta", "2026-12-15T00:00:00Z"),
                doc_with_modified("id-c", "Gamma", "2026-12-12T00:00:00Z"),
            ]),
        )
    });

    let out = run(&["list", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    let beta = text.find("Beta").unwrap();
    let gamma = text.find("Gamma").unwrap();
    let alpha = text.find("Alpha").unwrap();
    assert!(beta < gamma && gamma < alpha, "newest first:\n{text}");

    let out = run(&["list", "--sort", "name", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    let alpha = text.find("Alpha").unwrap();
    let beta = text.find("Beta").unwrap();
    let gamma = text.find("Gamma").unwrap();
    assert!(alpha < beta && beta < gamma, "name order:\n{text}");
}

#[test]
fn list_is_one_level_unless_recursive_is_given() {
    let folder = format!("/documents/{FOLDER_ID}");
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[doc(FOLDER_ID, "Books", "CollectionType")]),
        ),
        path if path == folder => (
            200,
            "application/json".to_owned(),
            docs(&[doc(DOC_ID, "Inside", "DocumentType")]),
        ),
        other => panic!("unexpected path {other}"),
    });

    let out = run(&["list", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Books"), "{text}");
    assert!(!text.contains("Inside"), "{text}");

    let out = run(&["list", "--recursive", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Books"), "{text}");
    assert!(text.contains("Inside"), "{text}");
}

#[test]
fn list_json_recursive_adds_path_and_is_flat() {
    let folder = format!("/documents/{FOLDER_ID}");
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[doc(FOLDER_ID, "Books", "CollectionType")]),
        ),
        path if path == folder => (
            200,
            "application/json".to_owned(),
            docs(&[doc(DOC_ID, "Inside", "DocumentType")]),
        ),
        other => panic!("unexpected path {other}"),
    });

    let out = run(&["list", "--json", "--recursive", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    let items = value.as_array().expect("an array");
    assert_eq!(items.len(), 2, "{value}");
    assert_eq!(items[0]["Path"], "Books");
    assert_eq!(items[1]["Path"], "Books");
}

#[test]
fn list_json_recursive_sorts_siblings_and_keeps_folders_above_children() {
    let folder = format!("/documents/{FOLDER_ID}");
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[
                doc_kind_modified(FOLDER_ID, "Older", "CollectionType", "2026-12-10T00:00:00Z"),
                doc_with_modified(DOC_ID, "Newest", "2026-12-15T00:00:00Z"),
            ]),
        ),
        path if path == folder => (
            200,
            "application/json".to_owned(),
            docs(&[doc_with_modified(
                "child-id",
                "Child",
                "2026-12-20T00:00:00Z",
            )]),
        ),
        other => panic!("unexpected path {other}"),
    });

    let out = run(&["list", "--json", "--recursive", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    let names: Vec<&str> = value
        .as_array()
        .expect("an array")
        .iter()
        .map(|item| item["VisibleName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Newest", "Older", "Child"], "{value}");
}

#[test]
fn list_resolves_a_folder_path() {
    let folder = format!("/documents/{FOLDER_ID}");
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[doc(FOLDER_ID, "Books", "CollectionType")]),
        ),
        path if path == folder => (
            200,
            "application/json".to_owned(),
            docs(&[doc(DOC_ID, "Inside", "DocumentType")]),
        ),
        other => panic!("unexpected path {other}"),
    });

    let out = run(&["list", "Books", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(stdout(&out).contains("Inside"), "{}", stdout(&out));
}

#[test]
fn list_paths_are_case_sensitive() {
    let folder = format!("/documents/{FOLDER_ID}");
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[doc(FOLDER_ID, "Books", "CollectionType")]),
        ),
        path if path == folder => (200, "application/json".to_owned(), docs(&[])),
        other => panic!("unexpected path {other}"),
    });

    let out = run(&["list", "books", "--host", &mock.url()]);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("no document or folder"), "{text}");
}

#[test]
fn download_resolves_a_path_and_uses_the_visible_name() {
    let folder = format!("/documents/{FOLDER_ID}");
    let download = format!("/download/{DOC_ID}/pdf");
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[doc(FOLDER_ID, "Books", "CollectionType")]),
        ),
        path if path == folder => (
            200,
            "application/json".to_owned(),
            docs(&[doc(DOC_ID, "七杀简史", "DocumentType")]),
        ),
        path if path == download => (
            200,
            "application/pdf".to_owned(),
            b"%PDF-1.4 annotated".to_vec(),
        ),
        other => panic!("unexpected path {other}"),
    });
    let dir = temp_dir();

    let out = run_in(&dir, &["download", "Books/七杀简史", "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(
        fs::read(dir.join("七杀简史.pdf")).unwrap(),
        b"%PDF-1.4 annotated"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn download_guid_uses_rmdoc_and_an_explicit_local_path() {
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[doc(DOC_ID, "七杀简史", "DocumentType")]),
        ),
        path if path == format!("/download/{DOC_ID}/rmdoc") => (
            200,
            "application/zip".to_owned(),
            b"PK\x03\x04archive".to_vec(),
        ),
        other => panic!("unexpected path {other}"),
    });
    let dir = temp_dir();
    let output = dir.join("notes.rmdoc");

    let out = run(&[
        "download",
        DOC_ID,
        output.to_str().unwrap(),
        "--format",
        "rmdoc",
        "--host",
        &mock.url(),
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(fs::read(&output).unwrap(), b"PK\x03\x04archive");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_failed_download_leaves_no_output_file() {
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[doc(DOC_ID, "七杀简史", "DocumentType")]),
        ),
        _ => (404, "text/plain".to_owned(), b"not found".to_vec()),
    });
    let dir = temp_dir();
    let output = dir.join("missing.pdf");

    let out = run(&[
        "download",
        DOC_ID,
        output.to_str().unwrap(),
        "--host",
        &mock.url(),
    ]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("HTTP 404"), "{}", stderr(&out));
    assert!(!output.exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn upload_single_file_to_the_root() {
    let dir = temp_dir();
    let file = dir.join("book.pdf");
    fs::write(&file, b"%PDF-1.4\nrmpp test\n").unwrap();
    let list_calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&list_calls);
    let mock =
        Mock::start(
            move |request, _| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/documents/") => {
                    let call = counter.fetch_add(1, Ordering::SeqCst);
                    let items = if call == 0 {
                        vec![]
                    } else {
                        vec![doc("new-id", "book", "DocumentType")]
                    };
                    (200, "application/json".to_owned(), docs(&items))
                }
                ("POST", "/upload") => (201, "application/json".to_owned(), b"{}".to_vec()),
                (method, path) => panic!("unexpected request {method} {path}"),
            },
        );

    let out = run(&["upload", file.to_str().unwrap(), "--host", &mock.url()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(stdout(&out).contains("-> new-id"), "{}", stdout(&out));

    let requests = mock.requests();
    assert_eq!(requests[0].path, "/documents/");
    assert_eq!(requests[1].path, "/upload");
    let body = String::from_utf8_lossy(&requests[1].body);
    assert!(body.contains("filename=\"book.pdf\""), "{body}");
    assert!(body.contains("Content-Type: application/pdf"), "{body}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn upload_single_file_to_a_path() {
    let dir = temp_dir();
    let file = dir.join("book.pdf");
    fs::write(&file, b"%PDF-1.4\nrmpp path test\n").unwrap();
    let folder = format!("/documents/{FOLDER_ID}");
    let list_calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&list_calls);
    let mock =
        Mock::start(
            move |request, _| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/documents/") => (
                    200,
                    "application/json".to_owned(),
                    docs(&[doc(FOLDER_ID, "Books", "CollectionType")]),
                ),
                ("GET", path) if path == folder.as_str() => {
                    let call = counter.fetch_add(1, Ordering::SeqCst);
                    let items = if call < 2 {
                        vec![]
                    } else {
                        vec![doc("new-id", "book", "DocumentType")]
                    };
                    (200, "application/json".to_owned(), docs(&items))
                }
                ("POST", "/upload") => (201, "application/json".to_owned(), b"{}".to_vec()),
                (method, path) => panic!("unexpected request {method} {path}"),
            },
        );

    let out = run(&[
        "upload",
        file.to_str().unwrap(),
        "Books",
        "--host",
        &mock.url(),
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(stdout(&out).contains("-> new-id"), "{}", stdout(&out));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn upload_directory_skips_other_files() {
    let dir = temp_dir();
    fs::write(dir.join("a.pdf"), b"%PDF-1.4 a").unwrap();
    fs::write(dir.join("notes.txt"), b"not a document").unwrap();
    let folder = format!("/documents/{FOLDER_ID}");
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let mock =
        Mock::start(
            move |request, _| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/documents/") => (
                    200,
                    "application/json".to_owned(),
                    docs(&[doc(FOLDER_ID, "Books", "CollectionType")]),
                ),
                ("GET", path) if path == folder.as_str() => {
                    let call = counter.fetch_add(1, Ordering::SeqCst);
                    let items = if call < 4 {
                        vec![]
                    } else {
                        vec![doc("new-id", "a", "DocumentType")]
                    };
                    (200, "application/json".to_owned(), docs(&items))
                }
                ("POST", "/upload") => (201, "application/json".to_owned(), b"{}".to_vec()),
                (method, path) => panic!("unexpected request {method} {path}"),
            },
        );

    let out = run(&[
        "upload",
        dir.to_str().unwrap(),
        "Books",
        "--host",
        &mock.url(),
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(stdout(&out).contains("skipping"), "{}", stdout(&out));
    assert!(stdout(&out).contains("-> new-id"), "{}", stdout(&out));
    assert_eq!(
        mock.requests()
            .iter()
            .filter(|request| request.path == "/upload")
            .count(),
        1
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn an_ambiguous_path_lists_the_candidates_and_downloads_nothing() {
    let other_folder = "1a2b3c4d-0000-4000-8000-000000000001";
    let first = format!("/documents/{FOLDER_ID}");
    let second = format!("/documents/{other_folder}");
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => (
            200,
            "application/json".to_owned(),
            docs(&[
                doc(FOLDER_ID, "Books", "CollectionType"),
                doc(other_folder, "Papers", "CollectionType"),
            ]),
        ),
        path if path == first || path == second => (
            200,
            "application/json".to_owned(),
            docs(&[doc(DOC_ID, "七杀简史", "DocumentType")]),
        ),
        other => panic!("unexpected path {other}"),
    });

    let out = run(&["download", "七杀简史", "--host", &mock.url()]);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("matches more than one"), "{text}");
    assert!(text.contains("Books/七杀简史"), "{text}");
    assert!(text.contains("Papers/七杀简史"), "{text}");
}

#[cfg(unix)]
#[test]
fn mkdir_writes_folders_and_waits_for_the_listing() {
    use std::os::unix::fs::PermissionsExt;

    let requests = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&requests);
    let folder = format!("/documents/{FOLDER_ID}");
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/documents/" => {
            let call = counter.fetch_add(1, Ordering::SeqCst);
            let items = if call == 0 {
                vec![]
            } else {
                vec![doc(FOLDER_ID, "Books", "CollectionType")]
            };
            (200, "application/json".to_owned(), docs(&items))
        }
        path if path == folder => (200, "application/json".to_owned(), docs(&[])),
        other => panic!("unexpected path {other}"),
    });

    let dir = temp_dir();
    let fake = dir.join("bin");
    fs::create_dir_all(&fake).unwrap();
    let ssh = fake.join("ssh");
    fs::write(
        &ssh,
        "#!/bin/sh\necho RMPPP_MKDIR_OK\necho active\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        fake.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let out = run_with_env(
        &["mkdir", "Books", "--host", &mock.url()],
        &[("PATH", &path)],
    );
    let _ = fs::remove_dir_all(dir);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(stdout(&out).contains("created Books"), "{}", stdout(&out));
}

#[test]
fn help_and_version_describe_the_binary() {
    let out = run(&["help"]);
    assert!(out.status.success());
    let text = stdout(&out);
    for needle in ["sh", "push", "wifi", "list", "upload", "download", "mkdir"] {
        assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
    }

    let out = run(&["version"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn missing_command_is_a_usage_error() {
    let out = run(&[]);
    assert!(!out.status.success());
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("missing command"));
}
