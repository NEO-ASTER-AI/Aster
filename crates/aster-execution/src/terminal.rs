use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{Reply, WorkspaceAction as Action};
use aster_storage::Store;
use base64::{Engine, engine::general_purpose::STANDARD};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::runtime::Handle;
use uuid::Uuid;

struct Terminal {
    viewport: Arc<Mutex<Viewport>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

type Key = (String, String);
type RecentScreens = Arc<Mutex<VecDeque<(Key, Reply)>>>;
// Keep subscriptions cheap: interpret terminal bytes once, even with no attached devices.
// Limit the aggregate grid area across sessions without changing valid individual dimensions.
#[derive(Clone)]
pub struct Terminals {
    items: Arc<Mutex<BTreeMap<Key, Arc<Terminal>>>>,
    recent: RecentScreens,
    cells: Arc<tokio::sync::Semaphore>,
}
impl Default for Terminals {
    fn default() -> Self {
        Self {
            items: Default::default(),
            recent: Default::default(),
            cells: Arc::new(tokio::sync::Semaphore::new(1_048_576)),
        }
    }
}

struct Viewport {
    parser: vt100::Parser,
    capacity: tokio::sync::OwnedSemaphorePermit,
}
fn cells(size: PtySize) -> u32 {
    u32::from(size.rows) * u32::from(size.cols)
}
impl Viewport {
    fn new(pool: &Arc<tokio::sync::Semaphore>, size: PtySize) -> Result<Self> {
        let capacity = pool
            .clone()
            .try_acquire_many_owned(cells(size))
            .context("terminal grid limit")?;
        let parser = vt100::Parser::new(size.rows.try_into()?, size.cols.try_into()?, 0);
        Ok(Self { parser, capacity })
    }
    fn resize(&mut self, size: PtySize, terminal: &Terminal) -> Result<()> {
        let old = self.capacity.num_permits();
        let new = cells(size) as usize;
        let extra = if new > old {
            Some(
                self.capacity
                    .semaphore()
                    .clone()
                    .try_acquire_many_owned((new - old) as u32)
                    .context("terminal grid limit")?,
            )
        } else {
            None
        };
        terminal.master.lock().unwrap().resize(size)?;
        self.parser
            .set_size(size.rows.try_into()?, size.cols.try_into()?);
        if let Some(extra) = extra {
            self.capacity.merge(extra);
        } else if old > new {
            drop(self.capacity.split(old - new));
        }
        Ok(())
    }
    fn snapshot(&self, id: String, after: i64, closed: bool) -> Reply {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        Reply::TerminalScreen {
            id,
            rows: rows.get(),
            cols: cols.get(),
            lines: screen.rows(0, cols.get()).collect(),
            cursor: (!closed && !screen.hide_cursor()).then(|| screen.cursor_position()),
            after,
            closed,
        }
    }
}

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
        self.items
            .lock()
            .unwrap()
            .get(&(session, id))
            .cloned()
            .context("unknown terminal")
    }
    fn screen(&self, db: &Store, key: Key, include_closed: bool) -> Result<Reply> {
        let items = self.items.lock().unwrap();
        if let Some(term) = items.get(&key).cloned() {
            drop(items);
            // The output and resize paths record their events under this lock.
            let viewport = term.viewport.lock().unwrap();
            let after = Handle::current().block_on(db.cursor())?;
            return Ok(viewport.snapshot(key.1, after, false));
        }
        ensure!(include_closed, "unknown terminal");
        self.recent
            .lock()
            .unwrap()
            .iter()
            .find_map(|(entry, frame)| (entry == &key).then(|| frame.clone()))
            .context("unknown terminal")
    }
    pub fn has_open(&self, session: &str) -> bool {
        self.items
            .lock()
            .unwrap()
            .keys()
            .any(|(id, _)| id == session)
    }

    pub async fn call(
        &self,
        db: Store,
        session: String,
        root: Option<PathBuf>,
        shell: PathBuf,
        action: Action,
    ) -> Result<Reply> {
        let terminals = self.clone();
        tokio::task::spawn_blocking(move || {
            match action {
                Action::Terminals => {
                    let items = terminals.items.lock().unwrap();
                    let ids = items
                        .keys()
                        .filter(|(s, _)| s == &session)
                        .map(|(_, id)| id.clone())
                        .collect();
                    return Ok(Reply::Terminals(ids));
                }
                Action::TerminalScreen { id } => {
                    return terminals.screen(&db, (session, id), false);
                }
                Action::ObserveTerminal { id } => {
                    return terminals.screen(&db, (session, id), true);
                }
                Action::OpenTerminal { rows, cols } => {
                    return terminals.open(
                        db,
                        session,
                        root.context("missing terminal directory")?,
                        shell,
                        size(rows, cols)?,
                    );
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
                    let term = terminals.get(session.clone(), id.clone())?;
                    let mut screen = term.viewport.lock().unwrap();
                    screen.resize(size(rows, cols)?, &term)?;
                    let payload = json!({"id":id,"rows":rows,"cols":cols});
                    Handle::current().block_on(db.terminal_event(
                        session,
                        "TerminalResized",
                        payload.to_string(),
                    ))?;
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
        let viewport = Arc::new(Mutex::new(Viewport::new(&self.cells, size)?));
        let pair = native_pty_system().openpty(size)?;
        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let mut command = CommandBuilder::new(shell);
        command.cwd(root);
        command.env_remove("ASTER_TOKEN");
        command.env_remove("ASTER_RELAY_TOKEN");
        command.env("TERM", "xterm-256color");
        let mut items = self.items.lock().unwrap();
        ensure!(items.len() < 32, "terminal limit");
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let id = Uuid::new_v4().to_string();
        let key = (session.clone(), id.clone());
        let terminal = Terminal {
            viewport: viewport.clone(),
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(child.clone_killer()),
        };
        items.insert(key.clone(), Arc::new(terminal));
        drop(items);
        let terminals = self.clone();
        let handle = Handle::current();
        std::thread::spawn(move || {
            if let Err(error) = relay_output(&handle, &db, &key, reader, &viewport) {
                tracing::warn!(%error,"terminal output stopped");
                let _ = child.kill();
            }
            let status = child.wait().ok().map(|s| s.exit_code());
            let mut items = terminals.items.lock().unwrap();
            if let Ok(after) = handle.block_on(db.cursor()) {
                let frame = viewport
                    .lock()
                    .unwrap()
                    .snapshot(key.1.clone(), after, true);
                if let Reply::TerminalScreen { lines, .. } = &frame
                    && lines.iter().map(String::len).sum::<usize>() <= 256 * 1024
                {
                    let mut recent = terminals.recent.lock().unwrap();
                    if recent.len() == 8 {
                        recent.pop_front();
                    }
                    recent.push_back((key.clone(), frame));
                }
            }
            items.remove(&key);
            drop(items);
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
    viewport: &Mutex<Viewport>,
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
        let mut screen = viewport.lock().unwrap();
        screen.parser.process(&buffer[..n]);
        let payload = json!({"id":id,"base64":STANDARD.encode(&buffer[..n])});
        handle.block_on(db.terminal_event(
            session.clone(),
            "TerminalOutput",
            payload.to_string(),
        ))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewport_retains_split_unicode_and_budgets_across_sessions() {
        let pool = Arc::new(tokio::sync::Semaphore::new(80));
        let mut viewport = Viewport::new(&pool, size(4, 20).unwrap()).unwrap();
        assert!(Viewport::new(&pool, size(1, 1).unwrap()).is_err());
        viewport.parser.process(b"a\x1b[35m\xe6");
        viewport
            .parser
            .process(b"\xb5\x8b\x1b[0m\r\nsecond\rX\x1b[?25l");
        let Reply::TerminalScreen {
            rows,
            cols,
            lines,
            after,
            cursor,
            ..
        } = viewport.snapshot("t".into(), 42, false)
        else {
            panic!()
        };
        assert_eq!((rows, cols, after, cursor), (4, 20, 42, None));
        assert_eq!(&lines[..2], &["a测", "Xecond"]);
        drop(viewport);
        assert_eq!(pool.available_permits(), 80);
    }
}
