# 2026-12 游戏网络库问题清单修复

状态：用户已确认全部实施。核心修复、多语言对齐与本地源码回归已完成；未勾选项与外部门禁不得视为已交付或已通过。勾选发布流程表示代码及离线测试已完成，不表示已经执行托管发布。
输入：用户提供的核心逻辑、边界、性能、交付问题清单。日期：2026-12-02。
范围：netlib；保留已有未提交的 Packages 工作，不修改 DServer，不覆盖已发布版本。

## 目标与验收边界

修复可导致错误断线、身份/加密状态异常、资源泄漏、消息乱序和监控失真的问题，
再处理多语言接口与交付一致性、可测的性能瓶颈。修复前用测试复现，修复后保留回归。
已有回环/安装验证不能替代负载下的状态机与异常路径测试；生产候选标签继续保留。
跨实例恢复及 Windows/macOS/ARM64/Unity/AOT 不在本次默认范围；目标环境长稳在功能收敛后做。

## 核查结论与需纠正的推断

以下“已核查”指确认代码存在相应结构，不等于攻击/竞态已经通过端到端测试复现：

- 发送仅按配置/UDP 限制检查，未统一 Noise 与 KCP 单消息上限；准入表淘汰前没有 refill，
  IPv4-mapped IPv6 没有 canonicalize；这些均已在代码确认。
- UDP `begin_input` 在认证前修改去重缓存，`end_input(success)` 将处理成功与控制确认混同；
  业务数据与无状态变化的忽略分支可干扰控制重传。需要有状态的丢包/伪包回归证明修复。
- 心跳 pending 阻止再次探测；poll 先冲刷业务；scheduler requeue 放回尾部；
  LatestQueue 出队即释放预算；KCP 新发送绕过 deferred。这些结构已确认。
- 客户端数据报清理、preflight 的 conv 绑定/重传、KCP 异常输入后的字节账目、
  resume 接管撤销与加密策略需要各自的状态机测试，不能仅通过正常回环宣称正确。
- Snow 默认 X25519 DH 没有全零共享密钥检查，必须按本库身份认证契约强化。
  但“全零私钥输入”和“全零共享密钥”不是一回事；X25519 scalar 会 clamp。
  也不能笼统拒绝所有非规范公钥编码：RFC 7748 明确要求接受并按模归约。
  moved-from C++ Keypair 的误用应在包装器生命周期边界拒绝。
- 累计/窗口延迟只用同一组直方图；Writable 只有枚举/转换路径，未发现发送端生产事件；
  C++ 释放失败前不清 token、FFI 最后才更新 out_count 等边界已确认。
- Prometheus 输出存在指标家族交错与元数据不完整，必须实际解析和 lint。
  但缺少 TYPE 在文本格式中表示 untyped；gauge 的 `quantile="max"` 不能直接称为非法浮点。
  本机 promtool 2.55.1 最小样本验证：缺 TYPE 可以通过；gauge 带 quantile 被 lint 拒绝。
- .NET 8 默认采用 portable RID，distro RID 不自动意味着受支持；按实际 RID graph 和
  publish 测试判断，不能只放宽字符串匹配后宣称支持任意 glibc Linux。
- 两个 GitHub Packages 确已上传，远端回读/新缓存安装证据在
  `target/registry-publication/20261202/`，均 private。不是“根本没发布”；
  但发布步骤尚未纳入仓库自动化，包装器源码确为 dirty，长期发布证据仍有缺口。
  当前记录明确区分干净 SDK 来源与 dirty 包装器，不等于已经伪报为干净源码。
- KCP 512 会话是按固定预算推导的更新吞吐阈值，不足以证明“永久饿死”；
  合并 TCP 写入不保证系统调用/PPS 恰好减半。两者均须测量后表述改善幅度。
- Go 同时返回结果与 error 本身合法；需明确释放错误时的批次语义并验证调用者，
  不能仅以这种返回形式判定内存错误。

## 已确认的行为契约

