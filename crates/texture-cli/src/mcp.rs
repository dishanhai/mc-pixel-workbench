use std::{
    collections::HashMap,
    fmt,
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use texture_core::{PaletteScope, PixelEdit, Workspace, audit_snapshot, summarize_palette};
use texture_link::{LinkError, Method, palette_view};
use tokio::sync::Mutex;

use crate::{
    desktop::{self, Desktop},
    preview::{self, Region},
};

const MAX_EDITS: usize = 4096;
const MAX_PROPOSALS: usize = 48;

#[derive(Clone)]
pub(crate) struct TextureMcp {
    backend: Backend,
    tool_router: ToolRouter<Self>,
}

#[derive(Clone)]
enum Backend {
    Headless(Arc<Mutex<State>>),
    Desktop(Arc<Desktop>),
}

struct State {
    workspace: Workspace,
    allow_save: bool,
    proposals: HashMap<String, Proposal>,
    session: String,
    sequence: u64,
}

struct Proposal {
    asset_id: String,
    base_revision: u64,
    edits: Vec<PixelEdit>,
    applied: Option<u64>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AssetList {
    /// Optional case-insensitive substring of the asset ID.
    query: Option<String>,
    offset: Option<usize>,
    /// Page size; defaults to 25, maximum 100.
    limit: Option<usize>,
}

#[derive(Deserialize, Serialize, JsonSchema, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum View {
    #[default]
    Summary,
    Region,
    Diff,
    Animation,
    Item,
    Palette,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inspection {
    /// Required except for the desktop project's saved palette.
    asset_id: Option<String>,
    #[serde(default)]
    view: View,
    /// Up to 96 × 96 source pixels; optional for region and diff.
    region: Option<Region>,
    /// A pending proposal ID to inspect against the same base revision.
    proposal_id: Option<String>,
    /// Zero-based playback step for animation view (defaults to the first step).
    step: Option<usize>,
    /// Palette scope: frame (default), source_sheet, or project (desktop only).
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    /// Physical source-frame index for palette frame scope, not a playback step. Defaults to 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_index: Option<u32>,
    /// For palette only. A page's nextOffset, omitted on the first request.
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<usize>,
    /// For palette only. Defaults to 25, maximum 64.
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<usize>,
    /// Required with a nonzero palette offset; copy it from the first page.
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot_id: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetPixel {
    x: u32,
    y: u32,
    rgba: [u8; 4],
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Propose {
    asset_id: String,
    base_revision: u64,
    /// Source-sheet pixel updates, one entry per coordinate. Maximum 512 in desktop mode or 4096 in headless mode.
    edits: Vec<SetPixel>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Audit {
    /// Restrict to this asset; omitted to audit the selected pack.
    asset_id: Option<String>,
    /// Run local rules against a pending candidate rather than the working pack.
    proposal_id: Option<String>,
    offset: Option<usize>,
    /// Page size; defaults to 25, maximum 50.
    limit: Option<usize>,
}

#[derive(Deserialize, Serialize, JsonSchema, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Target {
    #[default]
    Draft,
    Disk,
    Undo,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Commit {
    proposal_id: String,
    /// Desktop: the intended GUI action to check, never performed by the tool. Headless: draft, disk or undo the proposal.
    #[serde(default)]
    target: Target,
}

#[derive(Debug)]
pub(crate) struct ToolError {
    code: String,
    message: String,
}

impl ToolError {
    pub(crate) fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ToolError {}

impl From<texture_core::Error> for ToolError {
    fn from(error: texture_core::Error) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

impl From<LinkError> for ToolError {
    fn from(error: LinkError) -> Self {
        Self::new(error.code, error.message)
    }
}

pub(crate) type ToolResult<T> = Result<T, ToolError>;
pub(crate) type Response = (Value, Vec<ContentBlock>);

fn reply(result: ToolResult<Response>) -> CallToolResult {
    match result {
        Ok((data, images)) => {
            let mut result = CallToolResult::structured(data);
            result.content.extend(images);
            result
        }
        Err(error) => {
            CallToolResult::structured_error(json!({"code":error.code,"message":error.message}))
        }
    }
}

fn data(value: Value) -> ToolResult<Response> {
    Ok((value, Vec::new()))
}

fn page<T>(
    items: Vec<T>,
    offset: Option<usize>,
    limit: Option<usize>,
    max: usize,
) -> ToolResult<(Vec<T>, Option<usize>)> {
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(25);
    if !(1..=max).contains(&limit) {
        return Err(ToolError::new(
            "INVALID_PAGE",
            format!("limit must be between 1 and {max}."),
        ));
    }
    let end = offset.saturating_add(limit);
    let next = (end < items.len()).then_some(end);
    Ok((items.into_iter().skip(offset).take(limit).collect(), next))
}

impl State {
    fn proposal(&self, id: &str) -> ToolResult<&Proposal> {
        self.proposals.get(id).ok_or_else(|| ToolError::new(
            "UNKNOWN_PROPOSAL",
            "Proposal not found in this session. Inspect the current revision before proposing again.",
        ))
    }

    fn check_pending(proposal: &Proposal, snapshot_revision: u64) -> ToolResult<()> {
        if proposal.applied.is_some() {
            return Err(ToolError::new(
                "PROPOSAL_APPLIED",
                "Already applied. Inspect the working revision instead.",
            ));
        }
        if proposal.base_revision != snapshot_revision {
            return Err(ToolError::new(
                "STALE_REVISION",
                "Proposal was based on an older revision. Inspect and propose again.",
            ));
        }
        Ok(())
    }

    fn list(&self, args: AssetList) -> ToolResult<Response> {
        let mut assets = self.workspace.list_assets()?;
        let query = args.query.unwrap_or_default().to_ascii_lowercase();
        assets.retain(|asset| asset.asset_id.to_ascii_lowercase().contains(&query));
        let (assets, next_offset) = page(assets, args.offset, args.limit, 100)?;
        data(
            json!({"assets": assets, "nextOffset": next_offset, "mode": "exclusive_headless", "diskSaveEnabled": self.allow_save, "sessionId":self.session,"capabilities":{"commitMode":"explicit_target","maxEditPixels":MAX_EDITS,"previewEdgePx":preview::IMAGE_EDGE,"diffSampleLimit":preview::MAX_PIXELS_IN_EVIDENCE,"auditScope":"workspace_or_asset_or_proposal"}}),
        )
    }

    fn inspect_palette(&mut self, args: Inspection) -> ToolResult<Response> {
        if args.proposal_id.is_some() || args.region.is_some() || args.step.is_some() {
            return Err(ToolError::new(
                "INVALID_PALETTE_QUERY",
                "Palette inspection uses the working texture, not a candidate, crop, or playback step.",
            ));
        }
        let scope = palette_view::Scope::parse(args.scope.as_deref(), args.frame_index)?;
        let page = palette_view::Page::new(args.offset, args.limit, args.snapshot_id)?;
        let pixel_scope = match scope {
            palette_view::Scope::Frame(frame_index) => PaletteScope::Frame { frame_index },
            palette_view::Scope::SourceSheet => PaletteScope::SourceSheet,
            palette_view::Scope::Project => {
                return Err(ToolError::new(
                    "PROJECT_PALETTE_UNAVAILABLE",
                    "Project palettes are only available from an enabled desktop workspace.",
                ));
            }
        };
        let asset_id = args
            .asset_id
            .as_deref()
            .ok_or_else(|| ToolError::new("INVALID_ASSET", "Choose a texture assetId."))?;
        let snapshot = self.workspace.open(asset_id)?;
        let id = page.pixels_snapshot(
            &self.session,
            &snapshot.asset_id,
            snapshot.revision,
            snapshot.dirty,
            scope,
        )?;
        let summary = summarize_palette(&snapshot, pixel_scope)?;
        let count = summary.colors.len();
        let (colors, next) = page.select(summary.colors.into_iter(), count)?;
        data(json!({
            "assetId": snapshot.asset_id, "revision": snapshot.revision,
            "source": if snapshot.dirty { "draft" } else { "saved" },
            "scope": scope.name(), "sourceFrame": scope.source_frame(), "snapshotId": id,
            "totalPixels": summary.total_pixels, "transparentPixels": summary.transparent_pixels,
            "distinctVisibleColors": summary.distinct_visible_colors,
            "colors": colors, "nextOffset": next,
        }))
    }

    fn inspect(&mut self, args: Inspection) -> ToolResult<Response> {
        if args.view == View::Palette {
            return self.inspect_palette(args);
        }
        let asset_id = args
            .asset_id
            .as_deref()
            .ok_or_else(|| ToolError::new("INVALID_ASSET", "Choose a texture assetId."))?;
        let source = self.workspace.open(asset_id)?;
        let candidate = if let Some(id) = &args.proposal_id {
            let proposal = self.proposals.get(id).ok_or_else(|| {
                ToolError::new("UNKNOWN_PROPOSAL", "No pending proposal with this ID.")
            })?;
            if proposal.asset_id != asset_id {
                return Err(ToolError::new(
                    "ASSET_MISMATCH",
                    "Proposal is for a different asset.",
                ));
            }
            Self::check_pending(proposal, source.revision)?;
            Some(self.workspace.preview(
                &proposal.asset_id,
                proposal.base_revision,
                &proposal.edits,
            )?)
        } else {
            None
        };
        let viewed = candidate.as_ref().unwrap_or(&source);
        let mut result = preview::metadata(viewed);
        result["proposalId"] = json!(args.proposal_id);
        let mut images = Vec::new();
        match args.view {
            View::Palette => unreachable!(),
            View::Summary => {}
            View::Animation => {
                if let Some(animation) = &viewed.animation {
                    let step = args.step.unwrap_or(0);
                    let frame = animation.frames.get(step).ok_or_else(|| {
                        ToolError::new(
                            "INVALID_STEP",
                            "Playback step is outside the animation sequence.",
                        )
                    })?;
                    let columns = viewed.width / animation.frame_width;
                    let region = preview::crop(
                        viewed,
                        Some(Region {
                            x: (frame.index % columns) * animation.frame_width,
                            y: (frame.index / columns) * animation.frame_height,
                            width: animation.frame_width.min(preview::IMAGE_EDGE),
                            height: animation.frame_height.min(preview::IMAGE_EDGE),
                        }),
                        None,
                    )?;
                    let start_tick = animation.frames[..step]
                        .iter()
                        .map(|frame| u64::from(frame.time))
                        .sum::<u64>();
                    result["preview"] = json!({
                        "backend": "source_sheet", "inGame": false, "kind": "source_frame",
                        "step": step, "sourceFrame": frame.index, "startTick": start_tick, "durationTicks": frame.time
                    });
                    result["preview"]["timingSource"] =
                        json!(if viewed.timeline.as_ref().is_some_and(|t| t.dirty) {
                            "draft"
                        } else {
                            "saved"
                        });
                    result["preview"]["pixelSource"] = json!(if candidate.is_some() {
                        "proposal"
                    } else if viewed.dirty {
                        "draft"
                    } else {
                        "saved"
                    });
                    result["preview"]["explicitDurationTicks"] = json!(
                        viewed.timeline.as_ref().and_then(|t| t
                            .overrides
                            .get(step)
                            .copied()
                            .flatten())
                    );
                    result["region"] = json!(&region);
                    result["images"] = json!(["source_frame_region"]);
                    images.push(preview::image(viewed, region)?);
                } else {
                    result["preview"] = json!({"backend":"unavailable", "inGame":false, "reason":"No valid .png.mcmeta animation."});
                }
            }
            View::Item => {
                result["preview"] = json!({
                    "backend": "unavailable", "inGame": false,
                    "reason": "The headless server does not run a Minecraft item renderer. Use region for source pixels."
                });
            }
            View::Region => {
                let region = preview::crop(viewed, args.region, None)?;
                result["region"] = json!(&region);
                result["images"] = json!(["source_region"]);
                images.push(preview::image(viewed, region)?);
            }
            View::Diff => {
                if candidate.is_some() {
                    let diff = preview::difference(&source, viewed);
                    result["diff"] = diff.json;
                    let region = preview::crop(viewed, args.region, diff.bounds_origin)?;
                    result["region"] = json!(&region);
                    result["images"] = json!(["before_region", "candidate_region"]);
                    images.push(preview::image(&source, region)?);
                    images.push(preview::image(viewed, region)?);
                } else {
                    result["diff"] = json!(self.workspace.diff(asset_id)?);
                    let origin = result["diff"]["bounds"]["x"]
                        .as_u64()
                        .zip(result["diff"]["bounds"]["y"].as_u64())
                        .map(|(x, y)| (x as u32, y as u32));
                    let region = preview::crop(viewed, args.region, origin)?;
                    result["region"] = json!(&region);
                    result["images"] = json!(["working_region"]);
                    images.push(preview::image(viewed, region)?);
                }
            }
        }
        Ok((result, images))
    }

    fn propose(&mut self, args: Propose) -> ToolResult<Response> {
        if !(1..=MAX_EDITS).contains(&args.edits.len()) {
            return Err(ToolError::new(
                "INVALID_EDITS",
                "Supply 1 through 4096 explicit source pixels.",
            ));
        }
        if self.proposals.len() >= MAX_PROPOSALS {
            return Err(ToolError::new(
                "PROPOSAL_LIMIT",
                "Too many candidates in this session. Inspect the draft before restarting.",
            ));
        }
        let source = self.workspace.open(&args.asset_id)?;
        if source.revision != args.base_revision {
            return Err(ToolError::new(
                "STALE_REVISION",
                "Inspect the current revision before proposing.",
            ));
        }
        if source.dirty {
            return Err(ToolError::new(
                "UNSAVED_EDIT",
                "Save or undo the applied proposal before staging another edit on this asset.",
            ));
        }
        let mut edits = args
            .edits
            .into_iter()
            .map(|pixel| PixelEdit {
                x: pixel.x,
                y: pixel.y,
                rgba: pixel.rgba,
            })
            .collect::<Vec<_>>();
        edits.sort_unstable_by_key(|pixel| (pixel.y, pixel.x));
        if edits
            .windows(2)
            .any(|pair| (pair[0].x, pair[0].y) == (pair[1].x, pair[1].y))
        {
            return Err(ToolError::new(
                "INVALID_EDITS",
                "Duplicate pixel coordinates are ambiguous.",
            ));
        }
        let candidate = self
            .workspace
            .preview(&args.asset_id, args.base_revision, &edits)?;
        let diff = preview::difference(&source, &candidate);
        if diff.count == 0 {
            return Err(ToolError::new(
                "NO_CHANGES",
                "These pixels already match the source.",
            ));
        }
        self.sequence += 1;
        let id = format!("p_{}_{:x}", self.session, self.sequence);
        self.proposals.insert(
            id.clone(),
            Proposal {
                asset_id: args.asset_id.clone(),
                base_revision: args.base_revision,
                edits,
                applied: None,
            },
        );
        data(json!({
            "sessionId": self.session, "proposalId": id, "assetId": args.asset_id, "baseRevision": args.base_revision,
            "diff": diff.json, "state": "proposal", "saved": false,
        }))
    }

    fn audit(&mut self, args: Audit) -> ToolResult<Response> {
        let findings = if let Some(id) = &args.proposal_id {
            let proposal = self.proposals.get(id).ok_or_else(|| {
                ToolError::new("UNKNOWN_PROPOSAL", "No pending proposal with this ID.")
            })?;
            if args
                .asset_id
                .as_deref()
                .is_some_and(|id| id != proposal.asset_id)
            {
                return Err(ToolError::new(
                    "ASSET_MISMATCH",
                    "Proposal is for a different asset.",
                ));
            }
            let snapshot = self.workspace.open(&proposal.asset_id)?;
            Self::check_pending(proposal, snapshot.revision)?;
            let candidate = self.workspace.preview(
                &proposal.asset_id,
                proposal.base_revision,
                &proposal.edits,
            )?;
            audit_snapshot(&candidate)
        } else {
            self.workspace.audit(args.asset_id.as_deref())?
        };
        let count = findings.len();
        let (findings, next_offset) = page(findings, args.offset, args.limit, 50)?;
        data(json!({
            "scope": if args.proposal_id.is_some() { "candidate_local" } else if args.asset_id.is_some() { "asset" } else { "pack" },
            "assetId": args.asset_id, "proposalId": args.proposal_id,
            "findings": findings, "findingCount": count, "nextOffset": next_offset,
        }))
    }

    fn commit(&mut self, args: Commit) -> ToolResult<Response> {
        if matches!(args.target, Target::Disk) && !self.allow_save {
            return Err(ToolError::new(
                "SAVE_DISABLED",
                "This headless session is disk-read-only. It cannot save.",
            ));
        }
        let proposal = self.proposal(&args.proposal_id)?;
        let asset = proposal.asset_id.clone();
        let base_revision = proposal.base_revision;
        let applied = proposal.applied;
        let after = match args.target {
            Target::Draft => {
                if applied.is_some() {
                    return Err(ToolError::new(
                        "PROPOSAL_APPLIED",
                        "Already applied; no mutation was replayed.",
                    ));
                }
                let proposal = &self.proposals[&args.proposal_id];
                let after = self
                    .workspace
                    .edit(&asset, base_revision, &proposal.edits)?;
                self.proposals.get_mut(&args.proposal_id).unwrap().applied = Some(after.revision);
                after
            }
            Target::Disk => {
                let revision = applied.ok_or_else(|| {
                    ToolError::new(
                        "NOT_APPLIED",
                        "Apply the reviewed proposal to the draft before saving.",
                    )
                })?;
                let after = self.workspace.save(&asset, revision)?;
                self.proposals.retain(|_, entry| entry.asset_id != asset);
                after
            }
            Target::Undo => {
                let revision = applied.ok_or_else(|| {
                    ToolError::new("NOT_APPLIED", "The proposal has not been applied.")
                })?;
                let after = self.workspace.undo(&asset, revision)?;
                self.proposals.retain(|_, entry| entry.asset_id != asset);
                after
            }
        };
        data(json!({
            "sessionId": self.session, "baseRevision":base_revision, "assetId": asset, "proposalId": args.proposal_id, "revision": after.revision, "dirty": after.dirty,
            "state": match args.target { Target::Draft => "draft", Target::Disk => "saved", Target::Undo => "undone" },
            "saved": matches!(args.target, Target::Disk),
        }))
    }
}

#[tool_router]
impl TextureMcp {
    pub(crate) fn new(workspace: Workspace, allow_save: bool) -> Self {
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            backend: Backend::Headless(Arc::new(Mutex::new(State {
                workspace,
                allow_save,
                proposals: HashMap::new(),
                session: format!("{:x}_{started:x}", std::process::id()),
                sequence: 0,
            }))),
            tool_router: Self::tool_router(),
        }
    }

    pub(crate) async fn connect(root: &Path) -> ToolResult<Self> {
        let mut tool_router = Self::tool_router();
        let commit = &mut tool_router
            .map
            .get_mut("commit_edit")
            .expect("declared tool")
            .attr;
        commit.description = Some("Check a desktop proposal status. This tool cannot apply, undo, or save; use the Workbench for those actions.".into());
        if let Some(annotations) = &mut commit.annotations {
            annotations.read_only_hint = Some(true);
            annotations.destructive_hint = Some(false);
            annotations.idempotent_hint = Some(true);
        }
        tool_router.map.get_mut("audit_assets").expect("declared tool").attr.description = Some(
            "Audit one texture or proposal in the Workbench. Supply assetId or proposalId. Whole-pack audit requires exclusive headless mode.".into(),
        );
        Ok(Self {
            backend: Backend::Desktop(Arc::new(Desktop::connect(root).await?)),
            tool_router,
        })
    }

    async fn request<A: Serialize + Send>(
        &self,
        method: Method,
        args: A,
        headless: fn(&mut State, A) -> ToolResult<Response>,
    ) -> CallToolResult {
        let result = match &self.backend {
            Backend::Headless(state) => {
                let mut state = state.lock().await;
                headless(&mut state, args)
            }
            Backend::Desktop(desktop) => desktop.request(method, args).await,
        };
        reply(result)
    }

    #[tool(
        description = "Find texture PNG asset IDs within the one authorized resource-pack root.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_assets(&self, Parameters(args): Parameters<AssetList>) -> CallToolResult {
        self.request(Method::List, args, |state, args| state.list(args))
            .await
    }

    #[tool(
        description = "Inspect the current revision, source PNG region, candidate diff, animation timing, or a page of exact RGBA palette counts. Desktop can also read saved project swatches. Item rendering reports its availability.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn inspect_asset(&self, Parameters(args): Parameters<Inspection>) -> CallToolResult {
        if args.view != View::Palette
            && (args.scope.is_some()
                || args.frame_index.is_some()
                || args.offset.is_some()
                || args.limit.is_some()
                || args.snapshot_id.is_some())
        {
            return reply(Err(ToolError::new(
                "INVALID_PALETTE_QUERY",
                "Palette options require view: palette.",
            )));
        }
        self.request(Method::Inspect, args, State::inspect).await
    }

    #[tool(
        description = "Stage source-sheet pixel edits against a known revision for review; no draft or disk changes.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn propose_edit(&self, Parameters(args): Parameters<Propose>) -> CallToolResult {
        if matches!(self.backend, Backend::Desktop(_)) && args.edits.len() > desktop::MAX_EDITS {
            return reply(Err(ToolError::new(
                "INVALID_EDITS",
                "Desktop proposals accept at most 512 source pixels.",
            )));
        }
        self.request(Method::Propose, args, State::propose).await
    }

    #[tool(
        description = "Audit a resource pack, one asset, or one pending candidate; returns evidence and never changes files.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn audit_assets(&self, Parameters(args): Parameters<Audit>) -> CallToolResult {
        if matches!(self.backend, Backend::Desktop(_))
            && args
                .asset_id
                .as_deref()
                .is_none_or(|id| id.trim().is_empty())
            && args
                .proposal_id
                .as_deref()
                .is_none_or(|id| id.trim().is_empty())
        {
            return reply(Err(ToolError::new(
                "DESKTOP_AUDIT_REQUIRES_ASSET",
                "Choose an asset or proposal. To audit the whole pack, close this workspace and use exclusive headless mode.",
            )));
        }
        self.request(Method::Audit, args, State::audit).await
    }

    #[tool(
        description = "Apply a reviewed proposal to memory, undo an unsaved applied proposal, or explicitly save it when disk writes were enabled at startup.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn commit_edit(&self, Parameters(args): Parameters<Commit>) -> CallToolResult {
        let result = match &self.backend {
            Backend::Headless(state) => state.lock().await.commit(args),
            Backend::Desktop(desktop) => desktop
                .request(Method::ProposalStatus, json!({"proposalId": args.proposal_id}))
                .await
                .map(|(mut result, images)| {
                    let state = result["state"].as_str();
                    let requires_gui = matches!(
                        (args.target, state),
                        (_, Some("proposal"))
                            | (Target::Disk | Target::Undo, Some("draft"))
                            | (Target::Undo, Some("saved"))
                    );
                    let message = match state {
                        Some("stale") if result["sourceSaveRevision"].is_u64() && result["appliedRevision"].is_u64() =>
                            "A later source revision was saved after this proposal was applied. This does not confirm the proposal was saved intact; inspect the current texture.",
                        Some("stale") => "This proposal is stale. Inspect the current revision and create a new proposal; no action was taken.",
                        Some("rejected") => "The user rejected this proposal in the Workbench; no action was taken.",
                        Some("saved") => "The Workbench recorded a save at the reported revision. This status request did not write files; inspect the current texture before assuming it still matches.",
                        _ => "Checked the Workbench status only. Only the user can apply, undo, or save in the Workbench.",
                    };
                    result["requestedTarget"] = json!(args.target);
                    result["requiresGuiAction"] = json!(requires_gui);
                    result["mutatedByTool"] = json!(false);
                    result["message"] = json!(message);
                    (result, images)
                }),
        };
        reply(result)
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "mc-pixel",
    version = "0.1.0",
    instructions = "Inspect the revision, propose changes and show the candidate diff and audit. In desktop mode commit_edit only checks status; apply, undo and save in the Workbench. In exclusive headless mode apply after review, and persist only after approval and with disk writes enabled. Palette inspection is read-only. Save favorites only in the Workbench. Tools never write Minecraft animation metadata or launch a game."
)]
impl ServerHandler for TextureMcp {}
