# GitHub Packages 分发

状态：两种格式已发布，远端回读与独立接入验证完成；当前可见性均为 private。日期：2026-12-02。

## 目标与范围

让调用方通过包管理工具获取已发布 `v0.1.0-rc.1` 的 SDK，而不是仅在 Release 下载附件。
提供 NuGet 和 GHCR OCI 制品。首版仍限 Linux x86_64 / .NET 8，
不新增传输、ABI、wire 或其他操作系统支持；不改已有 Release/tag，不把分发验收写成生产认证。
GitHub Packages 不提供原生 Cargo 或 Go module registry：Rust 保持固定提交源码接入，
Go 保持现有模块/SDK 接入。GHCR 存放 SDK 数据制品，不构建游戏服务镜像。

## 行为契约

- 当准备包时，必须指定 SDK 归档及独立预期 SHA256，核对包内来源与清单后再读取文件；
  从已验证包提取二进制，不以当前 HEAD 重新编译并冒用旧提交资格。
- 当 C# 引用 NuGet 时，必须通过 PackageReference 获取托管 API 与匹配的 native 库，
  发布输出包含 native 库；不要求调用方手工复制 .so 或设置 LD_LIBRARY_PATH。
- 当拉取 GHCR SDK 时，所得 tar.gz 与原 Release SDK 字节完全一致；包页面关联 rnetlib 仓库，
  记录源码提交、SDK SHA256、平台、候选版本和许可证信息，并支持按 digest 拉取。
- 当相同版本已存在时，只可核对并复用相同内容；冲突则失败，不移动 tag、覆盖或删除包。
- 当认证、上传、远端摘要或真实安装验证失败时，不宣称发布完成；两个 registry 独立记录结果，
  不因一方失败删除另一方已发布的版本。凭据不进入源码、包、命令输出或证据日志。

## 包布局与实现

1. NuGet：使用 `RNet.Game`、版本 `0.1.0-rc.1`，关联 `https://github.com/jeffreycsj/rnetlib`。
   按 NuGet native asset 规则放置 RNet.dll、XML 注释与 `runtimes/linux-x64/native/librnet.so`，
   附许可证和来源说明。通过独立 .NET 消费项目验证实际 RID 选择、编译与 publish 的加载行为。
   不声称仅凭 `linux-x64` RID 就兼容所有 Linux；记录该二进制的系统依赖与已验证环境。
2. GHCR：使用 `ghcr.io/jeffreycsj/rnetlib-sdk:0.1.0-rc.1`，通过受版本约束的 ORAS 工具
   推送 SDK archive/checksum，设置 OCI source/revision/description/license 元数据。
   不设置浮动 latest；上传后按 digest 拉取到空目录并核对 SDK SHA256。
3. 新增聚焦的打包/验证脚本和测试，复用现有包来源与安全解压校验，避免复制一套资格规则。
   如果已有工具不足，记录具体差异后补必要验证，不放宽现有大小、路径和来源限制。
4. 发布优先使用 Actions 的 `GITHUB_TOKEN` + `packages: write`；若直接在本机发布，
   GitHub Packages 要求 classic PAT 的 `write:packages`（及拉取所需 read 权限）。
   现有 fine-grained PAT 不能直接作为 Packages 发布凭据，不向用户索取聊天中的 token。
   新增/触发工作流前单独核对现有 workflow 写入和 Actions 权限；不自动扩大令牌权限。
5. 本地包和真实消费测试先完成，再处理唯一必要的远端权限。发布后核对仓库关联与可见性，
   如仍为 private，明确说明安装的认证要求，不将 package 页面存在等同匿名可下载。

## 固定输入

- Release：`v0.1.0-rc.1`；源码：`c053533b85dfe6aa031f6a9a8a1f8406a498de3c`。
- SDK SHA256：`ba9675479da16d427e0cb24b36d7ccdbb97257bf38c6bac9b8ff44479fffb82e`。
- 新包格式/安装流程需单独验收；旧九项通过仅证明其中使用的原 SDK，不自动覆盖包装与分发。

