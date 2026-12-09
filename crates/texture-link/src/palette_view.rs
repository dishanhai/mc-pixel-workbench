//! The palette view's read-only contract is shared by the stdio and desktop handlers.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::{LinkError, Result};

#[derive(Clone, Copy, Hash)]
pub enum Scope {
    Frame(u32),
    SourceSheet,
    Project,
}

impl Scope {
    pub fn parse(scope: Option<&str>, frame_index: Option<u32>) -> Result<Self> {
        match (scope.unwrap_or("frame"), frame_index) {
            ("frame", index) => Ok(Self::Frame(index.unwrap_or(0))),
            ("source_sheet", None) => Ok(Self::SourceSheet),
            ("project", None) => Ok(Self::Project),
            _ => Err(LinkError::new(
                "INVALID_PALETTE_SCOPE",
                "Use frame, source_sheet or project. Use frameIndex only with frame.",
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Frame(_) => "frame",
            Self::SourceSheet => "source_sheet",
            Self::Project => "project",
        }
    }

    pub fn source_frame(self) -> Option<u32> {
        match self {
            Self::Frame(index) => Some(index),
            _ => None,
        }
    }
}

pub struct Page {
    offset: usize,
    limit: usize,
    snapshot_id: Option<String>,
}

impl Page {
    pub fn new(
        offset: Option<usize>,
        limit: Option<usize>,
        snapshot_id: Option<String>,
    ) -> Result<Self> {
        let offset = offset.unwrap_or(0);
        let limit = limit.unwrap_or(25);
        if !(1..=64).contains(&limit) || (offset > 0 && snapshot_id.is_none()) {
            return Err(LinkError::new(
                "INVALID_PAGE",
                "Palette limit must be 1 through 64; later pages require their original snapshotId.",
            ));
        }
        Ok(Self {
            offset,
            limit,
            snapshot_id,
        })
    }

    pub fn snapshot(&self, session: &str, identity: impl Hash) -> Result<String> {
        // This is a continuation check, not a credential. The caller already
        // authenticated the workspace/session before obtaining the snapshot.
        let mut hash = DefaultHasher::new();
        (session, identity).hash(&mut hash);
        let id = format!("p25_{:016x}", hash.finish());
        if self
            .snapshot_id
            .as_deref()
            .is_some_and(|requested| requested != id)
        {
            return Err(LinkError::new(
                "STALE_PALETTE_SNAPSHOT",
                "Palette data, scope, or workspace changed. Request its first page again.",
            ));
        }
        Ok(id)
    }

    pub fn pixels_snapshot(
        &self,
        session: &str,
        asset: &str,
        revision: u64,
        dirty: bool,
        scope: Scope,
    ) -> Result<String> {
        self.snapshot(session, ("pixels", asset, revision, dirty, scope))
    }

    pub fn select<T>(
        &self,
        items: impl Iterator<Item = T>,
        count: usize,
    ) -> Result<(Vec<T>, Option<usize>)> {
        if self.offset > 0 && self.offset >= count {
            return Err(LinkError::new(
                "INVALID_PAGE",
                "Use nextOffset from the previous palette page.",
            ));
        }
        let end = self.offset.saturating_add(self.limit);
        Ok((
            items.skip(self.offset).take(self.limit).collect(),
            (end < count).then_some(end),
        ))
    }
}
