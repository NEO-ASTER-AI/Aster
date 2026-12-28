# 数据与恢复

SQLite user_version 版本化迁移。sessions 持有 UUID、标题和代理，tasks 按递增序号排队，唯一请求 ID 防止重复提交，提示词与回复关联在任务上。events 以全局自增序号保存会话和任务事件。外键、事务和按会话索引保证一致性。Desktop 只缓存投影。

拟扩展表包括 hosts → devices → permissions → approvals、workspaces → projects → sessions → messages/terminals、agents、workflows → runs、artifacts → versions、plugins → grants、settings、usage。跨表关联限定 host。备份先停服并保留 WAL，恢复到独立目录后校验 integrity_check、foreign_key_check 和版本，核对任务后再启动。
