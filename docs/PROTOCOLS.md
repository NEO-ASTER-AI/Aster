# 接口约定

HTTP JSON /v1，Bearer 认证。Session、Task 使用 UUID。客户端为每次提示生成请求 ID，重试复用原 ID 和内容。事件按 seq 升序，after 为排除游标，支持按 session 限定。仅在处理后推进游标。长轮询超时返回空列表，客户端重试。各过滤条件分别维护游标。

## 调用方式

GET /healthz 返回 ok。POST /v1/call 使用 Content-Type application/json 和 Authorization: Bearer 后接令牌。请求对象包含 method，响应为 type 与 data，ok 无 data。失败使用 HTTP 状态，缺失或错误认证返回 401，业务调用失败目前统一 400，JSON 提取错误由 Axum 返回。

|method|附加字段|结果类型|
|---|---|---|
|status|无|status，含版本和可选 Agent 名称|
|sessions|无|sessions，含归档|
|create|title、agent|session|
|rename、fork|session、title|session，Fork 复制已完成轮次|
|archive|session、archived|session|
|submit|session、id、prompt|task，提示最多 65536 字节|
|history|session|history，含审批 ID 和内容|
|cancel|id 为任务 ID|ok|
|decide|id 为本次审批 ID、allow 布尔值|ok|
|events|after、可选 session、wait_ms|events，每页最多 128 条，最长等待 25 秒|

~~~json
{"method":"events","after":0,"wait_ms":20000}
~~~

文本驱动每轮起一个进程，stdin 写入完成轮次和新提示，stdout 要求 UTF-8。ACP 驱动按行解析 JSON-RPC，依次 initialize、session/new、session/prompt，仅接收 v1，处理文本、计划、工具状态和单次审批。每轮重建上下文。取消和超时终止进程。未知的双向请求返回 -32601。
