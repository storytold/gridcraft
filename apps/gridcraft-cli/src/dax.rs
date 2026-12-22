//! `gridcraft-cli dax`: format, dump or bind DAX text.

use std::io::{Cursor, Read, Write};

use gridcraft_dax::model::DataModel;
use gridcraft_dax::{
    Binder, Evaluator, Expr, ModelMeasure, Query, TableValue, TokenKind, parse_expression, parse_query, pivot_cross, pivot_fields, print_expression,
    print_query, read_measures, tokenize, write_measures,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::{Args, USAGE};

/// Decompressed bytes a single zip entry may hold.
///
/// `read_measures` only rejects a container past [`gridcraft_dax::model_file::MAX_CONTAINER_BYTES`]
/// once it is already in memory, so the same bound is enforced while the entry is decompressed: a
/// zip bomb would otherwise allocate without limit first.
const MAX_ENTRY_BYTES: usize = gridcraft_dax::model_file::MAX_CONTAINER_BYTES;

/// Total decompressed bytes a rewritten package may hold.
///
/// The replacement package is built in memory, so per-entry limits alone are not enough: deflate
/// reaches roughly 1000:1, and many individually-legal entries could still allocate tens of
/// gigabytes. Two entries at the per-entry limit is the most any single workbook is expected to
/// need.
const MAX_PACKAGE_BYTES: usize = 2 * MAX_ENTRY_BYTES;

/// Largest raw input (`--file`, `--model`, `--write`, or stdin) a `dax` command buffers.
///
/// The rewrite accepts at most [`MAX_PACKAGE_BYTES`] of decompressed package content and the XLSX
/// reader caps a package at 1 GiB, so a larger raw input can never be processed. Refusing it from
/// metadata (and again from the bytes actually read) stops the CLI buffering an oversized file
/// before any package or model check runs.
const MAX_INPUT_BYTES: u64 = MAX_PACKAGE_BYTES as u64;

/// Runs the `dax` subcommand named by `args` (`format`, `parse`, `bind`, `eval`, `pivot`, `measures`).
pub fn main(args: &[String]) -> Result<(), String> {
    let action = args.first().map(String::as_str).ok_or_else(|| format!("missing dax action\n{USAGE}"))?;
    let rest = args.get(1..).unwrap_or_default();
    match action {
        "format" => format(rest),
        "parse" => parse(rest),
        "bind" => bind(rest),
        "eval" => eval(rest),
        "pivot" => pivot_cmd(rest),
        "measures" => measures(rest),
        other => Err(format!("unknown dax action `{other}`\n{USAGE}")),
    }
}

/// Prints the canonical text of a query or an expression.
fn format(args: &[String]) -> Result<(), String> {
    let text = read_input(args)?;
    match parse_any(&text)? {
        Parsed::Query(query) => outln!("{}", print_query(&query)),
        Parsed::Expression(expr) => outln!("{}", print_expression(&expr)),
    }
    Ok(())
}

/// Prints the syntax tree of a query or an expression.
fn parse(args: &[String]) -> Result<(), String> {
    let text = read_input(args)?;
    match parse_any(&text)? {
        Parsed::Query(query) => outln!("{query:#?}"),
        Parsed::Expression(expr) => outln!("{expr:#?}"),
    }
    Ok(())
}

/// Binds a formula or a model measure against a JSON data model.
fn bind(args: &[String]) -> Result<(), String> {
    let parsed = Args::parse(args, &["file", "model", "measure"], &[])?;
    let path = parsed.opt("model").ok_or("dax bind needs --model PATH")?;
    let json = read_text_bounded(path)?;
    let mut model: DataModel = serde_json::from_str(&json).map_err(|e| format!("invalid model JSON: {e}"))?;
    model.parse_formulas().map_err(|e| e.to_string())?;
    let binder = Binder::new(&model);

    if let Some(name) = parsed.opt("measure") {
        if !parsed.positional.is_empty() || parsed.opt("file").is_some() {
            return Err("give --measure or a formula, not both".into());
        }
        let bound = binder.bind_measure(name).map_err(|e| e.to_string())?;
        outln!("{bound:#?}");
        let dependencies: Vec<&str> = bound.dependencies.iter().map(String::as_str).collect();
        outln!("dependencies: {}", dependencies.join(", "));
        return Ok(());
    }

    let text = read_input_with(args, &["file", "model"], &[])?;
    let expr = parse_expression(&text).map_err(|e| e.to_string())?;
    let bound = binder.bind_expression(&expr).map_err(|e| e.to_string())?;
    outln!("{bound:#?}");
    Ok(())
}

/// Like [`read_input`], but leaves the `model`/`measure` options to the caller.
fn read_input_with(args: &[String], with_value: &[&str], switches: &[&str]) -> Result<String, String> {
    let parsed = Args::parse(args, with_value, switches)?;
    if let Some(path) = parsed.opt("file") {
        if !parsed.positional.is_empty() {
            return Err("give either TEXT or --file, not both".into());
        }
        return read_text_bounded(path);
    }
    if !parsed.positional.is_empty() {
        return Ok(parsed.positional.join(" "));
    }
    read_stdin_bounded()
}

/// Groups a model by row fields and evaluates a measure per group.
fn pivot_cmd(args: &[String]) -> Result<(), String> {
    let parsed = Args::parse(args, &["model", "measure", "rows", "columns"], &[])?;
    // `dax pivot` takes everything from options, so a positional is an argument the command would
    // silently drop: `--rows Sales[Region] Sales[Year]` would group by region alone.
    parsed.no_extra(0)?;
    let path = parsed.opt("model").ok_or("dax pivot needs --model PATH")?;
    let measure = parsed.opt("measure").ok_or("dax pivot needs --measure NAME")?;
    let rows = parsed.opt("rows").ok_or("dax pivot needs --rows 'Sales[Region]'")?;
    let json = read_text_bounded(path)?;
    let mut model: DataModel = serde_json::from_str(&json).map_err(|e| format!("invalid model JSON: {e}"))?;
    model.parse_formulas().map_err(|e| e.to_string())?;
    let fields = pivot_fields(&model, &split_fields(rows)).map_err(|e| e.to_string())?;
    let columns = parsed.opt("columns").map(|columns| pivot_fields(&model, &split_fields(columns)));
    let column_fields = match columns {
        Some(Ok(fields)) => fields,
        Some(Err(error)) => return Err(error.to_string()),
        None => Vec::new(),
    };
    let table = pivot_cross(&model, measure, &fields, &column_fields).map_err(|e| e.to_string())?;
    let columns: Vec<&str> = table.columns.iter().map(|column| column.name.as_str()).collect();
    let rows = table_rows_json(&table)?;
    outln!("{}", serde_json::json!({"columns": columns, "rows": rows}));
    Ok(())
}

/// Splits a `--rows`/`--columns` list on the commas that separate fields.
///
/// A comma inside a quoted table name or a bracketed column name belongs to the reference
/// (`'Sales, EU'[Region]`, `Sales[Last, First]`), and DAX escapes those delimiters by doubling them:
/// `]]` stays inside a column name and `''` inside a table name.
fn split_fields(list: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let Ok(tokens) = tokenize(list) else {
        push_field(&mut fields, list);
        return fields;
    };
    let mut start = 0usize;
    for token in tokens {
        if token.kind == TokenKind::Comma {
            push_field(&mut fields, &list[start..token.span.start]);
            start = token.span.end;
        }
    }
    push_field(&mut fields, &list[start..]);
    fields
}

/// Adds one trimmed field, dropping the empty segments a trailing or doubled comma would produce.
fn push_field(fields: &mut Vec<String>, field: &str) {
    let field = field.trim();
    if !field.is_empty() {
        fields.push(field.to_string());
    }
}

/// Evaluates a formula or measure against a JSON data model.
fn eval(args: &[String]) -> Result<(), String> {
    let parsed = Args::parse(args, &["file", "model", "measure"], &["table"])?;
    let path = parsed.opt("model").ok_or("dax eval needs --model PATH")?;
    let json = read_text_bounded(path)?;
    let mut model: DataModel = serde_json::from_str(&json).map_err(|e| format!("invalid model JSON: {e}"))?;
    model.parse_formulas().map_err(|e| e.to_string())?;
    let evaluator = Evaluator::new(&model).map_err(|e| e.to_string())?;

    if let Some(name) = parsed.opt("measure") {
        // A measure result is a scalar: a formula or a table request alongside it would be silently
        // ignored, so the same conflicts `dax bind` rejects are rejected here.
        if parsed.opt("file").is_some() || !parsed.positional.is_empty() {
            return Err("dax eval takes either --measure or a formula, not both".into());
        }
        if parsed.has("table") {
            return Err("dax eval --measure returns a scalar; drop --table".into());
        }
        let value = evaluator.evaluate_measure(name, Default::default()).map_err(|e| e.to_string())?;
        outln!("{}", scalar_json(&value)?);
        return Ok(());
    }

    let text = read_input_with(args, &["file", "model"], &["table"])?;
    let expr = parse_expression(&text).map_err(|e| e.to_string())?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|e| e.to_string())?;
    if parsed.has("table") {
        let table = evaluator.evaluate_table(&bound).map_err(|e| e.to_string())?;
        let columns: Vec<&str> = table.columns.iter().map(|column| column.name.as_str()).collect();
        let rows = table_rows_json(&table)?;
        outln!("{}", serde_json::json!({"columns": columns, "rows": rows}));
    } else {
        let value = evaluator.evaluate(&bound).map_err(|e| e.to_string())?;
        outln!("{}", scalar_json(&value)?);
    }
    Ok(())
}