## 任务与验收

- [x] 用户确认包类型与上述方案。
- [x] 基线检查后 TDD：错误摘要/来源、缺失 native、平台不匹配、文件映射、版本格式及本地输出覆盖保护。
- [x] 实际认证、上传、下载及同版本同摘要重试通过。
- [ ] 远端冲突、认证失败和上传中断的自动化故障注入验证；本次成功发布不视为这些边界已覆盖。
- [x] 所选包格式的本地生成与内容验证；所有构建串行且保留至少 15 GiB 可用内存。
- [x] 独立消费者从实际 nupkg/OCI 产物安装，验证 TCP/UDP/KCP；无源码树库路径兜底。
- [x] 完成本地对抗性复核与接入文档，确认版本、平台、系统依赖及凭据行为。
- [x] 使用可用的 registry 认证发布，核对仓库关联、远端内容与安装流程，给出 Packages 链接。

## 依据

- [GitHub Packages 支持范围](https://docs.github.com/en/packages/learn-github-packages/introduction-to-github-packages)
- [GitHub NuGet registry 与认证](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-nuget-registry)
- [GHCR 与仓库关联](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry)
- [NuGet native asset 布局](https://learn.microsoft.com/nuget/create-packages/native-files-in-net-packages)


## 本地实现记录

- 现有来源/清单保护的 19 项测试基线通过。新测试先因模块缺失失败，再补实现；文件映射
  与版本前导零分别记录 RED/GREEN。NuGet 初次打包失败日志保留，未抑制 NuGet 警告。
- `.NET 8` 托管库采用 `lib/net8.0`，native 由 `runtimes/linux-x64/native` 选择；显式
  nuspec 描述预编译文件，避免空构建项目的引用分组推断。SDK 的 DLL/SO 字节未变。
- 隔离 NuGet 缓存实测 build/publish 自动加载 native，TCP/UDP/KCP 完成；Windows、ARM64、
  musl RID 明确拒绝。OCI digest 拉取后 SDK 摘要匹配，C/C++/Go 三传输接入通过。
- 原 native 引用 GLIBC_2.34；完整依赖和符号要求写入包，未宣称支持所有 Linux 发行版。
- 2026-12-01 本地验收时远端尚未发布；2026-12-02 使用 classic PAT 完成发布。
  现有 Release 不改动；远端状态与消费验证见下方发布验收记录。


## 本地复核结论

复核范围为新打包器、NuGet 元数据/平台检查、独立消费者、测试与文档。已修复的主要问题是
nuspec 无扩展名文件目标冲突、无必要引用分组及前导零预发布版本。全量 Python 脚本回归
129 项通过；实际消费不 mock native/socket，不依赖构建树或旧 NuGet 缓存。

本地验收不能替代 registry 验证；后续远端结果记录如下。两种原始候选保持在
`target/registry-packages/0.1.0-rc.1/`，此次发布未重新构建或替换其内容。

## 远端发布验收（2026-12-02）

- NuGet 与 GHCR 均已发布并关联 `jeffreycsj/rnetlib`，当前可见性为 private。
- 远端 nupkg、OCI manifest 与 SDK 摘要和候选完全一致；具体地址与摘要见
  [Packages 接入说明](../../docs/github-packages.md)。
- C# 使用新缓存从 GitHub feed 恢复后，build/publish 及 TCP/UDP/KCP 通过；
  GHCR SDK 的 C/C++11/Go 三传输接入通过，未依赖源码树的 native 库。
- NuGet 签名下载重定向处理后，同摘要已发布版本的重试完成，未覆盖或删除版本。
  尚未自动化验证远端不同内容冲突、认证失败或上传中断，不把这些列为通过。
- 发布与测试证据记录在 `target/registry-publication/20261202/`，当前仅为本机保存；
  不声称匿名安装可用，也不扩大原始 SDK 的生产资格范围。
