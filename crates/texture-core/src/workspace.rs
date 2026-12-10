use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, VecDeque},
    fs::{self, File, Metadata, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use crate::{
    animation, audit, png_io, AssetSummary, Diff, Error, Finding, PixelEdit, Rect, Result, Snapshot,
};

use crate::timeline::{Timeline, TimelineAction};

mod connected;
mod health;
pub use connected::{ConnectedPattern, ConnectedPreview};
pub use health::{HealthAction, HealthDraft, HealthReceipt, HealthRequest, HealthRun};

const LOCK_NAME: &str = ".mc-pixel-workspace.lock";
pub(crate) const MAX_METADATA_BYTES: u64 = 256 * 1024;
const MAX_OPEN: usize = 32;
const MAX_ASSETS: usize = 20_000;
const MAX_CHANGES: usize = 65_536;
const MAX_UNDO: usize = 64;
const MAX_UNDO_PIXELS: usize = 262_144;

#[derive(Debug)]
pub struct Workspace {
    root: PathBuf,
    documents: HashMap<String, Document>,
    recent: VecDeque<String>,
    next_revision: u64,
    // This file must not be deleted or renamed while any process holds the lock.
    _lock: File,
}

#[derive(Debug)]
struct Document {
    current: Snapshot,
    format: Option<png_io::Format>,
    exact_rgb8: bool,
    initial_png: Vec<u8>,
    initial_metadata: Option<Vec<u8>>,
    saved_pixels: Vec<u8>,
    timeline: Option<Timeline>,
    undo: VecDeque<Vec<Delta>>,
    redo: Vec<Vec<Delta>>,
}

#[derive(Debug)]
struct Delta {
    offset: usize,
    before: [u8; 4],
    after: [u8; 4],
}

pub(crate) fn linked(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // This includes directory junctions, not only symlinks.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn asset_relative(asset_id: &str) -> Result<PathBuf> {
    if asset_id.is_empty() || !asset_id.to_ascii_lowercase().ends_with(".png") {
        return Err(Error::InvalidAsset("Choose a relative .png path.".into()));
    }
    let mut result = PathBuf::new();
    for part in asset_id.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with(['.', ' '])
            || part.contains(['\\', ':', '\0'])
            || part.bytes().any(|b| b.is_ascii_control())
        {
            return Err(Error::InvalidAsset("Invalid relative texture path.".into()));
        }
        // Windows device names are not regular file names, even with extensions.
        #[cfg(windows)]
        {
            let base = part.split('.').next().unwrap_or("").to_ascii_uppercase();
            if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (base.starts_with("COM") || base.starts_with("LPT"))
                    && base.chars().count() == 4
                    && base.ends_with(['1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³'])
            {
                return Err(Error::InvalidAsset(
                    "Windows device paths are not assets.".into(),
                ));
            }
        }
        result.push(part);
    }
    Ok(result)
}

fn file_relative(root: &Path, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| Error::InvalidAsset("Path escapes the workspace.".into()))?;
    relative
        .iter()
        .map(|p| {
            p.to_str()
                .ok_or_else(|| Error::InvalidAsset("Asset path isn't valid UTF-8.".into()))
        })
        .collect::<Result<Vec<_>>>()
        .map(|parts| parts.join("/"))
}

fn existing_file(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    let mut iter = relative.iter().peekable();
    while let Some(part) = iter.next() {
        path.push(part);
        let metadata = fs::symlink_metadata(&path)?;
        let valid_kind = if iter.peek().is_some() {
            metadata.is_dir()
        } else {
            metadata.is_file()
        };
        if linked(&metadata) || !valid_kind {
            return Err(Error::InvalidAsset(
                "Textures and metadata must be regular files inside the workspace, not links."
                    .into(),
            ));
        }
    }
    let path = path.canonicalize()?;
    if !path.starts_with(root) {
        return Err(Error::InvalidAsset("Path escapes the workspace.".into()));
    }
    Ok(path)
}

pub(crate) fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > max {
        return Err(Error::Limit(format!("File exceeds the {max}-byte limit.")));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(Error::Limit(format!("File exceeds the {max}-byte limit.")));
    }
    Ok(bytes)
}

fn metadata_relative(relative: &Path) -> PathBuf {
    // Append to the actual filename without changing its extension.
    let mut name = relative
        .file_name()
        .expect("validated relative path")
        .to_os_string();
    name.push(".mcmeta");
    relative.with_file_name(name)
}

