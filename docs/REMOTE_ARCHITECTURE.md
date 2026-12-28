# 远程架构

Local 与 Remote 复用同一 HostRuntime 请求。Desktop 本机也连接独立服务。移动端只接远端，离线时保存按主机分区的事件游标。业务 API 以 Server 的数据库为权威。跨网络需 HTTPS 或经完整认证的端到端通道。Relay 出站隧道断开后，Server 调度器仍由自身生命周期管理。每台设备各自追赶历史。