1. **第一阶段不增加新的分片 wire**。所有发送入口在排队前按配置、传输和可切换加密
   的最小安全上限检查，超限同步返回 MessageTooLarge，连接仍可继续收发。
   TCP/KCP 普通传输负载受 Noise 65535 - tag 16 - protected header 5 - frame header 20
   限制，即最高 65494 字节；游戏负载还需扣除实际 envelope，KCP/UDP 再取各自上限。
   动态切换不能使已成功接收的大包后来变成断线原因。若要求完整保留 1 MiB 单消息，
   应先改此条，专门设计有界分片、重组、超时及协商，而不是只调大 Noise 缓冲区。
2. 可靠普通消息在同会话、同优先级内保持 FIFO；显式优先级仍可跨级调度，
   不把现有优先级功能悄悄改成全局严格 FIFO。WouldBlock 不改变既有顺序。
3. LatestOnly 在真正交给不可撤回的发送阶段前保留替换机会与预算；
   socket/KCP 已接收的消息仍不可召回。失败重试不重新占预算或静默丢最后快照。
4. 心跳允许有限重试，保持固定的失活截止时间；重试不能无限续命。
   ACK 的安全校验不放宽，重试样本避免污染 RTT；控制消息有有界的排队/重试保障，
   单个背压会话不能阻塞其他会话。持续正容量 poll 的既有要求保留。
5. 恢复只在新会话游戏就绪时原子接管；每个旧会话至多产生一个有效接管，
   撤销与候选清理不会互相抹掉安全状态。恢复保留服务端该身份最后生效的加密策略，
   未完成必要安全切换前不发布 Ready/Resumed，不静默退回监听器默认明文。
6. 在加密态接受的队列消息不因后续降级而泄露为明文；切换有明确边界。
   生命周期、质量和时钟事件遵守游戏 Ready 顺序，未就绪不启动无效采样。
7. 独占客户端 endpoint 在最终关闭后释放 socket、任务和配额；共享监听器不随单会话退出。
   清理按 session generation 判断，不删除同地址的新会话状态。
8. 累计遥测永不因窗口读取清空；Writable 为从阻塞恢复的提示，不是容量预留，
   需要合并通知并验证事件队列满后的恢复，避免无限事件风暴或业务永远等不到通知。
9. 发布修复时使用新版本，不覆盖 rc.1；本次不自动发布新版本、删除包或扩大其可见性。

## 实施分批与回归要求

每批先运行相关存量测试，再补能触发缺陷的 RED 测试，最后实现和回归。
不以放宽断言、增加睡眠或降低内存保护阈值让测试变绿。

### A. 安全输入、资源准入与所有权

- [x] Noise/KCP/UDP 长度预算统一；普通、options、latest、游戏/FFI 各入口边界及切换测试。
- [x] 准入桶惰性 refill 后淘汰；活跃桶不驱逐；IPv4-mapped 正规化，验证不同 IP 隔离。
- [x] DH 全零共享密钥拒绝；RFC 正常向量、低阶点、握手身份验证、moved-from 包装器测试。
- [x] FFI 逐项提交导出数量/失败回滚；C++ token 单次释放；Go 长度与清理错误契约。
- [x] C# 构造失败后的 native/logger 所有权回收，lease/Close/Dispose 竞态回归。

### B. UDP/KCP 控制与生命周期

- [x] UDP 仅由认证且匹配预期状态的响应推进重传；去重缓存不得被数据/伪包覆盖。
- [x] KCP preflight 有界重传、客户端请求 conv 绑定、伪造 Challenge 隔离。
- [x] KCP 部分成功后报错也修正字节账目；dead-link 回收与时间戳回绕/迟 ACK 测试。
- [x] deferred 同会话顺序、latest 槽保留、失败发送的 nonce 行为测试。
- [x] 数据报客户端 close/timeout/resume 重复后 endpoint/FD/任务/预算归零；旧清理隔离。
- [x] TCP 写阻塞超时和取消；明确慢连接边界；零窗口/停止路径不永久占住工作任务。
- [x] stop 按待发工作而不是活会话数排空；正常空队列及时退出；异步调用上下文不 panic。

### C. 游戏控制、队列与恢复

