# 设备配对与撤销

## 邀请设备

管理员在可信入口发起 `{"method":"invite","role":"operator"}`。响应只返回一次邀请 UUID、六位码、角色和截止时间。设备将 id、code、name 以 JSON POST 到 /v1/pair。使用可信 HTTPS，禁止在代理日志中记录请求体。有效期五分钟，失败五次后拒绝，成功后同一邀请不可重放。

新设备仅此一次收到 credential，包含 id、token、fingerprint。这里的指纹是 `SHA256(token)`，不是证书指纹。核对两侧 SHA-256 指纹后由管理员提交 authorize_device 的 id 和完整 fingerprint。批准前不能访问会话。拒绝或终止访问用 pair_revoke。凭据遗失时撤销并重新邀请。设备可调用 rotate_token 获取新凭据，旧令牌随即失效，响应丢失需重新配对。此流程使用可撤销的随机 Bearer 凭据，复制凭据即可冒用，需在系统密钥存储中保管。它不提供硬件设备证明。

## 证书模式

Server 绑定回环地址，Relay 链路使用两套隔离 CA。外层签发 Relay 服务证书与 Host 注册客户端证书；内层签发 Server 服务证书和每台设备的客户端证书。设备私钥不得提交给 Server，配对接口只接收 PEM 公钥证书。

## 在线登记

1. 管理员通过已认证管理连接调用 `pair_start`，提交非空且不超过 128 字节的设备名称和设备 PEM 证书。证书指纹是证书 DER 的 SHA-256，与令牌邀请流程中的 `SHA256(token)` 是不同对象。
2. Server 计算证书 DER 的 SHA-256 指纹，创建五分钟有效的六位数字配对码。数据库只保存 `SHA256(device_id + ":" + code)`，不保存明文配对码。相同指纹重新发起配对会使旧请求失效。
3. 管理员在带外渠道核对设备名称、证书指纹和短码，然后调用 `pair_confirm`。错误码返回 HTTP 400；连续五次有效格式但错误的尝试会使请求过期。过期或被撤销后可以显式重新发起。
4. 确认成功后设备状态为 `active`。Link 在每次内层 TLS 握手后查询账本；只有 `active` 指纹可继续连接。设备列表通过 `devices` 查询，`pair_revoke` 将状态改为 `revoked`。

~~~json
{"method":"pair_start","name":"Phone","certificate":"-----BEGIN CERTIFICATE-----\n..."}
{"method":"pair_confirm","id":"设备 UUID","code":"六位数字"}
{"method":"pair_revoke","id":"设备 UUID"}
~~~

`pair_start` 返回 `pairing`，其中包含 `device` 和仅本次返回的 `code`。确认和撤销返回 `device`。这些调用仍要求 `Authorization: Bearer ...`。证书模式下请求必须另持主令牌，设备令牌在该路径无效；中继上的证书默认只获得 operator。严禁在移动端分发主令牌，移动端应使用独立令牌模式。

## 配置兼容

`[[relay]]` 中的静态 `devices = ["/path/device.crt"]` 仍可使用，适合无需在线登记的部署。使用纯账本模式时设为 `devices = []`。如果某指纹存在于数据库，数据库状态优先于静态列表，因此显式撤销不会被静态文件重新放行。未知指纹才回退到静态证书列表。

Server 通过异步查询向 Link 注入授权判断；独立 `aster-relay-server` 不连接 SQLite，也不保存设备私钥或配对码。

## 撤销范围

证书的状态或角色发生变化时，Server 结束相应长连接。独立令牌模式每个请求重新鉴权，撤销也会使等待中的事件请求失败。已提交的任务继续运行。若管理员把 allow_tokens = true 加入 [[relay]]，内层 TLS 允许不提供设备证书的客户端通过邀请入网，仍要求服务器身份验证，且拒绝无证书客户端持主令牌访问。默认强制内层 mTLS。外层始终强制 mTLS。

测试临时证书只用于回环验证，不得用于生产。生产配置、CA、证书和私钥应放在权限受限目录。

桌面「设备与授权」允许管理员生成邀请。Windows、macOS 和 Linux Desktop 的本机内嵌主机与独立 Server 共用此流程。链接使用 aster://pair，参数为可选 HTTPS host、id 和 code。设备侧在「服务器」粘贴链接并核对地址后提交，管理员刷新列表并核对指纹。若未指定 host，接收方手动填写地址。不要把链接发到公开频道。桌面连接其它主机的 Bearer 凭据只在当前窗口内存保存，SavedServer 不含 token。内嵌主机自己的管理员凭据不同：会在用户数据目录的 `host/host.token` 持久化，Unix 上文件权限为 0600，目录权限为 0700，SQLite 位于同目录。`ASTER_DATA_DIR` 可覆盖数据目录，已存在目录的权限不会自动收紧，应自行检查。

Desktop 自动生成的本机配置位于其用户数据目录的 `host/host.toml`。如需 Relay，可在该文件追加既有 `[[relay]]` 配置并重启 Desktop，保留原来的回环 listen 地址与固定端口；改绑非回环地址会导致启动失败。邀请中的 host 必须填写移动设备能够访问的 HTTPS 入口，内外两套 CA 的路径和内容必须不同。内嵌主机仍只监听回环地址，不应改绑局域网地址来替代 TLS。完整退出 Desktop 后内嵌主机及其 Relay 一起停止，独立 Server 不受桌面退出影响。

### iOS 手动输入

在「邀请配对」切到「手动填写」，核对 HTTPS 地址，填写邀请 ID、六位一次性配对码和设备名。确认目标主机后设备凭据进入本机 Keychain。管理员必须在主机核对指纹并授权，再从「已配对主机」连接。邀请和访问令牌请求都拒绝 HTTP 重定向。