fn read_metadata(root: &Path, relative: &Path) -> Result<Option<Vec<u8>>> {
    match existing_file(root, &metadata_relative(relative)) {
        Ok(path) => read_limited(&path, MAX_METADATA_BYTES).map(Some),
        Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

impl Workspace {
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().canonicalize()?;
        if !root.is_dir() {
            return Err(Error::InvalidAsset(
                "The selected workspace isn't a directory.".into(),
            ));
        }
        let lock_path = root.join(LOCK_NAME);
        match fs::symlink_metadata(&lock_path) {
            Ok(md) if linked(&md) || !md.is_file() => {
                return Err(Error::InvalidAsset(
                    "Workspace lock is not a regular file.".into(),
                ))
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(|err| match err {
            TryLockError::WouldBlock => Error::Busy,
            TryLockError::Error(err) => err.into(),
        })?;
        Ok(Self {
            root,
            documents: HashMap::new(),
            recent: VecDeque::new(),
            next_revision: 0,
            _lock: lock,
        })
    }

    pub fn list_assets(&self) -> Result<Vec<AssetSummary>> {
        let mut assets = Vec::new();
        let mut directories = vec![self.root.clone()];
        while let Some(dir) = directories.pop() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let md = fs::symlink_metadata(entry.path())?;
                if linked(&md) || entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                if md.is_dir() {
                    if !matches!(
                        entry.file_name().to_str(),
                        Some("target" | "node_modules" | "build")
                    ) {
                        directories.push(entry.path());
                    }
                } else if md.is_file()
                    && entry
                        .path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                {
                    if assets.len() == MAX_ASSETS {
                        return Err(Error::Limit(format!(
                            "Workspace exceeds {MAX_ASSETS} PNGs; select a narrower directory."
                        )));
                    }
                    let asset_id = file_relative(&self.root, &entry.path())?;
                    // Apply the exact same path syntax as open, including Windows special names.
                    if asset_relative(&asset_id).is_ok() {
                        assets.push(AssetSummary {
                            asset_id,
                            size_bytes: md.len(),
                        });
                    }
                }
            }
        }
        assets.sort_by(|a, b| a.asset_id.cmp(&b.asset_id));
        Ok(assets)
    }

    fn ensure_open(&mut self, asset_id: &str) -> Result<String> {
        self.ensure_open_preserving(asset_id, None)
    }

    fn ensure_open_preserving(&mut self, asset_id: &str, keep: Option<&str>) -> Result<String> {
        let relative = asset_relative(asset_id)?;
        let id = if self.documents.contains_key(asset_id) {
            asset_id.to_owned()
        } else {
            file_relative(&self.root, &existing_file(&self.root, &relative)?)?
        };
        if self.documents.contains_key(&id) {
            if let Some(index) = self.recent.iter().position(|asset| asset == &id) {
                self.recent.remove(index);
            }
        } else {
            let evict = if self.documents.len() == MAX_OPEN {
                let index = self.recent.iter().enumerate()
                    .filter(|(_, asset)| {
                        let doc = &self.documents[*asset];
                        keep != Some(asset.as_str()) && !doc.current.dirty && !doc.timeline.as_ref().is_some_and(Timeline::dirty)
                    })
                    .min_by_key(|(_, asset)| {
                        let doc = &self.documents[*asset];
                        !doc.undo.is_empty() || !doc.redo.is_empty()
                    })
                    .map(|(index, _)| index)
                    .ok_or_else(|| Error::Limit(format!(
                        "No cached texture is available for eviction ({MAX_OPEN} slots). Save or undo a draft to open another."
                    )))?;
                Some(index)
            } else {
                None
            };
            // Reload a snapshot with a fresh revision even when its bytes haven't changed.
            // The evicted cache entry may still have an outstanding MCP proposal.
            let doc = Document::load(&self.root, id.clone(), self.next_revision)?;
            reserve_revision(&mut self.next_revision)?;
            if let Some(index) = evict {
                let asset = self.recent.remove(index).expect("cached asset");
                self.documents.remove(&asset);
            }
            self.documents.insert(id.clone(), doc);
        }
        self.recent.push_back(id.clone());
        Ok(id)
    }

    /// Looks up the canonical asset ID in memory without opening it, touching its
    /// eviction order or checking the disk.
    pub fn cached_snapshot(&self, asset_id: &str) -> Option<&Snapshot> {
        self.documents.get(asset_id).map(|doc| &doc.current)
    }

    /// None invalidates receipts for an asset that is not currently cached.
    pub fn cached_revision(&self, asset_id: &str) -> Option<u64> {
        self.cached_snapshot(asset_id)
            .map(|snapshot| snapshot.revision)
    }

    /// Verify the cached PNG and companion before reporting their contents as current.
    pub fn verified_snapshot(&self, asset_id: &str) -> Result<Option<&Snapshot>> {
        let Some(doc) = self.documents.get(asset_id) else {
            return Ok(None);
        };
        doc.check_disk(&self.root)?;
        Ok(Some(&doc.current))
    }

    pub fn open(&mut self, asset_id: &str) -> Result<Snapshot> {
        let next_revision = self.next_revision;
        let id = self.ensure_open(asset_id)?;
        if self.next_revision == next_revision {
            let doc = &self.documents[&id];
            match doc.check_disk(&self.root) {
                Ok(_) => {}
                // A clean read can follow disk changes; a draft or live undo/redo
                // history must survive until the user deliberately reloads or rescues it.
                Err(Error::ExternalChange)
                    if !doc.current.dirty
                        && !doc.timeline.as_ref().is_some_and(Timeline::dirty)
                        && doc.undo.is_empty()
                        && doc.redo.is_empty() =>
                {
                    return self.reload(&id, doc.current.revision);
                }
                Err(err) => return Err(err),
            }
        }
        Ok(self.documents[&id].current.clone())
    }

    /// An explicit desktop editor selection can recover a conflicted cached draft.
    /// The second return value must be displayed as an external conflict, never as saved.
    pub fn open_for_editor(&mut self, asset_id: &str) -> Result<(Snapshot, bool)> {
        match self.open(asset_id) {
            Ok(snapshot) => Ok((snapshot, false)),
            Err(Error::ExternalChange) => {
                let doc = self.documents.get(asset_id).ok_or(Error::ExternalChange)?;
                if !doc.has_unsaved_changes() {
                    return Err(Error::ExternalChange);
                }
                Ok((doc.current.clone(), true))
            }
            Err(err) => Err(err),
        }
    }

    /// Editor navigation must keep drafts selectable after their backing files disappear.
    /// MCP still enumerates disk assets through list_assets.
    pub fn editor_assets(&self) -> Result<Vec<AssetSummary>> {
        let mut assets = self.list_assets()?;
        let mut missing = Vec::new();
        for doc in self
            .documents
            .values()
            .filter(|doc| doc.has_unsaved_changes())
        {
            let asset_id = &doc.current.asset_id;
            if assets
                .binary_search_by(|asset| asset.asset_id.cmp(asset_id))
                .is_err()
            {
                missing.push(AssetSummary {
                    asset_id: asset_id.clone(),
                    // Draft-only row; there is no current file size to report.
                    size_bytes: 0,
                });
            }
        }
        assets.extend(missing);
        assets.sort_by(|a, b| a.asset_id.cmp(&b.asset_id));
        Ok(assets)
    }

    /// Explicitly discards the old draft on success. Revision IDs never rewind.
    pub fn reload(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_revision(expected_revision)?;
        let replacement = Document::load(&self.root, id.clone(), self.next_revision)?;
        reserve_revision(&mut self.next_revision)?;
        let snapshot = replacement.current.clone();
        self.documents.insert(id, replacement);
        Ok(snapshot)
    }

    pub fn preview(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        edits: &[PixelEdit],
    ) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let deltas = doc.deltas(edits)?;
        let mut preview = doc.current.clone();
        for delta in deltas {
            preview.rgba[delta.offset..delta.offset + 4].copy_from_slice(&delta.after);
        }
        preview.writable = false;
        preview.alpha_writable = false;
        preview.can_undo = false;
        preview.can_redo = false;
        preview.read_only_reason = Some("This is a candidate preview, not a saved texture.".into());
        preview.dirty = preview.rgba != doc.saved_pixels;
        Ok(preview)
    }

    pub fn edit(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        edits: &[PixelEdit],
    ) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = self.documents.get_mut(&id).expect("known document");
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let deltas = doc.deltas(edits)?;
        if !deltas.is_empty() {
            doc.current.revision = reserve_revision(&mut self.next_revision)?;
            doc.apply(&deltas, true);
            doc.redo.clear();
            doc.undo.push_back(deltas);
            let mut count: usize = doc.undo.iter().map(Vec::len).sum();
            while doc.undo.len() > MAX_UNDO || count > MAX_UNDO_PIXELS {
                count -= doc.undo.pop_front().expect("bounded undo stack").len();
            }
            doc.refresh_flags();
        }
        Ok(doc.current.clone())
    }

    pub fn undo(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        self.history(asset_id, expected_revision, false)
    }

    pub fn redo(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        self.history(asset_id, expected_revision, true)
    }

    fn history(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        forward: bool,
    ) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = self.documents.get_mut(&id).expect("known document");
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        if if forward {
            !doc.redo.is_empty()
        } else {
            !doc.undo.is_empty()
        } {
            doc.current.revision = reserve_revision(&mut self.next_revision)?;
            if forward {
                let stroke = doc.redo.pop().expect("checked nonempty");
                doc.apply(&stroke, true);
                doc.undo.push_back(stroke);
            } else {
                let stroke = doc.undo.pop_back().expect("checked nonempty");
                doc.apply(&stroke, false);
                doc.redo.push(stroke);
            }
            doc.refresh_flags();
        }
        Ok(doc.current.clone())
    }

    pub fn diff(&mut self, asset_id: &str) -> Result<Diff> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_disk(&self.root)?;
        Ok(doc.diff())
    }

    pub fn save(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = self.documents.get_mut(&id).expect("known document");
        doc.check_revision(expected_revision)?;
        let path = doc.check_disk(&self.root)?;
        if !doc.current.dirty {
            return Ok(doc.current.clone());
        }
        let format = doc
            .format
            .as_ref()
            .ok_or_else(|| Error::ReadOnly("The original PNG format is read-only.".into()))?;
        let png = png_io::encode_saved(&doc.current, format)?;
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().expect("validated file path"))?;
        temp.write_all(&png)?;
        temp.as_file().sync_all()?;
        // Check both files after encoding and staging, immediately before the atomic replace.
        if doc.check_disk(&self.root)? != path {
            return Err(Error::ExternalChange);
        }
        temp.persist(&path).map_err(|err| err.error)?;
        doc.initial_png = png;
        doc.saved_pixels.clone_from(&doc.current.rgba);
        doc.refresh_flags();
        Ok(doc.current.clone())
    }

    pub fn edit_timeline(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        action: TimelineAction,
    ) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = self.documents.get_mut(&id).expect("known document");
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let append = doc.can_append();
        let timeline = doc.timeline.as_mut().ok_or_else(no_timeline)?;
        if let Some(animation) = timeline.edit(action, doc.current.width, doc.current.height)? {
            doc.current.revision = reserve_revision(&mut self.next_revision)?;
            doc.current.animation = Some(animation);
            doc.current.timeline = Some(timeline.view(append));
        }
        Ok(doc.current.clone())
    }

    pub fn save_timeline(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = self.documents.get_mut(&id).expect("known document");
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let timeline = doc.timeline.as_ref().ok_or_else(no_timeline)?;
        if !timeline.dirty() {
            return Ok(doc.current.clone());
        }
        let relative = metadata_relative(&asset_relative(&id)?);
        let sidecar = existing_file(&self.root, &relative)?;
        let (bytes, animation) = timeline.save_bytes(doc.current.width, doc.current.height)?;
        let temp = stage(
            sidecar.parent().expect("validated path"),
            &bytes,
            MAX_METADATA_BYTES,
        )?;
        doc.check_disk(&self.root)?;
        if existing_file(&self.root, &relative)? != sidecar {
            return Err(Error::ExternalChange);
        }
        temp.persist(sidecar).map_err(|err| err.error)?;
        doc.initial_metadata = Some(bytes);
        let append = doc.can_append();
        let timeline = doc.timeline.as_mut().expect("validated timeline");
        timeline.save_baseline(animation);
        doc.current.timeline = Some(timeline.view(append));
        Ok(doc.current.clone())
    }

    /// Copy the current canvas and sequence to a preview with one new transparent tile.
    /// The new frame can be edited in the desktop before committing the pair.
    pub fn preview_append_frame(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        at: usize,
    ) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let (snapshot, _) = doc.append_frame(at)?;
        Ok(snapshot)
    }

    /// Destination is a new sibling PNG. This never overwrites either output or the source.
    pub fn save_appended_copy(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        at: usize,
        file_name: &str,
        new_frame: &[PixelEdit],
    ) -> Result<AssetSummary> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_revision(expected_revision)?;
        let source = doc.check_disk(&self.root)?;
        let parent = source.parent().expect("validated path");
        let name = asset_relative(file_name)?;
        if name.components().count() != 1 || file_name.starts_with('.') {
            return Err(Error::InvalidAsset(
                "Choose a new PNG filename in the same folder.".into(),
            ));
        }
        let path = parent.join(&name);
        let sidecar = parent.join(metadata_relative(&name));
        let (mut copy, meta) = doc.append_frame(at)?;
        if new_frame.len() > MAX_CHANGES {
            return Err(Error::Limit(
                "Too many changed texels in the new frame.".into(),
            ));
        }
        for edit in new_frame {
            if edit.x >= copy.width || !(doc.current.height..copy.height).contains(&edit.y) {
                return Err(Error::InvalidEdit(
                    "Only the new source frame can be changed before saving the copy.".into(),
                ));
            }
            let offset = ((edit.y * copy.width + edit.x) * 4) as usize;
            copy.rgba[offset..offset + 4].copy_from_slice(&edit.rgba);
        }
        let png = png_io::encode_saved(&copy, doc.format.as_ref().expect("editable RGBA"))?;
        let decoded = png_io::decode(&png)?;
        if (decoded.width, decoded.height) != (copy.width, copy.height) || decoded.rgba != copy.rgba
        {
            return Err(Error::InvalidEdit(
                "The new texture did not round-trip losslessly.".into(),
            ));
        }
        let new_id = file_relative(&self.root, &path)?;
        let png_temp = stage(parent, &png, png_io::MAX_PNG_BYTES)?;
        let meta_temp = stage(parent, &meta, MAX_METADATA_BYTES)?;
        if doc.check_disk(&self.root)? != source {
            return Err(Error::ExternalChange);
        }
        // Publish the metadata first so the workbench never advertises a PNG without its timing.
        // If the second no-clobber publish fails, retract only the sidecar we just created.
        let added_meta = meta_temp
            .persist_noclobber(&sidecar)
            .map_err(|err| err.error)?;
        drop(added_meta);
        if let Err(error) = png_temp.persist_noclobber(&path) {
            if existing_file(&self.root, &metadata_relative(&asset_relative(&new_id)?))
                .and_then(|p| read_limited(&p, MAX_METADATA_BYTES))
                .ok()
                .as_deref()
                == Some(&meta)
            {
                fs::remove_file(&sidecar)?;
            }
            return Err(error.error.into());
        }
        Ok(AssetSummary {
            asset_id: new_id,
            size_bytes: png.len() as u64,
        })
    }

    /// Export a separate copy, including current unsaved pixels and timing.
    pub fn export_texture(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        target: &Path,
        frame: Option<u32>,
    ) -> Result<bool> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let candidate = doc.export_candidate(frame)?;
        doc.check_disk(&self.root)?;
        publish_texture_files(target, &candidate.png, candidate.metadata.as_deref())?;
        Ok(candidate.metadata.is_some())
    }

    /// Validate against the cached draft without opening or reloading the source.
    pub fn check_rescue(&self, asset_id: &str, expected_revision: u64) -> Result<()> {
        let doc = self
            .documents
            .get(asset_id)
            .ok_or_else(|| Error::InvalidEdit("There is no in-memory draft to recover.".into()))?;
        doc.check_revision(expected_revision)?;
        if !doc.has_unsaved_changes() {
            return Err(Error::InvalidEdit(
                "There is no unsaved draft to recover.".into(),
            ));
        }
        match doc.check_disk(&self.root) {
            Err(Error::ExternalChange) => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Err(Error::InvalidEdit(
                "The source has no external conflict; use normal export or save.".into(),
            )),
        }
    }

    pub fn rescue_texture(
        &self,
        asset_id: &str,
        expected_revision: u64,
        target: &Path,
    ) -> Result<bool> {
        self.check_rescue(asset_id, expected_revision)?;
        let original = self.root.join(asset_relative(asset_id)?);
        let target_name = target
            .file_name()
            .ok_or_else(|| Error::InvalidAsset("Choose a different PNG filename.".into()))?;
        let target_parent = target
            .parent()
            .ok_or_else(|| Error::InvalidAsset("Choose an output directory.".into()))?
            .canonicalize()?;
        // The source may have been deleted. Even then the old pathname is not a recovery target.
        let original_parent = original.parent().expect("valid asset path");
        let original_parent = original_parent
            .canonicalize()
            .unwrap_or_else(|_| original_parent.to_owned());
        let destination = target_parent.join(target_name);
        let original = original_parent.join(original.file_name().expect("valid asset filename"));
        let same = original == destination
            || (cfg!(windows)
                && original.to_string_lossy().to_lowercase()
                    == destination.to_string_lossy().to_lowercase());
        if same {
            return Err(Error::InvalidAsset(
                "Recover to an independent PNG, not the original source.".into(),
            ));
        }
        let doc = &self.documents[asset_id];
        let candidate = doc.export_candidate(None)?;
        self.check_rescue(asset_id, expected_revision)?;
        publish_texture_files(&destination, &candidate.png, candidate.metadata.as_deref())?;
        Ok(candidate.metadata.is_some())
    }

    pub fn audit(&mut self, asset_id: Option<&str>) -> Result<Vec<Finding>> {
        let requested = asset_id.map(|id| self.ensure_open(id)).transpose()?;
        audit::workspace(self, requested.as_deref())
    }

    pub(crate) fn audit_input(&self, id: &str) -> Result<(Snapshot, Vec<u8>, bool)> {
        if let Some(doc) = self.documents.get(id) {
            doc.check_disk(&self.root)?;
            let bytes = if doc.current.dirty {
                Vec::new()
            } else {
                doc.initial_png.clone()
            };
            return Ok((doc.current.clone(), bytes, true));
        }
        let doc = Document::load(&self.root, id.to_owned(), 0)?;
        Ok((doc.current, doc.initial_png, false))
    }
}