/// Reads or rewrites Power Pivot measures in `xl/model/item.data` inside an `.xlsx` package.
fn measures(args: &[String]) -> Result<(), String> {
    let parsed = Args::parse(args, &["file", "write", "out"], &["cleanup-retained"])?;
    // Every input is an option, so a positional would be silently ignored.
    parsed.no_extra(0)?;
    let cleanup_retained = parsed.has("cleanup-retained");
    // Without `--write` the command only prints the current measures, so `--out` would be silently
    // ignored except when it names the directory whose retained backups are explicitly released.
    if parsed.opt("write").is_none() && parsed.opt("out").is_some() && !cleanup_retained {
        return Err("dax measures --out needs --write".into());
    }
    if cleanup_retained && parsed.opt("out").is_none() {
        return Err("dax measures --cleanup-retained needs --out PATH".into());
    }
    if cleanup_retained && parsed.opt("write").is_none() {
        let out = parsed.opt("out").ok_or("dax measures --cleanup-retained needs --out PATH")?;
        cleanup_retained_directory(out)?;
        return Ok(());
    }
    let path = parsed.opt("file").ok_or("dax measures needs --file PATH")?;
    // Decide before reading whether `--out` names the same directory entry as `--file` (including
    // aliases such as `book.xlsx` and `./book.xlsx`), so publication can require the source inode.
    let in_place = parsed.opt("out").is_some_and(|out| same_directory_entry(path, out));
    let (bytes, identity) = read_file_bounded_identity(path)?;
    // Bind to the part the workbook's `powerPivotData` relationship names, not a hard-coded
    // canonical entry: a package can hold `xl/model/item.data` while its declared model is another
    // retained part, and editing the canonical entry would leave the workbook's model unchanged.
    let declared = gridcraft_xlsx::data_model_parts(&bytes).map_err(|e| format!("can't read {path}: {e}"))?;
    let model_part = match declared.as_slice() {
        [] => return Err(format!("can't read {path}: the workbook declares no Data Model part")),
        [part] => part.as_str(),
        _ => return Err(format!("can't read {path}: the workbook declares more than one Data Model part: {}", declared.join(", "))),
    };
    let entry_name = zip_entry_name(&bytes, model_part).map_err(|e| format!("can't read {path}: {e}"))?;
    let item_data = read_zip_entry(&bytes, &entry_name)?;
    let current = read_measures(&item_data).map_err(|e| e.to_string())?;

    let Some(write_path) = parsed.opt("write") else {
        outln!("{}", serde_json::to_string_pretty(&current).map_err(|e| e.to_string())?);
        return Ok(());
    };
    let out = parsed.opt("out").ok_or("dax measures --write needs --out PATH")?;
    let json = read_text_bounded(write_path)?;
    let measures: Vec<ModelMeasure> = serde_json::from_str(&json).map_err(|e| format!("invalid measures JSON: {e}"))?;
    let updated = write_measures(&item_data, &measures).map_err(|e| e.to_string())?;
    let package = replace_zip_entry(&bytes, &entry_name, &updated)?;
    // Relative external-link targets name files relative to the workbook's folder. Saving the
    // package to another folder without rebasing would silently point them at a different file,
    // so refuse until the caller keeps the output beside the source workbook.
    if output_directory_differs(path, out) && package_has_relative_external_links(&package)? {
        return Err(format!(
            "can't write {out}: the workbook contains relative external links, which would name different files in another folder; save the output beside {path}"
        ));
    }
    // Refuse to publish a package the workbook reader would open without its Data Model: the
    // output may grow the model past the reader's kept-part/keep-budget limits and push other
    // preserved content over them. Check the exact output bytes before replacing any copy.
    gridcraft_xlsx::check_rewrite_preservation(&bytes, &package).map_err(|e| format!("can't publish the rewritten workbook: {e}"))?;
    write_atomically_bound(out, &package, in_place.then_some(identity))?;
    if cleanup_retained {
        cleanup_retained_directory(out)?;
    }
    outln!("{}", serde_json::to_string_pretty(&measures).map_err(|e| e.to_string())?);
    Ok(())
}

/// The access policy of an existing output file that an in-place rewrite must preserve.
#[cfg(unix)]
struct ExistingAccess {
    #[cfg(target_os = "linux")]
    dev: u64,
    #[cfg(target_os = "linux")]
    ino: u64,
    uid: u32,
    gid: u32,
    mode: u32,
    acl: Option<Vec<u8>>,
}

/// Opens the destination without following symlinks, so a replacement planted in the output
/// directory cannot supply the access policy copied onto the published file.
#[cfg(all(target_os = "linux", test))]
fn open_destination_nofollow(target: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;
    // Linux O_NOFOLLOW: an open of a symlink fails with ELOOP instead of resolving its target.
    // O_NONBLOCK makes a FIFO open return at once so its type can be refused without waiting for
    // a writer.
    const O_NOFOLLOW: i32 = 0o400000;
    const O_NONBLOCK: i32 = 0o4000;
    match std::fs::OpenOptions::new().read(true).custom_flags(O_NOFOLLOW | O_NONBLOCK).open(target) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) if error.raw_os_error() == Some(40) => {
            Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the output path is not a regular file; refusing in-place publication"))
        }
        Err(error) => Err(error),
    }
}

/// Refuses publication when the destination's access policy changed since it was sampled.
///
/// The check runs immediately before the rename, but Linux `rename(2)` cannot test mode or ACL:
/// a policy change made by a concurrent writer between this check and the rename is still
/// overwritten. Closing that window would require coordinating with every writer of the
/// destination's policy.
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn verify_destination_policy(target: &std::path::Path, existing: Option<&ExistingAccess>) -> std::io::Result<()> {
    let now = existing_access(target)?;
    same_destination_policy(existing, now.as_ref())
}

/// Compares a sampled destination policy with the current one.
#[cfg(unix)]
fn same_destination_policy(existing: Option<&ExistingAccess>, now: Option<&ExistingAccess>) -> std::io::Result<()> {
    let same = match (existing, now) {
        (None, None) => true,
        (Some(before), Some(after)) => before.uid == after.uid && before.gid == after.gid && before.mode == after.mode && before.acl == after.acl,
        _ => false,
    };
    if !same {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the destination's access policy changed during publication; refusing in-place publication",
        ));
    }
    Ok(())
}

/// Linux final check through the pinned parent descriptor: verifies the destination's policy and,
/// for an in-place rewrite, that it is still the source inode immediately before `renameat`. A
/// concurrent policy or identity change between this check and the rename is still overwritten;
/// closing that window would require coordinating with every writer of the destination.
#[cfg(target_os = "linux")]
fn verify_destination_policy_at(
    parent: &std::os::fd::OwnedFd,
    file_name: &std::ffi::OsStr,
    existing: Option<&ExistingAccess>,
    expected_identity: Option<FileIdentity>,
) -> std::io::Result<()> {
    let now = existing_access_at(parent, file_name)?;
    if let Some(expected) = expected_identity {
        let same_identity = now.as_ref().is_some_and(|actual| actual.dev == expected.dev && actual.ino == expected.ino);
        if !same_identity {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the destination was replaced during publication; refusing in-place publication",
            ));
        }
    }
    same_destination_policy(existing, now.as_ref())
}

/// Reads the existing destination's owner, group, mode and (on Linux) POSIX access ACL from one
/// descriptor, or `None` when the destination does not exist. A non-regular destination
/// (including a symlink) is refused: replacing it would not preserve the file it named.
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn existing_access(target: &std::path::Path) -> std::io::Result<Option<ExistingAccess>> {
    #[cfg(target_os = "linux")]
    {
        let Some(file) = open_destination_nofollow(target)? else { return Ok(None) };
        existing_access_from_file(file).map(Some)
    }
    #[cfg(not(target_os = "linux"))]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = match std::fs::symlink_metadata(target) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !metadata.file_type().is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the output path is not a regular file; refusing in-place publication",
            ));
        }
        Ok(Some(ExistingAccess { uid: metadata.uid(), gid: metadata.gid(), mode: metadata.mode() & 0o7777, acl: None }))
    }
}

/// Reads the destination policy from an already-open descriptor opened without following
/// symlinks.
#[cfg(target_os = "linux")]
fn existing_access_from_file(file: std::fs::File) -> std::io::Result<ExistingAccess> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the output path is not a regular file; refusing in-place publication"));
    }
    let acl = read_destination_acl(&file)?;
    Ok(ExistingAccess { dev: metadata.dev(), ino: metadata.ino(), uid: metadata.uid(), gid: metadata.gid(), mode: metadata.mode() & 0o7777, acl })
}

/// Reads the destination's Linux POSIX access ACL, treating a filesystem without xattr/ACL support
/// (`EOPNOTSUPP`, 95) as having no ACL to preserve.
#[cfg(target_os = "linux")]
fn read_destination_acl(file: &std::fs::File) -> std::io::Result<Option<Vec<u8>>> {
    use xattr::FileExt;
    match file.get_xattr("system.posix_acl_access") {
        Ok(acl) => Ok(acl),
        Err(error) if error.raw_os_error() == Some(95) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Opens the destination relative to the pinned parent without following symlinks or blocking on
/// a FIFO, so a replaced parent pathname cannot substitute a decoy policy.
#[cfg(target_os = "linux")]
fn existing_access_at(parent: &std::os::fd::OwnedFd, file_name: &std::ffi::OsStr) -> std::io::Result<Option<ExistingAccess>> {
    use rustix::fs::{Mode, OFlags, openat};
    let fd = match openat(parent, file_name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()) {
        Ok(fd) => fd,
        Err(error) if error == rustix::io::Errno::NOENT => return Ok(None),
        Err(error) if error == rustix::io::Errno::LOOP || error == rustix::io::Errno::NXIO => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the output path is not a regular file; refusing in-place publication",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    existing_access_from_file(std::fs::File::from(fd)).map(Some)
}

/// Gives the temporary file the existing destination's owner, group, mode and access ACL, or
/// refuses before publication when any of them cannot be preserved. The temporary file is still
/// owner-only until the caller verifies it is the same inode it created.
#[cfg(target_os = "linux")]
fn apply_existing_access(file: &std::fs::File, existing: Option<&ExistingAccess>) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Some(existing) = existing else { return Ok(()) };
    let before = file.metadata()?;
    if before.uid() != existing.uid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "cannot preserve the destination's owner; refusing in-place publication",
        ));
    }
    if before.gid() != existing.gid {
        let _ = std::os::unix::fs::fchown(file, None, Some(existing.gid));
    }
    let after = file.metadata()?;
    if after.uid() != existing.uid || after.gid() != existing.gid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "cannot preserve the destination's group; refusing in-place publication",
        ));
    }
    // Apply or clear the access ACL before widening the mode: on Linux the mode's group bits are
    // the ACL mask, so an inherited entry must not become effective while the mode is set first.
    #[cfg(target_os = "linux")]
    {
        use xattr::FileExt;
        if read_destination_acl(file)? != existing.acl {
            match &existing.acl {
                Some(acl) => file.set_xattr("system.posix_acl_access", acl)?,
                None => {
                    if let Err(error) = file.remove_xattr("system.posix_acl_access")
                        && error.raw_os_error() != Some(61)
                    {
                        return Err(error);
                    }
                }
            }
            if read_destination_acl(file)? != existing.acl {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "cannot preserve the destination's access ACL; refusing in-place publication",
                ));
            }
        }
    }
    file.set_permissions(std::fs::Permissions::from_mode(existing.mode))?;
    #[cfg(target_os = "linux")]
    {
        if read_destination_acl(file)? != existing.acl {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cannot preserve the destination's access ACL; refusing in-place publication",
            ));
        }
    }
    if file.metadata()?.mode() & 0o7777 != existing.mode {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cannot preserve the destination's access mode; refusing in-place publication",
        ));
    }
    Ok(())
}

/// Opens the output directory as a pinned descriptor. `O_PATH` permits `*at` creation, rename and
/// cleanup without requiring read permission on a write-only (`0300`) output directory.
#[cfg(target_os = "linux")]
fn open_output_parent(directory: &std::path::Path) -> std::io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, open};
    Ok(open(directory, OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn open_output_parent(directory: &std::path::Path) -> std::io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::from_bits_truncate((libc::O_SEARCH | libc::O_DIRECTORY | libc::O_CLOEXEC) as u32);
    Ok(open(directory, flags, Mode::empty())?)
}

/// Creates and opens a private 0700 staging directory inside the pinned parent, returning
/// `(staging, staging_name)`. The descriptor stays pinned to the directory it names, so a
/// concurrent rename or symlink swap cannot redirect file creation, verification, publication or
/// cleanup.
#[cfg(unix)]
fn create_private_staging(parent: &std::os::fd::OwnedFd) -> std::io::Result<(std::os::fd::OwnedFd, String)> {
    use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, openat};
    use rustix::process::getuid;
    for attempt in 0..32u64 {
        let name = format!(".gridcraft.{}.{}.{:x}.staging", std::process::id(), attempt, unpredictable_bits());
        match mkdirat(parent, &name, Mode::from_bits_truncate(0o700)) {
            Ok(()) => {
                let staging = match openat(parent, &name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()) {
                    Ok(staging) => staging,
                    Err(error) => {
                        let _ = rustix::fs::unlinkat(parent, &name, AtFlags::REMOVEDIR);
                        return Err(error.into());
                    }
                };
                let stat = rustix::fs::fstat(&staging)?;
                if stat.st_mode & 0o170777 != 0o040700 || stat.st_uid != getuid().as_raw() {
                    let _ = rustix::fs::unlinkat(parent, &name, AtFlags::REMOVEDIR);
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "the private staging directory was replaced before it could be used",
                    ));
                }
                return Ok((staging, name));
            }
            Err(error) if error == rustix::io::Errno::EXIST => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "could not create a private temporary directory"))
}

