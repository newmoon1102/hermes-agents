//! Proposal inbox persisted as `inbox/inbox.json` plus raw copies in `inbox/docs/{docId}.md`.

use crate::error::{err, CmdResult};
use crate::model::*;
use std::path::{Path, PathBuf};

pub struct Inbox {
    dir: PathBuf,
    pub docs: Vec<ProposalDocument>,
}

impl Inbox {
    /// Load from `dir` (missing or unreadable file -> empty inbox).
    pub fn load(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let docs = std::fs::read(dir.join("inbox.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<ProposalDocument>>(&b).ok())
            .unwrap_or_default();
        Inbox { dir, docs }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join("inbox.json")
    }

    pub fn save(&self) -> CmdResult<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| CommandError::io("create inbox dir", &e))?;
        let json = serde_json::to_vec_pretty(&self.docs).map_err(|e| err(ErrorCode::EIo, e.to_string()))?;
        crate::fs_guard::atomic_write(&self.path(), &json)
    }

    pub fn store_raw(&self, doc_id: &str, bytes: &[u8]) -> CmdResult<()> {
        let d = self.dir.join("docs");
        std::fs::create_dir_all(&d).map_err(|e| CommandError::io("create inbox docs dir", &e))?;
        crate::fs_guard::atomic_write(&d.join(format!("{doc_id}.md")), bytes)
    }

    pub fn by_sha(&self, sha: &str) -> Option<&ProposalDocument> {
        self.docs.iter().find(|d| d.source_sha256 == sha)
    }

    pub fn get(&self, doc_id: &str) -> CmdResult<&ProposalDocument> {
        self.docs.iter().find(|d| d.doc_id == doc_id).ok_or_else(|| err(ErrorCode::ENotFound, "document not found").with_detail(doc_id.to_string()))
    }

    /// (doc index, block index) for `{docId}#{blockId}`.
    pub fn locate(&self, block_ref: &str) -> CmdResult<(usize, usize)> {
        let (doc_id, block_id) = block_ref
            .rsplit_once('#')
            .ok_or_else(|| err(ErrorCode::ENotFound, "invalid blockRef").with_detail(block_ref.to_string()))?;
        let di = self.docs.iter().position(|d| d.doc_id == doc_id).ok_or_else(|| err(ErrorCode::ENotFound, "document not found").with_detail(doc_id.to_string()))?;
        let bi = self.docs[di].blocks.iter().position(|b| b.block_id == block_id).ok_or_else(|| err(ErrorCode::ENotFound, "block not found").with_detail(block_ref.to_string()))?;
        Ok((di, bi))
    }

    pub fn block(&self, block_ref: &str) -> CmdResult<(&ProposalDocument, &ProposalBlock)> {
        let (d, b) = self.locate(block_ref)?;
        Ok((&self.docs[d], &self.docs[d].blocks[b]))
    }

    pub fn set_status(&mut self, block_ref: &str, status: BlockStatus) -> CmdResult<()> {
        let (d, b) = self.locate(block_ref)?;
        self.docs[d].blocks[b].status = status;
        self.save()
    }

    pub fn summaries(&self) -> Vec<ProposalDocSummary> {
        self.docs
            .iter()
            .map(|d| {
                let count = |f: &dyn Fn(BlockStatus) -> bool| d.blocks.iter().filter(|b| f(b.status)).count() as u32;
                ProposalDocSummary {
                    doc_id: d.doc_id.clone(),
                    source_path: d.source_path.clone(),
                    format: d.format,
                    title: d.title.clone(),
                    imported_at: d.imported_at.clone(),
                    total: d.blocks.len() as u32,
                    pending: count(&|s| s == BlockStatus::Pending),
                    invalid: count(&|s| s == BlockStatus::Invalid),
                    done: count(&|s| !matches!(s, BlockStatus::Pending | BlockStatus::Invalid)),
                }
            })
            .collect()
    }
}
