//! File operations behind `rmppp books`: copy one row to the other side and
//! delete a file on one side.

use super::model::{rmdoc_index, Direction, Kind, Library, Node, Side};
use crate::cli::Format;
use crate::sh;
use crate::web::http::is_guid;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How long the books view waits for the web PDF export before falling back
/// to the stored original.  Large exports either fail or stall the terminal.
const EXPORT_TIMEOUT: u64 = 120;
/// The rmdoc fallback only zips existing files, so it needs less time.
const RMDOC_TIMEOUT: u64 = 300;

/// Copy one file from its current side to the other.  Folders are navigation
/// only and are never copied recursively.
pub fn copy(library: &mut Library, node: &Node, direction: Direction) -> Result<String, String> {
    if node.dir {
        return Err("folders are only for navigation; open one and copy a file".to_owned());
    }
    match direction {
        Direction::ToLocal => copy_to_local(library, node),
        Direction::ToDevice => copy_to_device(library, node),
    }
}

fn copy_to_local(library: &mut Library, node: &Node) -> Result<String, String> {
    let device = node
        .device
        .as_ref()
        .ok_or_else(|| format!("{} does not exist on the device", node.name()))?;
    let id = device
        .id
        .as_deref()
        .ok_or_else(|| format!("{} has no device ID", node.name()))?;

    let directory = library.local_path(&node.parent);
    fs::create_dir_all(&directory)
        .map_err(|err| format!("cannot create {}: {err}", directory.display()))?;
    let destination = destination_path(node, &directory);
    let host = crate::cli::ssh_host_from(&library.host);

    // Check the ink again instead of trusting a cached row: the document may
    // have been annotated since the folder was expanded.
    let annotated = match has_annotations(&host, id) {
        Some(value) => value,
        None => device.annotated,
    };

    if annotated {
        match copy_bundle(library, id, node, &destination) {
            Ok(message) => return Ok(message),
            Err(bundle_err) => {
                // The bundle path is best-effort: an rmdoc that cannot be
                // fetched or unpacked should not block a flattened export.
                return match library.client().download_timeout(
                    id,
                    Format::Pdf,
                    &destination,
                    EXPORT_TIMEOUT,
                ) {
                    Ok(bytes) => Ok(format!(
                        "copied {} ({} bytes) as a flattened PDF; the annotation bundle failed: {bundle_err}",
                        device.label(),
                        bytes
                    )),
                    Err(export_err) => Err(format!("{bundle_err}; flattened export also failed: {export_err}")),
                };
            }
        }
    }

    match library
        .client()
        .download_timeout(id, Format::Pdf, &destination, EXPORT_TIMEOUT)
    {
        Ok(bytes) => Ok(format!(
            "downloaded {} ({} bytes) -> {}",
            device.label(),
            bytes,
            destination.display()
        )),
        Err(export_err) => {
            if !is_guid(id) {
                return Err(export_err);
            }
            // No annotations: the stored PDF is exactly the original import,
            // so rsync is a lossless and much faster fallback for big files.
            let remote = format!("{}/{id}.pdf", crate::mkdir::LIBRARY);
            sh::pull_file(&host, &remote, &destination)
                .map_err(|err| format!("{export_err}; rsync fallback failed: {err}"))?;
            Ok(format!(
                "export failed ({export_err}); copied the stored PDF (no annotations) -> {}",
                destination.display()
            ))
        }
    }
}