/// Removes the staging directory entry through the pinned parent descriptor when it still names
/// the pinned directory; a replaced or symlinked name is left untouched.
#[cfg(unix)]
fn remove_private_staging(parent: &std::os::fd::OwnedFd, name: &str, staging: &std::os::fd::OwnedFd) {
    use rustix::fs::{AtFlags, fstat, statat, unlinkat};
    let (Ok(opened), Ok(named)) = (fstat(staging), statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)) else { return };
    if named.st_dev == opened.st_dev && named.st_ino == opened.st_ino && named.st_mode & 0o170000 == 0o040000 {
        let _ = unlinkat(parent, name, AtFlags::REMOVEDIR);
    }
}

/// Removes the temporary workbook through the pinned staging descriptor, then removes the staging
/// directory when its name still resolves to it.
#[cfg(unix)]
fn discard_private_temporary(staging: &std::os::fd::OwnedFd, parent: &std::os::fd::OwnedFd, name: &str) {
    let _ = rustix::fs::unlinkat(staging, "out.tmp", rustix::fs::AtFlags::empty());
    remove_private_staging(parent, name, staging);
}

/// Whether two paths name the same directory entry, compared by parent-directory identity and file
/// name rather than spelling (so `book.xlsx` and `./book.xlsx` match). Checked before reading the
/// workbook so aliases still carry the source inode into publication.
fn same_directory_entry(input: &str, output: &str) -> bool {
    if input == output {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let entry = |path: &str| -> Option<((u64, u64), std::ffi::OsString)> {
            let path = std::path::Path::new(path);
            let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| std::path::Path::new("."));
            let name = path.file_name()?.to_os_string();
            let metadata = std::fs::metadata(parent).ok()?;
            Some(((metadata.dev(), metadata.ino()), name))
        };
        if let (Some(left), Some(right)) = (entry(input), entry(output))
            && left == right
        {
            return true;
        }
        match (std::fs::metadata(input), std::fs::metadata(output)) {
            (Ok(left), Ok(right)) => left.dev() == right.dev() && left.ino() == right.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (std::fs::canonicalize(input), std::fs::canonicalize(output)) {
            (Ok(left), Ok(right)) => left == right,
            (Err(_), _) => true,
            (Ok(_), Err(error)) => error.kind() != std::io::ErrorKind::NotFound,
        }
    }
}

/// Identity of the source workbook opened for an in-place rewrite.
#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct FileIdentity {
    dev: u64,
    ino: u64,
    /// Fingerprint of the source bytes read before staging; `None` when no source content was
    /// captured (callers that only verify identity).
    content: Option<u64>,
    /// Length of the captured source bytes; a changed length is a conflict and bounds the
    /// displaced-file verification read.
    len: Option<u64>,
}

fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

impl FileIdentity {
    #[cfg(unix)]
    fn of(metadata: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self { dev: metadata.dev(), ino: metadata.ino(), content: None, len: None }
    }

    #[cfg(not(unix))]
    fn of(_metadata: &std::fs::Metadata) -> Self {
        Self { dev: 0, ino: 0, content: None, len: None }
    }
}

