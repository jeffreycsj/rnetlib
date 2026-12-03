# 2026-12-02 修复与独立 review 索引

状态：代码修复与本地源码回归已完成。未提交、未发布；仍是 production candidate。
范围依据 [本轮规格](../specs/review-remediation-202612/spec.md)。本记录不把历史 Release、
旧提交绿灯或短探测当作当前版本的生产资格。证据目录为 `target/review-remediation/20261202/`。

## 优先复查的安全和状态机入口

| 问题 | 修复入口 | 关键回归 |
| --- | --- | --- |
| Noise/KCP 上限导致异步断线 | `rnet-transport/session.rs`、`latest.rs`、游戏发送准入 | `adaptive_security` 的超限后连接可继续使用、小 MTU KCP；普通/options/latest 路径 |
| IP 表永久满、IPv4-mapped 合桶 | `rnet-transport/admission.rs` | 补令牌后淘汰、活跃桶保留、不同 IPv4 隔离 |
| UDP 业务/伪输入取消控制重传 | `adaptive_wire.rs`、`adaptive_datagram_process.rs` | `udp_control_loss`：丢切换/rekey 提议，同时持续业务及伪外层输入 |
| 心跳丢包必断、控制饿死 | `rnet-game/heartbeat.rs`、`heartbeat_runtime.rs`、`poll_runtime.rs`；传输 `outbound_queue.rs` | `heartbeat_udp_loss`；单丢 Probe/ACK 可恢复、持续丢控制仍超时、紧 timeout 仍有重试机会 |
| FIFO、Latest 竞争和背压 | 游戏 `scheduler.rs`、`realtime.rs`；传输 `adaptive_datagram_send.rs`、`latest.rs` | 同会话同优先级 requeue FIFO、在途预算竞争、KCP 取槽前检查容量、独立控制预留 |
| UDP/KCP 客户端泄漏与旧清理误删 | `adaptive_datagram.rs`、`session_close.rs` | `datagram_client_cleanup` 重复关闭/真实超时；`game_resume_resources` 连续恢复；旧 generation 清理测试 |
| KCP 预检、异常 ACK 账目及僵尸 | `adaptive_kcp_preflight.rs`、`adaptive_wire.rs`、`kcp.rs` | Hello/Challenge 丢包、伪 conv、部分 ACK 后坏片、dead-link、迟 ACK/回绕 |
| 恢复双活与加密降级 | `resume.rs`、`resume_runtime.rs`、`resume_security.rs`、`range_runtime.rs` | 多票据预留/撤销、失败候选保留旧会话、已断线策略保留、旧切换 ACK 丢失时等待安全恢复 |
| 队列跨降级泄露、TCP 慢连接 | `security_state.rs`、`tcp_io.rs`、游戏发送队列 | `resume_policy_tests` 与 `security_command_tests`：准入保护不因降级消失、写超时/取消、慢滴不续完整记录空闲期限 |
| X25519 低阶点 | `vendor/rnet-snow/src/resolvers/default.rs` | `x25519_vectors`：拒绝全零共享秘密、不写出结果、保留 RFC 非规范别名语义 |
| 新 Snow 回滚公告 | 官方 Snow 0.10.2 完整导入，见 [来源](../vendor/rnet-snow/UPSTREAM.md) | `handshake_rollback` 在旧版复现密钥流复用与未提交身份残留，新版恢复后可双向加密通信 |
| FFI/包装器资源所有权 | `rnet-ffi/events.rs`、C++ poll guard、Go copy/release、C# RuntimeOwner/ArrayPool | 中途导出失败仍报告前缀、token 单次释放、非法长度拒绝、构造/Close/Dispose/回调根生命周期 |

表中 crate 内路径均相对于 `crates/` 下相应模块的 `src/`；测试在该 crate 的 `tests/` 或相邻 `*_tests.rs`。
测试出现过的语法、测试夹具启动通知/token/stop 误用，以及隔离基准缓存混用，均有单独失败日志；
这些失败不算功能 RED。实际缺陷的 RED/GREEN 日志和失败原因另行保留。

## 可用性、监控与交付

- `Writable` 现由实际容量恢复产生，按会话合并；事件积压满时保留提示。Rust 与 C/C++/Go/C# 真实单槽队列均覆盖“WouldBlock → poll 收到提示 → 重试”。这不是容量预留，提示后发送仍可能再次背压。
- Ready 之后才启动游戏心跳/时钟；认证 ACK 优先于超时扫描，控制先于本轮业务冲刷。独立控制预留有上限，不承诺绕过已写入 TCP/KCP 可靠流的队头阻塞。
- 累计与窗口直方图分离，游戏 LoggerCallback 进入快照；真实 Prometheus 输出经过 promtool，分位数使用秒单位 summary，最大值独立 gauge。
- 各语言补齐验证回调、普通队列显式 flush、累计/窗口延迟、票据 TTL/容量、质量阈值与本地 bind。回调异常拒绝信任，销毁等待正在执行的回调；回调必须及时返回且不得 stop/destroy。
- 当前唯一 **ABI 5**。配置布局增加后，旧 ABI 1–4 都拒绝，必须重编译整套 native/绑定。游戏 wire 仍为 RGV4/RGR4，业务版本范围协商保留。
- **Rust MSRV 1.87**，跟随官方 Snow 0.10.2。主工程锁固定 AES 0.9.2 / SHA2 0.11.0 以满足该编译器；fuzz 对齐相同密码实现并新增漂移门禁。未添加安全公告忽略。
- Packages 增加只读计划、独立候选摘要绑定、逐项发布/回读与 Release 附件流程，默认禁用并要求人工 environment 审批。冲突、部分成功、重试、凭据跳转、dirty 来源与证据篡改有离线测试。未执行托管发布演练、未上传新包。
- NuGet 多 `RuntimeIdentifiers` 与标准 AppHost publish 已在历史 rc.1 SDK 上实测，用于验证包装规则；不是新 ABI 5 包的资格证据。Linux glibc x64 使用 portable `linux-x64`，不凭字符串放行发行版 RID、Windows、musl 或 ARM64。