/// Annotated document: save the rmdoc bundle, the original PDF inside it, and
/// an automatically converted annotated PDF next to them.
fn copy_bundle(
    library: &Library,
    id: &str,
    node: &Node,
    destination: &Path,
) -> Result<String, String> {
    let rmdoc = destination.with_extension("rmdoc");
    let bytes = library
        .client()
        .download_timeout(id, Format::Rmdoc, &rmdoc, RMDOC_TIMEOUT)?;
    let index = rmdoc_index(&rmdoc)
        .ok_or_else(|| format!("{} is not a readable rmdoc", rmdoc.display()))?;

    let mut notes = vec![format!(
        "saved {} ({} bytes, {} ink files)",
        rmdoc.display(),
        bytes,
        if index.annotated { "with" } else { "no" }
    )];

    match index.pdf_entry.as_deref() {
        Some(entry) => match extract_rmdoc_pdf(&rmdoc, entry, destination) {
            Ok(size) => notes.push(format!(
                "original PDF -> {} ({} bytes)",
                destination.display(),
                size
            )),
            Err(err) => notes.push(format!("original PDF not extracted: {err}")),
        },
        None => notes.push("the rmdoc contains no PDF".to_owned()),
    }

    let annotated = destination.with_extension("annotated.pdf");
    match convert_rmdoc(&rmdoc, &annotated) {
        Ok(Some(method)) => notes.push(format!(
            "annotated PDF -> {} ({method})",
            annotated.display()
        )),
        Ok(None) => {
            notes.push("no rmdoc→PDF converter (install rmdocs, remarquee or rmconvert)".to_owned())
        }
        Err(err) => notes.push(format!("annotated PDF not generated: {err}")),
    }

    Ok(format!("{}: {}", node.name(), notes.join("; ")))
}

/// Pull the `<uuid>.pdf` entry out of the bundle.  `unzip -p` writes it to a
/// partial file so a failure never leaves a half PDF under the final name.
fn extract_rmdoc_pdf(rmdoc: &Path, entry: &str, output: &Path) -> Result<u64, String> {
    let name = output
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "book.pdf".to_owned());
    let part = output.with_file_name(format!(".{name}.extract-{}", std::process::id()));
    let file = fs::File::create(&part)
        .map_err(|err| format!("cannot create {}: {err}", part.display()))?;
    let status = Command::new("unzip")
        .arg("-p")
        .arg(rmdoc)
        .arg(entry)
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::null())
        .status()
        .map_err(|err| format!("run unzip: {err} (is unzip on PATH?)"))?;
    if !status.success() {
        let _ = fs::remove_file(&part);
        return Err(format!("unzip exited with {:?}", status.code()));
    }
    let size = fs::metadata(&part)
        .map(|meta| meta.len())
        .map_err(|err| format!("cannot inspect {}: {err}", part.display()))?;
    if size == 0 {
        let _ = fs::remove_file(&part);
        return Err("the PDF entry is empty".to_owned());
    }
    fs::rename(&part, output).map_err(|err| format!("cannot move the PDF into place: {err}"))?;
    Ok(size)
}

/// One converter choice.  `rmdocs` came out best on the Paper Pro (it also
/// handles EPUB-backed documents), so it is tried first, directly or through
/// `uv`; `remarquee` and `rmconvert` follow as fallbacks.
enum Converter {
    Rmdocs(PathBuf),
    Uv(PathBuf),
    Remarquee(PathBuf),
    Rmconvert(PathBuf),
}

fn converters() -> Vec<Converter> {
    let mut found = Vec::new();
    if let Some(path) = on_path("rmdocs") {
        found.push(Converter::Rmdocs(path));
    }
    if let Some(path) = on_path("uv") {
        found.push(Converter::Uv(path));
    }
    if let Some(path) = on_path("remarquee") {
        found.push(Converter::Remarquee(path));
    }
    if let Some(path) = on_path("rmconvert") {
        found.push(Converter::Rmconvert(path));
    } else if let Some(path) = on_path("rmconvert.sh") {
        found.push(Converter::Rmconvert(path));
    }
    found
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Returns `None` when no converter is installed; `Some(method)` when a PDF
/// was written.  Converters are tried in order and a failing one is skipped.
/// Conversion happens out-of-process because the rM page format is a whole
/// ecosystem of its own.
fn convert_rmdoc(rmdoc: &Path, output: &Path) -> Result<Option<String>, String> {
    let candidates = converters();
    if candidates.is_empty() {
        return Ok(None);
    }
    let stem = output
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "book".to_owned());
    let mut errors = Vec::new();
    for (index, converter) in candidates.iter().enumerate() {
        let temp = output.with_file_name(format!(".{stem}.convert-{}-{index}", std::process::id()));
        match try_converter(converter, rmdoc, &temp, output) {
            Ok(method) => return Ok(Some(method)),
            Err(err) => {
                let _ = fs::remove_dir_all(&temp);
                errors.push(err);
            }
        }
    }
    Err(errors.join("; "))
}