/// Hashes at most `limit + 1` bytes of an already-open file without allocating a full buffer.
/// The returned count lets the caller reject a file that grew past its captured length.
#[cfg(target_os = "linux")]
fn content_hash_file(file: &mut std::fs::File, limit: u64) -> std::io::Result<(u64, u64)> {
    use std::io::Read;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut buffer = [0u8; 16 * 1024];
    let mut total = 0u64;
    let mut limited = (&*file).take(limit.saturating_add(1));
    loop {
        let read = limited.read(&mut buffer)?;
        if read == 0 {
            return Ok((hash, total));
        }
        total = total.saturating_add(read as u64);
        if total > limit {
            return Ok((hash, total));
        }
        for byte in &buffer[..read] {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// Writes `bytes` to a temporary file beside `path`, then renames it over `path`.
///
/// `--out` may name the workbook `--file` read, and an interrupted or full-disk write would then
/// leave no complete copy: the temporary file is flushed to disk before the rename, so the rename
/// never publishes bytes the filesystem has not stored.
#[cfg(all(target_os = "linux", test))]
fn write_atomically(path: &str, bytes: &[u8]) -> Result<(), String> {
    write_atomically_bound(path, bytes, None)
}

/// [`write_atomically`] that, when `expected` is given for an in-place rewrite, verifies the
/// destination entry is the same inode as the workbook read before staging and rechecks its
/// policy and identity immediately before `renameat`. A concurrent replacement between that final
/// check and the rename is still possible without coordination with other writers.
#[cfg(target_os = "linux")]
fn write_atomically_bound(path: &str, bytes: &[u8], expected: Option<FileIdentity>) -> Result<(), String> {
    use rustix::fs::{AtFlags, Mode, OFlags, openat, statat};
    use std::os::unix::fs::MetadataExt;
    let target = std::path::Path::new(path);
    let directory = target.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| std::path::Path::new("."));
    let file_name = target.file_name().ok_or_else(|| format!("can't write {path}: no file name"))?;
    let parent = open_output_parent(directory).map_err(|e| format!("can't write {path}: {e}"))?;
    let existing = existing_access_at(&parent, file_name).map_err(|e| format!("can't write {path}: {e}"))?;
    if let Some(expected) = expected {
        let same = existing.as_ref().is_some_and(|actual| actual.dev == expected.dev && actual.ino == expected.ino);
        if !same {
            return Err(format!("can't write {path}: the destination is no longer the workbook that was read"));
        }
    }
    let (staging, staging_name) = create_private_staging(&parent).map_err(|e| format!("can't write {path}: {e}"))?;
    let discard = || discard_private_temporary(&staging, &parent, &staging_name);
    let temp_fd = match openat(
        &staging,
        "out.tmp",
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    ) {
        Ok(file) => file,
        Err(error) => {
            discard();
            return Err(format!("can't write {path}: {error}"));
        }
    };
    let mut file = std::fs::File::from(temp_fd);
    let written = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = written {
        discard();
        return Err(format!("can't write {path}: {error}"));
    }
    let ours = file.metadata().map_err(|e| {
        discard();
        format!("can't write {path}: {e}")
    })?;
    let named = match statat(&staging, "out.tmp", AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) => {
            discard();
            return Err(format!("can't write {path}: {error}"));
        }
    };
    if named.st_mode & 0o170000 != 0o100000 || named.st_dev != ours.dev() || named.st_ino != ours.ino() {
        discard();
        return Err(format!("can't write {path}: the temporary file was replaced before it could be published"));
    }
    let expected_identity =
        expected.or_else(|| existing.as_ref().map(|sampled| FileIdentity { dev: sampled.dev, ino: sampled.ino, content: None, len: None }));
    if let Err(error) = verify_destination_policy_at(&parent, file_name, existing.as_ref(), expected_identity) {
        discard();
        return Err(format!("can't write {path}: {error}"));
    }
    let published = match expected_identity {
        Some(identity) => publish_existing_bound(&staging, &parent, file_name, identity, existing.as_ref(), &file),
        None => publish_fresh_bound(&staging, &parent, file_name)
            .map(|()| false)
            .map_err(|error| PublishRejection { message: error.to_string(), cleanup_staging: true }),
    };
    match published {
        Ok(displaced_retained) => {
            if displaced_retained {
                let _ = mark_retained_staging(&staging);
                let where_ = staging_recovery_location(&staging)
                    .map(|retained| retained.display().to_string())
                    .unwrap_or_else(|| "the private staging directory (pathname could not be verified)".into());
                eprintln!("gridcraft-cli: the displaced previous workbook was preserved at {where_}");
            } else {
                // `out.tmp` is gone after a rename or still links the published inode after
                // `linkat`; unlink it before the rmdir.
                discard();
            }
            Ok(())
        }
        Err(rejection) => {
            if rejection.cleanup_staging {
                discard();
            } else {
                let where_ = match staging_recovery_location(&staging) {
                    Some(retained) => format!("preserved at {}", retained.display()),
                    None => "preserved in the private staging directory (pathname could not be verified)".to_string(),
                };
                return Err(format!("can't write {path}: {} ({where_})", rejection.message));
            }
            Err(format!("can't write {path}: {}", rejection.message))
        }
    }
}

/// A refused publication and whether the private staging directory may be discarded. A failed
/// exchange restore leaves the displaced destination there for recovery, so it is not deleted.
#[cfg(target_os = "linux")]
#[derive(Debug)]
struct PublishRejection {
    message: String,
    cleanup_staging: bool,
}

#[cfg(target_os = "linux")]
fn mark_retained_staging(staging: &std::os::fd::OwnedFd) -> bool {
    use rustix::fs::{Mode, OFlags, openat};
    openat(staging, "retained", OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::from_bits_truncate(0o600))
        .is_ok()
}

/// Removes completed retained workbook backups only when the caller explicitly asks to
/// release them. Each directory is scanned through its pinned descriptor and removed through
/// the descriptor and parent name only when both still identify the validated directory.
#[cfg(target_os = "linux")]
fn cleanup_retained_staging(parent: &std::os::fd::OwnedFd) -> Result<usize, String> {
    use rustix::fs::{AtFlags, Mode, OFlags, fstat, openat, statat, unlinkat};
    use std::os::fd::AsRawFd;
    let root = format!("/proc/self/fd/{}", parent.as_raw_fd());
    let entries = std::fs::read_dir(root).map_err(|error| format!("can't enumerate retained backups: {error}"))?;
    let mut removed = 0usize;
    for entry in entries {
        let entry = entry.map_err(|error| format!("can't enumerate retained backups: {error}"))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if !(name.starts_with(".gridcraft.") && name.ends_with(".staging")) {
            continue;
        }
        let Ok(directory) = openat(parent, name.as_str(), OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        else {
            continue;
        };
        if statat(&directory, "retained", AtFlags::SYMLINK_NOFOLLOW).is_err() {
            continue;
        }
        let Ok(opened) = fstat(&directory) else { continue };
        let Ok(named) = statat(parent, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) else { continue };
        if named.st_dev != opened.st_dev || named.st_ino != opened.st_ino || named.st_mode & 0o170000 != 0o040000 {
            continue;
        }
        let _ = unlinkat(&directory, "out.tmp", AtFlags::empty());
        let _ = unlinkat(&directory, "retained", AtFlags::empty());
        remove_private_staging(parent, &name, &directory);
        if statat(parent, name.as_str(), AtFlags::SYMLINK_NOFOLLOW).is_err() {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(target_os = "linux")]
fn cleanup_retained_directory(path: &str) -> Result<(), String> {
    let target = std::path::Path::new(path);
    let directory = target.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| std::path::Path::new("."));
    let parent = open_output_parent(directory).map_err(|error| format!("can't clean retained backups for {path}: {error}"))?;
    cleanup_retained_staging(&parent).map_err(|error| format!("can't clean retained backups for {path}: {error}"))?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn cleanup_retained_directory(_path: &str) -> Result<(), String> {
    Ok(())
}

/// Resolves the retained entry through the open staging descriptor, so a moved parent path does
/// not make the diagnostic point at the old location.
#[cfg(target_os = "linux")]
fn staging_recovery_location(staging: &std::os::fd::OwnedFd) -> Option<std::path::PathBuf> {
    use std::os::fd::AsRawFd;
    let directory = std::fs::read_link(format!("/proc/self/fd/{}", staging.as_raw_fd())).ok()?;
    Some(directory.join("out.tmp"))
}

/// Publishes a fresh output without replacing a name another writer claimed. `RENAME_NOREPLACE`
/// is the fast path; filesystems such as NFS reject every nonzero rename flag, so fall back to a
/// descriptor-relative `linkat` (which also fails `EEXIST` when the destination is occupied).
#[cfg(target_os = "linux")]
fn publish_fresh_bound(staging: &std::os::fd::OwnedFd, parent: &std::os::fd::OwnedFd, file_name: &std::ffi::OsStr) -> rustix::io::Result<()> {
    use rustix::fs::{RenameFlags, renameat_with};
    use rustix::io::Errno;
    match renameat_with(staging, "out.tmp", parent, file_name, RenameFlags::NOREPLACE) {
        Err(Errno::NOSYS | Errno::INVAL | Errno::OPNOTSUPP) => link_fresh(staging, parent, file_name),
        other => other,
    }
}

#[cfg(target_os = "linux")]
fn link_fresh(staging: &std::os::fd::OwnedFd, parent: &std::os::fd::OwnedFd, file_name: &std::ffi::OsStr) -> rustix::io::Result<()> {
    use rustix::fs::{AtFlags, linkat};
    linkat(staging, "out.tmp", parent, file_name, AtFlags::empty())
}

/// Replaces an admitted existing destination only if the entry atomically exchanged out is still
/// that same inode. `renameat2(RENAME_EXCHANGE)` puts the staged file at the destination and the
/// displaced entry in staging; a mismatch is exchanged back before reporting the conflict, and
/// the staged file is retained for reconciliation. A writer can still replace the destination
/// between the identity check and the exchange (or while rollback runs), so the newest concurrent
/// save may be in staging while the destination holds an older one: manual reconciliation may be
/// required. Where `RENAME_EXCHANGE` is unsupported, the replacement is refused rather than
/// falling back to an unconditional rename.
#[cfg(target_os = "linux")]
fn publish_existing_bound(
    staging: &std::os::fd::OwnedFd,
    parent: &std::os::fd::OwnedFd,
    file_name: &std::ffi::OsStr,
    expected: FileIdentity,
    expected_access: Option<&ExistingAccess>,
    file: &std::fs::File,
) -> Result<bool, PublishRejection> {
    use rustix::fs::{AtFlags, Mode, OFlags, RenameFlags, openat, renameat_with, statat};
    use std::os::unix::fs::PermissionsExt;
    // Preflight the policy inside the private 0700 staging directory, then restore owner-only
    // mode before the exchange: known incompatibilities fail without changing the live path and
    // the replacement stays inaccessible until the post-exchange policy check succeeds.
    if let Some(access) = expected_access {
        let prepared = apply_existing_access(file, Some(access)).and_then(|()| file.sync_all());
        if let Err(error) = prepared {
            return Err(PublishRejection { message: format!("cannot preserve the destination's access policy: {error}"), cleanup_staging: true });
        }
    }
    // Keep the exchanged-in file unreadable even to its owner until the displaced destination
    // has passed identity, content and policy checks; the final access policy is applied only
    // after those checks succeed.
    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o000)) {
        return Err(PublishRejection { message: format!("cannot hide the staged workbook before publication: {error}"), cleanup_staging: true });
    }
    let ours = statat(staging, "out.tmp", AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|error| PublishRejection { message: error.to_string(), cleanup_staging: true })?;
    if let Err(error) = renameat_with(staging, "out.tmp", parent, file_name, RenameFlags::EXCHANGE) {
        return Err(PublishRejection { message: error.to_string(), cleanup_staging: true });
    }
    let displaced = match statat(staging, "out.tmp", AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) => {
            return Err(PublishRejection { message: format!("the destination was replaced during publication: {error}"), cleanup_staging: false });
        }
    };
    let identity_same = displaced.st_mode & 0o170000 == 0o100000 && displaced.st_dev == expected.dev && displaced.st_ino == expected.ino;
    let content_same = if !identity_same {
        false
    } else {
        match (expected.content, expected.len) {
            (None, _) => true,
            (Some(wanted), Some(len)) => {
                openat(staging, "out.tmp", OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())
                    .ok()
                    .map(|fd| {
                        let mut file = std::fs::File::from(fd);
                        let same_length = file.metadata().is_ok_and(|metadata| metadata.len() == len);
                        same_length && content_hash_file(&mut file, len).ok().is_some_and(|(actual, count)| count == len && actual == wanted)
                    })
                    .unwrap_or(false)
            }
            (Some(_), None) => false,
        }
    };
    // Re-check the destination policy after hashing the displaced file: the content scan can be
    // long, and a policy tightened during it must not be overwritten by the previously sampled
    // access mode when the published file is restored.
    let policy_same = if !identity_same {
        false
    } else {
        match expected_access {
            Some(before) => existing_access_at(staging, std::ffi::OsStr::new("out.tmp"))
                .ok()
                .flatten()
                .is_some_and(|after| same_destination_policy(Some(before), Some(&after)).is_ok()),
            None => true,
        }
    };
    if identity_same && policy_same && content_same {
        // Apply the sampled policy only after the exchange and its verification: until here the
        // published inode stays mode 0000, so a policy tightened during publication cannot expose
        // the new workbook under the old permissions.
        let applied = match expected_access {
            Some(access) => apply_existing_access(file, Some(access)),
            None => file.set_permissions(std::fs::Permissions::from_mode(0o600)),
        }
        .and_then(|()| file.sync_all());
        if let Err(error) = applied {
            let target_is_ours =
                statat(parent, file_name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|stat| stat.st_dev == ours.st_dev && stat.st_ino == ours.st_ino);
            let restored = target_is_ours && renameat_with(staging, "out.tmp", parent, file_name, RenameFlags::EXCHANGE).is_ok();
            if restored
                && statat(staging, "out.tmp", AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|stat| stat.st_dev == ours.st_dev && stat.st_ino == ours.st_ino)
            {
                let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
            }
            let consequence = if restored {
                "destination restored; the staged file may be a concurrent save, preserved for manual reconciliation"
            } else {
                "destination restoration failed and may require manual recovery"
            };
            return Err(PublishRejection {
                message: format!("cannot preserve the destination's access policy: {error}; {consequence}"),
                cleanup_staging: false,
            });
        }
        return Ok(true);
    }
    let conflict = if !identity_same {
        "the destination was replaced during publication"
    } else if !policy_same {
        "the destination's access policy changed during publication"
    } else {
        "the destination's contents changed during publication"
    };
    // Before restoring the displaced entry, confirm the destination is still our staged file. If a
    // concurrent writer already published C, leave C in place and retain the displaced entry for
    // reconciliation instead of exchanging over C.
    let target_is_ours =
        statat(parent, file_name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|stat| stat.st_dev == ours.st_dev && stat.st_ino == ours.st_ino);
    if !target_is_ours {
        return Err(PublishRejection {
            message: format!("{conflict}; concurrent saves were preserved, with the newest possibly in staging; reconcile manually"),
            cleanup_staging: false,
        });
    }
    match renameat_with(staging, "out.tmp", parent, file_name, RenameFlags::EXCHANGE) {
        Ok(()) => {
            let now_staged = statat(staging, "out.tmp", AtFlags::SYMLINK_NOFOLLOW);
            if now_staged.is_ok_and(|stat| stat.st_dev == ours.st_dev && stat.st_ino == ours.st_ino) {
                // A same-user writer can open the published inode and modify it in place before
                // rollback; even an inode match cannot prove our staged content is untouched, so
                // preserve the staged file for reconciliation instead of unlinking it.
                let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
                return Err(PublishRejection {
                    message: format!("{conflict}; the newest concurrent save may be in staging; reconcile manually"),
                    cleanup_staging: false,
                });
            }
            // A concurrent save C appeared while the exchange ran: C is now in staging and the
            // displaced entry is at the destination. Put C back only while the destination still
            // holds the displaced entry; otherwise a newer writer owns it and both are preserved.
            let target_is_displaced = statat(parent, file_name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| stat.st_dev == displaced.st_dev && stat.st_ino == displaced.st_ino);
            if target_is_displaced {
                let _ = renameat_with(staging, "out.tmp", parent, file_name, RenameFlags::EXCHANGE);
            }
            Err(PublishRejection {
                message: format!("{conflict}; concurrent saves were preserved, with the newest possibly in staging; reconcile manually"),
                cleanup_staging: false,
            })
        }
        Err(error) => Err(PublishRejection { message: format!("{conflict} and could not be restored: {error}"), cleanup_staging: false }),
    }
}

/// Writes `bytes` to a temporary file beside `path`, then renames it over `path`.
///
/// `--out` may name the workbook `--file` read, and an interrupted or full-disk write would then
/// leave no complete copy: the temporary file is flushed to disk before the rename, so the rename
/// never publishes bytes the filesystem has not stored.
#[cfg(all(not(target_os = "linux"), test))]
fn write_atomically(path: &str, bytes: &[u8]) -> Result<(), String> {
    write_atomically_bound(path, bytes, None)
}

#[cfg(not(target_os = "linux"))]
fn write_atomically_bound(path: &str, bytes: &[u8], expected: Option<FileIdentity>) -> Result<(), String> {
    let target = std::path::Path::new(path);
    let directory = target.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| std::path::Path::new("."));
    let file_name = target.file_name().ok_or_else(|| format!("can't write {path}: no file name"))?;
    #[cfg(not(unix))]
    let _ = file_name;
    if expected.is_some() {
        return Err(format!("can't write {path}: refusing in-place publication on this platform because the source identity cannot be verified"));
    }
    #[cfg(unix)]
    {
        use rustix::fs::{AtFlags, Mode, OFlags, fstat, openat, statat};
        let existing = existing_access(target).map_err(|e| format!("can't write {path}: {e}"))?;
        if existing.is_some() {
            return Err(format!(
                "can't write {path}: refusing in-place publication on this platform because the destination's access ACL cannot be preserved"
            ));
        }
        let parent = open_output_parent(directory).map_err(|e| format!("can't write {path}: {e}"))?;
        let (staging, staging_name) = create_private_staging(&parent).map_err(|e| format!("can't write {path}: {e}"))?;
        let discard = || discard_private_temporary(&staging, &parent, &staging_name);
        let temp_fd = match openat(
            &staging,
            "out.tmp",
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_bits_truncate(0o600),
        ) {
            Ok(file) => file,
            Err(error) => {
                discard();
                return Err(format!("can't write {path}: {error}"));
            }
        };
        let mut file = std::fs::File::from(temp_fd);
        let written = (|| -> std::io::Result<()> {
            file.write_all(bytes)?;
            file.sync_all()
        })();
        if let Err(error) = written {
            discard();
            return Err(format!("can't write {path}: {error}"));
        }
        let ours = fstat(&file).map_err(|error| {
            discard();
            format!("can't write {path}: {error}")
        })?;
        let named = match statat(&staging, "out.tmp", AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(error) => {
                discard();
                return Err(format!("can't write {path}: {error}"));
            }
        };
        if named.st_mode & 0o170000 != 0o100000 || named.st_dev != ours.st_dev || named.st_ino != ours.st_ino {
            discard();
            return Err(format!("can't write {path}: the temporary file was replaced before it could be published"));
        }
        if let Err(error) = verify_destination_policy(target, existing.as_ref()) {
            discard();
            return Err(format!("can't write {path}: {error}"));
        }
        if let Err(error) = rustix::fs::linkat(&staging, "out.tmp", &parent, file_name, AtFlags::empty()) {
            discard();
            return Err(format!("can't write {path}: {error}"));
        }
        discard();
        Ok(())
    }
    #[cfg(not(unix))]
    {
        if target.exists() {
            return Err(format!(
                "can't write {path}: refusing to replace an existing file on this platform because its access ACL cannot be preserved"
            ));
        }
        // The name is unpredictable and the file is created exclusively: the process id alone is
        // guessable, and `File::create` would truncate a link another user placed under that name
        // before the rename. The counter is process-local (each process draws a distinct sequence)
        // and the rest comes from OS-seeded hasher state, so another user cannot predict the name this
        // attempt takes. No clock is read: this code also builds for wasm, where clocks trap.
        static ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let (temporary, mut file) = loop {
            let attempt = ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = directory.join(format!(".gridcraft.{}.{}.{:x}.tmp", std::process::id(), attempt, unpredictable_bits()));
            match create_temporary(&candidate).map_err(|e| format!("can't write {path}: {e}"))? {
                Some(file) => break (candidate, file),
                // A taken name means someone else holds it: draw the next sequence value and retry
                // instead of truncating.
                None => continue,
            }
        };
        let written = (|| -> std::io::Result<()> {
            file.write_all(bytes)?;
            file.sync_all()
        })();
        written.map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            format!("can't write {path}: {e}")
        })?;
        // A user who can write to this directory could have replaced the temporary with a link after
        // it was created; publishing that name would rename their target over the workbook.
        ensure_still_ours(&temporary, &file).map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            format!("can't write {path}: {e}")
        })?;
        // Publish the fresh output with a platform no-replace move: unlike rename, it fails if another
        // writer claimed the destination after our admission check, without requiring hard links
        // (which FAT32/exFAT do not support on Windows).
        let temp_path = tempfile::TempPath::try_from_path(temporary.clone()).map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            format!("can't write {path}: {error}")
        })?;
        temp_path.persist_noclobber(target).map_err(|error| format!("can't write {path}: {}", error.error))
    }
}