## 短性能对照的范围

同一机器/编译器 release 优化，比较 `d52a894` 基线与本轮调度实现。测试真实 KCP 引擎与 UDP 发送，
每组 512/1024/2048 引擎；基线模拟原驱动每 5ms 服务一批，修复版按到期批次让出后继续追赶。
首次发送取三次中位数；空闲为 100 次维护周期；CPU 用进程 CPU 时钟，分配用系统 allocator 包装计数。
这不是带握手、加解密、ACK 往返或持续吞吐的容量压测。测量发生在最后 Snow 升级之前，
该探测不执行握手或业务加密；不得外推为新密码实现的性能证据。

| 引擎数 | 首发 P99 基线→修复（ms） | 活跃 CPU 基线→修复（ms） | 空闲 CPU 基线→修复（ms） |
| --- | --- | --- | --- |
| 512 | 11.588 → 6.274 | 7.823 → 8.422 | 11.244 → 3.493 |
| 1024 | 29.017 → 11.350 | 14.467 → 15.385 | 11.392 → 3.400 |
| 2048 | 64.781 → 22.656 | 30.147 → 30.785 | 12.466 → 3.251 |

2,048 引擎的首次发送阶段分配次数 12,289 → 12,630，申请字节 1,044,704 → 1,204,808。
到期索引减少等待/空闲扫描，但增加树节点维护；没有证明活跃 CPU 或分配减少。
原始日志：`performance-comparison.log`（基线部分）、`performance-current-isolated.log`。
隔离源码/测量夹具在 `/data/tmp/rnet-review-perf-20261202/`，保留原始来源摘要。

Go 空闲 Poll 边界探测（GOMAXPROCS=2，三次）：同一个 runtime 约 13.5 μs/op，
四个 runtime 约 4.85 μs/op，均 8 B/op、1 allocation/op。计入线程固定、FFI 句柄注册表
和游戏 poll，不是每包收发开销。结果不足以支持删掉 TLS 线程固定、敏感数据清零或销毁互斥；
保留这些正确性保护。C# native 事件数组改为池化并归还清空，输出消息仍独立拥有自己的副本。

## 验证与剩余边界

Snow 0.10.2 升级后的本机验证：

- `final-after-snow-msrv.log`：Rust 1.87 MSRV、主/fuzz/上游哨兵供应链检查、完整 `make check` 退出 0。包括 Rust workspace/Clippy/Loom、独立 Rust consumer、自动头文件/导出、C/C++/Go/C#、Prometheus 与 145 个 Python 测试。
- `post-snow-safety.log`：补充 UDP/KCP 连续恢复资源测试、严格 Clippy、两组 Go race（含故障注入标签）、Miri（rnet-core/rnet-protocol）、6 个 ASan fuzz 目标均退出 0。每个 fuzz 目标限时 10 秒，是 smoke，不是长时间安全 fuzz。
- SDK 打包与归档消费命令及结果记录在 `final-package.log`；实际来源/日志摘要见同目录 `final-local-validation.json`。该文件若缺失或非 passed，不可把包验收视为通过。

以上是未提交工作树的开发证据，不是绑定干净发布提交的资格报告。历史 rc.1 NuGet 包安装验证不计入新 ABI 的发布资格。

仍需外部完成：目标环境 24–72 小时 soak / tc netem、独立密码学审计、托管 Packages 审批演练
与新提交的发布证据封存。跨实例恢复、其他 OS/架构及 Unity/AOT 不在本轮范围。
恢复仍限单 runtime；必须持续正容量 poll；LatestOnly 不撤回已进入 socket/KCP 的数据。

## 对抗性复查记录

| 复查发现 | 处理 | 证据/边界 |
| --- | --- | --- |
| TCP 阻塞写仅靠写超时退出，close 不能及时取消 | 写入同时等待关闭通知 | 真实阻塞写的 close/预算回收回归 |
| 恢复候选可能在旧会话安全切换 ACK 之前读取旧策略 | 保留安全状态，等待切换完成，候选占用期间拒绝新切换 | 阻断旧 ACK 的端到端恢复回归 |
| HTTP 跳转凭据清理存在大小写漏网 | 按不区分大小写的字段名移除认证头 | 标准 urllib 规范化头名及跨主机跳转测试 |
| 发布可在检查 Release tag 前开始写 registry | 写入之前验证已发布 Release 及精确 SDK commit，归档前再检查 | 发布边界离线测试；托管演练仍未执行 |
| 新布局仍沿用旧 ABI 判别值 | 当前唯一 ABI 升至 5，各语言一起更新 | 旧版本拒绝、导出清单及多语言实际调用 |
| 新 Snow 安全公告及 fuzz 密码实现版本漂移 | 完整升级 0.10.2，主/fuzz 图对齐并设门禁 | 旧版真实失败、新版通过；不忽略公告 |

复查没有把非规范 X25519 编码、Go 同时返回值与 error、发行版 RID 默认不可用，
或未经实测的“512 会话永久饿死/合并写必减半 PPS”直接当作已证实漏洞。
已修正对应契约或增加针对性验证；不能从短基准推导生产容量。

测试盲区仍包括目标环境长期故障组合、真实远端 registry 并发发布及其他平台 ABI。
本轮是源码修复与本机回归，不是独立第三方安全审计；发布证据还须绑定后续干净提交。
