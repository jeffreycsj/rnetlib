# GitHub Packages

当前状态：**2026-12-02 已发布 `0.1.0-rc.1`，远端下载与独立接入验证通过**。
两个包都已关联 `jeffreycsj/rnetlib`，当前可见性为 **private**，安装者须有包读取权限并提供认证。
这两种格式包裹已有 Release SDK，不重新构建 native 库，不扩展原版本的生产验证范围。

## 包与平台

| 格式 | 包身份 | 用法 |
| --- | --- | --- |
| NuGet | `RNet.Game` / `0.1.0-rc.1` | .NET 8 的 PackageReference；自动部署匹配的 native 库 |
| OCI | `ghcr.io/jeffreycsj/rnetlib-sdk:0.1.0-rc.1` | ORAS 拉取完整 SDK；不是可运行的游戏服务镜像 |

首版源自 Release `v0.1.0-rc.1` 的 `linux-x86_64.tar.gz`，提交为
`c053533b85dfe6aa031f6a9a8a1f8406a498de3c`，SHA256 为
`ba9675479da16d427e0cb24b36d7ccdbb97257bf38c6bac9b8ff44479fffb82e`。

NuGet 的托管程序集和 XML 注释位于 `lib/net8.0`，native 位于
`runtimes/linux-x64/native/librnet.so`。`.NET 8` 使用 PackageReference；本包不支持
旧 packages.config。导入的 MSBuild target 拒绝 Windows、ARM64、musl 等不支持的 RID。
未设置 RuntimeIdentifier 时按当前 .NET SDK 的平台检查；交叉发布须显式指定 `linux-x64`。
项目可以列出多个 `RuntimeIdentifiers`，每次 build/publish 按实际选中的 RID 校验。
.NET 8 默认 portable RID graph 不支持 `ubuntu.22.04-x64` / `rhel.9-x64` 这类发行版 RID；
本包不启用已弃用的完整 RID graph，也不按字符串前缀放行。glibc x64 发行版统一使用
`linux-x64`，同时满足包内记录的 GLIBC 符号版本要求。

该 native 库引用 `GLIBC_2.34` 等版本符号，依赖 `libgcc_s.so.1`、`libc.so.6`、
`libm.so.6` 和 `ld-linux-x86-64.so.2`。完整要求记录在包内 `native-requirements.json`。
RID 匹配不保证旧发行版可用；Windows/macOS/Unity/IL2CPP 不在本次验证范围。
源码与 native 的 ABI 必须配套，调用方仍需持续正容量 poll；恢复仅支持同一 runtime。

## 本地构建与独立消费检查

