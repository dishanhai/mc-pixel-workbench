use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use texture_core::{
    audit_snapshot, png_region, summarize_palette, PaletteScope, PaletteStore, PixelEdit, Rect,
    Snapshot, Workspace,
};
use texture_link::{
    palette_view::{Page, Scope},
    LinkError, Method, Request,
};

const MAX_EDITS: usize = 512;
const MAX_PROPOSALS: usize = 48;
const MAX_EVIDENCE: usize = 16;
const IMAGE_EDGE: u32 = 96;
static SESSION_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static PROPOSAL_SEQUENCE: AtomicU64 = AtomicU64::new(0);

type LinkResult<T> = Result<T, LinkError>;

fn core_error(error: texture_core::Error) -> LinkError {
    LinkError::new(error.code(), error.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Proposal,
    Draft,
    Rejected,
    Stale,
    Saved,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangedPixel {
    x: u32,
    y: u32,
    before: [u8; 4],
    after: [u8; 4],
    visible: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Evidence {
    source_frames: Vec<u32>,
    changed_pixels: usize,
    visible_changed_pixels: usize,
    bounds: Rect,
    pixels: Vec<ChangedPixel>,
    pixels_truncated: bool,
    timeline_changed: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Proposal {
    session_id: String,
    applied_revision: Option<u64>,
    source_save_revision: Option<u64>,
    proposal_id: String,
    asset_id: String,
    base_revision: u64,
    state: Status,
    revision: Option<u64>,
    saved: bool,
    diff: Evidence,
    #[serde(skip)]
    edits: Vec<PixelEdit>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Activity {
    session_id: String,
    sequence: u64,
    kind: &'static str,
    actor: &'static str,
    asset_id: Option<String>,
    proposal_id: Option<String>,
    revision: Option<u64>,
    base_revision: Option<u64>,
    saved_exact: Option<bool>,
}

pub(crate) struct Inbox {
    key: String,
    epoch: String,
    public_session_id: String,
    seen_cli: bool,
    project_palette_path: Option<PathBuf>,
    entries: Vec<Proposal>,
    activity: std::collections::VecDeque<Activity>,
    activity_sequence: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    query: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum View {
    Summary,
    Region,
    Diff,
    Animation,
    Item,
    Palette,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inspect {
    asset_id: Option<String>,
    view: Option<View>,
    region: Option<Rect>,
    proposal_id: Option<String>,
    step: Option<usize>,
    scope: Option<String>,
    frame_index: Option<u32>,
    offset: Option<usize>,
    limit: Option<usize>,
    snapshot_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Propose {
    asset_id: String,
    base_revision: u64,
    edits: Vec<PixelEdit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Audit {
    asset_id: Option<String>,
    proposal_id: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

pub(crate) struct AuditTask {
    snapshot: Snapshot,
    args: Audit,
    epoch: String,
}

pub(crate) struct AuditStamp {
    pub(crate) asset_id: String,
    pub(crate) revision: u64,
    epoch: String,
    proposal_id: Option<String>,
}

impl AuditTask {
    pub(crate) fn run(self) -> LinkResult<(AuditStamp, Value)> {
        let scope = if self.args.proposal_id.is_some() {
            "candidate_local"
        } else {
            "asset_local"
        };
        let stamp = AuditStamp {
            asset_id: self.snapshot.asset_id.clone(),
            revision: self.snapshot.revision,
            epoch: self.epoch,
            proposal_id: self.args.proposal_id.clone(),
        };
        let findings = audit_snapshot(&self.snapshot);
        let count = findings.len();
        let (findings, next_offset) = page(findings, self.args.offset, self.args.limit, 50)?;
        let result = data(json!({
            "scope":scope,"assetId":stamp.asset_id,"proposalId":self.args.proposal_id,"revision":stamp.revision,
            "findings":findings,"findingCount":count,"nextOffset":next_offset,
        }));
        Ok((stamp, result))
    }
}

enum PaletteInput {
    Pixels(Snapshot, Scope),
    Project(PathBuf),
}

pub(crate) struct PaletteTask {
    input: PaletteInput,
    page: Page,
    epoch: String,
}

pub(crate) struct PaletteStamp {
    epoch: String,
    asset_revision: Option<(String, u64, bool)>,
}

impl PaletteTask {
    pub(crate) fn run(self) -> LinkResult<(PaletteStamp, Value)> {
        let (asset_revision, result) = match self.input {
            PaletteInput::Pixels(snapshot, scope) => {
                let id = self.page.pixels_snapshot(
                    &self.epoch,
                    &snapshot.asset_id,
                    snapshot.revision,
                    snapshot.dirty,
                    scope,
                )?;
                let pixel_scope = match scope {
                    Scope::Frame(frame_index) => PaletteScope::Frame { frame_index },
                    Scope::SourceSheet => PaletteScope::SourceSheet,
                    Scope::Project => unreachable!(),
                };
                let summary = summarize_palette(&snapshot, pixel_scope).map_err(core_error)?;
                let count = summary.colors.len();
                let (colors, next) = self.page.select(summary.colors.into_iter(), count)?;
                let result = json!({
                    "assetId": snapshot.asset_id, "revision": snapshot.revision,
                    "source": if snapshot.dirty { "draft" } else { "saved" },
                    "scope": scope.name(), "sourceFrame": scope.source_frame(), "snapshotId": id,
                    "totalPixels": summary.total_pixels, "transparentPixels": summary.transparent_pixels,
                    "distinctVisibleColors": summary.distinct_visible_colors,
                    "colors": colors, "nextOffset": next,
                });
                (
                    Some((snapshot.asset_id, snapshot.revision, snapshot.dirty)),
                    result,
                )
            }
            PaletteInput::Project(path) => {
                let store = PaletteStore::open(path).map_err(|error| {
                    LinkError::new(
                        error.code(),
                        "Could not read the saved project palette. See the Workbench.",
                    )
                })?;
                let snapshot = store.snapshot();
                let id = self
                    .page
                    .snapshot(&self.epoch, ("project", &snapshot.revision))?;
                let groups = &snapshot.palette.groups;
                let count = groups
                    .iter()
                    .map(|group| group.swatches.len())
                    .sum::<usize>();
                let swatches = groups
                    .iter()
                    .flat_map(|group| group.swatches.iter().map(move |swatch| (group, swatch)));
                let (swatches, next) = self.page.select(swatches, count)?;
                let swatches: Vec<_> = swatches.into_iter().map(|(group, swatch)| {
                    json!({"groupId":group.id, "id":swatch.id, "name":swatch.name, "rgba":swatch.rgba})
                }).collect();
                let groups: Vec<_> = groups.iter().map(|group| {
                    json!({"id":group.id, "name":group.name, "swatchCount":group.swatches.len()})
                }).collect();
                (
                    None,
                    json!({
                        "source":"saved", "scope":"project", "paletteRevision":snapshot.revision,
                        "schemaVersion":snapshot.palette.schema_version,
                        "snapshotId":id, "groups":groups, "swatches":swatches, "swatchCount":count,
                        "nextOffset":next,
                    }),
                )
            }
        };
        let stamp = PaletteStamp {
            epoch: self.epoch,
            asset_revision,
        };
        Ok((stamp, data(result)))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Lookup {
    proposal_id: String,
}

impl Inbox {
    pub(crate) fn new(key: String) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = SESSION_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        use std::hash::{BuildHasher, RandomState};
        Self {
            key,
            epoch: format!("{:x}_{now:x}_{id:x}", std::process::id()),
            public_session_id: format!("session_{:016x}", RandomState::new().hash_one(id)),
            seen_cli: false,
            project_palette_path: None,
            entries: Vec::new(),
            activity: Default::default(),
            activity_sequence: 0,
        }
    }

    pub(crate) fn activity(&self) -> Vec<Activity> {
        self.activity.iter().cloned().collect()
    }

    pub(crate) fn record(&mut self, kind: &'static str, actor: &'static str, receipt: &Value) {
        let string = |key| receipt[key].as_str().map(str::to_owned);
        self.activity_sequence += 1;
        self.activity.push_front(Activity {
            session_id: self.public_session_id.clone(),
            sequence: self.activity_sequence,
            kind,
            actor,
            asset_id: string("assetId"),
            proposal_id: string("proposalId"),
            revision: receipt["revision"].as_u64(),
            base_revision: receipt["baseRevision"].as_u64(),
            saved_exact: (kind == "source_save")
                .then(|| receipt["saved"].as_bool())
                .flatten(),
        });
        self.activity.truncate(32);
    }

    pub(crate) fn set_project_palette_path(&mut self, path: Option<PathBuf>) {
        self.project_palette_path = path;
    }

    pub(crate) fn is_palette_request(request: &Request) -> bool {
        request.method == Method::Inspect && request.params["view"] == "palette"
    }

    pub(crate) fn prepare_palette(
        &self,
        workspace: &mut Workspace,
        mut request: Request,
    ) -> LinkResult<PaletteTask> {
        self.authorize(&mut request)?;
        let args: Inspect = decode(request.params)?;
        if args.proposal_id.is_some() || args.region.is_some() || args.step.is_some() {
            return Err(LinkError::new(
                "INVALID_PALETTE_QUERY",
                "Palette inspection uses the working texture, not a candidate, crop, or playback step.",
            ));
        }
        let scope = Scope::parse(args.scope.as_deref(), args.frame_index)?;
        let page = Page::new(args.offset, args.limit, args.snapshot_id)?;
        let input = match scope {
            Scope::Project => {
                if args.asset_id.is_some() {
                    return Err(LinkError::new(
                        "INVALID_PALETTE_QUERY",
                        "The project palette comes from the shared workspace. Omit assetId.",
                    ));
                }
                let path = self.project_palette_path.clone().ok_or_else(|| {
                    LinkError::new(
                        "PROJECT_PALETTE_UNAVAILABLE",
                        "No saved project palette is available for this desktop workspace.",
                    )
                })?;
                PaletteInput::Project(path)
            }
            Scope::Frame(_) | Scope::SourceSheet => {
                let asset_id = args
                    .asset_id
                    .as_deref()
                    .ok_or_else(|| LinkError::new("INVALID_ASSET", "Choose a texture assetId."))?;
                let snapshot = workspace.open(asset_id).map_err(core_error)?;
                PaletteInput::Pixels(snapshot, scope)
            }
        };
        Ok(PaletteTask {
            input,
            page,
            epoch: self.epoch.clone(),
        })
    }

    pub(crate) fn validate_palette(
        &self,
        workspace: &Workspace,
        stamp: &PaletteStamp,
    ) -> LinkResult<()> {
        if self.epoch != stamp.epoch {
            return Err(LinkError::new(
                "STALE_LINK_SESSION",
                "The desktop workspace changed during palette inspection. Reconnect the MCP client.",
            ));
        }
        if let Some((asset, revision, dirty)) = stamp.asset_revision.as_ref() {
            let current = workspace.verified_snapshot(asset).map_err(core_error)?;
            if current.map(|s| (s.revision, s.dirty)) != Some((*revision, *dirty)) {
                return Err(LinkError::new(
                    "STALE_PALETTE_SNAPSHOT",
                    "The texture changed during palette inspection. Request its first page again.",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn seen_cli(&self) -> bool {
        self.seen_cli
    }

    pub(crate) fn validate_audit(
        &self,
        workspace: &Workspace,
        stamp: &AuditStamp,
    ) -> LinkResult<()> {
        if self.epoch != stamp.epoch {
            return Err(LinkError::new(
                "STALE_LINK_SESSION",
                "The desktop workspace changed during the audit. Reconnect the MCP client.",
            ));
        }
        if workspace.verified_snapshot(&stamp.asset_id).map_err(core_error)?
            .map(|doc| doc.revision) != Some(stamp.revision) {
            return Err(LinkError::new(
                "STALE_REVISION",
                "The document changed while the audit was running; inspect and retry.",
            ));
        }
        if let Some(id) = &stamp.proposal_id {
            self.pending(id)?;
        }
        Ok(())
    }

    pub(crate) fn refresh_pending(&mut self, workspace: &Workspace) -> bool {
        let mut changed = false;
        for proposal in self
            .entries
            .iter_mut()
            .filter(|p| p.state == Status::Proposal)
        {
            let revision = workspace.cached_revision(&proposal.asset_id);
            if revision != Some(proposal.base_revision) {
                proposal.state = Status::Stale;
                proposal.revision = revision;
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn entries(&self) -> &[Proposal] {
        &self.entries
    }

    pub(crate) fn detail(&self, id: &str) -> LinkResult<(&Proposal, &[PixelEdit])> {
        let proposal = self.entry(id)?;
        Ok((proposal, &proposal.edits))
    }

    fn entry(&self, id: &str) -> LinkResult<&Proposal> {
        self.entries
            .iter()
            .find(|p| p.proposal_id == id)
            .ok_or_else(|| {
                LinkError::new(
                    "UNKNOWN_PROPOSAL",
                    "No proposal with this ID in the current desktop session.",
                )
            })
    }

    fn pending(&self, id: &str) -> LinkResult<&Proposal> {
        let proposal = self.entry(id)?;
        if proposal.state == Status::Stale {
            return Err(LinkError::new(
                "STALE_REVISION",
                "The source revision is no longer available. Inspect and propose again.",
            ));
        }
        if proposal.state != Status::Proposal {
            return Err(LinkError::new(
                "PROPOSAL_NOT_PENDING",
                "The proposal is no longer pending. Read its status.",
            ));
        }
        Ok(proposal)
    }

    pub(crate) fn source_conflict(&mut self, asset_id: &str) {
        for proposal in self.entries.iter_mut().filter(|p| {
            p.asset_id == asset_id && matches!(p.state, Status::Proposal | Status::Draft)
        }) {
            proposal.state = Status::Stale;
        }
    }

    pub(crate) fn observe(&mut self, doc: &Snapshot, saved: bool) {
        let mut save_receipts = Vec::new();
        for proposal in self
            .entries
            .iter_mut()
            .filter(|p| p.asset_id == doc.asset_id)
        {
            let observed_save = saved
                && !doc.dirty
                && proposal.applied_revision.is_some()
                && proposal.source_save_revision.is_none();
            if observed_save {
                // First explicit source PNG save after application, never export or sidecar save.
                proposal.source_save_revision = Some(doc.revision);
            }
            if proposal.state == Status::Proposal && proposal.base_revision != doc.revision {
                proposal.state = Status::Stale;
                proposal.revision = Some(doc.revision);
            } else if proposal.state == Status::Draft {
                if proposal.applied_revision != Some(doc.revision)
                    || !proposal
                        .edits
                        .iter()
                        .all(|edit| pixel(doc, edit.x, edit.y) == Some(edit.rgba))
                {
                    proposal.state = Status::Stale;
                    proposal.revision = Some(doc.revision);
                } else if saved && !doc.dirty {
                    proposal.state = Status::Saved;
                    proposal.revision = Some(doc.revision);
                    proposal.saved = true;
                }
            }
            if observed_save {
                let mut receipt = json!(proposal);
                receipt["revision"] = json!(doc.revision);
                save_receipts.push(receipt);
            }
        }
        for receipt in save_receipts {
            self.record("source_save", "user", &receipt);
        }
    }

    pub(crate) fn apply(
        &mut self,
        workspace: &mut Workspace,
        id: &str,
        asset_id: &str,
        revision: u64,
    ) -> LinkResult<Snapshot> {
        self.refresh_pending(workspace);
        let proposal = self.pending(id)?;
        if proposal.asset_id != asset_id || proposal.base_revision != revision {
            return Err(LinkError::new(
                "STALE_REVISION",
                "Open and review the proposal on its current source revision.",
            ));
        }
        let result = workspace.edit(asset_id, revision, &proposal.edits);
        if matches!(
            &result,
            Err(texture_core::Error::StaleRevision { .. } | texture_core::Error::ExternalChange)
        ) {
            if let Some(proposal) = self.entries.iter_mut().find(|p| p.proposal_id == id) {
                proposal.state = Status::Stale;
            }
        }
        let snapshot = result.map_err(core_error)?;
        if let Some(proposal) = self.entries.iter_mut().find(|p| p.proposal_id == id) {
            proposal.applied_revision = Some(snapshot.revision);
            proposal.state = Status::Draft;
            proposal.revision = Some(snapshot.revision);
        }
        self.observe(&snapshot, false);
        let receipt = json!(self.entry(id)?);
        self.record("adopt", "user", &receipt);
        Ok(snapshot)
    }

    pub(crate) fn reject(&mut self, id: &str) -> LinkResult<()> {
        self.pending(id)?;
        if let Some(proposal) = self.entries.iter_mut().find(|p| p.proposal_id == id) {
            proposal.state = Status::Rejected;
        }
        let receipt = json!(self.entry(id)?);
        self.record("reject", "user", &receipt);
        Ok(())
    }

    pub(crate) fn dispatch(
        &mut self,
        workspace: &mut Workspace,
        mut request: Request,
    ) -> LinkResult<Value> {
        request.require_workspace(Some(&self.key))?;
        if matches!(request.method, Method::Probe) {
            self.seen_cli = true;
            return Ok(data(
                json!({"mode":"desktop", "connected":true, "workspaceSession":self.epoch}),
            ));
        }
        if Self::is_palette_request(&request) {
            let (stamp, result) = self.prepare_palette(workspace, request)?.run()?;
            self.validate_palette(workspace, &stamp)?;
            return Ok(result);
        }
        self.authorize(&mut request)?;
        self.refresh_pending(workspace);
        match request.method {
            Method::Probe => unreachable!(),
            Method::List => {
                let args: List = decode(request.params)?;
                let filter = args.query.unwrap_or_default().to_ascii_lowercase();
                let assets = workspace
                    .list_assets()
                    .map_err(core_error)?
                    .into_iter()
                    .filter(|asset| asset.asset_id.to_ascii_lowercase().contains(&filter))
                    .collect();
                let (assets, next_offset) = page(assets, args.offset, args.limit, 100)?;
                Ok(data(
                    json!({"assets": assets, "nextOffset": next_offset, "mode": "desktop", "diskSaveEnabled": false, "sessionId": self.public_session_id, "capabilities":{"commitMode":"status_only","maxEditPixels":MAX_EDITS,"previewEdgePx":IMAGE_EDGE,"diffSampleLimit":MAX_EVIDENCE,"auditScope":"asset_or_proposal"}}),
                ))
            }
            Method::Inspect => self.inspect(workspace, decode(request.params)?),
            Method::Audit => {
                let (_, result) = self
                    .prepare_audit_args(workspace, decode(request.params)?)?
                    .run()?;
                Ok(result)
            }
            Method::Propose => self.propose(workspace, decode(request.params)?),
            Method::ProposalStatus => {
                let args: Lookup = decode(request.params)?;
                Ok(data(json!(self.entry(&args.proposal_id)?)))
            }
        }
    }

    fn authorize(&self, request: &mut Request) -> LinkResult<()> {
        request.require_workspace(Some(&self.key))?;
        let session = request
            .params
            .as_object_mut()
            .and_then(|map| map.remove("workspaceSession"));
        if session.as_ref().and_then(Value::as_str) != Some(self.epoch.as_str()) {
            return Err(LinkError::new(
                "STALE_LINK_SESSION",
                "The desktop session changed. Reconnect the MCP client.",
            ));
        }
        Ok(())
    }

    pub(crate) fn prepare_audit(
        &mut self,
        workspace: &mut Workspace,
        mut request: Request,
    ) -> LinkResult<AuditTask> {
        self.authorize(&mut request)?;
        self.refresh_pending(workspace);
        self.prepare_audit_args(workspace, decode(request.params)?)
    }

    fn propose(&mut self, workspace: &mut Workspace, mut args: Propose) -> LinkResult<Value> {
        if !(1..=MAX_EDITS).contains(&args.edits.len()) {
            return Err(LinkError::new(
                "INVALID_EDITS",
                "Supply 1 through 512 explicit source pixels in desktop mode.",
            ));
        }
        args.edits.sort_unstable_by_key(|p| (p.y, p.x));
        if args
            .edits
            .windows(2)
            .any(|pair| (pair[0].x, pair[0].y) == (pair[1].x, pair[1].y))
        {
            return Err(LinkError::new(
                "INVALID_EDITS",
                "Duplicate pixel coordinates are ambiguous.",
            ));
        }
        let source = workspace.open(&args.asset_id).map_err(core_error)?;
        let preview = workspace
            .preview(&args.asset_id, args.base_revision, &args.edits)
            .map_err(core_error)?;
        let diff = difference(&source, &preview, &mut args.edits)?;
        if self.entries.len() >= MAX_PROPOSALS {
            let index = self
                .entries
                .iter()
                .position(|p| matches!(p.state, Status::Stale | Status::Rejected | Status::Saved))
                .ok_or_else(|| {
                    LinkError::new(
                        "PROPOSAL_LIMIT",
                        "Finish reviewing the current proposals in the desktop app.",
                    )
                })?;
            self.entries.remove(index);
        }
        let counter = PROPOSAL_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let proposal = Proposal {
            session_id: self.public_session_id.clone(),
            applied_revision: None,
            source_save_revision: None,
            proposal_id: format!("p_{now:x}_{counter:x}"),
            asset_id: source.asset_id,
            base_revision: source.revision,
            state: Status::Proposal,
            revision: None,
            saved: false,
            diff,
            edits: args.edits,
        };
        let receipt = data(json!(proposal));
        self.entries.push(proposal);
        Ok(receipt)
    }

    fn inspect(&self, workspace: &mut Workspace, args: Inspect) -> LinkResult<Value> {
        if args.scope.is_some()
            || args.frame_index.is_some()
            || args.offset.is_some()
            || args.limit.is_some()
            || args.snapshot_id.is_some()
        {
            return Err(LinkError::new(
                "INVALID_PALETTE_QUERY",
                "Palette options require view: palette.",
            ));
        }
        let asset = args
            .asset_id
            .as_deref()
            .ok_or_else(|| LinkError::new("INVALID_ASSET", "Choose a texture assetId."))?;
        let source = workspace.open(asset).map_err(core_error)?;
        let proposal = args
            .proposal_id
            .as_deref()
            .map(|id| self.pending(id))
            .transpose()?;
        let candidate = proposal
            .map(|p| candidate(workspace, p, Some(&source.asset_id)))
            .transpose()?;
        let viewed = candidate.as_ref().unwrap_or(&source);
        let mut info = metadata(viewed);
        info["sessionId"] = json!(self.public_session_id);
        info["proposalId"] = json!(args.proposal_id);
        let mut images = Vec::new();
        match args.view.unwrap_or(View::Summary) {
            View::Palette => unreachable!(),
            View::Summary => {}
            View::Region => {
                let region = crop(viewed, args.region, None)?;
                info["region"] = json!(region);
                info["images"] = json!(["source_region"]);
                images.push(image(viewed, region)?);
            }
            View::Diff => {
                let workspace_diff = if proposal.is_none() {
                    Some(workspace.diff(&source.asset_id).map_err(core_error)?)
                } else {
                    None
                };
                let bounds = proposal
                    .map(|p| p.diff.bounds)
                    .or_else(|| workspace_diff.as_ref().and_then(|d| d.bounds));
                let region = crop(viewed, args.region, bounds)?;
                info["region"] = json!(region);
                if let Some(proposal) = proposal {
                    info["diff"] = json!(proposal.diff);
                    info["images"] = json!(["before_region", "candidate_region"]);
                    images.push(image(&source, region)?);
                } else {
                    info["diff"] = json!(workspace_diff);
                    info["images"] = json!(["working_region"]);
                }
                images.push(image(viewed, region)?);
            }
            View::Animation => {
                if let Some(animation) = &viewed.animation {
                    let step = args.step.unwrap_or(0);
                    let frame = animation.frames.get(step).ok_or_else(|| {
                        LinkError::new(
                            "INVALID_STEP",
                            "Playback step is outside the animation sequence.",
                        )
                    })?;
                    let columns = viewed.width / animation.frame_width;
                    let region = crop(
                        viewed,
                        Some(Rect {
                            x: (frame.index % columns) * animation.frame_width,
                            y: (frame.index / columns) * animation.frame_height,
                            width: animation.frame_width.min(IMAGE_EDGE),
                            height: animation.frame_height.min(IMAGE_EDGE),
                        }),
                        None,
                    )?;
                    info["preview"] = json!({
                        "backend":"source_sheet", "inGame":false, "kind":"source_frame",
                        "step":step, "sourceFrame":frame.index,
                        "startTick":animation.frames[..step].iter().map(|f| u64::from(f.time)).sum::<u64>(),
                        "durationTicks":frame.time,
                    });
                    info["preview"]["timingSource"] =
                        json!(if viewed.timeline.as_ref().is_some_and(|t| t.dirty) {
                            "draft"
                        } else {
                            "saved"
                        });
                    info["preview"]["pixelSource"] = json!(if candidate.is_some() {
                        "proposal"
                    } else if viewed.dirty {
                        "draft"
                    } else {
                        "saved"
                    });
                    info["preview"]["explicitDurationTicks"] = json!(viewed
                        .timeline
                        .as_ref()
                        .and_then(|t| t.overrides.get(step).copied().flatten()));
                    info["region"] = json!(region);
                    info["images"] = json!(["source_frame_region"]);
                    images.push(image(viewed, region)?);
                } else {
                    info["preview"] = json!({"backend":"unavailable","inGame":false,"reason":"No valid .png.mcmeta animation."});
                }
            }
            View::Item => {
                info["preview"] = json!({"backend":"unavailable","inGame":false,"reason":"No Minecraft item renderer is attached. Use region for source pixels."});
            }
        }
        Ok(json!({"data": info, "images": images}))
    }

    fn prepare_audit_args(&self, workspace: &mut Workspace, args: Audit) -> LinkResult<AuditTask> {
        let snapshot = if let Some(id) = &args.proposal_id {
            candidate(workspace, self.pending(id)?, args.asset_id.as_deref())?
        } else if let Some(asset) = &args.asset_id {
            workspace.open(asset).map_err(core_error)?
        } else {
            return Err(LinkError::new("DESKTOP_AUDIT_REQUIRES_ASSET",
                "Choose one asset or proposal. Close this workspace and use explicit headless mode for a pack audit."));
        };
        Ok(AuditTask {
            snapshot,
            args,
            epoch: self.epoch.clone(),
        })
    }
}

fn candidate(
    workspace: &mut Workspace,
    proposal: &Proposal,
    asset: Option<&str>,
) -> LinkResult<Snapshot> {
    if asset.is_some_and(|asset| asset != proposal.asset_id) {
        return Err(LinkError::new(
            "ASSET_MISMATCH",
            "Proposal belongs to a different source sheet.",
        ));
    }
    workspace
        .preview(&proposal.asset_id, proposal.base_revision, &proposal.edits)
        .map_err(core_error)
}

fn pixel(doc: &Snapshot, x: u32, y: u32) -> Option<[u8; 4]> {
    if x >= doc.width || y >= doc.height {
        return None;
    }
    let index = (y as usize * doc.width as usize + x as usize) * 4;
    doc.rgba.get(index..index + 4)?.try_into().ok()
}

fn difference(
    source: &Snapshot,
    preview: &Snapshot,
    edits: &mut Vec<PixelEdit>,
) -> LinkResult<Evidence> {
    edits.retain(|p| pixel(source, p.x, p.y) != pixel(preview, p.x, p.y));
    if edits.is_empty() {
        return Err(LinkError::new(
            "NO_CHANGES",
            "These pixels already match the current draft.",
        ));
    }
    let mut frames = std::collections::BTreeSet::new();
    let mut evidence = Vec::new();
    let mut visible = 0;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (source.width, source.height, 0, 0);
    for edit in edits.iter() {
        frames.insert(source.animation.as_ref().map_or(0, |a| {
            (edit.y / a.frame_height) * (source.width / a.frame_width) + edit.x / a.frame_width
        }));
        let before = pixel(source, edit.x, edit.y)
            .ok_or_else(|| LinkError::new("INVALID_EDITS", "Pixel is outside the source sheet."))?;
        let after = edit.rgba;
        let change_visible = before[3] != 0 || after[3] != 0;
        visible += usize::from(change_visible);
        if evidence.len() < MAX_EVIDENCE {
            evidence.push(ChangedPixel {
                x: edit.x,
                y: edit.y,
                before,
                after,
                visible: change_visible,
            });
        }
        min_x = min_x.min(edit.x);
        min_y = min_y.min(edit.y);
        max_x = max_x.max(edit.x);
        max_y = max_y.max(edit.y);
    }
    Ok(Evidence {
        source_frames: frames.into_iter().collect(),
        changed_pixels: edits.len(),
        visible_changed_pixels: visible,
        bounds: Rect {
            x: min_x,
            y: min_y,
            width: max_x - min_x + 1,
            height: max_y - min_y + 1,
        },
        pixels: evidence,
        pixels_truncated: edits.len() > MAX_EVIDENCE,
        timeline_changed: false,
    })
}

fn decode<T: DeserializeOwned>(value: Value) -> LinkResult<T> {
    serde_json::from_value(value)
        .map_err(|_| LinkError::new("INVALID_PARAMS", "Invalid desktop MCP parameters."))
}

fn data(value: Value) -> Value {
    json!({"data": value, "images": []})
}

fn page<T>(
    items: Vec<T>,
    offset: Option<usize>,
    limit: Option<usize>,
    max: usize,
) -> LinkResult<(Vec<T>, Option<usize>)> {
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(25);
    if !(1..=max).contains(&limit) {
        return Err(LinkError::new(
            "INVALID_PAGE",
            format!("Limit must be between 1 and {max}."),
        ));
    }
    let end = offset.saturating_add(limit);
    let next = (end < items.len()).then_some(end);
    Ok((items.into_iter().skip(offset).take(limit).collect(), next))
}

fn metadata(snapshot: &Snapshot) -> Value {
    let animation = snapshot.animation.as_ref().map(|value| {
        json!({
            "frameWidth":value.frame_width, "frameHeight":value.frame_height,
            "stepCount":value.frames.len(), "frames": &value.frames[..value.frames.len().min(128)],
            "framesTruncated":value.frames.len() > 128, "interpolate":value.interpolate
        })
    });
    json!({
        "assetId":snapshot.asset_id, "revision":snapshot.revision, "width":snapshot.width, "height":snapshot.height,
        "writable":snapshot.writable,"alphaWritable":snapshot.alpha_writable,"readOnlyReason":snapshot.read_only_reason,
        "dirty":snapshot.dirty,"animation":animation,"animationError":snapshot.animation_error,
    })
}

fn crop(doc: &Snapshot, region: Option<Rect>, bounds: Option<Rect>) -> LinkResult<Rect> {
    let rect = region.unwrap_or_else(|| {
        let x = bounds.map(|b| b.x).unwrap_or(0);
        let y = bounds.map(|b| b.y).unwrap_or(0);
        Rect {
            x,
            y,
            width: (doc.width - x).min(IMAGE_EDGE),
            height: (doc.height - y).min(IMAGE_EDGE),
        }
    });
    if rect.width == 0
        || rect.height == 0
        || rect.width > IMAGE_EDGE
        || rect.height > IMAGE_EDGE
        || rect.x.checked_add(rect.width).is_none_or(|x| x > doc.width)
        || rect
            .y
            .checked_add(rect.height)
            .is_none_or(|y| y > doc.height)
    {
        return Err(LinkError::new(
            "INVALID_REGION",
            "Select a region wholly inside the source or frame, no greater than 96 by 96.",
        ));
    }
    Ok(rect)
}

fn image(doc: &Snapshot, region: Rect) -> LinkResult<String> {
    let png = png_region(doc, region).map_err(core_error)?;
    if png.len() > 48 * 1024 {
        return Err(LinkError::new(
            "PREVIEW_TOO_LARGE",
            "Request a smaller source region.",
        ));
    }
    Ok(STANDARD.encode(png))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const ASSET: &str = "lumen_lamp.png";
    const PNG: &[u8] = include_bytes!(
        "../../../../fixtures/sample-pack/assets/workbench/textures/block/lumen_lamp.png"
    );

    fn workspace() -> (tempfile::TempDir, Workspace) {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(ASSET), PNG).unwrap();
        let workspace = Workspace::new(root.path()).unwrap();
        (root, workspace)
    }

    fn propose(inbox: &mut Inbox, workspace: &mut Workspace, inputs: Value) -> String {
        let mut inputs = inputs;
        inputs["workspaceSession"] = json!(inbox.epoch);
        let value = inbox
            .dispatch(
                workspace,
                Request {
                    workspace_key: inbox.key.clone(),
                    method: Method::Propose,
                    params: inputs,
                },
            )
            .unwrap();
        value["data"]["proposalId"].as_str().unwrap().to_owned()
    }

    #[test]
    fn proposal_preview_status_apply_undo_and_save_are_separate() {
        let (root, mut ws) = workspace();
        let mut inbox = Inbox::new("fixture".into());
        let old = ws.open(ASSET).unwrap();
        let edited = [111, 123, 135, 255];
        let offer = json!({"assetId":ASSET,"baseRevision":0,"edits":[{"x":2,"y":2,"rgba":edited}]});
        let id = propose(&mut inbox, &mut ws, offer);
        assert_eq!(inbox.entry(&id).unwrap().diff.changed_pixels, 1);
        assert_eq!(inbox.entry(&id).unwrap().state, Status::Proposal);
        let selection = json!({"workspaceSession": inbox.epoch, "assetId":ASSET, "view":"diff", "proposalId":id});
        let reply = inbox
            .dispatch(
                &mut ws,
                Request {
                    workspace_key: inbox.key.clone(),
                    method: Method::Inspect,
                    params: selection,
                },
            )
            .unwrap();
        assert_eq!(reply["images"].as_array().unwrap().len(), 2);
        assert_eq!(fs::read(root.path().join(ASSET)).unwrap(), PNG);
        assert_eq!(ws.open(ASSET).unwrap().rgba, old.rgba);
        let after = inbox.apply(&mut ws, &id, ASSET, 0).unwrap();
        assert_eq!(after.revision, 1);
        assert_eq!(pixel(&after, 2, 2), Some(edited));
        assert_eq!(inbox.entry(&id).unwrap().state, Status::Draft);
        assert_eq!(fs::read(root.path().join(ASSET)).unwrap(), PNG);
        let undone = ws.undo(ASSET, after.revision).unwrap();
        inbox.observe(&undone, false);
        assert_eq!(undone.rgba, old.rgba);
        assert_eq!(inbox.entry(&id).unwrap().state, Status::Stale);
        let id = propose(
            &mut inbox,
            &mut ws,
            json!({"assetId":ASSET,"baseRevision":undone.revision,"edits":[{"x":2,"y":2,"rgba":edited}]}),
        );
        let applied = inbox.apply(&mut ws, &id, ASSET, undone.revision).unwrap();
        let persisted = ws.save(ASSET, applied.revision).unwrap();
        inbox.observe(&persisted, true);
        assert_eq!(inbox.entry(&id).unwrap().state, Status::Saved);
        assert_ne!(fs::read(root.path().join(ASSET)).unwrap(), PNG);
    }

    #[test]
    fn source_saves_after_later_edits_are_not_exact_proposal_saves() {
        let (root, mut ws) = workspace();
        // 16x48 sheet: source F0 is unplayed, F1 appears twice.
        fs::write(
            root.path().join(format!("{ASSET}.mcmeta")),
            r#"{"animation":{"width":16,"height":16,"frames":[1,1]}}"#,
        )
        .unwrap();
        let mut inbox = Inbox::new("receipt".into());
        let mut edits: Vec<_> = (0..16)
            .map(|x| json!({"x":x,"y":0,"rgba":[3,2,1,170]}))
            .collect();
        edits.push(json!({"x":0,"y":16,"rgba":[3,2,1,170]}));
        let id = propose(
            &mut inbox,
            &mut ws,
            json!({"assetId":ASSET,"baseRevision":0,"edits":edits}),
        );
        let staged = inbox.entry(&id).unwrap();
        assert_eq!(staged.session_id, inbox.public_session_id);
        assert_eq!(staged.diff.source_frames, vec![0, 1]);
        assert!(staged.diff.pixels_truncated);
        let b = inbox.apply(&mut ws, &id, ASSET, 0).unwrap();
        let c = ws
            .edit(
                ASSET,
                b.revision,
                &[PixelEdit {
                    x: 0,
                    y: 0,
                    rgba: [5, 4, 3, 2],
                }],
            )
            .unwrap();
        inbox.observe(&c, false);
        let persisted = ws.save(ASSET, c.revision).unwrap();
        inbox.observe(&persisted, true);
        let p = inbox.entry(&id).unwrap();
        assert_eq!(p.applied_revision, Some(b.revision));
        assert_eq!(p.source_save_revision, Some(c.revision));
        assert_eq!(p.state, Status::Stale);
        assert!(!p.saved);
        let activities = inbox.activity();
        assert_eq!(activities[0].kind, "source_save");
        assert_eq!(activities[0].actor, "user");
        assert_eq!(activities[0].revision, Some(c.revision));
        assert_eq!(activities[0].saved_exact, Some(false));
        assert_eq!(activities[1].kind, "adopt");
    }

    #[test]
    fn activity_is_bounded_scoped_and_sanitized() {
        let mut inbox = Inbox::new("private-key".into());
        let supplied = json!({"assetId":ASSET,"revision":3,"workspaceSession":inbox.epoch,"workspaceKey":inbox.key,"secret":"omitted"});
        for _ in 0..34 {
            inbox.record("inspect", "mcp", &supplied);
        }
        let entries = inbox.activity();
        assert_eq!(entries.len(), 32);
        assert_eq!(entries[0].sequence, 34);
        assert_eq!(entries[31].sequence, 3);
        assert_eq!(entries[0].revision, Some(3));
        let serialized = json!(entries[0]).to_string();
        assert!(!serialized.contains(&inbox.epoch));
        assert!(!serialized.contains(&inbox.key));
        assert!(!serialized.contains("omitted"));
        assert!(Inbox::new("private-key".into()).activity().is_empty());
    }

    #[test]
    fn rejects_old_epochs_and_proposals_on_new_editor_revision() {
        let (_root, mut ws) = workspace();
        let mut inbox = Inbox::new("fixture".into());
        let prior_epoch = inbox.epoch.clone();
        let id = propose(
            &mut inbox,
            &mut ws,
            json!({"assetId":ASSET,"baseRevision":0,"edits":[{"x":3,"y":3,"rgba":[2,9,14,255]}]}),
        );
        let new_draft = ws
            .edit(
                ASSET,
                0,
                &[PixelEdit {
                    x: 3,
                    y: 4,
                    rgba: [14, 20, 21, 255],
                }],
            )
            .unwrap();
        inbox.observe(&new_draft, false);
        assert_eq!(inbox.entry(&id).unwrap().state, Status::Stale);
        assert!(inbox.apply(&mut ws, &id, ASSET, 0).is_err());
        let mut reopened = Inbox::new("fixture".into());
        assert_eq!(
            reopened
                .dispatch(
                    &mut ws,
                    Request {
                        workspace_key: "fixture".into(),
                        method: Method::List,
                        params: json!({"workspaceSession":prior_epoch})
                    }
                )
                .unwrap_err()
                .code,
            "STALE_LINK_SESSION"
        );
        assert_eq!(
            reopened
                .dispatch(
                    &mut ws,
                    Request {
                        workspace_key: "other".into(),
                        method: Method::Probe,
                        params: json!({})
                    }
                )
                .unwrap_err()
                .code,
            "NO_MATCHING_WORKSPACE"
        );
    }

    #[test]
    fn proposal_id_and_cached_revision_are_independent_of_link_authorization() {
        let (root, mut ws) = workspace();
        let mut inbox = Inbox::new("fixture".into());
        for n in 0..40 {
            std::fs::write(root.path().join(format!("asset_{n:02}.png")), PNG).unwrap();
        }
        let first = ws.open(ASSET).unwrap();
        let id = propose(
            &mut inbox,
            &mut ws,
            json!({"assetId":ASSET,"baseRevision":first.revision,
            "edits":[{"x":3,"y":3,"rgba":[6,7,8,255]}]}),
        );
        assert!(!id.contains(&inbox.epoch));
        for n in 0..40 {
            let _ = ws.open(&format!("asset_{n:02}.png")).unwrap();
        }
        assert_eq!(ws.cached_revision(ASSET), None);
        let receipt = inbox
            .dispatch(
                &mut ws,
                Request {
                    workspace_key: inbox.key.clone(),
                    method: Method::ProposalStatus,
                    params: json!({"workspaceSession":inbox.epoch,"proposalId":id}),
                },
            )
            .unwrap();
        assert_eq!(receipt["data"]["state"], "stale");
        assert_eq!(
            ws.cached_revision(ASSET),
            None,
            "status must not reopen the asset"
        );
        assert_eq!(
            inbox
                .apply(&mut ws, &id, ASSET, first.revision)
                .unwrap_err()
                .code,
            "STALE_REVISION"
        );
        assert_eq!(std::fs::read(root.path().join(ASSET)).unwrap(), PNG);
    }

    #[test]
    fn desktop_audit_has_one_read_snapshot_and_refuses_cross_session_delivery() {
        let (_root, mut ws) = workspace();
        let mut inbox = Inbox::new("fixture".into());
        let request = |params: Value| Request {
            workspace_key: "fixture".into(),
            method: Method::Audit,
            params,
        };
        assert_eq!(
            inbox
                .prepare_audit(&mut ws, request(json!({"workspaceSession":inbox.epoch})))
                .err()
                .unwrap()
                .code,
            "DESKTOP_AUDIT_REQUIRES_ASSET"
        );
        let work = inbox
            .prepare_audit(
                &mut ws,
                request(json!({"workspaceSession":inbox.epoch,"assetId":ASSET})),
            )
            .unwrap();
        let (stamp, output) = work.run().unwrap();
        assert_eq!(output["data"]["scope"], "asset_local");
        assert_eq!(output["data"]["assetId"], ASSET);
        assert!(inbox.validate_audit(&ws, &stamp).is_ok());
        let reopened = Inbox::new("fixture".into());
        assert_eq!(
            reopened.validate_audit(&ws, &stamp).unwrap_err().code,
            "STALE_LINK_SESSION"
        );
        let snapshot = ws.open(ASSET).unwrap();
        let _ = ws
            .edit(
                ASSET,
                snapshot.revision,
                &[PixelEdit {
                    x: 0,
                    y: 0,
                    rgba: [0, 8, 18, 255],
                }],
            )
            .unwrap();
        assert_eq!(
            inbox.validate_audit(&ws, &stamp).unwrap_err().code,
            "STALE_REVISION"
        );
    }

    #[test]
    fn external_metadata_conflict_keeps_draft_unmodified() {
        let (root, mut ws) = workspace();
        let mut inbox = Inbox::new("fixture".into());
        let id = propose(
            &mut inbox,
            &mut ws,
            json!({"assetId":ASSET,"baseRevision":0,"edits":[{"x":2,"y":2,"rgba":[2,9,14,255]}]}),
        );
        fs::write(root.path().join("lumen_lamp.png.mcmeta"), "{}").unwrap();
        assert_eq!(
            inbox.apply(&mut ws, &id, ASSET, 0).unwrap_err().code,
            "EXTERNAL_CHANGE"
        );
        assert_eq!(inbox.entry(&id).unwrap().state, Status::Stale);
        let reopened = ws.open(ASSET).unwrap();
        assert!(reopened.revision > 0);
        assert!(reopened.animation.is_none());
        assert!(!reopened.dirty);
        assert_eq!(fs::read(root.path().join(ASSET)).unwrap(), PNG);
    }

    #[test]
    fn palette_worker_reads_the_authorized_draft_and_drops_old_results() {
        let (root, mut ws) = workspace();
        let png = include_bytes!(
            "../../../../fixtures/sample-pack/assets/workbench/textures/block/palette_probe.png"
        );
        let meta = include_bytes!(
            "../../../../fixtures/sample-pack/assets/workbench/textures/block/palette_probe.png.mcmeta"
        );
        fs::write(root.path().join("probe.png"), png).unwrap();
        fs::write(root.path().join("probe.png.mcmeta"), meta).unwrap();
        let mut inbox = Inbox::new("fixture".into());
        let epoch = inbox.epoch.clone();
        let req = |scope, attrs: Value| {
            let mut params = json!({"workspaceSession":epoch,"view":"palette","assetId":"probe.png","scope":scope});
            params
                .as_object_mut()
                .unwrap()
                .extend(attrs.as_object().unwrap().clone());
            Request {
                workspace_key: "fixture".into(),
                method: Method::Inspect,
                params,
            }
        };
        let mut wrong = req("source_sheet", json!({}));
        wrong.workspace_key = "wrong".into();
        assert_eq!(
            inbox.prepare_palette(&mut ws, wrong).err().unwrap().code,
            "NO_MATCHING_WORKSPACE"
        );

        let saved = inbox
            .dispatch(&mut ws, req("source_sheet", json!({"limit":2})))
            .unwrap();
        let data = &saved["data"];
        assert_eq!(data["source"], "saved");
        assert_eq!(data["transparentPixels"], 2);
        assert_eq!(data["nextOffset"], 2);
        assert!(saved["images"].as_array().unwrap().is_empty());
        let pending = inbox
            .prepare_palette(&mut ws, req("source_sheet", json!({})))
            .unwrap();
        let first = ws.open("probe.png").unwrap();
        let second = ws
            .edit(
                "probe.png",
                first.revision,
                &[PixelEdit {
                    x: 1,
                    y: 0,
                    rgba: [16, 32, 48, 255],
                }],
            )
            .unwrap();
        assert!(second.dirty);
        let (stamp, _) = pending.run().unwrap();
        assert_eq!(
            inbox.validate_palette(&ws, &stamp).unwrap_err().code,
            "STALE_PALETTE_SNAPSHOT"
        );
        assert_eq!(
            Inbox::new("fixture".into())
                .validate_palette(&ws, &stamp)
                .unwrap_err()
                .code,
            "STALE_LINK_SESSION"
        );
        let expired = inbox
            .dispatch(
                &mut ws,
                req(
                    "source_sheet",
                    json!({"offset":2, "snapshotId":data["snapshotId"]}),
                ),
            )
            .unwrap_err();
        assert_eq!(expired.code, "STALE_PALETTE_SNAPSHOT");
        let draft = inbox
            .dispatch(&mut ws, req("source_sheet", json!({})))
            .unwrap();
        assert_eq!(draft["data"]["source"], "draft");
        assert_eq!(
            draft["data"]["colors"][0],
            json!({"rgba":"#102030FF","count":4})
        );
        assert_eq!(fs::read(root.path().join("probe.png")).unwrap(), png);
        assert_eq!(
            fs::read(root.path().join("probe.png.mcmeta")).unwrap(),
            meta
        );
    }

    #[test]
    fn project_palette_only_reads_the_gui_bound_saved_file() {
        use texture_core::PaletteAction;

        let (root, mut ws) = workspace();
        let appdata = tempfile::tempdir().unwrap();
        let project = appdata.path().join("project-palettes").join("one.json");
        let mut inbox = Inbox::new("fixture".into());
        let epoch = inbox.epoch.clone();
        let req = |attrs: Value| {
            let mut params = json!({"workspaceSession":epoch,"view":"palette","scope":"project"});
            params
                .as_object_mut()
                .unwrap()
                .extend(attrs.as_object().unwrap().clone());
            Request {
                workspace_key: "fixture".into(),
                method: Method::Inspect,
                params,
            }
        };
        assert_eq!(
            inbox.dispatch(&mut ws, req(json!({}))).unwrap_err().code,
            "PROJECT_PALETTE_UNAVAILABLE"
        );
        inbox.set_project_palette_path(Some(project.clone()));
        let empty = inbox.dispatch(&mut ws, req(json!({}))).unwrap();
        assert_eq!(empty["data"]["swatchCount"], 0);
        assert_eq!(empty["data"]["source"], "saved");
        assert!(
            !project.parent().unwrap().exists(),
            "reading must not create a palette directory"
        );
        assert_eq!(
            inbox
                .dispatch(&mut ws, req(json!({"assetId":"other.json"})))
                .unwrap_err()
                .code,
            "INVALID_PALETTE_QUERY"
        );
        assert_eq!(
            inbox
                .dispatch(&mut ws, req(json!({"path":"other.json"})))
                .unwrap_err()
                .code,
            "INVALID_PARAMS"
        );
        assert_eq!(
            inbox
                .dispatch(&mut ws, req(json!({"action":"save"})))
                .unwrap_err()
                .code,
            "INVALID_PARAMS"
        );

        let mut gui_store = PaletteStore::open(&project).unwrap();
        let rev = gui_store.snapshot().revision.clone();
        let first = gui_store
            .apply(
                &rev,
                PaletteAction::AddSwatch {
                    group_id: None,
                    name: Some("Glass".into()),
                    rgba: "#12345680".into(),
                },
            )
            .unwrap();
        let group_id = first.group_id.unwrap();
        let second = gui_store
            .apply(
                &first.snapshot.revision,
                PaletteAction::AddSwatch {
                    group_id: Some(group_id.clone()),
                    name: Some("Frame".into()),
                    rgba: "#123456FF".into(),
                },
            )
            .unwrap();
        let bytes = fs::read(&project).unwrap();
        let output = inbox.dispatch(&mut ws, req(json!({"limit":1}))).unwrap();
        let page = &output["data"];
        assert_eq!(page["groups"][0]["id"], group_id);
        assert_eq!(page["swatches"][0]["rgba"], "#12345680");
        assert_eq!(page["swatchCount"], 2);
        assert_eq!(page["nextOffset"], 1);
        assert_eq!(page["paletteRevision"], second.snapshot.revision);
        let sequence = req(json!({"offset":1,"limit":1,"snapshotId":page["snapshotId"]}));
        let last = inbox.dispatch(&mut ws, sequence.clone()).unwrap();
        assert_eq!(last["data"]["swatches"][0]["rgba"], "#123456FF");
        assert_eq!(last["data"]["nextOffset"], Value::Null);
        assert_eq!(fs::read(&project).unwrap(), bytes);
        assert_eq!(fs::read(root.path().join(ASSET)).unwrap(), PNG);

        gui_store
            .apply(
                &second.snapshot.revision,
                PaletteAction::RenameGroup {
                    group_id,
                    name: "Reviewed".into(),
                },
            )
            .unwrap();
        assert_eq!(
            inbox.dispatch(&mut ws, sequence).unwrap_err().code,
            "STALE_PALETTE_SNAPSHOT"
        );
    }

    #[test]
    fn external_change_between_live_palette_capture_and_receipt_is_not_saved() {
        let (root, mut ws) = workspace();
        let mut inbox = Inbox::new("fixture".into());
        let epoch = inbox.epoch.clone();
        let request = || Request {
            workspace_key: "fixture".into(),
            method: Method::Inspect,
            params: json!({"workspaceSession":epoch,"assetId":ASSET,"view":"palette","scope":"source_sheet"}),
        };
        let pending = inbox.prepare_palette(&mut ws, request()).unwrap();
        let (stamp, _) = pending.run().unwrap();
        fs::write(root.path().join(format!("{ASSET}.mcmeta")), br#"{"animation":{"frametime":27}}"#).unwrap();
        assert_eq!(inbox.validate_palette(&ws, &stamp).unwrap_err().code, "EXTERNAL_CHANGE");
        let second = inbox.dispatch(&mut ws, request()).unwrap();
        assert_eq!(second["data"]["source"], "saved");

        let target = root.path().join(ASSET);
        let replacement = root.path().join("replacement.png");
        texture_core::publish_new_png(&replacement, 1, 1, &[97, 89, 53, 255]).unwrap();
        fs::copy(&replacement, &target).unwrap();
        let third = inbox.dispatch(&mut ws, request()).unwrap();
        assert_eq!(third["data"]["source"], "saved");
        assert_eq!(third["data"]["totalPixels"], 1);
        assert_eq!(third["data"]["colors"][0]["rgba"], "#615935FF");
        assert_ne!(third["data"]["snapshotId"], second["data"]["snapshotId"]);
        assert_eq!(fs::read(&target).unwrap(), fs::read(replacement).unwrap());
    }

}
