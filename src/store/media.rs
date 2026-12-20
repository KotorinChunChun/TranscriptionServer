use super::{Store, active, id_valid, now};
use anyhow::{Context, Result, bail};
use rusqlite::params;
use serde_json::{Value, json};
#[cfg(windows)]
use std::fs::OpenOptions;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

pub(super) fn digest(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(hex::encode(hash.finalize()))
}

// リンクを作れない場合は元のファイルを戻す。成功時の退避分はDB確定まで保持する。
fn try_share(path: &Path, candidate: &Path, backup: &Path) -> Result<bool> {
    fs::rename(path, backup)?;
    if fs::hard_link(candidate, path).is_ok() {
        return Ok(true);
    }
    fs::rename(backup, path)?;
    Ok(false)
}

impl Store {
    pub fn delete_job(&self, id: &str, client_id: &str) -> Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let job = Self::get_db(&tx, id)?;
        if !matches!(
            job["status"].as_str(),
            Some("complete" | "error" | "cancelled" | "interrupted")
        ) {
            bail!("CONFLICT: 処理中・待機中のジョブは削除できません。")
        }
        if client_id.is_empty() || job["clientId"].as_str() != Some(client_id) {
            bail!("FORBIDDEN: 利用アプリが一致しません。")
        }
        let path = self.dir.join(id);
        // Check every path before any irreversible file operation. Never follow links.
        let exists = match fs::symlink_metadata(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => {
                return Err(error)
                    .context("DELETE_FAILED: 保存先を確認できません。履歴は保持しています。");
            }
        };
        if exists {
            let root = self
                .dir
                .canonicalize()
                .context("DELETE_FAILED: 保存先を確認できません。")?;
            let canonical = path
                .canonicalize()
                .context("DELETE_FAILED: 対象の保存先を確認できません。")?;
            if canonical.parent() != Some(root.as_path())
                || canonical.file_name() != Some(std::ffi::OsStr::new(id))
            {
                bail!("DELETE_FAILED: 削除対象の保存先を確認できません。")
            }
            validate_delete_tree(&path)?;
        }
        // Keep all files until the SQLite commit succeeds. Startup resolves interrupted moves.
        for statement in [
            "DELETE FROM gpu_attempt_segments WHERE job_id=?",
            "DELETE FROM restart_segments WHERE job_id=?",
            "DELETE FROM restart_attempts WHERE job_id=?",
            "DELETE FROM segments WHERE job_id=?",
            "DELETE FROM job_index WHERE id=?",
            "DELETE FROM jobs WHERE id=?",
        ] {
            tx.execute(statement, [id])
                .context("DELETE_FAILED: 記録の削除を確定できません。")?;
        }
        let trash = self
            .dir
            .join(format!(".deleted-{id}-{}", uuid::Uuid::new_v4().simple()));
        if exists {
            fs::rename(&path, &trash)
                .context("DELETE_FAILED: 保存ファイルを退避できません。履歴は保持しています。")?;
        }
        if let Err(error) = tx.commit() {
            if exists {
                fs::rename(&trash, &path).context(
                    "DELETE_FAILED: 履歴削除失敗後の媒体復元に失敗しました。起動時に再試行します。",
                )?;
            }
            return Err(error).context(
                "DELETE_FAILED: 記録の削除を確定できません。媒体と履歴は保持しています。",
            );
        }
        if exists {
            let _ = fs::remove_dir_all(trash);
        } // Retry cleanup on next startup.
        Ok(())
    }
    pub fn remove_media(&self, id: &str) -> Result<Value> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let mut job = Self::get_db(&tx, id)?;
        if active(&job) {
            bail!("処理中の録音は整理できません")
        };
        let path = self.dir.join(id).join("source.media");
        let trash = self.dir.join(id).join("source.removing");
        if trash.exists() {
            bail!("媒体の整理が未完了です。サーバーを再起動して回復してください。")
        }
        let exists = path.exists();
        if exists {
            regular_job_file(&self.dir, id, "source.media")?;
            validate_delete_tree(&path)?;
            fs::rename(&path, &trash)?;
        }
        job["metadata"]["mediaRemoved"] = true.into();
        job["metadata"]["mediaRemovedAt"] = now().into();
        let saved = Self::put(&tx, &mut job).and_then(|_| tx.commit().map_err(Into::into));
        if let Err(error) = saved {
            if exists {
                fs::rename(&trash, &path)?;
            }
            return Err(error);
        }
        if exists {
            let _ = fs::remove_file(trash);
        }
        Ok(crate::timing::snapshot(job))
    }
    /// Replace only the new upload's pathname with another link to identical, immutable bytes.
    pub fn register_media(&self, id: &str, sha: &str, bytes: u64) -> Result<Value> {
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) || bytes == 0 {
            bail!("媒体ハッシュが不正です")
        }
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let mut job = Self::get_db(&tx, id)?;
        if !active(&job) {
            bail!("アップロード中に処理を中止しました")
        }
        let path = regular_job_file(&self.dir, id, "source.media")?;
        if fs::metadata(&path)?.len() != bytes {
            bail!("媒体の容量が一致しません")
        }
        let candidates = {
            let mut stmt = tx.prepare(concat!(
                "SELECT id FROM jobs WHERE id<>? AND json_extract(payload,'$.sourceSha256')=? ",
                "AND json_extract(payload,'$.sourceBytes')=?",
            ))?;
            stmt.query_map(params![id, sha, bytes], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let original = self.dir.join(id).join("source.unshared");
        if original.exists() {
            bail!("媒体の保存処理が未完了です。サーバーを再起動して回復してください。")
        }
        let mut shared = false;
        for other in candidates {
            let Ok(candidate) = regular_job_file(&self.dir, &other, "source.media") else {
                continue;
            };
            if fs::metadata(&candidate)?.len() != bytes {
                continue;
            }
            shared = try_share(&path, &candidate, &original)?;
            break;
        }
        job["sourceSha256"] = sha.into();
        job["sourceBytes"] = bytes.into();
        job["metadata"]["mediaDeduplicationApplied"] = shared.into();
        job["metadata"]["mediaUploaded"] = true.into();
        job["metadata"]["mediaUploadComplete"] = true.into();
        job["restartReplay"] = json!({"schemaVersion":1,"metadata":job["metadata"]});
        let saved = Self::put(&tx, &mut job).and_then(|_| tx.commit().map_err(Into::into));
        if let Err(error) = saved {
            if shared {
                fs::remove_file(&path)?;
                fs::rename(&original, &path)?;
            }
            return Err(error);
        }
        if shared {
            let _ = fs::remove_file(original);
        }
        Ok(crate::timing::snapshot(job))
    }
    /// Offline only: reuse the normal store lock, paths and crash-recovery filenames.
    pub fn compact_media(&self, apply: bool) -> Result<Value> {
        use std::collections::HashMap;
        let jobs: Vec<Value> = {
            let db = self.db.lock().unwrap();
            let mut stmt = db.prepare("SELECT payload FROM jobs ORDER BY id")?;
            let raw = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            raw.into_iter()
                .map(|row| serde_json::from_str(&row))
                .collect::<std::result::Result<_, _>>()?
        };
        if jobs.iter().any(active) {
            bail!("処理・待機・転送中は整理できません")
        }
        let mut known = HashMap::<(String, u64), PathBuf>::new();
        let (mut scanned, mut duplicates, mut shared, mut indexed) = (0, 0, 0, 0);
        let mut logical_bytes = 0u64;
        for mut job in jobs {
            let id = job["id"]
                .as_str()
                .context("ジョブIDがありません")?
                .to_owned();
            if job["metadata"]["mediaRemoved"] == true {
                continue;
            }
            let path = self.dir.join(&id).join("source.media");
            if !path.try_exists()? {
                continue;
            }
            let path = regular_job_file(&self.dir, &id, "source.media")?;
            let before = fs::metadata(&path)?;
            if before.len() == 0 {
                continue;
            }
            let sha = digest(&path)?;
            let after = fs::metadata(&path)?;
            if before.len() != after.len() || before.modified()? != after.modified()? {
                bail!("整理中に媒体が変更されました。再点検してください")
            }
            if job["sourceSha256"].as_str().is_some_and(|s| s != sha)
                || job["sourceBytes"]
                    .as_u64()
                    .is_some_and(|s| s != before.len())
            {
                bail!("記録済みの媒体指紋と一致しません。元データは削除しません")
            }
            scanned += 1;
            logical_bytes += before.len();
            let key = (sha.clone(), before.len());
            let candidate = known.get(&key);
            if candidate.is_some() {
                duplicates += 1;
            }
            let missing = job["sourceSha256"].is_null() || job["sourceBytes"].is_null();
            if apply {
                let backup = self.dir.join(&id).join("source.unshared");
                if backup.exists() {
                    bail!("媒体の退避ファイルが残っています。再起動して回復してください")
                }
                let linked = match candidate {
                    Some(candidate) => try_share(&path, candidate, &backup)?,
                    None => false,
                };
                job["sourceSha256"] = sha.into();
                job["sourceBytes"] = before.len().into();
                if missing {
                    job["metadata"]["mediaDigestBackfilled"] = true.into();
                }
                if linked {
                    job["metadata"]["mediaDeduplicationApplied"] = true.into();
                }
                let saved = (|| -> Result<()> {
                    let mut db = self.db.lock().unwrap();
                    let tx = db.transaction()?;
                    Self::put(&tx, &mut job)?;
                    tx.commit()?;
                    Ok(())
                })();
                if let Err(error) = saved {
                    if linked {
                        fs::remove_file(&path)?;
                        fs::rename(&backup, &path)?;
                    }
                    return Err(error);
                }
                if linked {
                    fs::remove_file(backup)?;
                    shared += 1;
                }
                if missing {
                    indexed += 1;
                }
            }
            known.entry(key).or_insert(path);
        }
        Ok(
            json!({"applied":apply,"scannedFiles":scanned,"duplicatePaths":duplicates,"sharedPaths":shared,"backfilledJobs":indexed,"logicalBytes":logical_bytes,"note":"ハードリンク共用後もパスと論理容量は同じです。sharedPathsは操作件数で、物理削減量ではありません。"}),
        )
    }

    pub(super) fn recover_media_operations(&self) -> Result<()> {
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(tail) = name.strip_prefix(".deleted-") {
                let Some((id, nonce)) = tail.split_once('-') else {
                    continue;
                };
                if !id_valid(id) || !id_valid(nonce) {
                    continue;
                }
                let path = entry.path();
                let db = self.db.lock().unwrap();
                let exists: bool =
                    db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE id=?)", [id], |r| {
                        r.get(0)
                    })?;
                if exists {
                    validate_delete_tree(&path)?;
                    let destination = self.dir.join(id);
                    if destination.exists() {
                        bail!("媒体の復元先が既に存在します。退避データは保持しました。")
                    }
                    fs::rename(path, destination)?;
                } else if validate_delete_tree(&path).is_ok() {
                    let _ = fs::remove_dir_all(path);
                }
            }
        }
        for job in self.list(None, None)? {
            let id = job["id"].as_str().context("ジョブIDがありません")?;
            for name in ["source.unshared", "source.removing"] {
                let pending = self.dir.join(id).join(name);
                if !pending.exists() {
                    continue;
                }
                regular_job_file(&self.dir, id, name)?;
                let source = self.dir.join(id).join("source.media");
                if job["metadata"]["mediaRemoved"] == true || source.exists() {
                    let _ = fs::remove_file(pending);
                } else {
                    fs::rename(pending, source)?;
                }
            }
        }
        Ok(())
    }
}
pub(super) fn regular_job_file(root: &Path, id: &str, name: &str) -> Result<PathBuf> {
    if !id_valid(id) {
        bail!("ジョブIDが不正です")
    }
    let dir = root.join(id);
    for path in [&dir, &dir.join(name)] {
        let meta = fs::symlink_metadata(path)?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if meta.file_type().is_symlink() || reparse {
            bail!("リンクされた媒体パスは変更しません")
        }
    }
    let file = dir.join(name);
    if !fs::metadata(&file)?.is_file()
        || dir.canonicalize()?.parent() != Some(root.canonicalize()?.as_path())
    {
        bail!("媒体の保存先が不正です")
    }
    Ok(file)
}
fn validate_delete_tree(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).context("DELETE_FAILED: 削除対象を点検できません。")?;
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = meta.file_type().is_symlink();
    if reparse || (!meta.is_dir() && !meta.is_file()) {
        bail!("DELETE_FAILED: リンクや特殊ファイルは削除対象にできません。")
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // DELETE access detects an existing handle that denies deletion before removing files.
        let _guard = OpenOptions::new()
            .access_mode(0x10000)
            .share_mode(7)
            .custom_flags(if meta.is_dir() { 0x02000000 } else { 0 })
            .open(path)
            .context(
                "DELETE_FAILED: ファイルが使用中か削除権限がありません。履歴は保持しています。",
            )?;
    }
    if meta.is_dir() {
        for entry in
            fs::read_dir(path).context("DELETE_FAILED: 保存ファイル一覧を確認できません。")?
        {
            validate_delete_tree(&entry?.path())?;
        }
    }
    Ok(())
}