/// Bits another user cannot predict, drawn from the OS-seeded hasher state.
fn unpredictable_bits() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

/// Fails when the name `temporary` no longer holds the file this process created, so a link
/// planted in its place is never renamed over the workbook.
#[cfg(all(unix, test))]
fn ensure_still_ours(temporary: &std::path::Path, file: &std::fs::File) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let ours = file.metadata()?;
    match std::fs::symlink_metadata(temporary) {
        Ok(path) if path.file_type().is_file() && path.dev() == ours.dev() && path.ino() == ours.ino() => Ok(()),
        _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the temporary file was replaced before it could be published")),
    }
}

#[cfg(not(unix))]
fn ensure_still_ours(_temporary: &std::path::Path, _file: &std::fs::File) -> std::io::Result<()> {
    Ok(())
}

/// Opens the temporary file `write_atomically` writes into.
///
/// `File::create` would give the temporary the umask-dependent default mode, and renaming it over
/// an existing `0600` workbook would then widen that workbook's permissions. Unix temporaries
/// therefore start at `0600` and only ever inherit the target's own permissions. Creation is
/// exclusive (`create_new`): `Ok(None)` means this attempt's unpredictable name is already taken,
/// so the caller retries with another one instead of truncating it.
#[cfg(all(unix, test))]
fn create_temporary(temporary: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;

    match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(temporary) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(error),
    }
}

/// Opens the temporary file `write_atomically` writes into, with the platform default mode.
/// Creation is exclusive like on Unix: a taken name retries instead of truncating.
#[cfg(not(unix))]
fn create_temporary(temporary: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    match std::fs::OpenOptions::new().write(true).create_new(true).open(temporary) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether two output names live in different folders (true when either parent cannot be resolved).
fn output_directory_differs(input: &str, output: &str) -> bool {
    fn parent(path: &str) -> Option<std::path::PathBuf> {
        let absolute = std::path::absolute(path).ok()?;
        Some(absolute.parent()?.to_path_buf())
    }
    let (Some(left), Some(right)) = (parent(input), parent(output)) else { return true };
    if left == right {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(left_meta), Ok(right_meta)) = (std::fs::metadata(&left), std::fs::metadata(&right)) {
            return !(left_meta.dev() == right_meta.dev() && left_meta.ino() == right_meta.ino());
        }
        let (Ok(left), Ok(right)) = (std::fs::canonicalize(&left), std::fs::canonicalize(&right)) else { return true };
        left != right
    }
    #[cfg(not(unix))]
    {
        let (Ok(left), Ok(right)) = (std::fs::canonicalize(&left), std::fs::canonicalize(&right)) else { return true };
        left != right
    }
}

/// Whether an external target is relative (not an absolute path or URI scheme).
fn relative_external_link_target(target: &str) -> bool {
    let target = target.trim();
    if target.is_empty() || target.starts_with('/') || target.starts_with('\\') {
        return false;
    }
    let bytes = target.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\') {
        return false;
    }
    !(target.starts_with("file:") || target.contains("://"))
}

/// Whether the package's relationship parts contain a relative external-link target.
fn package_has_relative_external_links(bytes: &[u8]) -> Result<bool, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("can't inspect relative links: {e}"))?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| format!("can't inspect relative links: {e}"))?;
        let name = entry.name().map_err(|e| format!("can't inspect relative links: {e}"))?.to_string();
        if !name.ends_with(".rels") {
            continue;
        }
        if entry.size() > MAX_ENTRY_BYTES as u64 {
            return Err(format!("{name} exceeds the supported size limit"));
        }
        let mut content = Vec::new();
        (&mut entry).take(MAX_ENTRY_BYTES as u64 + 1).read_to_end(&mut content).map_err(|e| format!("can't inspect {name}: {e}"))?;
        if content.len() > MAX_ENTRY_BYTES {
            return Err(format!("{name} exceeds the supported size limit"));
        }
        let text = String::from_utf8_lossy(&content);
        let mut reader = quick_xml::Reader::from_str(&text);
        loop {
            match reader.read_event().map_err(|e| format!("can't inspect {name}: {e}"))? {
                quick_xml::events::Event::Start(element) | quick_xml::events::Event::Empty(element) => {
                    if element.local_name().as_ref() != "Relationship" {
                        continue;
                    }
                    let mut ty = None;
                    let mut target = None;
                    let mut mode = None;
                    for attribute in element.attributes().flatten() {
                        let value =
                            attribute.normalized_value(quick_xml::XmlVersion::Explicit1_0).map(|value| value.into_owned()).unwrap_or_default();
                        match attribute.key.as_ref() {
                            "Type" => ty = Some(value),
                            "Target" => target = Some(value),
                            "TargetMode" => mode = Some(value),
                            _ => {}
                        }
                    }
                    if ty.as_deref().is_some_and(|value| value.ends_with("/externalLinkPath"))
                        && mode.as_deref().is_some_and(|value| value.eq_ignore_ascii_case("External"))
                        && target.as_deref().is_some_and(relative_external_link_target)
                    {
                        return Ok(true);
                    }
                }
                quick_xml::events::Event::Eof => break,
                _ => {}
            }
        }
    }
    Ok(false)
}

/// Opens an input path without blocking if it resolves to a FIFO or another special file, so the
/// type check below is made on the opened object rather than a racy pathname stat.
#[cfg(unix)]
fn open_input(path: &str) -> Result<std::fs::File, String> {
    use rustix::fs::{Mode, OFlags, open};
    let fd = open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())
        .map_err(|e| format!("can't read {path}: {}", std::io::Error::from(e)))?;
    Ok(std::fs::File::from(fd))
}

#[cfg(not(unix))]
fn open_input(path: &str) -> Result<std::fs::File, String> {
    std::fs::File::open(path).map_err(|e| format!("can't read {path}: {e}"))
}

/// Reads a regular file of at most [`MAX_INPUT_BYTES`] together with its inode identity: the opened
/// descriptor's metadata check refuses a non-regular file before any byte is read, and the
/// bounded read stops a growing file or a device that lies about its size.
fn read_file_bounded_identity(path: &str) -> Result<(Vec<u8>, FileIdentity), String> {
    let file = open_input(path)?;
    let metadata = file.metadata().map_err(|e| format!("can't read {path}: {e}"))?;
    if !metadata.file_type().is_file() {
        return Err(format!("can't read {path}: only a regular file can be read"));
    }
    if metadata.len() > MAX_INPUT_BYTES {
        return Err(format!("can't read {path}: the file is larger than the {MAX_INPUT_BYTES}-byte limit"));
    }
    let mut identity = FileIdentity::of(&metadata);
    let mut bytes = Vec::new();
    let mut limited = (&file).take(MAX_INPUT_BYTES + 1);
    limited.read_to_end(&mut bytes).map_err(|e| format!("can't read {path}: {e}"))?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(format!("can't read {path}: the file is larger than the {MAX_INPUT_BYTES}-byte limit"));
    }
    identity.content = Some(content_hash(&bytes));
    identity.len = Some(bytes.len() as u64);
    Ok((bytes, identity))
}

/// [`read_file_bounded_identity`] without the destination identity.
fn read_file_bounded(path: &str) -> Result<Vec<u8>, String> {
    read_file_bounded_identity(path).map(|(bytes, _)| bytes)
}

/// [`read_file_bounded`] decoded as UTF-8 text.
fn read_text_bounded(path: &str) -> Result<String, String> {
    String::from_utf8(read_file_bounded(path)?).map_err(|e| format!("can't read {path}: {e}"))
}

/// Reads stdin into text, refusing more than [`MAX_INPUT_BYTES`] instead of growing without bound.
fn read_stdin_bounded() -> Result<String, String> {
    let mut bytes = Vec::new();
    let mut limited = std::io::stdin().take(MAX_INPUT_BYTES + 1);
    limited.read_to_end(&mut bytes).map_err(|e| format!("can't read stdin: {e}"))?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(format!("stdin is larger than the {MAX_INPUT_BYTES}-byte limit"));
    }
    String::from_utf8(bytes).map_err(|e| format!("can't read stdin: {e}"))
}

/// Finds the archive entry holding the Data Model part `part` (OPC part names are
/// case-insensitive), returning the name as stored in the archive.
fn zip_entry_name(bytes: &[u8], part: &str) -> Result<String, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a zip package: {e}"))?;
    let mut found: Option<String> = None;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|e| format!("can't read zip entry: {e}"))?;
        let name = entry.name().map_err(|e| format!("can't read zip entry name: {e}"))?.to_string();
        if name.eq_ignore_ascii_case(part) {
            if found.is_some() {
                return Err(format!("the package has more than one entry for the Data Model part `{part}`"));
            }
            found = Some(name);
        }
    }
    found.ok_or_else(|| format!("the workbook's Data Model part `{part}` is missing from the package"))
}