fn stage(parent: &Path, bytes: &[u8], max: u64) -> Result<tempfile::NamedTempFile> {
    if bytes.len() as u64 > max {
        return Err(Error::Limit(format!("File exceeds the {max}-byte limit.")));
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

/// Publish a new static RGBA8 image without replacing either an asset or its sidecar.
pub fn publish_new_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<u64> {
    let png = png_io::encode_rgba(width, height, rgba)?;
    publish_texture_files(path, &png, None)?;
    Ok(png.len() as u64)
}

/// Import a validated PNG and its companion without re-encoding either file.
pub fn import_texture_files(source: &Path, target: &Path) -> Result<bool> {
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::InvalidAsset("请选择 PNG 文件。".into()))?;
    let relative = asset_relative(name)?;
    let parent = source
        .parent()
        .ok_or_else(|| Error::InvalidAsset("请选择源文件目录。".into()))?
        .canonicalize()?;
    let source = existing_file(&parent, &relative)?;
    let png = read_limited(&source, png_io::MAX_PNG_BYTES)?;
    let metadata = read_metadata(&parent, &relative)?;
    let decoded = png_io::decode(&png)?;
    animation::parse(metadata.as_deref(), decoded.width, decoded.height)
        .map_err(|error| Error::InvalidEdit(format!("动画配置无效：{error}")))?;
    publish_texture_files(target, &png, metadata.as_deref())?;
    Ok(metadata.is_some())
}

fn vacant(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "目标 PNG 或同名 .png.mcmeta 已存在；请选择新名称。",
        )
        .into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

pub(crate) fn publish_texture_files(
    path: &Path,
    png: &[u8],
    metadata: Option<&[u8]>,
) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::InvalidAsset("请选择有效的 PNG 文件名。".into()))?;
    let relative = asset_relative(name)?;
    if relative.components().count() != 1
        || name.starts_with('.')
        || name.contains(['<', '>', '"', '|', '?', '*'])
    {
        return Err(Error::InvalidAsset("请选择有效的 PNG 文件名。".into()));
    }
    let parent = path
        .parent()
        .ok_or_else(|| Error::InvalidAsset("请选择保存目录。".into()))?
        .canonicalize()?;
    let path = parent.join(&relative);
    let sidecar = parent.join(metadata_relative(&relative));
    vacant(&path)?;
    vacant(&sidecar)?;
    let temp = stage(&parent, png, png_io::MAX_PNG_BYTES)?;
    let meta_temp = metadata
        .map(|bytes| stage(&parent, bytes, MAX_METADATA_BYTES))
        .transpose()?;
    vacant(&path)?;
    vacant(&sidecar)?;
    if let Some(meta_temp) = meta_temp {
        drop(
            meta_temp
                .persist_noclobber(&sidecar)
                .map_err(|err| err.error)?,
        );
    }
    if let Err(error) = temp.persist_noclobber(&path) {
        if let Some(bytes) = metadata {
            if existing_file(&parent, &metadata_relative(&relative))
                .and_then(|p| read_limited(&p, MAX_METADATA_BYTES))
                .ok()
                .as_deref()
                == Some(bytes)
            {
                fs::remove_file(&sidecar)?;
            }
        }
        return Err(error.error.into());
    }
    Ok(())
}

