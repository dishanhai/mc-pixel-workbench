use super::{Document, Workspace, asset_relative, file_relative, linked};
use crate::{Error, Finding, Result, Snapshot, animation, audit, png_io};
use serde::{Deserialize, Serialize};
use std::fs;

const MAX_QUEUE: usize = 64;
const MAX_PEERS: usize = 8;
const DRAFT_ID: &str = "<new PNG draft>";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HealthDraft {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl HealthDraft {
    fn validate(&self) -> Result<()> {
        if self.rgba.len() != png_io::rgba_len(self.width, self.height)? {
            return Err(Error::InvalidEdit(
                "Draft RGBA length does not match its dimensions.".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "scope",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum HealthRequest {
    Selected {
        asset_id: String,
        expected_revision: u64,
        frame: Option<u32>,
    },
    Changed {
        draft: Option<HealthDraft>,
    },
    PreExport {
        asset_id: String,
        expected_revision: u64,
        frame: Option<u32>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Running,
    Paused,
    Cancelled,
    Done,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthAction {
    Pause,
    Resume,
    Cancel,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthReceipt {
    run_id: u64,
    scope: &'static str,
    status: Status,
    total: usize,
    truncated: usize,
    checked: usize,
    unreadable: usize,
    item: Option<Item>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    asset_id: String,
    revision: Option<u64>,
    state: &'static str,
    findings: Vec<Finding>,
    error: Option<Failure>,
    candidate: Option<Candidate>,
    comparisons: Comparisons,
}

#[derive(Serialize)]
struct Failure {
    code: &'static str,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    png_bytes: usize,
    metadata_bytes: Option<usize>,
}

#[derive(Serialize)]
struct Comparisons {
    scope: &'static str,
    checked: usize,
    unreadable: usize,
    truncated: usize,
}

impl Comparisons {
    fn new(scope: &'static str) -> Self {
        Self {
            scope,
            checked: 0,
            unreadable: 0,
            truncated: 0,
        }
    }
}

struct Target {
    asset_id: String,
    revision: Option<u64>,
}

pub struct HealthRun {
    id: u64,
    request: HealthRequest,
    targets: Vec<Target>,
    status: Status,
    omitted: usize,
    checked: usize,
    unreadable: usize,
}

impl HealthRun {
    pub fn start(id: u64, request: HealthRequest, ws: Option<&Workspace>) -> Result<Self> {
        let (targets, omitted) = queue(&request, ws)?;
        let status = if targets.is_empty() {
            Status::Done
        } else {
            Status::Running
        };
        Ok(Self {
            id,
            request,
            targets,
            status,
            omitted,
            checked: 0,
            unreadable: 0,
        })
    }

    pub fn receipt(&self) -> HealthReceipt {
        HealthReceipt {
            run_id: self.id,
            scope: match self.request {
                HealthRequest::Selected { .. } => "selected",
                HealthRequest::Changed { .. } => "changed",
                HealthRequest::PreExport { .. } => "pre-export",
            },
            status: self.status,
            total: self.targets.len(),
            truncated: self.omitted,
            checked: self.checked,
            unreadable: self.unreadable,
            item: None,
        }
    }

    pub fn control(
        &mut self,
        ws: Option<&Workspace>,
        action: HealthAction,
        new_draft: Option<HealthDraft>,
        new_revision: Option<u64>,
    ) -> Result<HealthReceipt> {
        match action {
            HealthAction::Pause if self.status == Status::Running => self.status = Status::Paused,
            HealthAction::Resume if self.status == Status::Paused => {
                // Build first; invalid resume arguments must not replace current run state.
                let request = match &self.request {
                    HealthRequest::Changed { .. } if new_revision.is_none() => {
                        HealthRequest::Changed { draft: new_draft }
                    }
                    HealthRequest::Selected {
                        asset_id,
                        expected_revision,
                        frame,
                    } if new_draft.is_none() => HealthRequest::Selected {
                        asset_id: asset_id.clone(),
                        expected_revision: new_revision.unwrap_or(*expected_revision),
                        frame: *frame,
                    },
                    HealthRequest::PreExport {
                        asset_id,
                        expected_revision,
                        frame,
                    } if new_draft.is_none() => HealthRequest::PreExport {
                        asset_id: asset_id.clone(),
                        expected_revision: new_revision.unwrap_or(*expected_revision),
                        frame: *frame,
                    },
                    _ => {
                        return Err(Error::InvalidEdit(
                            "Unexpected material health resume input.".into(),
                        ));
                    }
                };
                *self = Self::start(self.id, request, ws)?;
            }
            HealthAction::Cancel if matches!(self.status, Status::Running | Status::Paused) => {
                self.status = Status::Cancelled;
                if let HealthRequest::Changed { draft } = &mut self.request {
                    *draft = None;
                }
            }
            _ => {}
        }
        Ok(self.receipt())
    }

    pub fn step(&mut self, ws: Option<&Workspace>) -> HealthReceipt {
        if self.status != Status::Running {
            return self.receipt();
        }
        let pos = self.checked + self.unreadable;
        let target = &self.targets[pos];
        let item = match self.inspect(ws, target, pos) {
            Ok(item) => {
                self.checked += 1;
                item
            }
            Err(err) => {
                self.unreadable += 1;
                Item {
                    asset_id: target.asset_id.clone(),
                    revision: target.revision,
                    state: "unreadable",
                    findings: Vec::new(),
                    error: Some(Failure {
                        code: err.code(),
                        message: err.to_string(),
                    }),
                    candidate: None,
                    comparisons: Comparisons::new("not-run"),
                }
            }
        };
        if self.checked + self.unreadable == self.targets.len() {
            self.status = Status::Done;
            if let HealthRequest::Changed { draft } = &mut self.request {
                *draft = None;
            }
        }
        let mut receipt = self.receipt();
        receipt.item = Some(item);
        receipt
    }

    fn inspect(&self, ws: Option<&Workspace>, target: &Target, pos: usize) -> Result<Item> {
        let mut candidate = None;
        let mut snapshot;
        let mut exact;
        let mut bytes = Vec::new();
        let new = target.asset_id == DRAFT_ID;
        let (frame, export) = match self.request {
            HealthRequest::Selected { frame, .. } => (frame, false),
            HealthRequest::PreExport { frame, .. } => (frame, true),
            HealthRequest::Changed { .. } => (None, false),
        };
        if new {
            let HealthRequest::Changed { draft: Some(draft) } = &self.request else {
                unreachable!()
            };
            snapshot = Snapshot {
                asset_id: DRAFT_ID.into(),
                revision: 0,
                width: draft.width,
                height: draft.height,
                source_bit_depth: 8,
                rgba: draft.rgba.clone(),
                writable: true,
                alpha_writable: true,
                read_only_reason: None,
                dirty: true,
                animation: None,
                animation_error: None,
                timeline: None,
                can_undo: false,
                can_redo: false,
            };
            exact = true;
        } else {
            let workspace = ws.ok_or_else(no_workspace)?;
            let doc = workspace.documents.get(&target.asset_id).ok_or_else(|| {
                Error::InvalidAsset("Open this material again before checking.".into())
            })?;
            doc.check_revision(target.revision.expect("document revision"))?;
            doc.check_disk(&workspace.root)?;
            snapshot = doc.current.clone();
            exact = doc.exact_rgb8;
            if export {
                let payload = doc.export_candidate(frame)?;
                if payload.png.len() as u64 > png_io::MAX_PNG_BYTES
                    || payload
                        .metadata
                        .as_ref()
                        .is_some_and(|meta| meta.len() as u64 > super::MAX_METADATA_BYTES)
                {
                    return Err(Error::Limit(
                        "Export candidate exceeds transfer limits.".into(),
                    ));
                }
                let decoded = png_io::decode(&payload.png)?;
                exact = decoded.exact_rgb8;
                (
                    snapshot.width,
                    snapshot.height,
                    snapshot.source_bit_depth,
                    snapshot.rgba,
                ) = (
                    decoded.width,
                    decoded.height,
                    decoded.source_bit_depth,
                    decoded.rgba,
                );
                snapshot.animation =
                    animation::parse(payload.metadata.as_deref(), snapshot.width, snapshot.height)
                        .map_err(Error::InvalidEdit)?;
                snapshot.animation_error = None;
                candidate = Some(Candidate {
                    png_bytes: payload.png.len(),
                    metadata_bytes: payload.metadata.as_ref().map(|meta| meta.len()),
                });
                bytes = payload.png.into_owned();
            } else if !doc.current.dirty {
                bytes = doc.initial_png.clone();
            }
        };
        if !export {
            if let Some(frame) = frame {
                let anim = snapshot.animation.as_ref().ok_or_else(super::no_timeline)?;
                if frame
                    >= (snapshot.width / anim.frame_width) * (snapshot.height / anim.frame_height)
                {
                    return Err(Error::InvalidEdit(
                        "Selected source frame is out of bounds.".into(),
                    ));
                }
            }
        }
        let mut findings = audit::inspect_frame(&snapshot, !new, if export { None } else { frame });
        if export {
            if let Some(frame) = frame {
                // Candidate ROI is cropped; UI locators always refer to the original sheet.
                let sheet = &ws.expect("export workspace").documents[&target.asset_id].current;
                for finding in &mut findings {
                    for asset in &mut finding.assets {
                        asset.source_frame = Some(frame);
                        let columns = sheet.width / snapshot.width;
                        if let Some(roi) = &mut asset.roi {
                            roi.x += frame % columns * snapshot.width;
                            roi.y += frame / columns * snapshot.height;
                        }
                    }
                }
            }
        }
        let mut comparisons = Comparisons::new("not-run");
        if exact && frame.is_none() {
            if let Some(ws) = ws {
                let (ids, mut stats) = match self.request {
                    HealthRequest::Changed { .. } => {
                        let mut stats = Comparisons::new("changed");
                        stats.truncated = pos.saturating_sub(MAX_PEERS);
                        (
                            self.targets[..pos.min(MAX_PEERS)]
                                .iter()
                                .map(|t| (t.asset_id.clone(), t.revision))
                                .collect(),
                            stats,
                        )
                    }
                    _ => sibling_sample(ws, &target.asset_id)?,
                };
                for (id, rev) in ids {
                    let peer = peer(ws, &id, rev);
                    match peer {
                        Ok(Some((other, raw, opened))) => {
                            stats.checked += 1;
                            if let Some(finding) = audit::health_duplicate(
                                &snapshot, &bytes, !new, &other, &raw, opened,
                            ) {
                                findings.push(finding);
                            }
                        }
                        Ok(None) | Err(_) => stats.unreadable += 1,
                    }
                }
                comparisons = stats;
            }
        }
        Ok(Item {
            asset_id: target.asset_id.clone(),
            revision: target.revision,
            state: "checked",
            findings,
            error: None,
            candidate,
            comparisons,
        })
    }
}

fn no_workspace() -> Error {
    Error::InvalidAsset(
        "Material health needs an open workspace or a standalone new PNG draft.".into(),
    )
}

fn queue(request: &HealthRequest, ws: Option<&Workspace>) -> Result<(Vec<Target>, usize)> {
    match request {
        HealthRequest::Changed { draft } => {
            if let Some(draft) = draft {
                draft.validate()?;
            } else if ws.is_none() {
                return Err(no_workspace());
            }
            let mut targets: Vec<_> = ws
                .into_iter()
                .flat_map(|ws| ws.documents.values())
                .filter(|doc| {
                    doc.current.dirty || doc.timeline.as_ref().is_some_and(super::Timeline::dirty)
                })
                .map(|doc| Target {
                    asset_id: doc.current.asset_id.clone(),
                    revision: Some(doc.current.revision),
                })
                .collect();
            targets.sort_by(|a, b| a.asset_id.cmp(&b.asset_id));
            if draft.is_some() {
                targets.push(Target {
                    asset_id: DRAFT_ID.into(),
                    revision: None,
                });
            }
            let omitted = targets.len().saturating_sub(MAX_QUEUE);
            targets.truncate(MAX_QUEUE);
            Ok((targets, omitted))
        }
        HealthRequest::Selected {
            asset_id,
            expected_revision,
            ..
        }
        | HealthRequest::PreExport {
            asset_id,
            expected_revision,
            ..
        } => {
            if asset_id.len() > 4096 {
                return Err(Error::Limit("Asset path is too long.".into()));
            }
            asset_relative(asset_id)?;
            let workspace = ws.ok_or_else(no_workspace)?;
            let doc = workspace
                .documents
                .get(asset_id)
                .ok_or_else(|| Error::InvalidAsset("Open the selected material first.".into()))?;
            doc.check_revision(*expected_revision)?;
            Ok((
                vec![Target {
                    asset_id: asset_id.clone(),
                    revision: Some(*expected_revision),
                }],
                0,
            ))
        }
    }
}

type PeerId = (String, Option<u64>);
fn sibling_sample(ws: &Workspace, id: &str) -> Result<(Vec<PeerId>, Comparisons)> {
    let file = super::existing_file(&ws.root, &asset_relative(id)?)?;
    let mut stats = Comparisons::new("siblings");
    let Ok(entries) = fs::read_dir(file.parent().expect("workspace asset parent")) else {
        stats.unreadable = 1;
        return Ok((Vec::new(), stats));
    };
    // Limit directory iteration even when a pack puts non-texture files beside the asset.
    let mut peers = Vec::new();
    for (index, entry) in entries.enumerate() {
        if index >= 256 {
            stats.truncated += 1;
            break;
        }
        let Ok(entry) = entry else {
            stats.unreadable += 1;
            continue;
        };
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("png"))
        {
            continue;
        }
        let peer_id = match file_relative(&ws.root, &path) {
            Ok(peer_id) if peer_id == id => continue,
            Ok(peer_id) => peer_id,
            Err(_) => {
                stats.unreadable += 1;
                continue;
            }
        };
        let Ok(meta) = fs::symlink_metadata(&path) else {
            stats.unreadable += 1;
            continue;
        };
        if !meta.is_file() || linked(&meta) {
            stats.unreadable += 1;
            continue;
        }
        peers.push((peer_id, None));
    }
    peers.sort();
    stats.truncated += peers.len().saturating_sub(MAX_PEERS);
    peers.truncate(MAX_PEERS);
    Ok((peers, stats))
}

fn peer(
    ws: &Workspace,
    id: &str,
    expected: Option<u64>,
) -> Result<Option<(Snapshot, Vec<u8>, bool)>> {
    if let Some(doc) = ws.documents.get(id) {
        if let Some(expected) = expected {
            doc.check_revision(expected)?;
        }
        doc.check_disk(&ws.root)?;
        return Ok(doc.exact_rgb8.then(|| {
            (
                doc.current.clone(),
                if doc.current.dirty {
                    Vec::new()
                } else {
                    doc.initial_png.clone()
                },
                true,
            )
        }));
    }
    if expected.is_some() {
        return Ok(None);
    }
    let doc = Document::load(&ws.root, id.into(), 0)?;
    Ok(doc
        .exact_rgb8
        .then_some((doc.current, doc.initial_png, false)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PixelEdit, TimelineAction, publish_new_png};

    fn draft(value: u8) -> HealthDraft {
        HealthDraft {
            width: 2,
            height: 2,
            rgba: [value, 20, 80, 255].repeat(4),
        }
    }

    #[test]
    fn standalone_draft_and_payload_limits() {
        let mut run = HealthRun::start(
            3,
            HealthRequest::Changed {
                draft: Some(draft(200)),
            },
            None,
        )
        .unwrap();
        let r = run.step(None);
        assert!(r.status == Status::Done && r.checked == 1);
        let item = r.item.unwrap();
        assert_eq!(item.asset_id, DRAFT_ID);
        assert!(item.revision.is_none());
        assert_eq!(item.comparisons.scope, "not-run");
        let invalid = HealthDraft {
            width: 2,
            height: 2,
            rgba: vec![0; 15],
        };
        assert!(
            HealthRun::start(
                4,
                HealthRequest::Changed {
                    draft: Some(invalid)
                },
                None
            )
            .is_err()
        );
        let escaped = HealthRequest::Selected {
            asset_id: "../outside.png".into(),
            expected_revision: 1,
            frame: None,
        };
        assert_eq!(
            HealthRun::start(5, escaped, None).err().unwrap().code(),
            "INVALID_ASSET"
        );
    }

    #[test]
    fn pause_resume_rebuilds_and_stale_pending_is_unreadable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("a.png");
        let mut ws = Workspace::new(root).unwrap();
        publish_new_png(&path, 2, 2, &draft(10).rgba).unwrap();
        let initial = ws.open("a.png").unwrap();
        let edited = ws
            .edit(
                "a.png",
                initial.revision,
                &[PixelEdit {
                    x: 0,
                    y: 0,
                    rgba: [255, 0, 0, 255],
                }],
            )
            .unwrap();
        let mut run = HealthRun::start(
            3,
            HealthRequest::Changed {
                draft: Some(draft(100)),
            },
            Some(&ws),
        )
        .unwrap();
        assert_eq!(run.receipt().total, 2);
        assert_eq!(
            run.step(Some(&ws)).item.unwrap().revision,
            Some(edited.revision)
        );
        let paused = run
            .control(Some(&ws), HealthAction::Pause, None, None)
            .unwrap();
        assert!(paused.status == Status::Paused && paused.checked == 1);
        assert!(run.step(Some(&ws)).item.is_none());
        let undone = ws.undo("a.png", edited.revision).unwrap();
        assert!(!undone.dirty);
        let resumed = run
            .control(Some(&ws), HealthAction::Resume, Some(draft(105)), None)
            .unwrap();
        assert!(resumed.status == Status::Running && resumed.total == 1 && resumed.checked == 0);
        assert_eq!(run.step(Some(&ws)).item.unwrap().asset_id, DRAFT_ID);
        let mut run = HealthRun::start(
            4,
            HealthRequest::Selected {
                asset_id: "a.png".into(),
                expected_revision: undone.revision,
                frame: None,
            },
            Some(&ws),
        )
        .unwrap();
        fs::write(&path, b"corrupted").unwrap();
        let failure = run.step(Some(&ws));
        assert_eq!(failure.unreadable, 1);
        assert_eq!(failure.item.unwrap().error.unwrap().code, "EXTERNAL_CHANGE");
        let mut canceled = HealthRun::start(
            5,
            HealthRequest::Changed {
                draft: Some(draft(100)),
            },
            None,
        )
        .unwrap();
        assert!(
            canceled
                .control(None, HealthAction::Cancel, None, None)
                .unwrap()
                .status
                == Status::Cancelled
        );
        assert!(canceled.step(None).item.is_none());
    }

    #[test]
    fn timeline_only_candidate_equals_real_export_and_duplicate_evidence_is_independent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let rgba = [1, 2, 3, 255].repeat(8);
        let meta = br#"{"animation":{"frames":[0,1]},"ldlib":{"other":true}}"#;
        for id in ["a", "b"] {
            publish_new_png(&root.join(format!("{id}.png")), 2, 4, &rgba).unwrap();
            fs::write(root.join(format!("{id}.png.mcmeta")), meta).unwrap();
        }
        fs::write(root.join("broken.png"), b"corrupted").unwrap();
        let mut ws = Workspace::new(root).unwrap();
        let a = ws.open("a.png").unwrap();
        assert_eq!(a.revision, 0);
        let mut selected = HealthRun::start(
            5,
            HealthRequest::Selected {
                asset_id: "a.png".into(),
                expected_revision: a.revision,
                frame: None,
            },
            Some(&ws),
        )
        .unwrap();
        let selected = selected.step(Some(&ws)).item.unwrap();
        assert_eq!(selected.findings[0].assets[0].revision, Some(0));
        assert_eq!(selected.findings[0].assets[1].revision, None);
        let edited = ws
            .edit_timeline("a.png", a.revision, TimelineAction::Duplicate { step: 0 })
            .unwrap();
        assert!(!edited.dirty && edited.timeline.as_ref().unwrap().dirty);
        let changed =
            HealthRun::start(6, HealthRequest::Changed { draft: None }, Some(&ws)).unwrap();
        assert_eq!(changed.targets[0].asset_id, "a.png");
        assert_eq!(changed.targets.len(), 1);
        let mut pre = HealthRun::start(
            7,
            HealthRequest::PreExport {
                asset_id: "a.png".into(),
                expected_revision: edited.revision,
                frame: None,
            },
            Some(&ws),
        )
        .unwrap();
        let item = pre.step(Some(&ws)).item.unwrap();
        assert_eq!(item.comparisons.checked, 1);
        assert_eq!(item.comparisons.unreadable, 1);
        assert_eq!(item.findings[0].evidence["samePngBytes"], true);
        assert_eq!(item.findings[0].evidence["sameKnownAnimationTiming"], false);
        assert_eq!(fs::read(root.join("a.png.mcmeta")).unwrap(), meta);
        assert!(!root.join("export.png").exists());
        let bytes = item.candidate.unwrap();
        ws.export_texture("a.png", edited.revision, &root.join("export.png"), None)
            .unwrap();
        let exported = fs::read(root.join("export.png.mcmeta")).unwrap();
        assert_eq!(bytes.metadata_bytes, Some(exported.len()));
        assert_eq!(
            bytes.png_bytes,
            fs::read(root.join("export.png")).unwrap().len()
        );
        let parsed = animation::parse(Some(&exported), 2, 4).unwrap().unwrap();
        assert_eq!(
            parsed.frames.iter().map(|f| f.index).collect::<Vec<_>>(),
            vec![0, 0, 1]
        );
        assert_eq!(fs::read(root.join("a.png.mcmeta")).unwrap(), meta);
    }
}
