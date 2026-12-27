use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::error::io_error;
use crate::Error;

pub(super) struct PendingDicomOutput {
    final_path: PathBuf,
    temp_file: tempfile::NamedTempFile,
    overwrite: bool,
}

impl PendingDicomOutput {
    pub(super) fn create(final_path: &Path, overwrite: bool) -> Result<Self, Error> {
        validate_final_output_path(final_path, overwrite)?;
        let parent = output_parent_dir(final_path);
        let temp_file = tempfile::Builder::new()
            .prefix(".wsi-dicom-output-")
            .suffix(".tmp")
            .tempfile_in(parent)
            .map_err(io_error(parent))?;
        Ok(Self {
            final_path: final_path.to_path_buf(),
            temp_file,
            overwrite,
        })
    }

    pub(super) fn path(&self) -> &Path {
        self.temp_file.path()
    }

    pub(super) fn reopen(&self) -> Result<File, Error> {
        self.temp_file
            .reopen()
            .map_err(io_error(self.temp_file.path()))
    }

    pub(super) fn persist(self) -> Result<(), Error> {
        if self.overwrite {
            reject_symlink_output_path(&self.final_path)?;
        }
        let result = if self.overwrite {
            self.temp_file.persist(&self.final_path)
        } else {
            self.temp_file.persist_noclobber(&self.final_path)
        };
        result
            .map(|_| ())
            .map_err(|error| io_error(&self.final_path)(error.error))
    }
}

fn output_parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// What is at `path` itself, a symlink not followed; `None` when nothing is.
fn existing_file_type(path: &Path) -> Result<Option<fs::FileType>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata.file_type())),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(io_error(path)(source)),
    }
}

fn validate_final_output_path(path: &Path, overwrite: bool) -> Result<(), Error> {
    let Some(file_type) = existing_file_type(path)? else {
        return Ok(());
    };
    if !overwrite {
        return Err(refusal(
            path,
            io::ErrorKind::AlreadyExists,
            "output path already exists",
        ));
    }
    if file_type.is_symlink() {
        return Err(symlink_refusal(path));
    }
    if !file_type.is_file() {
        return Err(refusal(
            path,
            io::ErrorKind::InvalidInput,
            "refusing to overwrite non-file output path",
        ));
    }
    Ok(())
}

fn reject_symlink_output_path(path: &Path) -> Result<(), Error> {
    match existing_file_type(path)? {
        Some(file_type) if file_type.is_symlink() => Err(symlink_refusal(path)),
        _ => Ok(()),
    }
}

fn symlink_refusal(path: &Path) -> Error {
    refusal(
        path,
        io::ErrorKind::InvalidInput,
        "refusing to overwrite symlink output path",
    )
}

fn refusal(path: &Path, kind: io::ErrorKind, reason: &'static str) -> Error {
    io_error(path)(io::Error::new(kind, reason))
}

pub(super) fn flush_and_sync_dicom_writer(
    file: &mut BufWriter<File>,
    path: &Path,
) -> Result<(), Error> {
    file.flush().map_err(io_error(path))?;
    file.get_ref().sync_all().map_err(io_error(path))
}