#[cfg(test)]
mod publish_tests {
    use super::*;

    #[test]
    fn rescue_keeps_conflicted_source_and_exact_live_pixel_and_timing_draft() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("source.png");
        let metadata = root.join("source.png.mcmeta");
        let separate = root.join("rescued.png");
        let collision = root.join("collision.png");
        let png = png_io::encode_rgba(1, 2, &[7, 8, 9, 0, 0, 0, 0, 255]).unwrap();
        let meta = br#"{"custom":{"original":7},"animation":{"frames":[0,1]}}"#;
        publish_texture_files(&path, &png, Some(meta)).unwrap();
        let mut ws = Workspace::new(&root).unwrap();
        let saved = ws.open("source.png").unwrap();
        let edited = ws
            .edit(
                "source.png",
                saved.revision,
                &[PixelEdit {
                    x: 0,
                    y: 1,
                    rgba: [11, 22, 33, 128],
                }],
            )
            .unwrap();
        let draft = ws
            .edit_timeline(
                "source.png",
                edited.revision,
                TimelineAction::Time {
                    step: 1,
                    ticks: Some(13),
                },
            )
            .unwrap();
        assert!(ws
            .rescue_texture("source.png", draft.revision, &separate)
            .is_err());
        let external = br#"{"custom":{"external":8},"animation":{"frames":[1,0]}}"#;
        fs::write(&metadata, external).unwrap();
        assert!(matches!(
            ws.check_rescue("source.png", saved.revision),
            Err(Error::StaleRevision { .. })
        ));
        fs::write(root.join("collision.png.mcmeta"), b"retain this").unwrap();
        assert!(ws
            .rescue_texture("source.png", draft.revision, &collision)
            .is_err());
        assert!(!collision.exists());
        assert_eq!(
            fs::read(root.join("collision.png.mcmeta")).unwrap(),
            b"retain this"
        );
        assert!(ws
            .rescue_texture("source.png", draft.revision, &separate)
            .unwrap());
        assert_eq!(fs::read(&path).unwrap(), png);
        assert_eq!(fs::read(&metadata).unwrap(), external);
        let live = ws.cached_snapshot("source.png").unwrap();
        assert!(live.dirty && live.timeline.as_ref().unwrap().dirty);
        let recovered = Document::load(&root, "rescued.png".into(), 0).unwrap();
        assert_eq!(recovered.current.rgba, draft.rgba);
        assert_eq!(recovered.current.animation.unwrap().frames[1].time, 13);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &fs::read(root.join("rescued.png.mcmeta")).unwrap()
            )
            .unwrap()["custom"]["original"],
            7
        );
        fs::remove_file(&path).unwrap();
        fs::remove_file(&metadata).unwrap();
        assert!(matches!(
            ws.rescue_texture("source.png", draft.revision, &path),
            Err(Error::InvalidAsset(_))
        ));
        assert!(!path.exists());
        assert!(ws
            .rescue_texture(
                "source.png",
                draft.revision,
                &root.join("removed_source_recovery.png")
            )
            .unwrap());
        assert_eq!(ws.cached_snapshot("source.png").unwrap().rgba, draft.rgba);
    }

    #[test]
    fn transfer_preserves_originals_and_exports_drafts_or_selected_frame() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let source = root.join("source.png");
        let pixels = [112, 96, 80, 0, 16, 32, 48, 128, 90, 20, 10, 255];
        let png = png_io::encode_rgba(1, 3, &pixels).unwrap();
        let meta = br#"{"custom":{"key":7},"animation":{"frametime":2,"frames":[0,{"index":1,"time":3,"tag":true}]}}"#;
        publish_texture_files(&source, &png, Some(meta)).unwrap();
        let imported = root.join("imported.png");
        assert!(import_texture_files(&source, &imported).unwrap());
        assert!(import_texture_files(&source, &imported).is_err());
        let mut ws = Workspace::new(&root).unwrap();
        let doc = ws.open("imported.png").unwrap();
        assert!(ws
            .export_texture("imported.png", doc.revision, &root.join("clean.png"), None)
            .unwrap());
        assert_eq!(fs::read(root.join("clean.png")).unwrap(), png);
        assert_eq!(fs::read(root.join("clean.png.mcmeta")).unwrap(), meta);
        let doc = ws
            .edit(
                "imported.png",
                doc.revision,
                &[PixelEdit {
                    x: 0,
                    y: 1,
                    rgba: [2, 4, 8, 96],
                }],
            )
            .unwrap();
        let doc = ws
            .edit_timeline(
                "imported.png",
                doc.revision,
                TimelineAction::Time {
                    step: 1,
                    ticks: Some(11),
                },
            )
            .unwrap();
        assert!(ws
            .export_texture("imported.png", doc.revision, &root.join("draft.png"), None)
            .unwrap());
        let anim: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("draft.png.mcmeta")).unwrap()).unwrap();
        assert_eq!(
            anim["animation"]["frames"][1],
            serde_json::json!({"index":1,"time":11,"tag":true})
        );
        assert_eq!(anim["custom"]["key"], 7);
        let changed = png_io::decode(&fs::read(root.join("draft.png")).unwrap())
            .unwrap()
            .rgba;
        assert_eq!(changed, [112, 96, 80, 0, 2, 4, 8, 96, 90, 20, 10, 255]);
        let frame = root.join("frame.png");
        assert!(!ws
            .export_texture("imported.png", doc.revision, &frame, Some(2))
            .unwrap());
        assert_eq!(
            png_io::decode(&fs::read(frame).unwrap()).unwrap().rgba,
            [90, 20, 10, 255]
        );
        assert!(!root.join("frame.png.mcmeta").exists());
        assert_eq!(fs::read(&imported).unwrap(), png);
        assert_eq!(fs::read(root.join("imported.png.mcmeta")).unwrap(), meta);
        let cached = ws.cached_snapshot("imported.png").unwrap();
        assert!(cached.dirty && cached.timeline.as_ref().unwrap().dirty);
    }

    #[test]
    fn transfer_rejects_invalid_input_and_preserves_conflicting_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let source = root.join("source.png");
        let target = root.join("target.png");
        fs::write(&source, b"broken PNG").unwrap();
        assert!(import_texture_files(&source, &target).is_err());
        fs::remove_file(&source).unwrap();
        publish_new_png(&source, 2, 1, &[0; 8]).unwrap();
        let sidecar = root.join("source.png.mcmeta");
        fs::write(&sidecar, br#"{"animation":{"frames":[99]}}"#).unwrap();
        assert!(import_texture_files(&source, &target).is_err());
        assert!(!target.exists());
        fs::remove_file(sidecar).unwrap();
        let existing = root.join("target.png.mcmeta");
        fs::write(&existing, b"keep").unwrap();
        assert!(import_texture_files(&source, &target).is_err());
        assert_eq!(fs::read(existing).unwrap(), b"keep");
        assert!(!target.exists());
    }

    #[test]
    fn new_png_protects_orphan_sidecar_and_preserves_exact_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("icon.png");
        let sidecar = dir.path().join("icon.png.mcmeta");
        fs::write(&sidecar, b"orphan").unwrap();
        assert!(publish_new_png(&png, 1, 1, &[1, 2, 3, 128]).is_err());
        assert!(!png.exists());
        assert_eq!(fs::read(&sidecar).unwrap(), b"orphan");
        fs::remove_file(&sidecar).unwrap();
        let exact = [16, 32, 48, 128, 112, 96, 80, 0];
        publish_new_png(&png, 2, 1, &exact).unwrap();
        let old = fs::read(&png).unwrap();
        assert_eq!(png_io::decode(&old).unwrap().rgba, exact);
        assert!(publish_new_png(&png, 1, 1, &[0; 4]).is_err());
        assert_eq!(fs::read(&png).unwrap(), old);
        assert!(!sidecar.exists());
        #[cfg(windows)]
        {
            assert!(publish_new_png(&dir.path().join("ICON.png"), 1, 1, &[0; 4]).is_err());
            assert!(publish_new_png(&dir.path().join("CON.png"), 1, 1, &[0; 4]).is_err());
        }
    }
}

