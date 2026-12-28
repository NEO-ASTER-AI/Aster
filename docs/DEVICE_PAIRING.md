# 设备配对与撤销

## 当前边界

当前实现的是**管理员在线登记已签发设备证书**，不是未认证设备的扫码自助入网。新设备仍需按现有 PKI 流程取得 inner CA 签发、用途为 clientAuth 的证书和私钥，并取得 API Bearer 令牌。Desktop 和移动端尚未提供完整配对向导、二维码生成或 CSR 签名服务。

Server 绑定回环地址，Relay 链路使用两套隔离 CA。外层签发 Relay 服务证书与 Host 注册客户端证书；内层签发 Server 服务证书和每台设备的客户端证书。设备私钥不得提交给 Server，配对接口只接收 PEM 公钥证书。

## 在线登记

1. 管理员通过已认证管理连接调用 `pair_start`，提交不超过 128 字节的设备名称和设备 PEM 证书。
2. Server 计算证书 DER 的 SHA-256 指纹，创建五分钟有效的六位数字配对码。数据库只保存 `SHA256(device_id + ":" + code)`，不保存明文配对码。相同指纹重新发起配对会使旧请求失效。
3. 管理员在带外渠道核对设备名称、证书指纹和短码，然后调用 `pair_confirm`。错误码返回 HTTP 400；连续五次有效格式但错误的尝试会使请求过期。过期或被撤销后可以显式重新发起。
4. 确认成功后设备状态为 `active`。Link 在每次内层 TLS 握手后查询账本；只有 `active` 指纹可继续连接。设备列表通过 `devices` 查询，`pair_revoke` 将状态改为 `revoked`。

~~~json
{"method":"pair_start","name":"Phone","certificate":"-----BEGIN CERTIFICATE-----\n..."}
{"method":"pair_confirm","id":"设备 UUID","code":"六位数字"}
{"method":"pair_revoke","id":"设备 UUID"}
~~~

`pair_start` 返回 `pairing`，其中包含 `device` 和仅本次返回的 `code`。确认和撤销返回 `device`。这些调用仍要求 `Authorization: Bearer ...`；持有令牌的客户端当前具有同级管理员权限，没有按设备拆分 API 权限。

## 配置兼容

`[[relay]]` 中的静态 `devices = ["/path/device.crt"]` 仍可使用，适合无需在线登记的部署。使用纯账本模式时设为 `devices = []`。如果某指纹存在于数据库，数据库状态优先于静态列表，因此显式撤销不会被静态文件重新放行。未知指纹才回退到静态证书列表。

Server 通过异步查询向 Link 注入授权判断；独立 `aster-relay-server` 不连接 SQLite，也不保存设备私钥或配对码。

## 撤销范围

撤销会立即阻断该证书的**新连接**，`tests/relay.py` 对此有端到端验证。已建立的加密流不会因数据库更新被定向断开；需要立即终止现有流量时，应同时重启对应 Relay 链路或采取网络隔离措施，这会影响该链路上的其他设备。单设备在线强制断流、令牌按设备分权、自动轮换、二维码和自助配对仍未完成。

测试临时证书只用于回环验证，不得用于生产。生产配置、CA、证书和私钥应放在权限受限目录。