/// Reads one zip entry, refusing to decompress past [`MAX_ENTRY_BYTES`].
fn read_zip_entry(bytes: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a zip package: {e}"))?;
    let mut entry = archive.by_name(name).map_err(|e| format!("missing {name}: {e}"))?;
    if entry.size() > MAX_ENTRY_BYTES as u64 {
        return Err(format!("{name} exceeds the supported size limit"));
    }
    let mut content = Vec::new();
    let mut bounded = (&mut entry).take(MAX_ENTRY_BYTES as u64 + 1);
    let read = bounded.read_to_end(&mut content).map_err(|e| format!("can't read {name}: {e}"))?;
    if read > MAX_ENTRY_BYTES {
        return Err(format!("{name} exceeds the supported size limit"));
    }
    Ok(content)
}

/// Rewrites one entry of the package, copying the other entries and charging every decompressed byte
/// against [`MAX_PACKAGE_BYTES`]. Fails when the entry is missing.
fn replace_zip_entry(bytes: &[u8], name: &str, content: &[u8]) -> Result<Vec<u8>, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a zip package: {e}"))?;
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut replaced = false;
    // Decompressed bytes written so far; the whole rewritten package is held in memory.
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| format!("can't read zip entry: {e}"))?;
        let entry_name = entry.name().map_err(|e| format!("can't read zip entry name: {e}"))?.to_string();
        if entry_name == name {
            charge_package(&mut total, content.len() as u64, name)?;
            writer.start_file(name, options).map_err(|e| format!("can't write {name}: {e}"))?;
            writer.write_all(content).map_err(|e| format!("can't write {name}: {e}"))?;
            replaced = true;
        } else if entry.is_dir() {
            writer.add_directory(entry_name, options).map_err(|e| format!("can't copy zip directory: {e}"))?;
        } else {
            if entry.size() > MAX_ENTRY_BYTES as u64 {
                return Err(format!("can't copy {entry_name}: exceeds the supported size limit"));
            }
            let remaining = (MAX_PACKAGE_BYTES as u64).saturating_sub(total);
            writer.start_file(&entry_name, options).map_err(|e| format!("can't copy {entry_name}: {e}"))?;
            let copied = copy_entry(&mut entry, &mut writer, &entry_name, remaining)?;
            charge_package(&mut total, copied, &entry_name)?;
        }
    }
    if !replaced {
        return Err(format!("missing {name}"));
    }
    let cursor = writer.finish().map_err(|e| format!("can't finish zip: {e}"))?;
    Ok(cursor.into_inner())
}

/// Charges `bytes` against the running decompressed total of the rewritten package.
fn charge_package(total: &mut u64, bytes: u64, name: &str) -> Result<(), String> {
    *total = total.saturating_add(bytes);
    if *total > MAX_PACKAGE_BYTES as u64 {
        return Err(format!("can't copy {name}: package exceeds the supported size limit of {MAX_PACKAGE_BYTES} bytes"));
    }
    Ok(())
}

/// Copies one archive entry into `writer` and returns the actual bytes copied.
///
/// `remaining` is the decompressed budget left for the whole package. Copying stops at the smaller
/// of [`MAX_ENTRY_BYTES`] and `remaining` so it cannot write past either bound: a zip bomb declares
/// a small compressed entry that expands without bound, and the declared size checked by the caller
/// can lie. Both limits are verified against the bytes actually copied, not the declared size.
fn copy_entry(entry: &mut impl Read, writer: &mut impl Write, name: &str, remaining: u64) -> Result<u64, String> {
    let per_entry = MAX_ENTRY_BYTES as u64;
    let allowance = per_entry.min(remaining);
    let copied = std::io::copy(&mut (&mut *entry).take(allowance), writer).map_err(|e| format!("can't copy {name}: {e}"))?;
    if copied == allowance {
        // Exactly at the bound: probe for one more byte without writing it, to tell "fits" from
        // "lies about its size".
        let mut probe = [0u8; 1];
        let extra = entry.read(&mut probe).map_err(|e| format!("can't copy {name}: {e}"))?;
        if extra > 0 {
            if allowance == per_entry {
                return Err(format!("can't copy {name}: exceeds the supported size limit"));
            }
            return Err(format!("can't copy {name}: package exceeds the supported size limit of {MAX_PACKAGE_BYTES} bytes"));
        }
    }
    Ok(copied)
}

/// Renders a scalar as the JSON value the CLI prints, mapping blank to `null`.
///
/// JSON has no infinity: `serde_json` would print a non-finite number as `null`, which is also how
/// a blank is printed, so an overflow or a division by zero would look like an empty result. Those
/// values are reported instead.
fn scalar_json(value: &gridcraft_dax::Scalar) -> Result<serde_json::Value, String> {
    if let gridcraft_dax::Scalar::Decimal(number) = value
        && !number.is_finite()
    {
        return Err(format!("result is not a finite number: {number}"));
    }
    match value {
        gridcraft_dax::Scalar::Blank => Ok(serde_json::Value::Null),
        other => serde_json::to_value(other).map_err(|error| format!("can't serialize result: {error}")),
    }
}

/// Renders a result table's cells as JSON, reporting the first cell [`scalar_json`] rejects.
fn table_rows_json(table: &TableValue) -> Result<Vec<Vec<serde_json::Value>>, String> {
    table.rows.iter().map(|row| row.iter().map(scalar_json).collect()).collect()
}

enum Parsed {
    Query(Query),
    Expression(Expr),
}

/// Reads `TEXT`, `--file PATH`, or stdin (in that order of preference). Multiple positionals
/// are joined with spaces, so an unquoted `dax format 1 + 2` works.
fn read_input(args: &[String]) -> Result<String, String> {
    let parsed = Args::parse(args, &["file"], &[])?;
    if let Some(path) = parsed.opt("file") {
        if !parsed.positional.is_empty() {
            return Err("give either TEXT or --file, not both".into());
        }
        return read_text_bounded(path);
    }
    if !parsed.positional.is_empty() {
        return Ok(parsed.positional.join(" "));
    }
    read_stdin_bounded()
}

/// Queries are tried first; a malformed `EVALUATE`/`DEFINE` reports its query error instead of
/// a misleading expression error.
fn parse_any(text: &str) -> Result<Parsed, String> {
    match parse_query(text) {
        Ok(query) => Ok(Parsed::Query(query)),
        Err(query_error) => {
            // A query-length error is returned before the keyword check: tokenizing the oversized
            // text there would collect a token per character before reporting the same limit.
            if text.len() > gridcraft_dax::MAX_QUERY_LEN {
                return Err(query_error.to_string());
            }
            if starts_with_query_keyword(text) {
                return Err(query_error.to_string());
            }
            parse_expression(text).map(Parsed::Expression).map_err(|e| e.to_string())
        }
    }
}

