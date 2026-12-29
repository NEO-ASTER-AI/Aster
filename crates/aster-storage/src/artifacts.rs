//! Append-only document versions and revocable snapshot access.
use super::*;
use aster_protocol::{
    Artifact, ArtifactAction, Comment, Format, Revision, Share, SharedDocument, SharedRead,
};
use tokio::sync::Semaphore;

static PASSWORD_SLOTS: Semaphore = Semaphore::const_new(2);
const INFO: &str = "SELECT a.id,a.session,v.version,v.title,v.format,v.size,v.created FROM artifacts a JOIN artifact_versions v ON v.artifact=a.id";

fn info(r: &Row<'_>) -> rusqlite::Result<Artifact> {
    Ok(Artifact {
        id: r.get("id")?,
        session: r.get("session")?,
        title: r.get("title")?,
        format: serde_json::from_str(&r.get::<_, String>("format")?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        version: r.get("version")?,
        size: u64::from(r.get::<_, u32>("size")?),
        created: r.get("created")?,
    })
}
fn lookup(db: &Transaction, id: &str, version: Option<u32>) -> Result<Artifact> {
    Ok(db.query_row(
        &format!("{INFO} WHERE a.id=? AND v.version=coalesce(?,a.head)"),
        params![id, version],
        info,
    )?)
}
fn share(r: &Row<'_>) -> rusqlite::Result<Share> {
    Ok(Share {
        id: r.get("id")?,
        artifact: r.get("artifact")?,
        version: r.get("version")?,
        expires: r.get("expires")?,
        protected: r.get::<_, Option<Vec<u8>>>("password_hash")?.is_some(),
        revoked: r.get("revoked")?,
    })
}
fn content(db: &Transaction, a: &Artifact) -> Result<String> {
    Ok(db.query_row(
        "SELECT content FROM artifact_versions WHERE artifact=? AND version=?",
        params![a.id, a.version],
        |r| r.get(0),
    )?)
}
fn revision(db: &Transaction, a: Artifact) -> Result<Reply> {
    let mut stmt =
        db.prepare("SELECT * FROM comments WHERE artifact=? AND version=? ORDER BY rowid")?;
    let comments = stmt
        .query_map(params![a.id, a.version], |r| {
            Ok(Comment {
                id: r.get("id")?,
                author: r.get("author")?,
                anchor: r.get("anchor")?,
                body: r.get("body")?,
                resolved: r.get("resolved")?,
                created: r.get("created")?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Reply::Revision(Revision {
        content: content(db, &a)?,
        artifact: a,
        comments,
    }))
}

pub(super) fn save(
    db: &Transaction,
    session: &str,
    id: Option<String>,
    expected: u32,
    title: &str,
    format: Format,
    content: &str,
) -> Result<Artifact> {
    ensure!(!get_session(db, session)?.archived, "archived session");
    validate_title(title)?;
    aster_artifact::validate(format, content)?;
    let id = if let Some(id) = id {
        ensure!(
            db.execute(
                "UPDATE artifacts SET head=head+1 WHERE id=? AND session=? AND head=?",
                params![id, session, expected]
            )? == 1,
            "stale or foreign artifact"
        );
        id
    } else {
        ensure!(expected == 0, "unexpected version");
        let id = Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO artifacts(id,session,head) VALUES(?,?,1)",
            params![id, session],
        )?;
        id
    };
    let version = expected.checked_add(1).context("revision limit")?;
    db.execute("INSERT INTO artifact_versions(artifact,version,title,format,content,size) VALUES(?,?,?,?,?,?)",
        params![id,version,title,serde_json::to_string(&format)?,content,u32::try_from(content.len())?])?;
    emit(db, session, None, "ArtifactSaved", &id)?;
    lookup(db, &id, Some(version))
}

fn handle(db: &Transaction, actor: &str, action: ArtifactAction) -> Result<Reply> {
    match action {
        ArtifactAction::List { session } => {
            let mut stmt=db.prepare(&format!("{INFO} JOIN sessions s ON a.session=s.id WHERE v.version=a.head AND s.deleted=0 AND (?1 IS NULL OR a.session=?1) ORDER BY v.created DESC,v.rowid DESC"))?;
            Ok(Reply::Artifacts(
                stmt.query_map([session], info)?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        ArtifactAction::Save {
            session,
            id,
            expected,
            title,
            format,
            content,
        } => revision(
            db,
            save(db, &session, id, expected, &title, format, &content)?,
        ),
        ArtifactAction::Versions { id } => {
            let mut stmt = db.prepare(&format!("{INFO} WHERE a.id=? ORDER BY v.version DESC"))?;
            Ok(Reply::Artifacts(
                stmt.query_map([id], info)?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        ArtifactAction::Read { id, version } => revision(db, lookup(db, &id, version)?),
        ArtifactAction::Comment {
            id,
            version,
            anchor,
            body,
        } => {
            ensure!(
                anchor.len() <= 256 && !body.trim().is_empty() && body.len() <= 8192,
                "invalid comment"
            );
            let item = lookup(db, &id, Some(version))?;
            ensure!(
                !get_session(db, &item.session)?.archived,
                "archived session"
            );
            let count: i64 = db.query_row(
                "SELECT count(*) FROM comments WHERE artifact=? AND version=?",
                params![id, version],
                |r| r.get(0),
            )?;
            ensure!(count < 512, "annotation limit");
            db.execute(
                "INSERT INTO comments(id,artifact,version,author,anchor,body) VALUES(?,?,?,?,?,?)",
                params![Uuid::new_v4().to_string(), id, version, actor, anchor, body],
            )?;
            let row = db.last_insert_rowid();
            emit(db, &item.session, None, "ArtifactCommented", &id)?;
            db.execute(
                "UPDATE comments SET notice_seq=? WHERE rowid=?",
                params![db.last_insert_rowid(), row],
            )?;
            revision(db, item)
        }
        ArtifactAction::Resolve { comment, resolved } => {
            let (id, version): (String, u32) = db.query_row(
                "UPDATE comments SET resolved=? WHERE id=? RETURNING artifact,version",
                params![resolved, comment],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let item = lookup(db, &id, Some(version))?;
            ensure!(
                !get_session(db, &item.session)?.archived,
                "archived session"
            );
            emit(db, &item.session, None, "ArtifactReviewed", &id)?;
            revision(db, item)
        }
        ArtifactAction::Publish { .. } => bail!("use asynchronous publishing"),
        ArtifactAction::Shares { id } => {
            let mut stmt =
                db.prepare("SELECT * FROM shares WHERE artifact=? ORDER BY rowid DESC")?;
            Ok(Reply::Shares(
                stmt.query_map([id], share)?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        ArtifactAction::Revoke { share: id } => {
            let item: Share = db.query_row(
                "UPDATE shares SET revoked=1 WHERE id=? RETURNING *",
                [&id],
                share,
            )?;
            identity::audit(db, actor, "share_revoked", &id)?;
            let doc = lookup(db, &item.artifact, Some(item.version))?;
            emit(db, &doc.session, None, "ShareRevoked", &item.artifact)?;
            handle(db, actor, ArtifactAction::Shares { id: item.artifact })
        }
    }
}

impl Store {
    pub async fn artifact(&self, actor: String, action: ArtifactAction) -> Result<Reply> {
        let ArtifactAction::Publish {
            id,
            version,
            expires_in,
            password,
        } = action
        else {
            return self.transaction(move |db| handle(db, &actor, action)).await;
        };
        ensure!((60..=2_592_000).contains(&expires_in), "invalid lifetime");
        let sid = Uuid::new_v4().to_string();
        let hash = if let Some(password) = password {
            let permit = PASSWORD_SLOTS.try_acquire()?;
            let salt = sid.clone();
            Some(
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    aster_artifact::derive(&salt, &password)
                })
                .await??,
            )
        } else {
            None
        };
        self.transaction(move|db|{
            let item=lookup(db,&id,Some(version))?;
            ensure!(!get_session(db,&item.session)?.archived,"archived session");
            let key=format!("share_{}",rand::random::<[u8;32]>().iter().map(|b|format!("{b:02x}")).collect::<String>());
            let fingerprint=format!("{:x}",Sha256::digest(key.as_bytes()));
            let entry=db.query_row("INSERT INTO shares(id,artifact,version,key_hash,password_hash,expires) VALUES(?,?,?,?,?,unixepoch()+?) RETURNING *",
                params![sid,id,version,fingerprint,hash,expires_in],share)?;
            identity::audit(db,&actor,"share_created",&sid)?;
            emit(db,&item.session,None,"ArtifactPublished",&id)?;
            Ok(Reply::Published{share:entry,key})
        }).await
    }
    pub async fn shared(&self, request: SharedRead) -> Result<SharedDocument> {
        ensure!(
            request.key.len() == 70 && request.key.starts_with("share_"),
            "invalid key"
        );
        let hash = format!("{:x}", Sha256::digest(request.key.as_bytes()));
        let (sid,stored):(String,Option<Vec<u8>>)=self.transaction(move|db|{
            Ok(db.query_row("SELECT id,password_hash FROM shares WHERE key_hash=? AND revoked=0 AND expires>unixepoch()",
                [hash],|r|Ok((r.get(0)?,r.get(1)?)))?)
        }).await?;
        if let Some(stored) = stored {
            let password = request.password.context("password required")?;
            let permit = PASSWORD_SLOTS.try_acquire()?;
            let salt = sid.clone();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                aster_artifact::verify(&salt, &password, &stored)
            })
            .await??;
        }
        self.transaction(move |db| {
            // Expiration, revocation or deletion can race with password verification.
            let entry = db.query_row(
                "SELECT * FROM shares WHERE id=? AND revoked=0 AND expires>unixepoch()",
                [sid],
                share,
            )?;
            let doc = lookup(db, &entry.artifact, Some(entry.version))?;
            get_session(db, &doc.session)?;
            Ok(SharedDocument {
                content: content(db, &doc)?,
                title: doc.title,
                format: doc.format,
                version: doc.version,
            })
        })
        .await
    }
}
