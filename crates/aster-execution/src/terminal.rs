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
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
};
use tokio::runtime::Handle;
use uuid::Uuid;

struct Terminal {
    viewport: Arc<Mutex<Viewport>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    revision: Arc<AtomicI64>,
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
    history_slots: Arc<tokio::sync::Semaphore>,
}
impl Default for Terminals {
    fn default() -> Self {
        Self {
            items: Default::default(),
            recent: Default::default(),
            cells: Arc::new(tokio::sync::Semaphore::new(1_048_576)),
            // At most 16 × 128 historical rows, even across resizes to 1000 columns.
            history_slots: Arc::new(tokio::sync::Semaphore::new(16)),
        }
    }
}

struct Viewport {
    parser: vt100::Parser,
    capacity: tokio::sync::OwnedSemaphorePermit,
    _history: Option<tokio::sync::OwnedSemaphorePermit>,
}
fn cells(size: PtySize) -> u32 {
    u32::from(size.rows) * u32::from(size.cols)
}
impl Viewport {
    fn new(
        pool: &Arc<tokio::sync::Semaphore>,
        size: PtySize,
        history: Option<tokio::sync::OwnedSemaphorePermit>,
    ) -> Result<Self> {
        let capacity = pool
            .clone()
            .try_acquire_many_owned(cells(size))
            .context("terminal grid limit")?;
        let parser = vt100::Parser::new(
            size.rows.try_into()?,
            size.cols.try_into()?,
            if history.is_some() { 128 } else { 0 },
        );
        Ok(Self {
            parser,
            capacity,
            _history: history,
        })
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
    fn snapshot(&mut self, id: String, after: i64, closed: bool, history: bool) -> Reply {
        let screen = self.parser.screen_mut();
        let mut scrollback = Vec::new();
        if history && !screen.alternate_screen() {
            let (rows, cols) = screen.size();
            let mut remaining = screen.scrollback_len();
            while remaining > 0 {
                screen.set_scrollback(remaining);
                let count = remaining.min(usize::from(rows.get()));
                scrollback.extend(screen.rows(0, cols.get()).take(count));
                remaining -= count;
            }
            screen.set_scrollback(0);
            // Bound repeated snapshot traffic even when every cell contains Unicode.
            let mut bytes = 0;
            let keep = scrollback
                .iter()
                .rev()
                .take_while(|line| {
                    bytes += line.len() + 1;
                    bytes <= 32 * 1024
                })
                .count();
            scrollback.drain(..scrollback.len() - keep);
        }
        let (rows, cols) = screen.size();
        Reply::TerminalScreen {
            id,
            rows: rows.get(),
            cols: cols.get(),
            lines: screen.rows(0, cols.get()).collect(),
            scrollback,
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
    fn screen(
        &self,
        db: &Store,
        key: Key,
        include_closed: bool,
        persist: bool,
    ) -> Result<Reply> {
        let items = self.items.lock().unwrap();
        if let Some(term) = items.get(&key).cloned() {
            let revision = term.revision.clone();
            drop(items);
            // The output and resize paths record their events under this lock.
            let mut viewport = term.viewport.lock().unwrap();
            let after = if persist {
                Handle::current().block_on(db.cursor())?
            } else {
                revision.load(Ordering::Relaxed)
            };
            return Ok(viewport.snapshot(key.1, after, false, include_closed));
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
        self.call_inner(db, session, root, shell, action, true).await
    }

    /// Project-owned terminal for a workspace sidebar without a session. Output
    /// is served from the in-memory viewport and monotonic revision counter, so
    /// nothing is written to session-scoped `events` rows.
    pub async fn call_project(
        &self,
        db: Store,
        owner: String,
        root: Option<PathBuf>,
        shell: PathBuf,
        action: Action,
    ) -> Result<Reply> {
        self.call_inner(db, owner, root, shell, action, false).await
    }

    async fn call_inner(
        &self,
        db: Store,
        session: String,
        root: Option<PathBuf>,
        shell: PathBuf,
        action: Action,
        persist: bool,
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
                    return terminals.screen(&db, (session, id), false, persist);
                }
                Action::ObserveTerminal { id } => {
                    return terminals.screen(&db, (session, id), true, persist);
                }
                Action::OpenTerminal { rows, cols } => {
                    return terminals.open(
                        db,
                        session,
                        root.context("missing terminal directory")?,
                        shell,
                        size(rows, cols)?,
                        persist,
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
                    term.revision.fetch_add(1, Ordering::Relaxed);
                    if persist {
                        let payload = json!({"id":id,"rows":rows,"cols":cols});
                        Handle::current().block_on(db.terminal_event(
                            session,
                            "TerminalResized",
                            payload.to_string(),
                        ))?;
                    }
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
        persist: bool,
    ) -> Result<Reply> {
        let viewport = Arc::new(Mutex::new(Viewport::new(
            &self.cells,
            size,
            self.history_slots.clone().try_acquire_owned().ok(),
        )?));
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
        let revision = Arc::new(AtomicI64::new(0));
        let terminal = Terminal {
            viewport: viewport.clone(),
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(child.clone_killer()),
            revision: revision.clone(),
        };
        items.insert(key.clone(), Arc::new(terminal));
        drop(items);
        let terminals = self.clone();
        let handle = Handle::current();
        std::thread::spawn(move || {
            if let Err(error) = relay_output(
                &handle,
                &db,
                &key,
                reader,
                &viewport,
                &revision,
                persist,
            ) {
                tracing::warn!(%error,"terminal output stopped");
                let _ = child.kill();
            }
            let status = child.wait().ok().map(|s| s.exit_code());
            let mut items = terminals.items.lock().unwrap();
            revision.fetch_add(1, Ordering::Relaxed);
            let after = if persist {
                handle.block_on(db.cursor()).unwrap_or_default()
            } else {
                revision.load(Ordering::Relaxed)
            };
            {
                let frame = viewport
                    .lock()
                    .unwrap()
                    .snapshot(key.1.clone(), after, true, true);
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
            if persist {
                let payload = json!({"id":key.1,"exit":status});
                let _ = handle.block_on(
                    db.terminal_event(session, "TerminalClosed", payload.to_string()),
                );
            }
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
    revision: &Arc<AtomicI64>,
    persist: bool,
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
        revision.fetch_add(1, Ordering::Relaxed);
        if !persist {
            continue;
        }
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
    fn observer_gets_ordered_history_without_moving_live_viewport() {
        let pool = Arc::new(tokio::sync::Semaphore::new(100));
        let slot = Arc::new(tokio::sync::Semaphore::new(1));
        let mut viewport = Viewport::new(
            &pool,
            size(3, 20).unwrap(),
            slot.clone().try_acquire_owned().ok(),
        )
        .unwrap();
        for n in 0..140 {
            viewport.parser.process(format!("row {n}\r\n").as_bytes());
        }
        let Reply::TerminalScreen {
            scrollback, lines, ..
        } = viewport.snapshot("t".into(), 10, false, true)
        else {
            panic!()
        };
        assert_eq!(scrollback.len(), 128);
        assert_eq!(scrollback[0], "row 10");
        assert_eq!(scrollback[127], "row 137");
        assert_eq!(lines, ["row 138", "row 139", ""]);
        let Reply::TerminalScreen {
            scrollback,
            lines: current,
            ..
        } = viewport.snapshot("t".into(), 10, false, false)
        else {
            panic!()
        };
        assert!(scrollback.is_empty());
        assert_eq!(current, lines);
        viewport.parser.process(b"\x1b[3J");
        let Reply::TerminalScreen { scrollback, .. } =
            viewport.snapshot("t".into(), 10, false, true)
        else {
            panic!()
        };
        assert!(scrollback.is_empty());
        drop(viewport);
        assert_eq!(slot.available_permits(), 1);
    }

    #[test]
    fn observer_scrollback_stays_contiguous_under_partial_windows_and_byte_cap() {
        let pool = Arc::new(tokio::sync::Semaphore::new(10_000));
        let mut viewport = Viewport::new(&pool, size(4, 40).unwrap(), None).unwrap();
        for n in 0..37 {
            viewport.parser.process(format!("seq {n}\r\n").as_bytes());
        }
        // Without a history permit the viewport retains no scrollback (plain screen read).
        let Reply::TerminalScreen { scrollback, .. } =
            viewport.snapshot("t".into(), 1, false, true)
        else {
            panic!()
        };
        assert!(scrollback.is_empty());

        let pool = Arc::new(tokio::sync::Semaphore::new(10_000));
        let slot = Arc::new(tokio::sync::Semaphore::new(1));
        let mut viewport =
            Viewport::new(&pool, size(4, 40).unwrap(), slot.try_acquire_owned().ok()).unwrap();
        for n in 0..37 {
            viewport.parser.process(format!("seq {n}\r\n").as_bytes());
        }
        let Reply::TerminalScreen {
            scrollback, lines, ..
        } = viewport.snapshot("t".into(), 2, false, true)
        else {
            panic!()
        };
        assert_eq!(scrollback.len(), 34);
        assert_eq!(lines, ["seq 34", "seq 35", "seq 36", ""]);
        let numbers: Vec<u32> = scrollback
            .iter()
            .chain(&lines[..3])
            .map(|line| line.strip_prefix("seq ").unwrap().parse().unwrap())
            .collect();
        assert_eq!(numbers, (0..37).collect::<Vec<_>>());

        // Multi-byte rows exceed 32 KiB well before 128 rows; the budget keeps the newest tail.
        let row_text = format!("tag {}", "测".repeat(90)); // ~272 bytes per row
        let mut viewport = Viewport::new(
            &pool,
            size(2, 500).unwrap(),
            Arc::new(tokio::sync::Semaphore::new(1))
                .try_acquire_owned()
                .ok(),
        )
        .unwrap();
        for _ in 0..150 {
            viewport
                .parser
                .process(format!("{row_text}\r\n").as_bytes());
        }
        let Reply::TerminalScreen {
            scrollback, lines, ..
        } = viewport.snapshot("t".into(), 3, false, true)
        else {
            panic!()
        };
        assert!(scrollback.len() <= 128);
        assert!(scrollback.iter().map(|line| line.len() + 1).sum::<usize>() <= 32 * 1024);
        assert!(scrollback.iter().all(|line| line == &row_text));
        assert_eq!(lines, [row_text.as_str(), ""]);
        assert_eq!(viewport.parser.screen().scrollback(), 0);
    }

    #[test]
    fn viewport_retains_split_unicode_and_budgets_across_sessions() {
        let pool = Arc::new(tokio::sync::Semaphore::new(80));
        let mut viewport = Viewport::new(&pool, size(4, 20).unwrap(), None).unwrap();
        assert!(Viewport::new(&pool, size(1, 1).unwrap(), None).is_err());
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
        } = viewport.snapshot("t".into(), 42, false, false)
        else {
            panic!()
        };
        assert_eq!((rows, cols, after, cursor), (4, 20, 42, None));
        assert_eq!(&lines[..2], &["a测", "Xecond"]);
        drop(viewport);
        assert_eq!(pool.available_permits(), 80);
    }
}