/// Whether `text` opens with `EVALUATE` or `DEFINE`, so a malformed query reports its query error.
fn starts_with_query_keyword(text: &str) -> bool {
    tokenize(text).is_ok_and(|tokens| match tokens.first().map(|token| &token.kind) {
        Some(TokenKind::Evaluate) => true,
        Some(TokenKind::Ident(word)) => word.eq_ignore_ascii_case("DEFINE"),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishing_a_long_valid_basename_fits_short_temporary_names() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-long-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let name = format!("{}.xlsx", "a".repeat(235));
        let path = directory.join(&name);
        write_atomically(path.to_str().ok_or("temporary path is not UTF-8")?, b"new")?;
        assert_eq!(std::fs::read(&path)?, b"new");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[test]
    fn oversized_text_reports_the_query_size_limit_without_tokenizing() {
        let text = "a".repeat(gridcraft_dax::MAX_QUERY_LEN + 1);
        let Err(error) = parse_any(&text) else { panic!("text past the query limit is refused") };
        assert!(error.contains("query is too long"), "{error}");
    }

    #[test]
    fn split_fields_ignores_commas_in_dax_comments() {
        assert_eq!(
            split_fields("Sales/* note, detail */[Region], 'Sales, EU'[Amount], Sales[Last, First]"),
            vec!["Sales/* note, detail */[Region]", "'Sales, EU'[Amount]", "Sales[Last, First]"]
        );
    }

    #[test]
    fn relative_external_links_refuse_a_different_output_folder() -> Result<(), Box<dyn std::error::Error>> {
        let archive = |rels: &str| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
            let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
            writer.start_file("xl/externalLinks/_rels/externalLink1.xml.rels", SimpleFileOptions::default())?;
            writer.write_all(rels.as_bytes())?;
            Ok(writer.finish()?.into_inner())
        };
        let relative = archive(
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLinkPath" Target="Book2.xlsx" TargetMode="External"/></Relationships>"#,
        )?;
        assert!(package_has_relative_external_links(&relative)?);
        let absolute = archive(
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLinkPath" Target="file:///C:/Book2.xlsx" TargetMode="External"/></Relationships>"#,
        )?;
        assert!(!package_has_relative_external_links(&absolute)?);
        assert!(relative_external_link_target("Book2.xlsx"));
        assert!(!relative_external_link_target("file:///C:/Book2.xlsx"));
        assert!(output_directory_differs("/tmp/source/book.xlsx", "/tmp/output/book.xlsx"));
        assert!(!output_directory_differs("/tmp/source/book.xlsx", "/tmp/source/out.xlsx"));
        Ok(())
    }

    #[test]
    fn zip_entry_is_replaced_without_dropping_other_entries() -> Result<(), Box<dyn std::error::Error>> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        writer.start_file("xl/model/item.data", options)?;
        writer.write_all(b"old")?;
        writer.start_file("xl/workbook.xml", options)?;
        writer.write_all(b"<workbook/>")?;
        let bytes = writer.finish()?.into_inner();

        let replaced = replace_zip_entry(&bytes, "xl/model/item.data", b"new")?;
        assert_eq!(read_zip_entry(&replaced, "xl/model/item.data")?, b"new");
        assert_eq!(read_zip_entry(&replaced, "xl/workbook.xml")?, b"<workbook/>");
        Ok(())
    }

    /// Builds a one-entry stored zip whose headers claim `declared` uncompressed bytes for `data`.
    fn zip_declaring_size(name: &str, data: &[u8], declared: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&20u16.to_le_bytes()); // version needed
        bytes.extend_from_slice(&0u16.to_le_bytes()); // flags
        bytes.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        bytes.extend_from_slice(&0u16.to_le_bytes()); // modification time
        bytes.extend_from_slice(&0u16.to_le_bytes()); // modification date
        bytes.extend_from_slice(&0u32.to_le_bytes()); // CRC-32
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes()); // compressed size
        bytes.extend_from_slice(&declared.to_le_bytes()); // uncompressed size
        bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes()); // extra length
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(data);
        let directory_at = bytes.len() as u32;

        let mut directory = Vec::new();
        directory.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        directory.extend_from_slice(&20u16.to_le_bytes()); // version made by
        directory.extend_from_slice(&20u16.to_le_bytes()); // version needed
        directory.extend_from_slice(&0u16.to_le_bytes()); // flags
        directory.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        directory.extend_from_slice(&0u16.to_le_bytes()); // modification time
        directory.extend_from_slice(&0u16.to_le_bytes()); // modification date
        directory.extend_from_slice(&0u32.to_le_bytes()); // CRC-32
        directory.extend_from_slice(&(data.len() as u32).to_le_bytes()); // compressed size
        directory.extend_from_slice(&declared.to_le_bytes()); // uncompressed size
        directory.extend_from_slice(&(name.len() as u16).to_le_bytes());
        directory.extend_from_slice(&0u16.to_le_bytes()); // extra length
        directory.extend_from_slice(&0u16.to_le_bytes()); // comment length
        directory.extend_from_slice(&0u16.to_le_bytes()); // disk number
        directory.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        directory.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        directory.extend_from_slice(&0u32.to_le_bytes()); // local header offset
        directory.extend_from_slice(name.as_bytes());
        let directory_size = directory.len() as u32;

        bytes.extend_from_slice(&directory);
        bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes()); // this disk
        bytes.extend_from_slice(&0u16.to_le_bytes()); // central directory disk
        bytes.extend_from_slice(&1u16.to_le_bytes()); // entries on this disk
        bytes.extend_from_slice(&1u16.to_le_bytes()); // entries in total
        bytes.extend_from_slice(&directory_size.to_le_bytes());
        bytes.extend_from_slice(&directory_at.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes()); // comment length
        bytes
    }

    #[test]
    fn an_entry_declaring_past_the_bound_is_rejected_before_it_is_read() {
        let declared = (MAX_ENTRY_BYTES + 1) as u32;
        let bomb = zip_declaring_size("xl/other.bin", b"tiny", declared);
        let error = read_zip_entry(&bomb, "xl/other.bin").unwrap_err();
        assert!(error.contains("exceeds the supported size limit"), "{error}");

        let error = replace_zip_entry(&bomb, "xl/model/item.data", b"x").unwrap_err();
        assert!(error.contains("exceeds the supported size limit"), "{error}");
    }

    #[test]
    fn a_stream_past_the_bound_is_rejected_rather_than_truncated() {
        let error = copy_entry(&mut std::io::repeat(0), &mut std::io::sink(), "bomb", MAX_PACKAGE_BYTES as u64).unwrap_err();
        assert!(error.contains("exceeds the supported size limit"), "{error}");
    }

    #[test]
    fn copy_entry_reports_the_bytes_it_copied() -> Result<(), Box<dyn std::error::Error>> {
        let copy = |data: &[u8], remaining: u64| {
            let mut source = Cursor::new(data.to_vec());
            copy_entry(&mut source, &mut std::io::sink(), "entry", remaining)
        };

        assert_eq!(copy(b"hello", MAX_PACKAGE_BYTES as u64)?, 5);
        // Exactly filling the remaining budget is allowed; the probe must not count as copied.
        assert_eq!(copy(b"12345678", 8)?, 8);
        assert_eq!(copy(b"", 0)?, 0);
        Ok(())
    }

    #[test]
    fn copying_past_the_remaining_package_budget_is_rejected() {
        let error = copy_entry(&mut std::io::repeat(0), &mut std::io::sink(), "bomb", 16).unwrap_err();
        assert!(error.contains("package exceeds the supported size limit"), "{error}");
        assert!(error.contains(&MAX_PACKAGE_BYTES.to_string()), "{error}");
    }

    #[test]
    fn the_package_budget_is_charged_across_entries() {
        let mut total = 0u64;
        assert_eq!(charge_package(&mut total, MAX_ENTRY_BYTES as u64, "a"), Ok(()));
        assert_eq!(charge_package(&mut total, MAX_ENTRY_BYTES as u64, "b"), Ok(()));
        assert_eq!(total, MAX_PACKAGE_BYTES as u64);

        let error = charge_package(&mut total, 1, "c").unwrap_err();
        assert!(error.contains("package exceeds the supported size limit"), "{error}");
        assert!(error.contains(&MAX_PACKAGE_BYTES.to_string()), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_changed_destination_policy_is_refused_before_publication() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-stale-policy-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let path = directory.join("book.xlsx");
        std::fs::write(&path, b"old")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let existing = existing_access(&path)?.ok_or("destination exists")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
        let error = verify_destination_policy(&path, Some(&existing)).expect_err("a changed destination policy is refused");
        assert!(error.to_string().contains("access policy changed"), "{error}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        verify_destination_policy(&path, Some(&existing))?;
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_rename_removes_the_private_temporary() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-dax-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let parent = open_output_parent(&directory)?;
        let (staging, name) = create_private_staging(&parent)?;
        let temporary = directory.join(&name).join("out.tmp");
        std::fs::write(&temporary, b"data")?;
        discard_private_temporary(&staging, &parent, &name);
        assert!(!temporary.exists(), "the temporary workbook is removed");
        assert!(!directory.join(&name).exists(), "the private directory is removed once empty");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn staging_cleanup_does_not_follow_a_replaced_staging_name() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-dax-cleanup-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let parent = open_output_parent(&directory)?;
        let (staging, name) = create_private_staging(&parent)?;
        let original = directory.join(&name);
        std::fs::write(original.join("out.tmp"), b"ours")?;
        let moved = directory.join("moved");
        std::fs::rename(&original, &moved)?;
        let victim = directory.join("victim");
        std::fs::create_dir_all(&victim)?;
        std::fs::write(victim.join("out.tmp"), b"victim")?;
        std::os::unix::fs::symlink(&victim, &original)?;
        discard_private_temporary(&staging, &parent, &name);
        assert!(!moved.join("out.tmp").exists(), "our pinned temporary file is removed");
        assert_eq!(std::fs::read(victim.join("out.tmp"))?, b"victim", "the symlink's target is untouched");
        assert!(std::fs::symlink_metadata(&original)?.file_type().is_symlink(), "the replaced directory entry is not followed");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn final_publication_check_refuses_a_replaced_inode_with_same_policy() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-dax-final-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let target = directory.join("book.xlsx");
        std::fs::write(&target, b"old")?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
        let parent = open_output_parent(&directory)?;
        let name = std::ffi::OsStr::new("book.xlsx");
        let existing = existing_access_at(&parent, name)?.ok_or("destination exists")?;
        let expected = FileIdentity { dev: existing.dev, ino: existing.ino, content: None, len: None };
        let replacement = directory.join("replacement");
        std::fs::write(&replacement, b"new")?;
        std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&replacement, &target)?;
        verify_destination_policy_at(&parent, name, Some(&existing), None)?;
        let error = verify_destination_policy_at(&parent, name, Some(&existing), Some(expected))
            .expect_err("a same-policy replacement of a different inode is refused before publication");
        assert!(error.to_string().contains("replaced during publication"), "{error}");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn destination_policy_is_checked_through_the_pinned_parent() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("gridcraft-dax-policy-parent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = root.join("real");
        std::fs::create_dir_all(&real)?;
        let target = real.join("book.xlsx");
        std::fs::write(&target, b"old")?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
        let parent = open_output_parent(&real)?;
        let name = std::ffi::OsStr::new("book.xlsx");
        let existing = existing_access_at(&parent, name)?.ok_or("destination exists")?;
        let moved = root.join("moved");
        std::fs::rename(&real, &moved)?;
        std::fs::create_dir_all(&real)?;
        let decoy = real.join("book.xlsx");
        std::fs::write(&decoy, b"decoy")?;
        std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o600))?;
        std::fs::set_permissions(moved.join("book.xlsx"), std::fs::Permissions::from_mode(0o644))?;
        let error = verify_destination_policy_at(&parent, name, Some(&existing), None)
            .expect_err("a revocation on the pinned destination is caught despite a matching decoy pathname");
        assert!(error.to_string().contains("access policy changed"), "{error}");
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn publishing_in_place_refuses_after_the_parent_path_is_redirected() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("gridcraft-dax-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = root.join("real");
        std::fs::create_dir_all(&real)?;
        let source = real.join("book.xlsx");
        std::fs::write(&source, b"source")?;
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o600))?;
        let (_bytes, identity) = read_file_bounded_identity(source.to_str().ok_or("path is not UTF-8")?)?;
        let moved = root.join("moved");
        std::fs::rename(&real, &moved)?;
        std::fs::create_dir_all(&real)?;
        let victim = real.join("book.xlsx");
        std::fs::write(&victim, b"victim")?;
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o600))?;
        let error = write_atomically_bound(victim.to_str().ok_or("path is not UTF-8")?, b"edited", Some(identity))
            .expect_err("a redirected destination with the same policy is not the workbook that was read");
        assert!(error.contains("no longer the workbook that was read"), "{error}");
        assert_eq!(std::fs::read(&victim)?, b"victim", "the newly resolved workbook is untouched");
        let real_source = moved.join("book.xlsx");
        write_atomically_bound(real_source.to_str().ok_or("path is not UTF-8")?, b"edited", Some(identity))?;
        assert_eq!(std::fs::read(&real_source)?, b"edited", "the original workbook is replaced in place");
        let retained = std::fs::read_dir(&moved)?
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("out.tmp"))
            .find(|path| path.exists())
            .ok_or("the displaced destination inode was not retained")?;
        assert_eq!(std::fs::read(&retained)?, b"source", "the displaced workbook is retained for a writer holding its descriptor");
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn retained_backups_require_explicit_cleanup() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("gridcraft-dax-retained-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        let path = root.join("book.xlsx");
        std::fs::write(&path, b"v0")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        for index in 1..=6 {
            let (_, identity) = read_file_bounded_identity(path.to_str().ok_or("path is not UTF-8")?)?;
            write_atomically_bound(path.to_str().ok_or("path is not UTF-8")?, format!("v{index}").as_bytes(), Some(identity))?;
        }
        assert_eq!(std::fs::read(&path)?, b"v6");
        let retained_count = || -> Result<usize, Box<dyn std::error::Error>> {
            Ok(std::fs::read_dir(&root)?
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry
                        .path()
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with(".gridcraft.") && name.ends_with(".staging"))
                        && entry.path().join("retained").exists()
                })
                .count())
        };
        assert_eq!(retained_count()?, 6, "saves preserve displaced backups until cleanup is requested");
        let parent = open_output_parent(&root)?;
        assert_eq!(cleanup_retained_staging(&parent).expect("cleanup"), 6);
        assert_eq!(retained_count()?, 0);
        assert_eq!(std::fs::read(&path)?, b"v6", "explicit cleanup leaves the published workbook intact");
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn publishing_in_a_write_only_parent_does_not_need_read_permission() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-dax-writeonly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let path = directory.join("book.xlsx");
        std::fs::write(&path, b"old")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o300))?;
        let result = write_atomically(path.to_str().ok_or("path is not UTF-8")?, b"new");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        assert_eq!(result, Ok(()));
        assert_eq!(std::fs::read(&path)?, b"new");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    #[test]
    fn fresh_output_in_a_write_only_parent_works_on_non_linux_unix() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-dax-writeonly-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let path = directory.join("book.xlsx");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o300))?;
        let result = write_atomically(path.to_str().ok_or("path is not UTF-8")?, b"new");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        assert_eq!(result, Ok(()));
        assert_eq!(std::fs::read(&path)?, b"new");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn reading_a_fifo_input_is_refused_without_blocking() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::FileTypeExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-dax-fifo-input-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let fifo = directory.join("input.json");
        let status = std::process::Command::new("mkfifo").arg(&fifo).status()?;
        assert!(status.success(), "mkfifo failed to create the FIFO fixture");
        let error = read_file_bounded(fifo.to_str().ok_or("FIFO path is not UTF-8")?).expect_err("a FIFO input is refused");
        assert!(error.contains("only a regular file"), "{error}");
        assert!(std::fs::symlink_metadata(&fifo)?.file_type().is_fifo(), "the FIFO is untouched");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn same_directory_entry_matches_spelled_aliases() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-dax-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("sub"))?;
        let book = directory.join("book.xlsx");
        let alias = directory.join(".").join("book.xlsx");
        let other = directory.join("sub").join("book.xlsx");
        std::fs::write(&book, b"book")?;
        std::fs::write(&other, b"other")?;
        assert!(same_directory_entry(book.to_str().ok_or("path is not UTF-8")?, alias.to_str().ok_or("path is not UTF-8")?));
        assert!(!same_directory_entry(book.to_str().ok_or("path is not UTF-8")?, other.to_str().ok_or("path is not UTF-8")?));
        assert!(!same_directory_entry(book.to_str().ok_or("path is not UTF-8")?, directory.join("other.xlsx").to_str().ok_or("path is not UTF-8")?));
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(not(unix))]
    #[test]
    fn same_directory_entry_detects_aliases_and_missing_output() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-dax-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let book = directory.join("book.xlsx");
        let alias = directory.join(".").join("book.xlsx");
        let other = directory.join("other.xlsx");
        std::fs::write(&book, b"book")?;
        std::fs::write(&other, b"other")?;
        assert!(same_directory_entry(book.to_str().ok_or("path is not UTF-8")?, alias.to_str().ok_or("path is not UTF-8")?));
        assert!(!same_directory_entry(book.to_str().ok_or("path is not UTF-8")?, other.to_str().ok_or("path is not UTF-8")?));
        assert!(!same_directory_entry(book.to_str().ok_or("path is not UTF-8")?, directory.join("new.xlsx").to_str().ok_or("path is not UTF-8")?));
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rewriting_in_place_keeps_the_workbook_permissions() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;

        let directory = std::env::temp_dir().join(format!("gridcraft-cli-permissions-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let path = directory.join("book.xlsx");
        std::fs::write(&path, b"old")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;

        let written = write_atomically(path.to_str().ok_or("temporary path is not UTF-8")?, b"new");
        assert_eq!(written, Ok(()));
        assert_eq!(std::fs::read(&path)?, b"new");
        assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    #[test]
    fn existing_destination_is_refused_on_non_linux_unix() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-nonlinux-acl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let path = directory.join("book.xlsx");
        std::fs::write(&path, b"old")?;
        let error = write_atomically(path.to_str().ok_or("path is not UTF-8")?, b"new")
            .expect_err("existing destinations are refused where ACLs cannot be preserved");
        assert!(error.contains("access ACL") || error.contains("refusing in-place publication"), "{error}");
        assert_eq!(std::fs::read(&path)?, b"old", "the destination bytes stay unchanged");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_output_is_refused_for_in_place_publication() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-symlink-output-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let target = directory.join("real.xlsx");
        let link = directory.join("link.xlsx");
        std::fs::write(&target, b"old")?;
        std::os::unix::fs::symlink(&target, &link)?;
        let error = write_atomically(link.to_str().ok_or("temporary path is not UTF-8")?, b"new").expect_err("a symlink output is refused");
        #[cfg(target_os = "linux")]
        assert!(error.contains("not a regular file"), "{error}");
        assert_eq!(std::fs::read(&target)?, b"old", "the symlink target is untouched");
        assert!(std::fs::symlink_metadata(&link)?.file_type().is_symlink(), "the link is not replaced");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_fifo_output_is_refused_without_blocking() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::FileTypeExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-fifo-output-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let fifo = directory.join("pipe.xlsx");
        let status = std::process::Command::new("mkfifo").arg(&fifo).status()?;
        assert!(status.success(), "mkfifo failed to create the FIFO fixture");
        let error = write_atomically(fifo.to_str().ok_or("FIFO path is not UTF-8")?, b"new").expect_err("a FIFO output is refused");
        assert!(error.contains("not a regular file"), "{error}");
        assert!(std::fs::symlink_metadata(&fifo)?.file_type().is_fifo(), "the FIFO is untouched");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn the_temporary_this_process_created_publishes() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-publish-own-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let temporary = directory.join("own.tmp");
        let file = create_temporary(&temporary)?.expect("a free name is created");
        ensure_still_ours(&temporary, &file)?;
        std::fs::remove_file(&temporary)?;
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_temporary_replaced_by_a_link_is_not_published() -> Result<(), Box<dyn std::error::Error>> {
        // Another user with write access to the output directory can replace the temporary with a
        // link after it is created. Publishing that name would rename their target over the
        // workbook, so the writer refuses instead of following the link.
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-publish-link-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let temporary = directory.join("planted.tmp");
        let victim = directory.join("victim.txt");
        std::fs::write(&victim, b"victim")?;
        let file = create_temporary(&temporary)?.expect("a free name is created");
        std::fs::remove_file(&temporary)?;
        std::os::unix::fs::symlink(&victim, &temporary)?;
        let error = ensure_still_ours(&temporary, &file).expect_err("a replaced temporary is refused");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(std::fs::read(&victim)?, b"victim", "the planted link's target is untouched");
        std::fs::remove_file(&temporary)?;
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[test]
    fn exclusive_creation_never_truncates_a_taken_name() -> Result<(), Box<dyn std::error::Error>> {
        // A sibling writer (or a planted link) may already hold the file the writer would create:
        // `create_new` reports it instead of truncating it. Pinning the whole unpredictable name
        // is impractical, so this test pins the mechanism directly: a taken path reports `None`
        // (the retry signal) with the planted bytes intact, and a free path is created.
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-exclusive-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let taken = directory.join("taken.tmp");
        std::fs::write(&taken, b"planted")?;
        assert!(create_temporary(&taken)?.is_none(), "a taken name reports instead of truncating");
        assert_eq!(std::fs::read(&taken)?, b"planted");
        let free = directory.join("free.tmp");
        let created = create_temporary(&free)?;
        assert!(created.is_some(), "a free name is created");
        drop(created);
        assert!(std::fs::read_dir(&directory)?.count() == 2, "only the planted file and the new temporary remain");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn stage_bytes(staging: &std::os::fd::OwnedFd, bytes: &[u8]) -> Result<std::fs::File, Box<dyn std::error::Error>> {
        use rustix::fs::{Mode, OFlags, openat};
        let fd = openat(
            staging,
            "out.tmp",
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )?;
        let mut file = std::fs::File::from(fd);
        file.write_all(bytes)?;
        Ok(file)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fresh_publication_link_fallback_never_clobbers_a_destination() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-link-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let target = directory.join("book.xlsx");
        let parent = open_output_parent(&directory)?;
        let name = std::ffi::OsStr::new("book.xlsx");
        let (staging, staging_name) = create_private_staging(&parent)?;
        let _staged = stage_bytes(&staging, b"new")?;
        link_fresh(&staging, &parent, name)?;
        assert_eq!(std::fs::read(&target)?, b"new", "the fallback links a fresh destination");
        discard_private_temporary(&staging, &parent, &staging_name);

        let (staging, staging_name) = create_private_staging(&parent)?;
        let _staged = stage_bytes(&staging, b"other")?;
        let error = link_fresh(&staging, &parent, name).expect_err("an occupied destination is refused");
        assert_eq!(error, rustix::io::Errno::EXIST);
        assert_eq!(std::fs::read(&target)?, b"new", "the occupied destination is untouched");
        discard_private_temporary(&staging, &parent, &staging_name);
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn content_hash_file_stops_at_the_captured_length_cap() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-hash-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let path = directory.join("grown.bin");
        std::fs::write(&path, b"old-and-grown")?;
        let mut file = std::fs::File::open(&path)?;
        let (_, count) = content_hash_file(&mut file, 3)?;
        assert_eq!(count, 4, "the reader stops one byte past the captured length");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exchange_existing_publication_refuses_changed_contents_on_the_same_inode() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-exchange-content-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let target = directory.join("book.xlsx");
        std::fs::write(&target, b"old")?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
        let parent = open_output_parent(&directory)?;
        let name = std::ffi::OsStr::new("book.xlsx");
        let existing = existing_access_at(&parent, name)?.ok_or("destination exists")?;
        let expected = FileIdentity { dev: existing.dev, ino: existing.ino, content: Some(content_hash(b"old")), len: Some(3) };
        let (staging, staging_name) = create_private_staging(&parent)?;
        let staged = stage_bytes(&staging, b"new")?;
        std::fs::write(&target, b"concurrent")?;

        let error = publish_existing_bound(&staging, &parent, name, expected, Some(&existing), &staged).expect_err("changed contents are refused");
        assert!(error.message.contains("contents changed"), "{error:?}");
        assert!(!error.cleanup_staging, "the staged inode is preserved for reconciliation: {error:?}");
        assert_eq!(std::fs::read(&target)?, b"concurrent", "the concurrent in-place save is restored");
        discard_private_temporary(&staging, &parent, &staging_name);
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exchange_existing_publication_refuses_a_policy_change_on_the_same_inode() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-exchange-policy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let target = directory.join("book.xlsx");
        std::fs::write(&target, b"old")?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
        let parent = open_output_parent(&directory)?;
        let name = std::ffi::OsStr::new("book.xlsx");
        let existing = existing_access_at(&parent, name)?.ok_or("destination exists")?;
        let expected = FileIdentity { dev: existing.dev, ino: existing.ino, content: Some(content_hash(b"old")), len: Some(3) };
        let (staging, staging_name) = create_private_staging(&parent)?;
        let staged = stage_bytes(&staging, b"new")?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o400))?;

        let error = publish_existing_bound(&staging, &parent, name, expected, Some(&existing), &staged).expect_err("a changed policy is refused");
        assert!(error.message.contains("access policy changed"), "{error:?}");
        assert!(!error.cleanup_staging, "the staged inode is preserved for reconciliation: {error:?}");
        assert_eq!(std::fs::read(&target)?, b"old", "the old inode remains");
        assert_eq!(std::fs::metadata(&target)?.permissions().mode() & 0o777, 0o400, "the restriction remains");
        discard_private_temporary(&staging, &parent, &staging_name);
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exchange_existing_publication_refuses_a_concurrently_replaced_destination() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("gridcraft-cli-exchange-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)?;
        let target = directory.join("book.xlsx");
        std::fs::write(&target, b"old")?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
        let parent = open_output_parent(&directory)?;
        let name = std::ffi::OsStr::new("book.xlsx");
        let existing = existing_access_at(&parent, name)?.ok_or("destination exists")?;
        let expected = FileIdentity { dev: existing.dev, ino: existing.ino, content: None, len: None };
        let (staging, staging_name) = create_private_staging(&parent)?;
        let staged = stage_bytes(&staging, b"new")?;
        let replacement = directory.join("replacement");
        std::fs::write(&replacement, b"concurrent")?;
        std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&replacement, &target)?;

        let error =
            publish_existing_bound(&staging, &parent, name, expected, Some(&existing), &staged).expect_err("a changed destination is refused");
        assert!(!error.cleanup_staging, "the staged inode is preserved for reconciliation: {error:?}");
        assert_eq!(std::fs::read(&target)?, b"concurrent", "the concurrent writer's file is restored");
        discard_private_temporary(&staging, &parent, &staging_name);
        assert_eq!(std::fs::read(&target)?, b"concurrent", "cleanup keeps the restored destination");
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }
}
