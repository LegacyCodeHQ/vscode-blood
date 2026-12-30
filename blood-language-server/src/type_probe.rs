use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const HOLE: &str = "blood_lsp_type_probe";

/// Ask Blood for the type of an expression in a private copy. The caller runs
/// this off the LSP thread because even a small project may need a cold check.
pub fn infer(executable: &OsStr, root: &Path, snapshot: crate::analysis::WorkspaceSnapshot) -> Option<HashMap<String, String>> {
    let temporary = crate::stage_workspace(root, snapshot.documents()).ok()?;
    let output = temporary.0.join("probe.json");
    let mut child = Command::new(executable)
        .arg("--db").arg(temporary.0.join("compiler-db"))
        .args(["--json", "--all-errors", "check", "--offline"])
        .env("BLOOD_TOOLCHAIN", "local")
        .current_dir(&temporary.0)
        .stdin(Stdio::null())
        .stdout(File::create(&output).ok()?)
        .stderr(Stdio::null())
        .spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break, // A typed hole is reported as a compiler error.
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut json = String::new();
    File::open(output).ok()?.take(1024 * 1024).read_to_string(&mut json).ok()?;
    let report: serde_json::Value = serde_json::from_str(&json).ok()?;
    let types = report.get("diagnostics")?.as_array()?.iter().filter_map(|diagnostic| {
        let line = diagnostic.as_str()?.lines().next()?.strip_prefix("[check] rejected typed_hole: $")?;
        let (name, hint) = line.split_once(" : ")?;
        if !name.starts_with(HOLE) {
            return None;
        }
        // With live bindings in scope, Blood puts the context and location on
        // later lines. In either form the type starts on the first line.
        let ty = if let Some((hint, _)) = hint.rsplit_once(" at ") {
            let (ty, symbol) = hint.rsplit_once(" (")?;
            if !symbol.ends_with(')') {
                return None;
            }
            ty
        } else {
            hint
        }.trim();
        (!ty.is_empty() && !ty.contains(['?', '`'])).then(|| (name.to_string(), ty.to_string()))
    }).collect();
    Some(types)
}
