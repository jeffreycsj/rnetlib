# 修复 RUSTSEC-2026-0620 依赖阻断

状态：实现及干净提交 `c053533` 的本地九项资格验证已完成；托管归档与目标验收仍待完成。基线 `d2155c17b3c5ed84760dad39f5a18db601b5eecb`。日期：2026-11-30。

## 已确认事实

- 本次基线 Go race（普通/故障标签）、Rust 1.85 全目标、fuzz 构建、六目标短时 ASan、core/protocol Miri 通过。供应链检查被新公告阻断，不能视为完整发布资格通过。
- [RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html) 于 2026-11-29 发布，修复范围为 `curve25519-dalek >=5.1.0`；问题涉及 AVX-512 后端对攻击者选择的 Edwards/Ristretto 点的标量乘法。公告明确 X25519 的 x-only 运算不受影响。
- rnet-security 的身份恢复和 Snow 的 DH 均调用 Montgomery x-only 路径。目前证据不足以认定存在可利用的 RNet 握手缺陷，但不能因此忽略安全公告或通过现行依赖门禁。
- crates.io 最新 Snow 仍为 `0.10.0`，其 dalek 依赖要求为 `4.1.3`。仅升级 workspace 的直接依赖会保留受影响的传递依赖。
- dalek `5.1.0` 的 MSRV 是 1.85.0，无须提高项目最低 Rust 版本。

## 推荐方案及维护边界

采用最小本地 Snow 副本，参照已有 rnet-kcp 的来源管理方式：

1. 从 crates.io 的 Snow 0.10.0 发布归档引入 `vendor/rnet-snow`，记录归档哈希、上游版本/提交、许可证及精确补丁。使用独立本地包名，netlib 仍以 `snow` 依赖别名使用。
2. 只变更包身份、必要清单配置和 dalek 最低版本至 `5.1.0`；Rust 算法/握手源码必须与发布归档逐文件一致。无需自写 DH resolver、替换密码算法或改变 Noise pattern。
3. 通过直接 path 依赖让独立 Rust 消费者继承修复，不使用只有仓库根有效的 `[patch]` 或 RUSTFLAGS 缓解措施。
4. 将副本排除出主 workspace 成员，仅作为直接库依赖使用。上游 benchmark 的 `x25519-dalek 2.x` 开发依赖会带回 dalek 4.x，不能让它进入主库或 fuzz 的解析图。保留上游测试/bench 源码和原始元数据供比对；默认验收使用项目内标准向量、握手/传输回归和独立消费者测试，不声称已跑完整上游测试套件。
5. 同时更新 workspace 最低版本约束、主 Cargo.lock 和 fuzz/Cargo.lock；实际依赖图不得残留受影响的 dalek 版本。许可证策略保持原样，不新增公告 ignore。
6. 继续审计上游 Snow 身份，避免本地改名丢失后续公告跟踪；打包包含副本许可证和来源记录。上游正式支持修复版本后，评估移除本地副本并重新执行相同验收。

这是新增一项第三方本地维护责任，用户已确认采用；不是普通的 lockfile 小版本更新。替代选择是等待 Snow 上游发布兼容版本，期间保留发布阻断。暂不建议新增自定义密码后端或公告豁免。

## 行为契约

- 现有 `Noise_XX_25519_ChaChaPoly_BLAKE2s`、32 字节身份、pin 校验、授权、重放防护、加密切换和 rekey 语义保持不变。
- 对外 Rust/C/C++/Go/C# API、ABI、wire 标记与业务版本协商不变，不新增旧 SDK 兼容路径。
- 主库、fuzz 和独立消费者的实际依赖解析均必须移除旧 dalek；仅根工作区审计通过不算完成。
- 升级后旧基线的测试结果不自动覆盖新源码；仍然是候选版本，长稳和目标弱网最后执行。

## 隔离可行性验证（已完成，不等于落地）

在 `/tmp` 的独立项目复制 Snow 0.10.0，仅修改其 Cargo.toml 的 dalek 要求；所有 Snow Rust 源码未变。最初自动加入 workspace 时，上游开发依赖仍使锁文件保留 dalek 4.x；将 Snow 作为非成员直接依赖后，锁文件只剩 dalek 5.1.0。

Rust 1.85.0 下通过 RFC 7748 Alice 公钥标准向量，以及现有 Noise pattern 的三步握手、双方静态公钥识别、双向加密收发；最终隔离锁文件通过刚刷新公告库的 `cargo audit --deny warnings --no-fetch`。这未验证完整 RNet、全部边界、最终本地包身份或上游全部算法。

证据：`target/release-evidence/20261130-d2155c1-additional/`，含分项索引、隔离测试源码/锁文件和日志。原始失败保留在 `target/release-evidence/20261130-d2155c1-supply-chain/`。分项 run ID 不同，未伪装成单次完整 suite 报告。