- [x] 丢 Probe、丢 ACK、延迟 ACK、持续丢包：可恢复则不断线，失活则按原截止时间关闭。
- [x] 控制先于业务冲刷及有界 ACK 重试；小写队列、多会话背压仍能推进控制。
- [x] scheduler 重入保持同会话同优先级 FIFO；多优先级公平性保持。
- [x] realtime 在途预留与新快照竞争，WouldBlock 不静默丢最后状态。
- [x] 多票据/并发恢复/撤销/延迟 READY 只允许一次接管；恢复加密策略无降级。
- [x] Ready 后再启动心跳/时钟并发布对应通知；首个采样无无效 15 秒等待。
- [x] connect/DNS/TCP 等待移出 poll 所需全局锁；保留端点注册与早到事件的竞态保护。
- [x] Writable 真正贯穿传输、调度与各语言绑定；关闭后的句柄不再发送可写通知。

### D. 日志与遥测

- [x] 累计/窗口直方图分离，包括并发 record/drain；游戏 LoggerCallback 接入实际采样。
- [x] 导出连续指标家族、准确 TYPE/HELP/单位和合理分位数模型；更新告警与接入文档。
- [x] 对真实 runtime 的 prometheus_snapshot 执行 parser/promtool，而不仅是告警 YAML。
- [x] Error 日志及时排空、正常日志不饿死、空闲有阻塞等待；保留有界容量和丢弃计数。

### E. 多语言与性能

- [x] C++ 游戏发送补 const void* + size_t，覆盖空值、零长度和边界；不新增 msg_type 参数。
- [x] C#/Go/C++ 自定义信任回调的异常、并发、销毁生命周期设计与测试。
- [x] C# GameProfile 和现有 ABI 支持的 IP 限流字段对齐。
- [x] 清点 flush_scheduled、游戏延迟窗口、恢复/质量配置、bind_addr 的 ABI 缺口，
  在同一现行 ABI 方案下给出具体结构/签名后实施，自动生成 rnet.h 并更新各包装器。
- [x] HandleTable 常数时间活跃计数、移除仅为失败句柄读取而做的 payload clone。
- [x] TCP 长度头与负载合并写；KCP 到期任务可追赶、有界让出与活跃/空闲分离。
- [x] 减少 poll 全表扫描、避免服务端无用时钟扫描；使用到期调度而不是盲目加大 batch。
- [x] C# poll 数组复用并清理敏感内容；测量 FFI 锁与 Go TLS 错误边界后再决定优化，
  不直接移除 LockOSThread 导致 last_error 串线程，也不省略票据/密钥清零。
- [x] 记录 512/1024/2048 KCP 引擎短探测的首发延迟、空闲/活跃 CPU 与分配对照；
  见修复记录，测量未包含握手、加密与 ACK，不能证明持续吞吐或玩家容量。
- [ ] 目标环境完整协议的持续吞吐与容量验证，随最后的长稳/弱网矩阵进行。

### F. 交付与最终验收

- [x] Packages 构建/消费/发布入口入库；发布要求干净且可定位的包装器源码。
  本地开发可显式使用 dirty，发布路径禁止；不追溯篡改 rc.1 的真实来源记录。
- [x] NuGet RID graph 与多 RuntimeIdentifiers 回归；standard dotnet publish 验证 AppHost，
  不用隐藏的 UseAppHost=false 替代文档承诺；未经验证的平台继续明确拒绝。
- [x] SDK 文档链接完整性检查，包括 github-packages.md；修正滞后的语言能力表。
- [x] 版本冲突/部分发布/重试的自动测试；长期 evidence 附件与手工批准的发布流程衔接。
  不把未运行的托管资格作业或缺失 Release 附件标成已完成。
- [ ] Rust 测试/Clippy/文档、C/C++/Go/C# 实际消费、Go race、Loom/Miri、ASan/fuzz、
  supply-chain 及包解压安装按最终变更范围重跑，证据绑定最终提交。
- [x] 使用 adversarial-review 技能复核；逐项给出已修复、反例、未复现和剩余边界。
- [ ] 功能收敛后再安排目标环境 24–72 小时 soak 与弱网矩阵；独立密码学审计另行记录。

## 基线与工作区保护

已有 Packages 源码/文档为未提交工作，保留，不混入无关改动或擅自提交。
所有高内存构建串行，启动前检查资源，运行中至少保留 15 GiB MemAvailable，不停止 gopls。
当前 lib 基线：rnet-game 102、rnet-transport 57 项通过；security/observe 无 lib 单测，
其 tests 目录额外通过 26 项（security 16、observe 10），合计 185 项；不把零测试算作覆盖。日志在
`target/review-remediation/20261202/`。新增回归与修复证据记录在同一目录；本文件后续状态不把历史资格结果延伸到当前未提交树。


