use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{Reply, WorkspaceAction as Action};
use aster_storage::Store;
use base64::{Engine, engine::general_purpose::STANDARD};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::runtime::Handle;
use uuid::Uuid;

struct Terminal {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

type Key = (String, String);
#[derive(Default, Clone)]
pub struct Terminals(Arc<Mutex<BTreeMap<Key, Arc<Terminal>>>>);

fn size(rows: u16, cols: u16) -> Result<PtySize> {
    ensure!(
        (1..=500).contains(&rows) && (1..=1000).contains(&cols),
        "invalid terminal size"
    );
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}

impl Terminals {
    fn get(&self, session: String, id: String) -> Result<Arc<Terminal>> {
        self.0
            .lock()
            .unwrap()
            .get(&(session, id))
            .cloned()
            .context("unknown terminal")
    }
    pub async fn call(
        &self,
        db: Store,
        session: String,
        root: PathBuf,
        shell: PathBuf,
        action: Action,
    ) -> Result<Reply> {
        let terminals = self.clone();
        tokio::task::spawn_blocking(move || {
            match action {
                Action::Terminals => {
                    let items = terminals.0.lock().unwrap();
                    let ids = items
                        .keys()
                        .filter(|(s, _)| s == &session)
                        .map(|(_, id)| id.clone())
                        .collect();
                    return Ok(Reply::Terminals(ids));
                }
                Action::OpenTerminal { rows, cols } => {
                    return terminals.open(db, session, root, shell, size(rows, cols)?);
                }
                Action::Input { id, data } => {
                    ensure!(data.len() <= 65536, "input limit");
                    let terminal = terminals.get(session, id)?;
                    let mut writer = terminal
                        .writer
                        .try_lock()
                        .map_err(|_| anyhow::anyhow!("terminal busy"))?;
                    writer.write_all(data.as_bytes())?;
                    writer.flush()?;
                }
                Action::Resize { id, rows, cols } => {
                    terminals
                        .get(session, id)?
                        .master
                        .lock()
                        .unwrap()
                        .resize(size(rows, cols)?)?;
                }
                Action::CloseTerminal { id } => {
                    terminals.get(session, id)?.killer.lock().unwrap().kill()?
                }
                _ => bail!("invalid terminal operation"),
            }
            Ok(Reply::Ok)
        })
        .await?
    }
    fn open(
        &self,
        db: Store,
        session: String,
        root: PathBuf,
        shell: PathBuf,
        size: PtySize,
    ) -> Result<Reply> {
        let pair = native_pty_system().openpty(size)?;
        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let mut command = CommandBuilder::new(shell);
        command.cwd(root);
        command.env_remove("ASTER_TOKEN");
        command.env_remove("ASTER_RELAY_TOKEN");
        command.env("TERM", "xterm-256color");
        let mut items = self.0.lock().unwrap();
        ensure!(items.len() < 32, "terminal limit");
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let id = Uuid::new_v4().to_string();
        let key = (session.clone(), id.clone());
        let terminal = Terminal {
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(child.clone_killer()),
        };
        items.insert(key.clone(), Arc::new(terminal));
        drop(items);
        let terminals = self.clone();
        let handle = Handle::current();
        std::thread::spawn(move || {
            if let Err(error) = relay_output(&handle, &db, &key, reader) {
                tracing::warn!(%error,"terminal output stopped");
                let _ = child.kill();
            }
            let status = child.wait().ok().map(|s| s.exit_code());
            terminals.0.lock().unwrap().remove(&key);
            let payload = json!({"id":key.1,"exit":status});
            let _ =
                handle.block_on(db.terminal_event(session, "TerminalClosed", payload.to_string()));
        });
        Ok(Reply::Terminal(id))
    }
}

fn relay_output(
    handle: &Handle,
    db: &Store,
    key: &Key,
    mut reader: Box<dyn Read + Send>,
) -> Result<()> {
    let (session, id) = key;
    let mut buffer = [0u8; 8192];
    let mut total = 0;
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            return Ok(());
        }
        total += n;
        ensure!(total <= 16 * 1024 * 1024, "terminal transcript limit");
        let payload = json!({"id":id,"base64":STANDARD.encode(&buffer[..n])});
        handle.block_on(db.terminal_event(
            session.clone(),
            "TerminalOutput",
            payload.to_string(),
        ))?;
    }
}
