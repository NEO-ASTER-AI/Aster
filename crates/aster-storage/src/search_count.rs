//! Exact palette message-scope count reusing `search_hits` with a high safety cap.
use anyhow::Result;
use aster_protocol::Reply;
use rusqlite::Transaction;

pub(crate) const COUNT_CAP: usize = 10_000;

pub(crate) fn handle(
    db: &Transaction,
    query: &str,
    archived: bool,
    project: Option<String>,
) -> Result<Reply> {
    let trimmed = query.trim();
    if trimmed.len() < 2 || trimmed.len() > 512 {
        return Ok(Reply::SearchCount {
            total: 0,
            capped: false,
        });
    }
    let words = trimmed.split_whitespace().count();
    if words == 0 || words > 12 {
        return Ok(Reply::SearchCount {
            total: 0,
            capped: false,
        });
    }
    let hits = super::sessions::search_hits(
        db,
        trimmed.to_owned(),
        archived,
        None,
        project,
        COUNT_CAP + 1,
    )?;
    let capped = hits.len() > COUNT_CAP;
    let total = if capped { COUNT_CAP } else { hits.len() };
    Ok(Reply::SearchCount {
        total: total as i64,
        capped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use aster_protocol::ExtensionAction;

    #[tokio::test]
    async fn search_count_uses_identical_matching_semantics() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).unwrap();
        store.transaction(|db| {
            db.execute("INSERT INTO project_roots(id,root) VALUES('p1','/tmp/p1'),('p2','/tmp/p2')", [])?;
            db.execute("INSERT INTO sessions(id,title,agent,project,archived) VALUES('s1','first','test','p1',0),('s2','second','test','p2',0),('s3','old','test','p1',1)", [])?;
            db.execute("INSERT INTO tasks(id,session,agent,prompt,output,state) VALUES('t1','s1','test','quartz needle','r','completed'),('t2','s1','test','again needle','r2','completed'),('t3','s2','test','none','needle here','completed'),('t4','s3','test','archived needle','r','completed')", [])?;
            Ok(())
        }).await.unwrap();
        // Global search (sid=None) deduplicates per session: s1 -> 1, s2 -> 1, s3 archived excluded => 2.
        let r = store
            .extension(
                "admin".into(),
                ExtensionAction::SearchCount {
                    query: "needle".into(),
                    archived: false,
                    project: None,
                },
                std::sync::Arc::new(Vec::new()),
            )
            .await
            .unwrap();
        match r {
            Reply::SearchCount { total, capped } => {
                assert_eq!(total, 2);
                assert!(!capped);
            }
            other => panic!("unexpected {other:?}"),
        }
        let r2 = store
            .extension(
                "admin".into(),
                ExtensionAction::SearchCount {
                    query: "needle".into(),
                    archived: true,
                    project: Some("p1".into()),
                },
                std::sync::Arc::new(Vec::new()),
            )
            .await
            .unwrap();
        match r2 {
            Reply::SearchCount { total, capped } => {
                assert_eq!(total, 2);
                assert!(!capped);
            }
            other => panic!("unexpected {other:?}"),
        }
        let short = store
            .extension(
                "admin".into(),
                ExtensionAction::SearchCount {
                    query: "n".into(),
                    archived: false,
                    project: None,
                },
                std::sync::Arc::new(Vec::new()),
            )
            .await
            .unwrap();
        match short {
            Reply::SearchCount { total, .. } => assert_eq!(total, 0),
            _ => panic!(),
        }
    }
}
