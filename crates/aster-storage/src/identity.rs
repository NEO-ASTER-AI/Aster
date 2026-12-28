use super::*;
use aster_protocol::{AuditEntry, Credential, Enrollment, Invitation, Role};
use subtle::ConstantTimeEq;

pub(super) fn role(row: &Row<'_>) -> rusqlite::Result<Role> {
    match row.get::<_, String>("role")?.as_str() {
        "viewer" => Ok(Role::Viewer),
        "operator" => Ok(Role::Operator),
        "reviewer" => Ok(Role::Reviewer),
        "maintainer" => Ok(Role::Maintainer),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(super) fn audit(db: &Transaction, actor: &str, action: &str, target: &str) -> Result<()> {
    db.execute(
        "INSERT INTO audit(actor,action,target) VALUES(?,?,?)",
        params![actor, action, target],
    )?;
    Ok(())
}

pub(super) fn code() -> String {
    format!("{:06}", rand::random_range(0..1_000_000u32))
}
fn fingerprint(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
fn credential(id: String) -> Credential {
    let token = format!(
        "aster_{}",
        rand::random::<[u8; 32]>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    Credential {
        id,
        fingerprint: fingerprint(&token),
        token,
    }
}

impl Store {
    pub fn subscribe_access(&self) -> watch::Receiver<i64> {
        self.access.subscribe()
    }
    pub async fn authenticate(&self, token: &str) -> Result<Device> {
        ensure!(
            token.len() == 70 && token.starts_with("aster_"),
            "invalid device token"
        );
        let hash = fingerprint(token);
        self.transaction(move |db| {
            Ok(db.query_row(
                "SELECT * FROM devices WHERE fingerprint=? AND state='active' AND kind='token'",
                [hash],
                device,
            )?)
        })
        .await
    }
    pub async fn certificate(&self, fingerprint: String) -> Result<Option<Device>> {
        self.transaction(move |db| {
            Ok(db
                .query_row(
                    "SELECT * FROM devices WHERE fingerprint=? AND kind='certificate'",
                    [fingerprint],
                    device,
                )
                .optional()?)
        })
        .await
    }
    pub async fn enroll(&self, request: Enrollment) -> Result<Option<Credential>> {
        self.transaction(move |db| {
            let Enrollment { id, code, name } = request;
            ensure!(
                name.trim().len() <= 128
                    && !name.trim().is_empty()
                    && !name.chars().any(char::is_control),
                "invalid device name"
            );
            let Some((expected, role, expires)) = db
                .query_row(
                    "SELECT * FROM invitations WHERE id=? AND expires>unixepoch() AND attempts<5",
                    [&id],
                    |r| {
                        Ok((
                            r.get::<_, String>("code_hash")?,
                            role(r)?,
                            r.get::<_, i64>("expires")?,
                        ))
                    },
                )
                .optional()?
            else {
                return Ok(None);
            };
            let hash = fingerprint(&format!("{id}:{code}"));
            if !bool::from(hash.as_bytes().ct_eq(expected.as_bytes())) {
                db.execute(
                    "UPDATE invitations SET attempts=attempts+1 WHERE id=?",
                    [&id],
                )?;
                audit(db, "anonymous", "pair_denied", &id)?;
                // Return normally so failed attempts commit.
                return Ok(None);
            }
            db.execute("DELETE FROM invitations WHERE id=?", [&id])?;
            let key = credential(Uuid::new_v4().to_string());
            db.execute(
                "INSERT INTO devices(id,name,fingerprint,state,expires,role,kind)
                VALUES(?,?,?,'pending',?,?,'token')",
                params![key.id, name.trim(), key.fingerprint, expires, role.name()],
            )?;
            audit(db, &key.id, "pair_requested", &id)?;
            Ok(Some(key))
        })
        .await
    }
    pub async fn rotate(&self, device: Device) -> Result<Credential> {
        self.transaction(move|db|{
            let key=credential(device.id);
            let changed=db.execute("UPDATE devices SET fingerprint=? WHERE id=? AND kind='token' AND fingerprint=? AND state='active'",
                params![key.fingerprint,key.id,device.fingerprint])?;
            ensure!(changed==1,"invalid device");
            audit(db,&key.id,"rotated",&key.id)?;
            Ok(key)
        }).await
    }
    pub async fn log(&self, actor: String, action: &'static str, target: String) -> Result<()> {
        self.transaction(move |db| audit(db, &actor, action, &target))
            .await
    }
}

pub(super) fn dispatch(db: &Transaction, call: Call) -> Result<Reply> {
    match call {
        Call::Invite { role } => {
            ensure!(
                role != Role::Admin,
                "cannot issue an administrator credential"
            );
            let id = Uuid::new_v4().to_string();
            let code = code();
            let hash = fingerprint(&format!("{id}:{code}"));
            db.execute(
                "DELETE FROM invitations WHERE expires<=unixepoch() OR attempts>=5",
                [],
            )?;
            let expires=db.query_row("INSERT INTO invitations(id,role,code_hash,expires) VALUES(?,?,?,unixepoch()+300) RETURNING expires", params![id,role.name(),hash],|r|r.get(0))?;
            audit(db, "admin", "invited", &id)?;
            Ok(Reply::Invitation(Invitation {
                id,
                role,
                expires,
                code,
            }))
        }
        Call::AuthorizeDevice { id, fingerprint } => {
            let device=db.query_row("UPDATE devices SET state='active',expires=0 WHERE id=? AND fingerprint=? AND kind='token' AND state='pending' AND expires>unixepoch() RETURNING *",
                params![id,fingerprint],device)?;
            audit(db, "admin", "approved", &id)?;
            Ok(Reply::Device(device))
        }
        Call::DeviceRole { id, role } => {
            ensure!(role != Role::Admin, "invalid role");
            let device = db.query_row(
                "UPDATE devices SET role=? WHERE id=? AND state='active' RETURNING *",
                params![role.name(), id],
                device,
            )?;
            audit(db, "admin", &format!("role:{}", role.name()), &id)?;
            Ok(Reply::Device(device))
        }
        Call::Audit => {
            let mut query = db.prepare(
                "SELECT seq,actor,action,target,created FROM audit ORDER BY seq DESC LIMIT 200",
            )?;
            Ok(Reply::Audit(
                query
                    .query_map([], |row| {
                        Ok(AuditEntry {
                            seq: row.get(0)?,
                            actor: row.get(1)?,
                            action: row.get(2)?,
                            target: row.get(3)?,
                            created: row.get(4)?,
                        })
                    })?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        _ => bail!("requires identity context"),
    }
}