## 实施进度与剩余风险（2026-12-02）

功能修复已完成，源码回归通过；目标环境吞吐/长稳及干净提交发布资格仍单列未完成。以下信息供后续独立 review 定位，不作为发布批准。

已落地并有回归的改动：

- 单记录长度在 send/options/latest/control 准入时同步验证；TCP/KCP 65494 字节和小 MTU KCP 片数边界，不再把超限发送变成异步断线。
- IP 桶补令牌后淘汰、IPv4-mapped 正规化；X25519 低阶共享秘密拒绝并保留正常非规范别名行为；源码 guard 精确钉住此补丁，未改写上游 inventory。
- UDP 重传只随控制状态推进，未验证输入不再覆盖最后有效响应缓存；KCP 预检重传及 conv 绑定、部分错误后的字节记账、终态回收、90 秒延迟 ACK 和时间回绕。
- KCP deferred 保持顺序，在预算检查后才取 Latest 槽/加密；独占 UDP/KCP 客户端退出注销 endpoint；旧清理不再删除新 peer 的配额。
- 心跳多 challenge 有界重试、单槽 ACK 重试、控制先于本轮业务冲刷；Ready 后启动心跳/时钟；scheduler 失败重入队首；Latest 在途预算保留。
- 票据消费时预留旧身份，候选期间签发返回 WouldBlock；候选失败释放预留；接管撤销旧票据，过期候选不删除别人的预留。
- FFI 逐项提交已导出前缀、避免 payload clone；C++ token 单次释放与 moved-from 密钥拒绝；Go 日志长度校验与 Poll 错误时 nil 批次；C# 预分配 owner 再创建 native runtime，Poll 数组池归还时清零。
- 累计与窗口直方图分离；游戏日志回调进入公开快照、汇总日志和 Prometheus；日志队列用可靠唤醒代替固定 5ms 等待。
- Prometheus HELP/TYPE/连续家族、秒单位 summary 与独立 max gauge；告警和 C# 对照测试同步；ops-test 新增真实 runtime exposition 的 promtool 检查。
- stop 等待待发预算而非活会话，避免嵌套 Tokio block_on；句柄计数常数时间；事件背压重试保留原 payload；TCP 使用 vectored write 并覆盖跨头/体短写。
- C++ const void* + size_t 游戏发送重载；C# Profile、IP 限流参数，与实际 native ABI 集成验证。
- 新增 TCP 每记录写截止时间、关闭取消与完整记录空闲回收；所有 route 移除路径统一结算取消和保留的安全状态。真实慢接收端写超时后待发预算归零。
- 恢复票据保留旧会话安全状态观察，签发后再切换也生效；候选等待旧命令及自身恢复屏障，再发 SELECT。候选期间旧会话的新模式命令返回 WouldBlock；应用看到的 SecurityChanged 仅属于已就绪会话。
- 游戏普通/实时队列和传输槽保留准入时的保密要求，跨降级仍加密；新准入消息遵循新明文策略。三传输真实回归检查接收事件的 integrity_verified。
- DNS/连接准备与协议登记拆成两个阶段；准备期不持有 poll 依赖锁，取消准备回收 socket/route，开始后再握手。旧持锁顺序的变异测试能检出全局 poll 卡顿。
- 包装器默认拒绝 dirty 源码，开发需显式选项并记录不可发布；SDK 补入 github-packages.md；现有 rc.1 本地包已用标准 AppHost publish/运行验证，不再用 UseAppHost=false。

当前剩余验收边界：

1. 目标机器 24–72 小时 soak、tc netem 矩阵及第三方密码学审计尚未执行。
2. Packages 人工审批环境/runner 需管理员配置；默认禁用。本轮不执行远端写入，不补写历史 rc.1 为“干净来源”。
3. 最终代码仍在工作区；提交后必须按干净提交重新封存发布资格。以下本地记录不能替代提交绑定证据。
4. KCP 首次发送与空闲调度的 CPU/分配对照、Go/FFI 边界短基准，以及最后一轮安全专项正在执行。
5. UDP/KCP 已有重复 close 与真实握手 timeout 的 FD/配额回归；resume 路径有接管与清理测试，但没有把任务存活数量作为公开指标，不能声称量化了所有后台任务。