准备 .NET 8、Python 3.10+、readelf、C/C++ 编译器、Go，以及 ORAS **1.4.0**。
ORAS Linux amd64 官方归档 SHA256 为
`d8e1dce2fd8ce996f1d901845b688eb0cf505a6082897606f053825bb47935d1`；
工具来源见 [ORAS 1.4.0](https://github.com/oras-project/oras/releases/tag/v1.4.0)。
所有构建串行，启动前满足 19 GiB 可用内存并在运行中保留 15 GiB，使用现有资源保护器。

```sh
python3 -B scripts/build_registry_packages.py \
  --sdk /path/to/linux-x86_64.tar.gz \
  --sha256 ba9675479da16d427e0cb24b36d7ccdbb97257bf38c6bac9b8ff44479fffb82e \
  --commit c053533b85dfe6aa031f6a9a8a1f8406a498de3c \
  --version 0.1.0-rc.1 --output target/registry-packages/candidate-001

python3 -B scripts/check_registry_packages.py \
  --packages target/registry-packages/candidate-001 \
  --sha256 ba9675479da16d427e0cb24b36d7ccdbb97257bf38c6bac9b8ff44479fffb82e \
  --commit c053533b85dfe6aa031f6a9a8a1f8406a498de3c
```

`DOTNET` 和 `ORAS` 可指定隔离工具路径。输出目录必须不存在；失败只留临时构建日志，
不会覆盖以前版本。打包只接受明确的原始 SDK 摘要、干净来源和 x86_64 ELF；归档内
路径、清单、文件大小与链接检查复用现有交付校验。包装器本身的源码身份也写入
`packages.json`，不能把新包装器的未提交修改冒充已验证 SDK 提交。

输出包括 `.nupkg`、OCI layout、原始 SDK/checksum、OCI manifest 和 `packages.json`。
OCI 创建时间取源码提交时间以保持重复包装的 manifest 稳定，不代表测试运行时间。
NuGet archive 应原样保留用于重试，不依赖重建后 ZIP 字节完全一致。

独立检查会使用全新 NuGet 缓存，仅配置本地产物源，没有 ProjectReference 或源码树
native 路径；清除 LD_LIBRARY_PATH 后验证 build、publish 和 TCP/UDP/KCP。
另外从 OCI digest 拉取并检查 SDK，再以其内容编译/运行 C/C++/Go 三传输示例。
这些工具会运行匹配预期 SDK 的代码，只用于受信构建产物的接入验证，不是下载不明包的沙箱。

## 发布认证与不可覆盖规则

GitHub Packages 使用 classic PAT 的 `write:packages`/`read:packages`，或仓库 Actions 的
`GITHUB_TOKEN` + `packages: write`。此前用于 Release 的 fine-grained PAT 不适用。
本地凭据约定文件为 `~/.config/rnet-release/packages-token`，仅保存 token，权限 600；
不要把凭据写进源码、包、nuget.config 或命令参数。Actions 发布需要先确认工作流配置与权限，
仓库已提供默认禁用的 `registry-packages.yml`，未启用或执行远端发布。

实际发布前必须核对现有 NuGet 版本与 OCI tag；同名不同内容则停止。NuGet 不能用
`--skip-duplicate` 隐藏冲突，OCI 不得把已有版本 tag 移到新 digest。操作者须串行发布；
OCI tag 更新没有跨发布者的原子 compare-and-swap 保证。任一 registry 失败时保留另一方
的真实结果，不删除已成功版本，也不把整次任务写成成功。

发布后从远端重新下载 `.nupkg`/OCI digest，核对内容，再使用空缓存完成接入测试，确认
包与仓库关联、可见性。GitHub 新包可能默认为 private；NuGet 即使公开也可能要求认证，
不能只凭 Packages 页面出现就声称所有调用方均可匿名安装。

## 已发布包的消费方式

NuGet：添加 `https://nuget.pkg.github.com/jeffreycsj/index.json`，源名称为 `github`。
通过凭据管理器或环境变量 `NuGetPackageSourceCredentials_github` 提供认证，格式为
`Username=你的GitHub用户名;Password=你的classic-PAT;ValidAuthenticationTypes=Basic`。
不在文档命令中填入真实 token。配置好后使用：

```sh
dotnet add package RNet.Game --version 0.1.0-rc.1
dotnet publish -r linux-x64 --self-contained false
```

OCI：通过 `oras login ghcr.io --password-stdin` 登录，然后按发布记录的固定 digest 拉取：

```sh
oras pull ghcr.io/jeffreycsj/rnetlib-sdk@sha256:36a8b8ab885245b15a808b4c3a4877bfefd3db50ca33b48022c26ba2e03cd694
sha256sum -c linux-x86_64.tar.gz.sha256
tar -xzf linux-x86_64.tar.gz
```

包页面：

- [RNet.Game / NuGet](https://github.com/users/jeffreycsj/packages/nuget/package/RNet.Game)
- [rnetlib-sdk / GHCR](https://github.com/users/jeffreycsj/packages/container/package/rnetlib-sdk)

当前需要登录有权限的 GitHub 账号查看；未登录或无权访问时可能显示 404。
Cargo/Go 没有 GitHub Packages 原生 registry；Rust 使用固定源码提交，Go 使用现有模块/SDK。

## 本次发布验证记录

- NuGet `RNet.Game.0.1.0-rc.1.nupkg` SHA256：
  `ed01f6516fef91a5c88242c9a8a5418c6ef03d220b97594d5e2ea26dfb18a629`。
- OCI manifest digest：
  `sha256:36a8b8ab885245b15a808b4c3a4877bfefd3db50ca33b48022c26ba2e03cd694`。
- 发布后从 GitHub 下载 NuGet 和 OCI 内容，确认字节摘要与原本地候选一致，未修改已有 Release。
- 使用全新 NuGet 缓存、仅配置 GitHub feed，实测 C# build/publish 自动加载 native 和三传输收发；
  恢复后的缓存 nupkg 摘要也与候选相同。Windows、ARM64、musl RID 仍明确拒绝。
- 使用远端 OCI SDK 实测 C/C++11/Go 三传输接入。首次回读遇到 NuGet 签名重定向时停止，
  随后以不转发 GitHub 认证头的方式下载；重试只复用了摘要相同的已发布版本，未覆盖内容。
- 本机发布记录及日志在 `target/registry-publication/20261202/`；其中含来源、摘要、可见性和验证结果。
  本次为分发验证，不代表新增目标环境长稳结果或生产认证；本机日志尚未作为长期证据发布到 Release。

依据：[GitHub NuGet 认证](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-nuget-registry)、
[NuGet 环境凭据](https://learn.microsoft.com/en-us/nuget/consume-packages/consuming-packages-authenticated-feeds)。


包装器源码默认必须是干净工作树。仅本地试验可以显式添加
`--allow-dirty-development`；这样的 `packages.json` 会记录
`publishable_wrapper: false`，不能用作发布输入。此规则不改写 rc.1 当时的
真实 dirty 包装器记录，也不让历史验证覆盖当前源码。

消费检查使用标准 `dotnet publish -r linux-x64 --self-contained false` 并执行
生成的 AppHost，不再强制关闭 AppHost。必须安装对应 .NET 8 Linux x64 host
pack；缺少 pack 应使验证失败。未指定 RID 的构建使用 portable SDK RID；
使用多个 RuntimeIdentifiers 时，每个实际发布目标仍需单独验证。
.NET 8 默认 portable graph 不把任意发行版 RID 视为受支持平台；当前发布契约仍是
`linux-x64`，不是所有 `ubuntu.*` / `rhel.*` 或 musl 目标。

## 后续版本的人工批准流程

使用新版本和对应的已发布 Release SDK；不重打或覆盖 rc.1。管理员先配置
`rnet-packages` environment 的必要审阅人及禁止自批准，确认包写权限与专用
`rnet-qualification` runner，再设置 `RNET_REGISTRY_PACKAGES_ENABLED=true`。
工作流仅接受默认分支的手动触发；准备与发布均固定到工作流的完整提交。

准备阶段核对 SDK 摘要、要求干净包装器来源、运行全部包消费检查，并产生只读计划。
批准阶段重新检查所有候选文件的绑定摘要和消费结果，只发布不存在的版本，回读验证
NuGet 字节与 OCI manifest。相同版本不同摘要立即失败，不删除已成功的另一种包。
上传超时属于结果未知；重试先回读，再决定是否上传，不盲目重试写入。
OCI tag 没有通用原子 compare-and-swap，必须保持单一发布者；工作流的 concurrency
只约束本仓库工作流，不阻止其他凭据持有人改 tag。消费推荐固定 OCI digest。

完成后将 `packages.json`、发布结果及消费日志附加到 SDK 提交对应的已有 Release，
附件名包含 ZIP 摘要；已存在则核对，不覆盖。该附件证明分发，不代表生产资格验证。
Actions artifact 只保留 30 天作为审批中转；归档失败会使作业失败，应保留同一候选重试。
本轮仅完成本地离线状态机/消费验证，尚未执行托管审批发布演练或上传长期证据。

脚本入口为 `build_registry_packages.py`、`check_registry_packages.py` 和
`publish_registry_packages.py`（默认只读）。工作流通过 `registry_workflow.py`
串行监督构建、消费、发布：启动至少 19 GiB，运行保留 15 GiB，并记录来源与退出状态。
`--publish` 必须同时提供审批计划的 `--approved-binding` 及独立的
`--receipt-sha256`；token 通过环境提供，不出现在参数、日志或包内。
