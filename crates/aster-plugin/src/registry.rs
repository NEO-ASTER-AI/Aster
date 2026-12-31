use crate::{Entry, Package, valid_id};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
};
const MAX_INSTALLED: usize = 64;

#[derive(Clone)]
pub struct Registry {
    root: PathBuf,
}

impl Registry {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn guard(&self) -> Result<File> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&self.root)?;
        ensure!(self.root.symlink_metadata()?.is_dir(), "插件目录无效");
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(".lock"))?;
        file.try_lock()
            .context("另一个窗口正在更新插件，请稍后重试")?;
        Ok(file)
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        ensure!(valid_id(id), "无效的插件标识");
        Ok(self.root.join(format!("plugin-{id}.json")))
    }

    pub fn list(&self) -> Result<Vec<Entry>> {
        if !self.root.try_exists()? {
            return Ok(Vec::new());
        }
        ensure!(self.root.symlink_metadata()?.is_dir(), "插件目录无效");
        let mut items = Vec::new();
        for file in fs::read_dir(&self.root)? {
            let file = file?;
            let name = file.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|n| n.strip_prefix("plugin-"))
                .and_then(|n| n.strip_suffix(".json"))
            else {
                continue;
            };
            ensure!(items.len() < MAX_INSTALLED, "已超出本机插件上限");
            let package = Package::read(&file.path())?;
            ensure!(package.entry().id == id, "本地插件与清单标识不符");
            items.push(package.meta);
        }
        items.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(items)
    }

    fn checked(&self, entry: &Entry) -> Result<Package> {
        let stored = Package::read(&self.path(&entry.id)?)?;
        ensure!(stored.entry() == entry, "插件已经变化，请刷新后重新确认");
        Ok(stored)
    }

    /// Never replace a different snapshot from another window. Instantiation
    /// validates the binary but cannot execute a start function.
    pub fn install(&self, package: &Package, prior: Option<&Entry>) -> Result<()> {
        crate::Guest::prepare(&package.bytes)?;
        let _guard = self.guard()?;
        let path = self.path(&package.meta.id)?;
        if let Some(entry) = prior {
            ensure!(
                entry.id == package.meta.id && entry.version < package.meta.version,
                "更新必须使用相同标识和更高版本"
            );
            self.checked(entry)?;
        } else {
            ensure!(self.list()?.len() < MAX_INSTALLED, "最多可安装 64 个插件");
            ensure!(!path.try_exists()?, "已安装同名插件，请刷新列表");
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&package.encode())?;
        temp.as_file().sync_all()?;
        if prior.is_some() {
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        Ok(())
    }

    pub fn remove(&self, entry: &Entry) -> Result<()> {
        let _guard = self.guard()?;
        self.checked(entry)?;
        fs::remove_file(self.path(&entry.id)?)?;
        Ok(())
    }

    pub fn run(&self, entry: &Entry, input: &str) -> Result<String> {
        self.checked(entry)?.run(input)
    }
}