fn try_converter(
    converter: &Converter,
    rmdoc: &Path,
    temp: &Path,
    output: &Path,
) -> Result<String, String> {
    let _ = fs::remove_dir_all(temp);
    fs::create_dir_all(temp).map_err(|err| format!("cannot create {}: {err}", temp.display()))?;
    let (method, produced) = match converter {
        Converter::Remarquee(exe) => {
            let target = temp.join("out.pdf");
            let first = run_converter(
                Command::new(exe)
                    .arg("rmdoc")
                    .arg("render-v6")
                    .arg(rmdoc)
                    .arg("--out")
                    .arg(&target),
            );
            if let Err(first_err) = first {
                if let Err(second_err) = run_converter(
                    Command::new(exe)
                        .arg("rmdoc")
                        .arg("render-legacy")
                        .arg(rmdoc)
                        .arg("--out")
                        .arg(&target),
                ) {
                    return Err(format!("remarquee: {first_err}; legacy: {second_err}"));
                }
            }
            ("remarquee", target)
        }
        Converter::Rmdocs(exe) => {
            let mut command = Command::new(exe);
            command.arg(rmdoc).arg(temp);
            run_converter(apply_cairo_env(&mut command)).map_err(|err| format!("rmdocs: {err}"))?;
            (
                "rmdocs",
                pick_pdf(temp).map_err(|err| format!("rmdocs: {err}"))?,
            )
        }
        Converter::Rmconvert(exe) => {
            let target = temp.join("out.pdf");
            let mut command = Command::new(exe);
            command.arg("-o").arg(&target).arg(rmdoc);
            run_converter(apply_cairo_env(&mut command))
                .map_err(|err| format!("rmconvert: {err}"))?;
            ("rmconvert", target)
        }
        Converter::Uv(exe) => {
            let mut command = Command::new(exe);
            command
                .arg("run")
                .arg("--with")
                .arg("rmdocs")
                .arg("rmdocs")
                .arg(rmdoc)
                .arg(temp);
            run_converter(apply_cairo_env(&mut command))
                .map_err(|err| format!("uv + rmdocs: {err}"))?;
            (
                "uv + rmdocs",
                pick_pdf(temp).map_err(|err| format!("uv + rmdocs: {err}"))?,
            )
        }
    };

    let size = fs::metadata(&produced).map(|meta| meta.len()).unwrap_or(0);
    if size == 0 {
        return Err(format!("{method} wrote an empty PDF"));
    }
    fs::rename(&produced, output)
        .map_err(|err| format!("{method}: cannot move the annotated PDF into place: {err}"))?;
    Ok(method.to_owned())
}

/// cairocffi looks for libcairo by its Linux name; Homebrew's
/// `/opt/homebrew/lib` provides `libcairo.2.dylib`.
fn apply_cairo_env(command: &mut Command) -> &mut Command {
    if cfg!(target_os = "macos") && Path::new("/opt/homebrew/lib").is_dir() {
        let existing = env::var("DYLD_FALLBACK_LIBRARY_PATH").unwrap_or_default();
        let value = if existing.is_empty() {
            "/opt/homebrew/lib".to_owned()
        } else {
            format!("/opt/homebrew/lib:{existing}")
        };
        command.env("DYLD_FALLBACK_LIBRARY_PATH", value);
    }
    command
}

fn run_converter(command: &mut Command) -> Result<(), String> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("cannot run the converter: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no error output");
    Err(format!(
        "exited with {:?}: {}",
        output.status.code(),
        detail.trim()
    ))
}