证据：`target/review-remediation/20261202/` 下保留 RED/GREEN、工作区测试、Clippy、promtool、C++/Go/C# 日志。
期间工作区测试通过过一轮；后续变更必须按最终文件再回归，不能拿早期绿灯覆盖后来代码。

## 依据

- [RFC 7748：X25519 输入与共享密钥](https://www.rfc-editor.org/rfc/rfc7748.html)
- [Noise 协议](https://noiseprotocol.org/noise.html)
- [Prometheus 文本规范](https://prometheus.io/docs/instrumenting/exposition_formats/)
- [.NET RID 与 .NET 8 portable graph](https://learn.microsoft.com/en-us/dotnet/core/rid-catalog)

## 本轮对抗性复查记录

- 发现 TCP 本地 close/endpoint close 不走错误关闭函数，单独在错误路径发送取消信号不完整。
  已统一到所有 route 移除路径调用的释放函数，新增本地会话/端点关闭后取消通知及最后生效策略回归。
- 发现已有安全屏障测试把“对端 ACK 已写出”当作“本端已处理 ACK”；此时新消息可能仍应保留保护。
  已等待本端已提交策略后断言新消息明文，保留旧队列跨降级的独立泄密回归，未放宽保护断言。
- 验证慢连接测试的检出能力：临时恢复旧的持锁准备顺序时测试失败，随后恢复修复文件。
- 该次复查时 Writable 和共享控制容量仍是缺口；后续已实现并补回归（见下面追加记录），仍不能据此把整份清单标成全部完成。
- 新增 TCP 字段改变现行配置布局。rnet.h 由生成器更新，C# native 结构同步，旧 SDK 仍按精确大小拒绝；必须整体重编译绑定。

## 队列与调度追加记录（2026-12-02）

- 传输 `Writable` 在 poll 中按实际应用通道/字节预算生成，绕开可满额的事件队列；
  重复阻塞按句柄合并，先观察 SessionOpened，关闭清理后不再通知，正容量下与普通事件交替。
- 普通/Latest 游戏暂存队列用准入同一预算条件判定恢复；提示进入有界公共积压，零容量
  poll 保留，关闭清理。TCP/UDP/KCP 的真实游戏建连、重复阻塞、零容量和关闭回归通过。
- 发送增加独立 64 槽控制通道；控制字节可用额外每会话 4 KiB、runtime 64 KiB 预留，
  仍计入相同 RAII 字节/峰值指标。通道及数据报 deferred 最多连续优先八条控制，再服务业务。
  预留不是可靠流内的插队能力，控制自身耗尽仍返回 WouldBlock。
- KCP 调度树每个 peer 最多一条，输入不推迟已到期工作；发送/ACK 即时驱动。
  空闲引擎退出更新表，积压按 256 个一批让出后追赶；KCP update delay 记录实际截止时间延迟。
  debug 短探测首次发送耗时约 3.4/15.2/38.1/74.9 ms（128/512/1024/2048 engines），
  这是本机无握手的引擎/UDP 调度测试，不是线上容量、尾延迟或稳定性结论。
- 心跳、客户端时钟、业务版本协商各有可替换到期索引；单次维护最多 256 项。
  服务端只保留时钟回复限流状态，不进入探测调度；就绪会话退出协商 timer。
  数据报周期维护对无需动作的 Established 状态原位保留，减少整表 remove/insert。

验证记录：`writable-red/green`、`game-writable-red/green`、`writable-regression`、
`kcp-schedule-red`、`kcp-schedule-regression`、`kcp-short-probe`、`control-reserve-red`、
`control-reserve-regression`、`queues-schedule-workspace`、`game-timers-red/green`、
`range-timers-red`、`game-timers-regression`、`timer-lifecycle-regression` 日志。
队列/KCP 改动后的全 workspace、Clippy、doc-check 通过；其后的游戏 timer 改动另通过
115 项单测、range/resume/三传输通信、弱网协商与安全命令回归及 Clippy/结构检查。
尚未以最终提交重新打包、发布或声称生产认证。

## 当前 ABI 补齐方案

在同一现行 ABI 中追加 `resume_ticket_ttl_ms`（0=30秒，最大300秒）、
`max_resume_tickets`（0=65536）、可空 `quality_policy` 指针（NULL=Rust默认）。
质量策略使用带精确 size/ABI 的独立结构及 initializer；RTT/抖动用微秒，
比例用千分数，样本最小数和三档阈值均验证范围/单调性，不把0阈值当默认。
客户端追加 `bind_host` 和 `bind_port`：空host+0端口选择OS；非空host必须数字IP，
端口0可用。域名解析仅尝试匹配本地绑定IP族的地址，不静默丢弃显式绑定。
游戏新增 `rnet_game_flush_scheduled` 与 `rnet_game_latency_snapshot`，后者沿用
现有延迟结构，capacity=0只查询长度、不清窗口。所有语言同步布局、整体重编译；
不新增兼容旧SDK的执行路径。

本轮 ABI 布局变化同步更新唯一判别值至 5，拒绝旧 1..4；这不是维护多版本执行路径。
新增验证回调三传输接受/拒绝/异常、Go race 与 C# 并发关闭回调根保留通过。
游戏 flush/latency 和质量/恢复配置的 FFI 回归通过；最终 C/C++/Go/C# 回归已通过。
C# lease 计数复查：Dispose 尚未返回时仍算活跃调用，Close 返回 WouldBlock 符合重叠生命周期契约；
没有把 DangerousRelease 移入锁内，避免 teardown 等待正在查询同一 owner 的回调造成死锁。

## 最后组合回归与接口对齐

- 当前 native ABI **5**：新增配置布局后必须整体更新 SDK。ABI 1–4 均拒绝，游戏 wire 仍为 RGV4/RGR4；业务版本协商保持。
- C/C++/Go/C# 对齐服务端验证回调、普通队列显式 flush、累计/窗口延迟、恢复票据配置、质量阈值及客户端本地 bind；rnet.h 自动生成。
- 自定义信任回调覆盖接受/拒绝/异常、并发及销毁等待；C++ move 后上下文仍有效。回调必须及时返回，禁止 stop/destroy，不将异常传播进 native。
- UDP 真实代理丢安全提议，持续业务及伪外层输入不再取消重传。丢单个 Probe/ACK 可恢复；持续控制丢失仍超时。
- 恢复组合测试故意阻断旧会话加密 ACK：候选不能提前 Ready，旧句柄的新切换返回 WouldBlock；解除阻断后新会话继承加密并完成双端映射。
- C/C++/Go/C# 均以单槽队列制造真实 WouldBlock，再从 poll 收到 Writable 并重试，覆盖三种传输。
- TCP 慢滴记录不能重置完整记录空闲期限；真实写阻塞可由 close 取消，待发预算释放。
- 发布脚本验证干净来源、完整候选绑定、远端摘要和对应 Release tag；跨主机跳转移除认证头。离线测试覆盖冲突、部分成功、模糊失败重试、证据冲突、输入篡改及重定向。
- 新增的 native 导出三项已纳入显式清单。验证期间发现的新测试自身 C token/stop 误用、Rust 密钥成员 move 编译错误已修正；失败日志保留，不计作功能 RED 证据。

## 新公告触发的修复扩展

最终供应链门禁刷新 RustSec 后发现 RUSTSEC-2026-0626（2026-11-30）。
真实测试已在旧 Snow 上复现失败写重试的密钥流复用，以及失败读残留未提交对端身份。
本轮采用 crates.io Snow 0.10.2 完整来源升级，校验官方索引摘要与完整文件清单，
保留单独钉住的 X25519 全零共享秘密拒绝补丁；未加入公告豁免。
上游最低 Rust 提高到 1.87，工作区、CI、资格脚本和接入要求同步，已向用户说明影响。
`handshake_rollback` 和 `x25519_vectors` 已通过；依赖升级后的完整 make check、MSRV、供应链、Go race、Miri 与 ASan fuzz smoke 已通过。包消费结果与剩余边界见 docs/review-remediation-202612.md。
