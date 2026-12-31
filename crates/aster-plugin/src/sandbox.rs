use crate::{MAX_INPUT, MAX_OUTPUT};
use anyhow::{Context, Result, ensure};
use wasmi::{
    Config, Engine, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
};

/// A fresh interpreter for every invocation. There is no WASI, shared store,
/// environment, filesystem, network or Aster host callback in the linker.
pub(crate) struct Guest {
    store: Store<StoreLimits>,
    alloc: TypedFunc<i32, i32>,
    run: TypedFunc<(i32, i32), i64>,
    memory: Memory,
}
impl Guest {
    pub(crate) fn prepare(bytes: &[u8]) -> Result<Self> {
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, bytes).context("WebAssembly 模块格式无效")?;
        ensure!(module.imports().next().is_none(), "插件不得导入外部接口");
        let limits = StoreLimitsBuilder::new()
            .memory_size(8 * 1024 * 1024)
            .instances(1)
            .memories(1)
            .tables(1)
            .table_elements(4096)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(&engine, limits);
        store.limiter(|limits| limits);
        store
            .set_fuel(8_000_000)
            .map_err(|_| anyhow::anyhow!("无法启用插件计算限额"))?;
        let instance = Linker::new(&engine)
            .instantiate(&mut store, &module)
            .context("插件的资源声明超出限制")?
            .ensure_no_start(&mut store)
            .context("插件不得带自动启动函数")?;
        let memory = instance
            .get_memory(&store, "memory")
            .context("缺少插件内存 memory")?;
        let alloc = instance
            .get_typed_func(&store, "alloc")
            .context("插件没有有效的 alloc 函数")?;
        let run = instance
            .get_typed_func(&store, "run")
            .context("插件没有有效的 run 函数")?;
        Ok(Self {
            store,
            alloc,
            run,
            memory,
        })
    }

    pub(crate) fn apply(mut self, input: &str) -> Result<String> {
        ensure!(input.len() <= MAX_INPUT, "插件输入不能超过 64 KiB");
        let length = input.len() as i32;
        let offset = self
            .alloc
            .call(&mut self.store, length)
            .context("插件分配输入内存失败")?;
        self.memory
            .write(&mut self.store, offset as u32 as usize, input.as_bytes())
            .map_err(|_| anyhow::anyhow!("插件返回了无效的输入区域"))?;
        let result = self
            .run
            .call(&mut self.store, (offset, length))
            .context("插件运行失败或超出计算限额")? as u64;
        let size = result as u32 as usize;
        ensure!(size <= MAX_OUTPUT, "插件输出超过 192 KiB");
        let mut output = vec![0; size];
        self.memory
            .read(&self.store, (result >> 32) as usize, &mut output)
            .map_err(|_| anyhow::anyhow!("插件返回了无效的输出区域"))?;
        let text = String::from_utf8(output).context("插件输出不是有效的 UTF-8 文本")?;
        ensure!(!text.contains('\0'), "插件输出含有空字节");
        Ok(text)
    }
}