fn pick_pdf(dir: &Path) -> Result<PathBuf, String> {
    let entries =
        fs::read_dir(dir).map_err(|err| format!("cannot read {}: {err}", dir.display()))?;
    let mut pdfs: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    pdfs.sort();
    pdfs.into_iter()
        .next()
        .ok_or_else(|| format!("no PDF was produced in {}", dir.display()))
}

/// `Some(true)`/`Some(false)` when the device answered, `None` when it did
/// not: an unknown answer must take the rmdoc path, which never loses ink.
fn has_annotations(host: &str, id: &str) -> Option<bool> {
    let script = format!("ls {}/{id}/*.rm 2>/dev/null | wc -l", crate::mkdir::LIBRARY);
    sh::capture(host, &script)
        .ok()?
        .stdout
        .trim()
        .parse::<u64>()
        .ok()
        .map(|count| count > 0)
}

/// Where a device PDF lands locally: the paired PDF keeps its name; a paired
/// EPUB gets a PDF next to it (epub and PDF are different files).
fn destination_path(node: &Node, directory: &std::path::Path) -> PathBuf {
    match node.local.as_ref() {
        Some(local) if local.kind == Kind::Pdf => directory.join(&local.name),
        _ => directory.join(format!("{}.pdf", node.key)),
    }
}

fn copy_to_device(library: &mut Library, node: &Node) -> Result<String, String> {
    let local = node
        .local
        .as_ref()
        .ok_or_else(|| format!("{} does not exist locally", node.name()))?;
    if local.kind == Kind::Rmdoc {
        return Err(format!(
            "{} is a reMarkable bundle; the device accepts PDF/EPUB, not rmdoc",
            local.label()
        ));
    }
    let source = library.local_path(&node.parent).join(&local.name);
    let folder = library.ensure_device_folder(&node.parent)?;
    let uploaded = library.client().upload(&source, folder.as_deref())?;
    Ok(match uploaded.id {
        Some(id) => format!(
            "uploaded {} -> device {} (the PDF appears after conversion)",
            source.display(),
            id
        ),
        None => format!(
            "uploaded {} (not in the device listing yet; press r to refresh)",
            source.display()
        ),
    })
}

/// Delete one file on `side`.  Directories are refused: the view only offers
/// deletion for documents.
pub fn delete(library: &Library, node: &Node, side: Side) -> Result<String, String> {
    if node.dir {
        return Err("open the folder and delete a file instead".to_owned());
    }
    let item = node.item(side).ok_or_else(|| {
        format!(
            "{} does not exist on the {} side",
            node.name(),
            side.label()
        )
    })?;
    match side {
        Side::Local => {
            let path = library.local_path(&node.parent).join(&item.name);
            fs::remove_file(&path)
                .map_err(|err| format!("cannot delete {}: {err}", path.display()))?;
            Ok(format!("deleted {}", path.display()))
        }
        Side::Device => delete_device(library, item.id.as_deref(), &item.label()),
    }
}

fn delete_device(library: &Library, id: Option<&str>, name: &str) -> Result<String, String> {
    let id = id.ok_or_else(|| format!("{name} has no device ID"))?;
    if !is_guid(id) {
        return Err(format!("refusing to delete non-UUID device ID {id:?}"));
    }
    let host = crate::cli::ssh_host_from(&library.host);
    let remote = format!(
        "cd {} && rm -rf -- '{id}' '{id}'.* && systemctl restart xochitl && sleep 2 \
         && echo RMPPP_DELETE_OK",
        crate::mkdir::LIBRARY
    );
    let result = sh::capture(&host, &remote)?;
    if result.code == 0 && result.stdout.contains("RMPPP_DELETE_OK") {
        Ok(format!("deleted {name} ({id}) from the device"))
    } else {
        let detail = if result.stderr.trim().is_empty() {
            result.stdout.trim()
        } else {
            result.stderr.trim()
        };
        Err(format!("device delete failed ({}): {detail}", result.code))
    }
}
