# 手动设备登记

1. 由部署管理员通过独立 PKI 准备两套隔离 CA。外层签发 Relay 服务证书（SAN 匹配 link.name）与 Host 注册客户端证书。内层签发 Server 服务证书（SAN 匹配 Desktop 访问的域名）与每台设备的独立客户端证书。用途分别为 serverAuth、clientAuth。私钥由各端保管。
2. Relay 只接收 outer.crt、relay.crt、relay.key。按 deploy/relay.toml 运行 aster-relay-server。Server 收到 outer.crt、link.crt、link.key、inner.crt、server.crt、server.key。将 deploy/link.toml 的内容追加到 Server 配置。
3. 管理员核对设备证书后将公钥证书存到 devices 列表中的路径，修改路径列表需重启。每次握手都重新核对证书文件。移走文件将拒绝新连接，已建立的流可持续至关闭或连接时限。需立即结束时重启对应 Relay。
4. Desktop 配置 ASTER_URL=https://设备入口域名:9444、ASTER_CA 指向 inner.crt，ASTER_IDENTITY 指向该设备的证书与私钥拼接 PEM，另设 ASTER_TOKEN。配置文件和 PEM 使用权限受限目录。

测试中的临时证书仅供回环验证。二维码、短码、配对链接、在线审批、主动撤销和自动轮换待实现。