fn no_timeline() -> Error {
    Error::ReadOnly("No valid animation metadata to edit.".into())
}

fn reserve_revision(next: &mut u64) -> Result<u64> {
    let revision = *next;
    *next = revision
        .checked_add(1)
        .ok_or_else(|| Error::Limit("Revision counter is full; reopen the workspace.".into()))?;
    Ok(revision)
}

struct ExportCandidate<'a> {
    png: Cow<'a, [u8]>,
    metadata: Option<Cow<'a, [u8]>>,
}

impl Document {
    fn has_unsaved_changes(&self) -> bool {
        self.current.dirty || self.timeline.as_ref().is_some_and(Timeline::dirty)
    }

    fn export_candidate(&self, frame: Option<u32>) -> Result<ExportCandidate<'_>> {
        if let Some(frame) = frame {
            let animation = self.current.animation.as_ref().ok_or_else(no_timeline)?;
            let (width, height) = (animation.frame_width, animation.frame_height);
            let columns = self.current.width / width;
            let rows = self.current.height / height;
            if frame >= columns * rows {
                return Err(Error::InvalidEdit("源帧超出图集范围。".into()));
            }
            if self.current.source_bit_depth != 8 {
                return Err(Error::ReadOnly("当前格式不能保真导出 RGBA8 源帧。".into()));
            }
            let crop = Rect {
                x: (frame % columns) * width,
                y: (frame / columns) * height,
                width,
                height,
            };
            return Ok(ExportCandidate {
                png: png_io::png_region(&self.current, crop)?.into(),
                metadata: None,
            });
        }
        if let Some(error) = &self.current.animation_error {
            return Err(Error::InvalidEdit(format!("先修复动画配置再导出：{error}")));
        }
        let png = if self.current.dirty {
            let format = self
                .format
                .as_ref()
                .ok_or_else(|| Error::ReadOnly("PNG is read-only.".into()))?;
            Cow::Owned(png_io::encode_saved(&self.current, format)?)
        } else {
            Cow::Borrowed(self.initial_png.as_slice())
        };
        let metadata = if let Some(timeline) = self.timeline.as_ref().filter(|t| t.dirty()) {
            Some(Cow::Owned(
                timeline
                    .save_bytes(self.current.width, self.current.height)?
                    .0,
            ))
        } else {
            self.initial_metadata.as_deref().map(Cow::Borrowed)
        };
        Ok(ExportCandidate { png, metadata })
    }

    fn load(root: &Path, id: String, revision: u64) -> Result<Self> {
        let relative = asset_relative(&id)?;
        let path = existing_file(root, &relative)?;
        let initial_png = read_limited(&path, png_io::MAX_PNG_BYTES)?;
        let initial_metadata = read_metadata(root, &relative)?;
        let decoded = png_io::decode(&initial_png)?;
        let (animation, animation_error) =
            match animation::parse(initial_metadata.as_deref(), decoded.width, decoded.height) {
                Ok(animation) => (animation, None),
                Err(error) => (None, Some(error)),
            };
        let writable = decoded.format.is_some();
        let alpha_writable = decoded
            .format
            .as_ref()
            .is_some_and(|format| format.has_alpha());
        let saved_pixels = decoded.rgba.clone();
        let timeline = animation
            .as_ref()
            .zip(initial_metadata.as_deref())
            .map(|(saved, meta)| Timeline::load(meta, saved.clone()))
            .transpose()?;
        let timeline_view = timeline.as_ref().map(|timeline| {
            timeline.view(
                alpha_writable
                    && animation
                        .as_ref()
                        .is_some_and(|a| a.frame_width == decoded.width),
            )
        });
        let current = Snapshot {
            asset_id: id,
            revision,
            width: decoded.width,
            height: decoded.height,
            source_bit_depth: decoded.source_bit_depth,
            rgba: decoded.rgba,
            writable,
            alpha_writable,
            read_only_reason: decoded.read_only_reason,
            dirty: false,
            animation,
            animation_error,
            timeline: timeline_view,
            can_undo: false,
            can_redo: false,
        };
        Ok(Self {
            current,
            format: decoded.format,
            exact_rgb8: decoded.exact_rgb8,
            initial_png,
            initial_metadata,
            saved_pixels,
            timeline,
            undo: VecDeque::new(),
            redo: Vec::new(),
        })
    }

    fn can_append(&self) -> bool {
        self.current.alpha_writable
            && self
                .current
                .animation
                .as_ref()
                .is_some_and(|a| a.frame_width == self.current.width)
    }

    fn append_frame(&self, at: usize) -> Result<(Snapshot, Vec<u8>)> {
        if !self.can_append() {
            return Err(Error::ReadOnly(
                "Adding source frames requires a single-column writable RGBA8 PNG.".into(),
            ));
        }
        let mut copy = self.current.clone();
        copy.height += copy
            .animation
            .as_ref()
            .expect("validated animation")
            .frame_height;
        copy.rgba
            .resize(png_io::rgba_len(copy.width, copy.height)?, 0);
        let (meta, animation) = self
            .timeline
            .as_ref()
            .ok_or_else(no_timeline)?
            .append_bytes(copy.width, copy.height, at)?;
        copy.animation = Some(animation);
        copy.timeline = None;
        copy.can_undo = false;
        copy.can_redo = false;
        Ok((copy, meta))
    }

    fn check_revision(&self, expected: u64) -> Result<()> {
        let actual = self.current.revision;
        if expected != actual {
            return Err(Error::StaleRevision { expected, actual });
        }
        Ok(())
    }

    fn check_disk(&self, root: &Path) -> Result<PathBuf> {
        let relative = asset_relative(&self.current.asset_id)?;
        let verify = || -> Result<PathBuf> {
            let path = existing_file(root, &relative)?;
            if read_limited(&path, png_io::MAX_PNG_BYTES)? != self.initial_png
                || read_metadata(root, &relative)? != self.initial_metadata
            {
                return Err(Error::ExternalChange);
            }
            Ok(path)
        };
        match verify() {
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound => {
                Err(Error::ExternalChange)
            }
            Err(Error::InvalidAsset(_) | Error::Limit(_)) => Err(Error::ExternalChange),
            result => result,
        }
    }

    fn deltas(&self, edits: &[PixelEdit]) -> Result<Vec<Delta>> {
        if edits.is_empty() {
            return Ok(Vec::new());
        }
        let Some(format) = &self.format else {
            return Err(Error::ReadOnly(
                self.current.read_only_reason.clone().unwrap_or_default(),
            ));
        };
        if edits.len() > MAX_CHANGES {
            return Err(Error::Limit(format!(
                "One stroke may change at most {MAX_CHANGES} texels."
            )));
        }
        let mut offsets = BTreeMap::new();
        for edit in edits {
            if edit.x >= self.current.width || edit.y >= self.current.height {
                return Err(Error::InvalidEdit(format!(
                    "Pixel ({},{}) is outside the texture.",
                    edit.x, edit.y
                )));
            }
            if !format.has_alpha() && edit.rgba[3] != 255 {
                return Err(Error::InvalidEdit(
                    "The source is RGB; this version does not add an alpha channel on save.".into(),
                ));
            }
            let offset = ((edit.y * self.current.width + edit.x) * 4) as usize;
            offsets.insert(offset, edit.rgba);
        }
        Ok(offsets
            .into_iter()
            .filter_map(|(offset, after)| {
                let before: [u8; 4] = self.current.rgba[offset..offset + 4]
                    .try_into()
                    .expect("validated pixel");
                (before != after).then_some(Delta {
                    offset,
                    before,
                    after,
                })
            })
            .collect())
    }

    fn apply(&mut self, edits: &[Delta], forward: bool) {
        for edit in edits {
            let value = if forward { edit.after } else { edit.before };
            self.current.rgba[edit.offset..edit.offset + 4].copy_from_slice(&value);
        }
    }

    fn refresh_flags(&mut self) {
        self.current.dirty = self.current.rgba != self.saved_pixels;
        self.current.can_undo = !self.undo.is_empty();
        self.current.can_redo = !self.redo.is_empty();
    }

    fn diff(&self) -> Diff {
        let mut changed_pixels = 0;
        let mut visible_changed_pixels = 0;
        let (mut left, mut top, mut right, mut bottom) =
            (self.current.width, self.current.height, 0, 0);
        for (index, (before, after)) in self
            .saved_pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(self.current.rgba.as_chunks::<4>().0)
            .enumerate()
        {
            if before == after {
                continue;
            }
            changed_pixels += 1;
            if before[3] != 0 || after[3] != 0 {
                visible_changed_pixels += 1;
            }
            let (x, y) = (
                index as u32 % self.current.width,
                index as u32 / self.current.width,
            );
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
        Diff {
            asset_id: self.current.asset_id.clone(),
            revision: self.current.revision,
            changed_pixels,
            visible_changed_pixels,
            bounds: (changed_pixels > 0).then(|| Rect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            }),
        }
    }
}