## 确认后的任务与验收

- [x] 导入有来源/许可证/哈希及精确清单补丁的最小 Snow 副本，并验证 Rust 源码未变。
- [x] 用现行审计失败作为供应链 RED；补解析图保护检查与标准向量，再更新主库/fuzz 解析图至 GREEN。
- [x] 验证标准公钥/DH 向量、pin 失败、握手、加密收发、重放、rekey、动态安全切换及 TCP/UDP/KCP 恢复路径。
- [x] 补独立 Rust 消费者解析验证、来源/许可证打包与上游公告跟踪，禁止只在仓库内部生效的修补。
- [x] 执行 make check、Go race、Rust 1.85、ASan/Miri、双锁文件及上游身份审计、完整 SDK 打包消费；复核实际 diff 和失败路径。
- [x] 干净提交 `c053533b85dfe6aa031f6a9a8a1f8406a498de3c` 的九项本地资格检查使用同一 run ID 完成，汇总 `passed`。
- [ ] 完成托管归档、实际游戏接入与独立安全审查；目标环境弱网和长稳留到最后。未经明确授权不提交、推送或发布。


## 落地结果与验证（2026-11-30）

- `vendor/rnet-snow` 使用本地包名 `rnet-snow 0.1.0`，仅修改包身份、禁止发布配置及 dalek 最低要求。来源检查逐文件比对上游归档哈希，拒绝源码修改、文件增删、符号链接、超出范围的清单修改和公告身份丢失。
- 主库及 fuzz 解析为 dalek 5.1.0；独立 Rust 消费者也验证实际依赖图，且运行握手与 KCP 回归。未新增 advisory ignore、全局许可证放行或密码算法实现。
- TDD：现行供应链失败为升级的 RED；新解析图、来源、审计串联、独立消费者保护测试先失败后通过。RFC 7748 标准向量在升级前先作为行为基线通过，升级后继续通过，不把该保护测试声称为 RED。
- 完整工作区 suite 的九项门禁均为 `passed / exit 0`：`check`、`go-race`、`msrv`、`fuzz-build`、`fuzz-asan`、`miri`、`supply-chain`、`package`、`package-smoke`。`check` 覆盖 Rust、Clippy、Loom、ABI 和各语言回归；打包消费覆盖实际归档解压后 C/C++/Go/C# 编译链接及运行。
- 全部命令串行执行并受内存保护器监控：启动要求至少 19 GiB 可用，运行低于 15 GiB 则停止本次进程组。本次未触发资源终止。

证据目录：`target/release-evidence/20261130-dalek5-worktree/`。
共同 run ID：`ef5a5047-39e5-4ea4-b338-61ba358f2cc4`。
测试输入 SHA-256：`de05363a8e306680d9fb5d5f87ad5276d3a1ecfec66e65589a09e36bf525f4ff`。
SDK 归档 SHA-256：`8c6b18f1ec274d4c4ad1e73c2096f41ae4f3d5b4fff674d7d960775f105a6e2d`。

复核了九份报告的前后源码指纹一致、同一 run ID、日志及环境哈希、package/package-smoke 产物一致且归档哈希匹配。汇总仍为 `incomplete`，其九条原因均是工作区未提交（`dirty=true`），没有掩盖成正式资格通过。本节和依赖说明的文字澄清写于 suite 完成之后，不属于上述冻结输入；不修改或追认已有报告。

## 对抗性复核与边界

复核了清单、锁文件、来源/解析图守卫、错误传播、独立消费者和打包变更，未发现本轮新增的高置信逻辑缺陷。测试包含旧 dalek 与新版本共存、预发布版本、丢失本地依赖路径、上游 Snow 混入、来源文件篡改/缺失/符号链接，以及审计或消费者验证失败后停止执行。

仍有明确验证边界：六目标 ASan 是短时检查；Miri 只覆盖 core/protocol；没有完整执行上游 Snow 开发/benchmark 套件，没有专用 AVX-512 硬件矩阵，也不构成第三方密码学审计。仍需在最终干净提交上重跑同一 run ID 的发布资格，再进行目标环境弱网和 24–72 小时长稳；本次未提交、推送或发布。


## 干净提交资格补录（2026-12-01）

2026-11-30 的 `20261130-c053533-clean-retry1` 完整 suite 已通过，九项报告源码均为
`c053533b85dfe6aa031f6a9a8a1f8406a498de3c`、`dirty=false`，同一 run ID 为
`f6a30812-5640-4ab2-a779-175a4ba2644e`。日志/环境摘要、源码前后指纹与 SDK 归档身份
已重新核对，详情见 [资格记录](../../docs/game-production-qualification.md)。前文工作区
验证及其限制为历史记录，不改写；本补录不属于原测试输入，也不声称完成目标环境认证。
