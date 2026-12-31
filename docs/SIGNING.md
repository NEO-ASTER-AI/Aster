# 签名与发布前复核

## 仓库边界

原生移动客户端及对应签名脚本已迁移到独立仓库：

- [Aster-Android：APK、AAB 与上传证书](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/SIGNING.md)
- [Aster-iOS：设备归档、描述文件与 TestFlight 准备](https://github.com/NEO-ASTER-AI/Aster-iOS/blob/main/docs/SIGNING.md)
- [Aster-HarmonyOS：HAP、OpenHarmony SDK 与临时签名验证](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS/blob/main/docs/SIGNING.md)

本文件只保留 Aster 主仓的桌面签名流程。生产签名只应在可信发布机和已审阅提交上运行。密钥、口令、授权文件和证书签发材料在仓库外保管，脚本不会向应用商店发布，也不会修改已有发布草稿。

## macOS 与 Windows

在目标系统安装 Python 3.11+、Rust 目标、cargo-packager 0.11.8 与平台构建工具。在仓库根目录运行。脚本会强制核对 cargo-packager 版本，在内存中构造带签名的配置并通过 `--config` 传给打包器，不写入临时 Packager.toml。临时二进制和包验证通过后才移动到新目录，`--out` 必须不存在。

```sh
python3 scripts/desktop_sign.py --arch arm64 --identity "$DEVELOPER_ID" --out dist/mac-arm64
python3 scripts/desktop_sign.py --arch x86_64 --identity "$DEVELOPER_ID" \
  --notarize "$NOTARY_PROFILE" --out dist/mac-x64-notarized
python3 scripts/desktop_sign.py --identity "$WINDOWS_THUMBPRINT" \
  --timestamp "$RFC3161_SERVER" --out dist/windows-release
```

macOS 输入完整的 Developer ID Application 名称，签名需要时间戳。工具检查 APP 信息、目标架构、身份和 Hardened Runtime。只有使用 `--notarize` 才会以指定钥匙串配置提交 APP 和 DMG，执行 [Apple 公证与票据核验](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow)。两种架构分别执行所需模式。

Windows 使用本机证书存储区的指纹选择证书，文件摘要使用 SHA-256，时间戳服务应由证书供应商指定。构建 NSIS 和 MSI 后，用 [Get-AuthenticodeSignature](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.security/get-authenticodesignature) 检查应用 EXE 和两个安装器的信任状态、签名证书与时间戳。

生产凭据和平台信任仍待发行环境验收。`python3 tests/package_config.py` 检查配置和元数据拒绝逻辑，也断言桌面包只有一个主二进制且 Desktop 链接 aster-server。
