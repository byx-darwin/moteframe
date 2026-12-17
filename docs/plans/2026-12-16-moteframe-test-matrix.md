# MoteFrame 五层测试矩阵与验收方案 V1.0

定稿 · 2026-12-17 · 盘点基线 `main` / `4a76cd8`

方案按五层、六个维度组织测试，明确每次改动要验证的行为、所需证据和责任方。共 86 个框架场景组和 14 个产品示例。一个场景组可以展开为多种配置和多个故障点，数量不代表独立用例数或通过率。

**适用范围。** V1.0 固定场景编号、责任边界和判定方法。定稿时采用基线已有记录。[T1 证据核对](#10-t1-证据核对)按 `ff19a13` 重跑部分离线用例并复查历史归档，未操作硬件。轮数和时长作为参考负载，产品团队在执行前确定适用范围及门槛，已有项目要求继续适用。[T2 离线回归](#11-t2-离线回归)记录五类 P1，[T2 边界与资源](#12-t2-边界与资源)记录三项 P2。[T3 签名与回退](#13-t3-签名与回退)记录 ARM 夹具、离线结果及仅从机 A→B 板测。第 10 节保留核对时的统计和排期。

## 1. 责任和测试维度

| 层级 | 负责范围 | 主要交付者 | 下游接手点 |
|---|---|---|---|
| L1 单元测试 | 纯 Rust 接口、协议、数据结构和状态机 | MoteFrame 通用库和共享组件维护者 | 产品自己的字段与策略另测 |
| L2 芯片与驱动 | 外设事务、寄存器、启动、中断、时钟和板级接线 | MoteFrame 芯片及参考板维护者 | 产品在实际 PCB 核对引脚、上拉、器件、时钟和供电 |
| L3 模块集成 | 参考固件的角色、采集、存储、升级及输入输出 | MoteFrame 参考固件维护者 | 产品验证自己选用的组合、分区、授权和运行时 |
| L4 整机可靠性 | 故障恢复、负载、持续运行、时延及资源 | MoteFrame 提供工作负载和参考板基线，产品团队对最终镜像签收 | 使用产品锁文件、硬件和功耗预算独立复测 |
| L5 产品应用 | 用户可见结果、业务数据、平台兼容和体验 | 下游产品团队 | 只将可复用的最小反例和脱敏断言回传框架 |

[硬件分层](../architecture/hardware-support.md)定义代码归属。测试层级按验证对象确定，同一驱动的寄存器解码可在 L1 验证，接线与应答由 L2 验证。FreeRTOS 共用桥接归框架，芯片端口、时钟和中断配置随固件验证。产品任务、优先级和业务期限由产品负责。

| 维度 | 设计问题 | 可核查的结果 |
|---|---|---|
| D1 正常 | 首次使用、再次使用是否都成功 | 核对输出内容、顺序和最终状态 |
| D2 异常 | 在关键状态中断，如何恢复 | 记录第一处错误、已发生的副作用、恢复步骤和下一次成功 |
| D3 边界 | 下限、上限、越界、回绕怎样处理 | 取有效边界及相邻非法值，核对拒绝时的写入次数 |
| D4 并发 | 两个事件争用同一资源时谁先执行 | 明确允许顺序、所有权、被延期或拒绝的动作 |
| D5 长期 | 重复运行会不会积累错误 | 先定轮数或时长，记录全部尝试、首次失败、重试和趋势 |
| D6 资源 | 运行是否在可用预算内 | 比较同一构建的字节数、最低栈余量、时延和功耗 |

每条用例选一个主层级，可标多个维度。缺少某一维时在模块评审中写明理由或关联到承担该维度的用例。例如 L3 主从交接的长期和栈验证分别见 L4-04、L4-13、L4-14，不重复计算。

### 读表规则

- **P1** 优先排查无法启动、越权、数据破坏、永久失联、栈越界等风险。**P2** 关注可恢复的功能、时序和兼容性问题。**P3** 用于已有基本保障后的额外优化或扩展。这里是建议验证顺序，既有板级矩阵的回归分级保留。尚未验证不能据此判定存在缺陷。
- **已验** 只对所述层级、配置、动作和证据有效。**部分** 表示只覆盖部分路径或旧镜像。**离线** 表示存在相关行为回放，但还缺实物证据。**构建** 只确认编译或链接。**待验** 包括缺少可核对结果。**待条件** 说明外设、仪器、测试入口或人员未就绪。**不适用** 只用于确实没有该能力的配置。执行时另记 **失败** 和 **阻塞**，不覆盖历史失败。
- L1 的合格证据可以是主机断言。L2 至 L4 分开记录模拟、模型执行、目标构建、实机。L3、L4 未注明时以 FR8029D DEV0.2 为参考，两版指裸机和 FreeRTOS。没有单独指出的历史通过项，具体被测镜像以原始记录为准。
- 同一行含多个判据时，逐项标明证据。按型号与运行时分别判定，未覆盖全部适用判据时不得标为“已验”。先核实能力是否已接入。不能组合的功能先做可行性判断，不把未实现的产品功能登记为框架缺陷。

## 2. L1 通用库与协议组件（14 组）

来源为[根工作区](../../crates)、[设备共享组件](../../devices/crates)、[现行 CI](../../.github/workflows/check.yml) 与[对应运行记录](https://github.com/byx-darwin/moteframe/actions/runs/49826251176)。已验仅限已有断言，不外推到外设。

| 编号 | 维度 | 优先级 | 场景与判据 | 证据与缺口 |
|---|---|---|---|---|
| L1-01 | D1 | P2 | 核心类型转换、错误映射与公共调用契约一致 | 已验 · [Core](../../crates/moteframe-core/tests) |
| L1-02 | D1 | P1 | BLE 字段编码、解码与固定例包逐字节一致 | 已验 · [基础协议 33 组固定请求和成功回复](../../devices/crates/moteframe-wearable-protocol/tests/session.rs)、认证及 [BLE 值](../../crates/moteframe-ble/tests)，不含产品扩展 |
| L1-03 | D1 | P1 | 保存后重建存储，读到最后成功提交的版本与内容 | 已验 · [快照](../../crates/moteframe-storage/tests/snapshot.rs) |
| L1-04 | D1 | P2 | 坐标映射、资源解析、渲染像素与参考值一致 | 已验 · [输入](../../crates/moteframe-input/tests)、[资源](../../crates/moteframe-assets/tests)、[低内存示例](../../examples/ui-low-memory/tests/render.rs) |
| L1-05 | D2 | P1 | 总线首错可见，失败后释放片选，结果不明的写入不自动重放 | 已验 · [共享 SPI](../../crates/moteframe-core/tests/faults.rs)、[I²C](../../crates/moteframe-i2c/tests) 和 FR802x SPI、I²C0 故障模型，见第 11 节 |
| L1-06 | D2 | P1 | 非法长度、非法字段或错误校验值被拒，业务状态不前移 | 已验 · [控制通道](../../devices/crates/moteframe-wearable-protocol/tests/session.rs)和[历史批次](../../devices/crates/moteframe-wearable-protocol/src/history/client_tests.rs)拒绝坏帧后仍接受有效回复 |
| L1-07 | D2 | P1 | 错签名、错误身份、未授权载荷不能发布试启动记录 | 已验 · [发布授权](../../devices/crates/moteframe-ota/tests/release.rs)与[槽位模型](../../devices/firmware/fr8029d-bringup/tests/ota_ab.rs) |
| L1-08 | D3 | P1 | 512 B 可提交，513 B 必须拒绝且不擦写 | 已验 · [存储边界](../../crates/moteframe-storage/tests/snapshot.rs) |
| L1-09 | D3 | P1 | 按通道分别校验协商长度、超长和分片重组 | 已验 · [控制、原始数据、OTA](../../devices/crates/moteframe-wearable-protocol/tests/channels.rs)、历史分片及[控制器分段](../../devices/crates/ble-controller/tests/controller.rs)，分别核对 GATT 值与链路长度 |
| L1-10 | D3 | P2 | 时钟、序号和代次到边界时保持各自排序与过期语义 | 已验 · [时钟、序号与代次](#12-t2-边界与资源)覆盖超时、批内回绕、旧代次拒绝和配置代次耗尽 |
| L1-11 | D4 | P1 | 重复、迟到、乱序事件不污染下一会话，不重复消费 | 已验 · [会话](../../devices/crates/moteframe-wearable-protocol/tests/session.rs)、历史乱序分片、断链后旧 ACK 与[升级接收器](../../devices/crates/moteframe-ota/tests/receiver.rs)回放，限第 11 节的隔离条件 |
| L1-12 | D5 | P2 | 固定种子生成事件序列，限定步数，保存首个卡死或状态不一致的最短复现 | 已验 · [历史同步](../../devices/crates/moteframe-wearable-protocol/src/history/client_tests.rs)和[采集队列](../../devices/firmware/fr8029d-bringup/tests/capture-demo.rs)逐步断言，首错前缀和超时反例见第 12 节 |
| L1-13 | D6 | P1 | 可移植运行库保持 no_std、无堆及禁止 unsafe，核对依赖图和目标构建 | 已验 · [8 个根运行库](../../scripts/check_portable_modules.py)的属性、运行依赖与 ARM 无分配器链接，含引入 alloc 的反例 |
| L1-14 | D6 | P2 | 只改变一个功能开关，比较代码、静态数据和缓冲容量增量 | 已验 · [UI 预算](../ui-memory-profiles.md)与 [FR8029D 单开关对照](../../devices/firmware/fr8029d-bringup/tools/check_feature_cost.py)，限第 12 节列出的组合 |

## 3. L2 型号与驱动（17 组）

型号列是现有证据的下限。[FR8029D](../../devices/firmware/fr8029d-bringup/test-matrix.md)、[FR8026D](../../devices/firmware/fr8026d-bringup/README.md)、[FR8029DP](../../devices/firmware/fr8029dp-bringup/README.md) 分开验收。后两者尚缺首板证据。共用 FR802x 驱动只能继承对应的主机断言。新厂商复用接口测试和判据，重新验证寄存器、时钟、供电和引脚。型号能力见[型号表](../../devices/chips/freqchip/README.md)。

| 编号 | 维度 | 优先级 | 验收动作 | FR8029D | FR8026D | FR8029DP |
|---|---|---|---|---|---|---|
| L2-01 | D1 | P1 | 冷启动，核对向量、初始化数据、时钟和心跳 | 部分 · 断电启动与向量有摘要，原日志待核。广播另测，非空段初始化、时钟及持续心跳待验 | 离线 | 离线 |
| L2-02 | D1 | P2 | GPIO 配置与输出回读，输入时无意外驱动 | 部分 · PA5 | 离线 | 部分 · 输出模型已验，输入安全与实板待验 |
| L2-03 | D1 | P1 | TIMER 定时、中断及事件唤醒不漏报 | 部分 · MIC1 | 构建 | 构建 |
| L2-04 | D1 | P1 | 校准、收发、连接事件时序和断开后调度 | 部分 · 单连接 | 构建 | 离线 |
| L2-05 | D1 | P1 | QSPI 擦写、回读、恢复保护，邻区不变 | 已验 | 离线 | 离线 |
| L2-06 | D1 | P1 | 按器件协议核对地址、应答、重复起始或 STOP 分隔读写及返回值 | 构建 · 缺模块 | 构建 | 部分 · 触控读写模型 |
| L2-07 | D1 | P2 | SPI 显示传输次序、像素及片选时序 | 待条件 · 屏 | 待核板型 | 离线 |
| L2-08 | D1 | P2 | ADC 或传感器读数对照已知输入，核对单位 | 部分 · MIC1 | 离线 | 待核板型 |
| L2-09 | D1 | P2 | 触摸、释放、PWM 与可见或可听反馈相符 | 部分 · 双键 | 待核板型 | 待核板型 |
| L2-10 | D1/D3 | P1 | PSRAM 初始化、地址边界及跨块读写无别名 | 不适用 · 无片载 | 不适用 · 无片载 | 离线 |
| L2-11 | D2 | P1 | I²C 超时锁存，恢复前拒绝新事务，显式恢复成功后原实例可再读 | 离线 · 缺模块 | 待验 | 部分 · 离线恢复模型，待实板 |
| L2-12 | D2 | P1 | 分开注入控制器不空闲、控制器空闲但 NOR 忙，核对恢复与下一次保存 | 部分 | 待验 | 待验 |
| L2-13 | D2 | P1 | 丢失扫描完成事件后恢复扫描并能进入维护 | 已验 · dual | 待核角色 | 待验 |
| L2-14 | D3 | P1 | 首末地址、页尾、跨页和越界 1 B，核对未授权区域无变化 | 部分 | 离线 · 首末边界、跨页拒绝、映射和邻区通过，实板待验 | 待验 |
| L2-15 | D4 | P1 | 引脚互斥、IRQ 同源与嵌套时只清自有事件 | 部分 | 部分 · 模型 | 部分 · 已验资源冲突构建，IRQ 嵌套待验 |
| L2-16 | D5 | P2 | 反复初始化、停止和恢复后，无残留中断或占用 | 待验 | 待验 | 待验 |
| L2-17 | D6 | P2 | 指定时钟及中断负载，记录最坏延迟、吞吐和供电轨能耗 | 部分 | 待验 | 待验 |

**L2-01 冷启动。** FR8029D 的[断电启动记录](../../devices/firmware/fr8029d-bringup/README.md#flash-冷启动试验)确认 VTOR 为 `0x10002000`，另有[独立供电后恢复广播](../../devices/firmware/fr8029d-bringup/README.md#原厂应用前的-rf-初始化试验)的实测。早期[启动探针](../../devices/firmware/fr8029d-bringup/README.md#启动和内存)的 `.data` 和 `.bss` 均为 0 B。补验时选两个段均非空的同一镜像，断开反向供电后冷启动，在业务初始化前核对 `.data` 初值和 `.bss` 清零，按独立时基核对时钟频率及心跳连续性。记录预定观察时长、允许偏差和实际结果。

**L2-02 与 L2-14 现有离线证据。**

| 型号与场景 | 已有证据 | 仍需验证 |
|---|---|---|
| FR8029DP GPIO 输出 | [寄存器模型](../../devices/firmware/fr8029dp-bringup/README.md#可选-spi-显示传输)在 A、B、C 各覆盖 18 个正常与故障场景，核对相邻位、安全电平预装及输出回读。另测 CS 拉高失败后阻断后续访问 | 输入态不误驱动，实板测引脚电平和切换时序 |
| FR8026D QSPI 边界 | [主机边界](../../devices/chips/freqchip/fr802x/fr8026d/tests/qspi.rs)和 [M33 重放](../../devices/firmware/fr8026d-bringup/check_qspi.py)覆盖分区首末、页尾、越界 1 B、禁写路径与映射。T2 重跑结果见第 11 节 | 用实装 NOR 核物理地址、授权分区、写保护及邻区回读，拒绝路径观测零擦写 |

**器件判据。** L2-06、08、11 按器件展开，另验供电、地址、接线和数据就绪。BME280 等有 ID 寄存器的器件按规定时序读 ID，恢复后核对同一器件。对 [GX112](../../devices/crates/moteframe-gx112/src/lib.rs)，上电或复位后等首次转换完成，写温度寄存器指针 `0x00`，发 STOP，再读 2 B。两次传输间保持该器件独占。按[温度回归](../../devices/crates/moteframe-gx112/tests/temperature.rs)核对符号、格式和 1/16 °C 单位，恢复后用已知温度输入复核，不要求读 ID。GH3026 的 FIFO 解码可离线回放，实物仍需独立验收。L2-14 仅用于有相应地址或页边界的器件。

**I²C 故障与恢复（L2-11、L3-38）。** 先让器件 A、B 各返回可区分的读数。按 [FR802x 总线回归](../../devices/chips/freqchip/fr802x/common/src/i2c/tests.rs)区分三条路径，故障注入后不自动重放结果不明的写入。

| 注入条件 | 恢复前 | 通过条件 |
|---|---|---|
| A 返回 NACK，STOP 成功 | 首错为 NACK，总线已释放 | 原实例可直接访问 B，数据不串台 |
| 总线超时，或 NACK 后 STOP 失败 | 锁存故障，访问 A、B 均返回 `RecoveryRequired`，无新总线事务。后一种保留首错 NACK 及 `nack_release_error()` | 解除故障后显式调用 `recover_with_budget`，成功才解锁，原实例可依次复读两个正常器件 |
| 显式恢复期间继续拉低 SCL | 在截止时间或轮询上限内退出，控制器释放 SDA、SCL，保持故障锁存 | 撤掉外部拉低后重新显式恢复，成功后才允许新事务 |

**FR8029DP 离线依据。** 裸机、FreeRTOS 各含仅从机和主从版。[I²C0 恢复模型](../../devices/firmware/fr8029dp-bringup/README.md#i2c0-和坐标映射)对四种配置分别注入计时器回绕和停走，共 8 种情况，验证首次恢复受阻后在下一可用窗口恢复。[板级资源预检](../../devices/firmware/fr8029dp-bringup/README.md#qfn68-板级资源预检)在四种配置各注入四类冲突，16 次均在编译期拒绝。实际总线波形、共线器件交互及嵌套中断仍待实板验证。

## 4. L3 多模块集成（39 组）

以 [FR8029D 测试矩阵](../../devices/firmware/fr8029d-bringup/test-matrix.md) 和 [固件实测记录](../../devices/firmware/fr8029d-bringup/README.md) 为主要依据。不同镜像分开执行。当前主从版是 v2 单连接、固定 LE 1M 的短包配置。外设 2M、专用长包、穿戴加密 v1、MIC1 与 M4 各有入口。不要把下表当成一个固件的功能集合。

### 4.1 BLE、穿戴与角色切换

| 编号 | 维度 | 优先级 | 场景与判据 | 裸机 | FreeRTOS |
|---|---|---|---|---|---|
| L3-01 | D1 | P1 | 从机广播、断开后可再次发现连接，重订阅后收到本轮新值 | 已验 | 已验 |
| L3-02 | D1 | P1 | 主机连续 12 轮重新发现，读到 8 B FR29READ 后才订阅并完成写入和回显 | 已验 | 已验 |
| L3-03 | D1 | P1 | 普通特征 20 B 回显，专用长包特征 244 B 数据逐字节匹配 | 已验 | 已验 |
| L3-04 | D1/D2/D4 | P1 | 下载中和挂起时普通退出均被阻止，显式取消后恢复扫描与两轮读写 | 已验 | 已验 |
| L3-05 | D1 | P2 | FFF0/FFF3 固定回复与自定义原样回显分别核对，连续 8 轮 | 部分 · 长包 Flash 固定回复 8 轮、自定义回显 2 轮 | 待验 |
| L3-06 | D2 | P1 | 扫描窗口超时后恢复发现，另一轮通过维护特征发现 | 已验 | 已验 |
| L3-07 | D2 | P2 | 抑制 E0 后有效首包只报一次成功，早期事件全失只报一次失败，下轮仍可连接 | 待验 | 部分 · E1/E2 恢复 |
| L3-08 | D2 | P1 | 写请求进入描述符但首发前断链，旧写成功数为 0，重连收到新值 | 已验 | 已验 |
| L3-09 | D2 | P1 | 对端已执行写入但链路 ACK 丢失，执行结果不明时不宣告成功、不盲重写 | 待条件 | 待条件 |
| L3-10 | D2/D3 | P2 | FR29READ 错值、截短、带尾字节、拒读各自只计失败，不继续订阅或写入 | 离线 | 离线 |
| L3-11 | D3 | P2 | 按协商 MTU、链路长度和应用开销验最大值及超长，重组后内容一致 | 部分 | 部分 |
| L3-12 | D3 | P2 | 对端接受 2M→1M→2M，约定事件切换且积压包仍可交付 | 待条件 | 待条件 |
| L3-13 | D4 | P1 | 扫描窗口超时后进入维护，实际上传到 FINISH、安装并核对新应用 | 待验 | 待验 |
| L3-14 | D4 | P1 | 穿戴 v1 配对、链路加密、App 认证、电量与不同升级权限，重连重新认证 | 部分 · 旧镜像 | 部分 · 旧镜像 |

[主机验收入口](../../devices/scripts/ble_peripheral.swift)验证读取、订阅、带响应写和通知顺序。L3-08 的对端未执行写入。L3-09 要同时获取对端执行证据和链路层失确认的证据，丢弃应用回调只覆盖应用层。L3-12 目前仅覆盖 Mac 选择维持 2M 的实机路径，需可控制速率的对端。

### 4.2 OTA、存储与恢复

| 编号 | 维度 | 优先级 | 场景与判据 | 裸机 | FreeRTOS |
|---|---|---|---|---|---|
| L3-15 | D1 | P1 | v1 完整下载、ROM 搬运、启动及应用回读 | 已验 | 已验 |
| L3-16 | D1 | P1 | 预置摘要 v2，分别经 BLE 完成 A→B、B→A，启动后核对目标槽、镜像身份与确认记录 | 部分 · B→A 已验，A→B 分两次运行，待连续复测 | 已验 · 实机 A→B→A |
| L3-17 | D1/D2 | P1 | v2 正常确认后再次复位仍启动新槽，故意不确认由看门狗退回旧槽 | 已验 · 签名仅从机 A→B | 已验 · 签名仅从机 A→B |
| L3-18 | D1 | P1 | v2 正确签名，同角色升级并读到新确认序号 | 部分 · 仅从机 A→B，确认发布序号 2 | 部分 · 仅从机 A→B，确认发布序号 2 |
| L3-19 | D2/D3 | P1 | 错签名、旧序号、类别或运行时不匹配，未授权时首次擦写前拒绝 | 离线 | 离线 |
| L3-20 | D2 | P1 | 断连撤销写权限，重连复核相同签名包后才能从合法检查点续传 | 部分 · 长短包均从 4 KiB 续传，撤权反例待测 | 部分 · 长短包均从 4 KiB 续传，撤权反例待测 |
| L3-21 | D2 | P1 | v1 跨 4 KiB 后复位，拒绝旧 RESUME 且无新增擦写，从零完成升级 | 已验 | 已验 |
| L3-22 | D2 | P1 | v2 双向复位后拒绝旧偏移，从零重传，核对首次确认与再次启动 | 部分 · A→B | 部分 · A→B |
| L3-23 | D2 | P1 | 忽略首次 FINISH 成功回调，重连复核后仅重发 FINISH，无重复 DATA | 已验 · 既有配置 | 已验 · 既有配置 |
| L3-24 | D2 | P1 | v1 新应用初始化后主动恢复并回读写保护，保留区不变 | 已验 | 已验 |
| L3-25 | D3 | P1 | v2 两向 216 KiB 满槽，从 64 KiB 续传、重发 FINISH，核对槽内容 | 部分 · A→B | 部分 · A→B |
| L3-26 | D2/D3 | P1 | 错槽、超限 1 B 不擦写，提前结束或载荷错 1 bit 不发布，旧槽仍启动 | 部分 · A→B | 部分 · A→B |
| L3-27 | D4 | P1 | 签名版仅从机与主从版互升，确认后启用新角色，失败恢复旧角色 | 离线 | 离线 |
| L3-28 | D4 | P1 | MIC1 采集中配置立即生效，连接中待保存，断开后只提交末版，复位读回 | 已验 · 2 B | 已验 · 2 B |
| L3-29 | D4 | P1 | 配置提交时申请维护，Flash 写者互斥，已确认配置和升级分区相互隔离 | 待组合入口 | 待组合入口 |
| L3-30 | D6 | P1 | 测授权分片结束到可复连、验签、FINISH 与首次确认各段耗时和最低栈余量 | 已验 · 短包单样本，长包未单测验签 | 已验 · 短包单样本，长包未单测验签 |

**L3-16 的证据范围。** [双向模型与 FreeRTOS 实测](../../devices/firmware/fr8029d-bringup/README.md#通过-ble-更新-v2-备用槽)覆盖两版的双向模型和 FreeRTOS 两次 82,152 B 升级。T1 找到另一组裸机记录，B→A 同轮完成。A→B 上传后的回读与再次装入的镜像完全相同，但中途恢复过 SDK，仍需连续完成上传、启动和确认。见[双向回读对照](#双向回读对照)。[另一轮槽 A 第 4 代确认](../../devices/firmware/fr8029d-bringup/README.md#ota-续传与-ab-回退实测2026-11-28)不并入本组。签名升级另列在 L3-18 至 20、27。

**L3-17 确认与再启动。** [两版实测](../../devices/firmware/fr8029d-bringup/README.md#ota-续传与-ab-回退实测2026-11-28)均覆盖首次确认和故意不确认后的看门狗回退。确认后重新选择新槽有[离线模型断言](../../devices/firmware/fr8029d-bringup/tests/ota_ab.rs)。[T3 签名实机](#仅从机签名实机)补到确认后的独立系统复位。该结论限两版签名仅从机 A→B，不替代预置摘要版、反向或冷启动。

补验时，裸机和 FreeRTOS 各自记录首次确认成功后的日志代次、确认槽和镜像 SHA-256。在不发布新升级、不改写启动记录的情况下执行一次独立正常复位，记录复位原因，重新读取启动日志与实际运行槽。确认代次、槽位和镜像摘要与复位前一致，且无待试启动项，才通过这一分支。两条分支均有匹配的实机证据后，该运行时才标为已验。

**签名矩阵。** [签名 OTA](../../devices/firmware/fr8029d-bringup/README.md#独立发布签名清单)的旧记录只有一个发布序号。[T3](#13-t3-签名与回退)用 16 份两代镜像复核 32 条离线路径。按裸机或 FreeRTOS × 两种槽方向 × 两种源角色 × 两种目标角色 × 确认或不确认展开，共 32 个路径。每次升级保持运行时不变。L3-18 和 L3-27 分别负责同角色和跨角色，L3-19、20、30 作为异常或观测点，不把同一轮当成多轮。首批可选两版各一个正例和一个拒绝例，不能据此判定整个组合通过。

用 [Mac 上传工具](../../devices/scripts/ble_ota.swift)与测试签名。负例必须区分工具在本机拒绝、板端拒绝和传输失败。板端拒绝需记录请求确已到达、响应或状态及触发擦写的次数。授权前的非法清单与授权后损坏的载荷分别判断。后者允许备用槽已有数据，不能更新启动记录或破坏已确认镜像。逐次核对启动日志、当前槽、FlashEnv 与配置 A/B。真实发布私钥和设备凭据不进入本仓。

### 4.3 采集、显示与输入

| 编号 | 维度 | 优先级 | 场景与判据 | 证据与缺口 |
|---|---|---|---|---|
| L3-31 | D1 | P2 | MIC1 分别核对硬件转换、FIFO 取数、抽取后生成数及 Mac 收到的序号 | 部分 · 两版已验软件上报完整性，硬件漏采待验 |
| L3-32 | D2 | P2 | MIC1 断连后重连、重新订阅，再次采集可用 | 已验 · 两版各 10 轮 |
| L3-33 | D3 | P2 | M4 模拟源缓冲满，丢弃通知后重取，重复确认不跳批 | 已验 · 两版 SRAM，应用层丢弃 |
| L3-34 | D4 | P1 | 采集中切换抽取因子，分别核对参数回读、分段有效输出速率和末版保存值 | 部分 · 两版参数与保存已验，分段速率待验 |
| L3-35 | D4 | P1 | 采集中请求 OTA，按约定停采或拒绝，取消后采集可恢复 | 待验 · 先补组合固件与停采契约 |
| L3-36 | D4 | P2 | FR8029DP 局部刷屏叠加 BLE，核对像素、链路进展和刷新期限 | 部分 · 四配置离线模型，实板时序待验 |
| L3-37 | D4 | P2 | 滑条方向、圆盘跨零、全释放、重连上报与短鸣均正确 | 待条件 · 两版需实触、J2 跳线和听测 |
| L3-38 | D4 | P1 | 多器件共用 I²C，普通 NACK 且 STOP 成功后可访问其他器件，锁存故障按 L2-11 恢复后核对读数归属 | 待条件 · 共享总线接线与目标模块 |
| L3-39 | D6 | P2 | 分档记录硬件漏采、FIFO 异常、缓冲覆盖、上报缺口及最长交付延迟 | 部分 · 已有固定负载计数，硬件漏采与延迟上限待验 |

**MIC1 已验范围。** [两版 Flash 长测](../../devices/firmware/fr8029d-bringup/README.md#m3-flash-版长时间采集与重连)中，裸机 600.40 秒生成并收齐 15,006 个上报样本，FreeRTOS 600.66 秒生成并收齐 15,010 个。两版均未观测到 FIFO 异常、环形覆盖或序号缺口。[采集工具](../../devices/scripts/ble_mic1.swift)回读抽取因子 6、12、8，断连后复位读到 8。保存证据与 L3-28 共用，只计一次。

**MIC1 待验范围。** [FIFO 计数限制](../../devices/firmware/fr8029d-bringup/README.md#与-m2-的资源对照)使软件无法精确统计未进入 FIFO 的转换。用独立时基记录各档生效区间，按区间内板端生成数和持续时间核对有效输出速率，预先确定容差。验证硬件漏采还需逐次可核对的转换事件或可识别缺样的输入基准，对照计划、转换和 FIFO 取数。缺少该证据时漏采数记为未知。传输另对照生成数、覆盖数、排空后积压和 Mac 去重序号。

**M4 模拟源。** 只有[模拟采集](../../devices/firmware/fr8029d-bringup/README.md#m4-滑条圆盘蜂鸣器与模拟采集)按计划统计错过的定时时隙。[M4 工具](../../devices/scripts/ble_m4.swift)另核对重取、重复确认和排空结果。外接传感器的断线恢复需单独验证。

**FR8029DP 显示与 BLE。** [触控到局部数字联测](../../devices/firmware/fr8029dp-bringup/README.md#触控到局部数字联测)在上述四种配置的模型中逐像素核对局部刷新。绘制暂停时 BLE 先推进，每种配置均完成两轮 20 B 带响应写入和通知。产品团队需先确定面板、刷新期限与 BLE 响应上限，再用真实触控、面板和无线对端分别测量。

## 5. L4 整机可靠性（16 组）

以下为首轮建议负载。每个适用的运行时、板型和候选镜像独立判定。测试前固定环境、计时方式、允许重试和失败界限。超时或缺失证据的轮次保留在分母中，另报中断原因。同一故障连续重试不能冲掉首轮失败。

| 编号 | 维度 | 优先级 | 建议负载与判据 | 当前证据 |
|---|---|---|---|---|
| L4-01 | D5 | P2 | 100 轮主机连接，每轮验证发现、读取、本轮写响应及完整回显，目标 100/100 | 部分 · 两版 12/12 |
| L4-02 | D5 | P2 | 保持 BLE 连接 8 小时，每分钟往返一次带序号的消息，零异常断链、零错包 | 待验 |
| L4-03 | D5 | P1 | 正常负载固定频率采集 24 小时，FIFO 异常、覆盖、排空后积压和序号缺口均为零。硬件零漏采另按 L3-31 核验 | 部分 · 两版 MIC1 约 600 秒软件链路已验，24 小时与硬件漏采待验 |
| L4-04 | D5 | P1 | 100 次主机进入维护再退出，检查重发现、授权清除及计数。空闲退出和真实下载取消分别统计 | 部分 · 两版各 1 次取消切换 |
| L4-05 | D5 | P1 | 20 轮升级与回退候选负载，记录每轮槽位、序号、保护和各扇区擦除次数 | 待验 · 先核定磨损预算 |
| L4-06 | D2 | P1 | 记录注入种子和复位位置，在下载、发布、试启动、首次确认前后恢复到允许的状态 | 部分 · 已有选定点复位 |
| L4-07 | D2 | P1 | v2 首次确认期间按下表分阶段断电，复电后核对有效记录、实际启动槽和保留区 | 待条件 · 两版各验四个阶段，需同步触发和 NOR 电压记录 |
| L4-08 | D2/D3 | P1 | 旧值有效，300/512 B 跨页写入中断两次，复电均读旧值，再保存另一载荷，复位后读回新值 | 离线 · 300 B QSPI 模型、512 B 存储模型。实板需多页夹具 |
| L4-09 | D3 | P1 | 耗尽缓冲池和收发队列，资源释放后可重连，未确认写入不误报 | 部分 · 第 11 节收发队列、回复池和通知池离线恢复通过，实机各故障点待补 |
| L4-10 | D4 | P1 | BLE 活跃时采集并多次改配置，核对延期规则、保存后代次、样本和下一次连接 | 部分 · 已验 MIC1 参数保存和既有负载上报，分段速率与完整组合待验 |
| L4-11 | D4 | P1 | 定时采样和无线中断叠加，检查任务进展、排队时长和看门狗 | 待验 · 先定中断负载和服务期限 |
| L4-12 | D6 | P1 | 目标 ELF 逐段对照该配置的 Flash、RAM、栈和保留区预算，越界链接失败 | 部分 · 第 11 节 4 份事件驱动 XIP 和链接超限反例通过，其他配置及产品 ELF 另验 |
| L4-13 | D6 | P1 | 裸机从启动到最坏负载测 MSP 最低余量，标明与启动管理器共用的区域 | 部分 · 历史主从版 720 B，当前切换镜像待测 |
| L4-14 | D6 | P1 | FreeRTOS 分开测 MSP、BLE、Idle 和其他任务，逐一比较各自门槛 | 部分 · 历史主从版 1,648 / 5,864 / 944 B，当前切换镜像待测 |
| L4-15 | D6 | P2 | 固定电压和采样率，分睡眠、广播、连接及采集积分，记录平均和峰值电流 | 待条件 · 供电轨定义及功耗仪器 |
| L4-16 | D5/D6 | P1 | 在相同空闲点比较池可用量、队列深度、最小栈余量及恢复次数，定位持续下降 | 待验 · 和 L4-01 至 04 共采 |

**资源口径。** Flash 计入初始化数据的装载字节。静态区分别列数据、BSS、对齐空洞、预留区及已计入 BSS 的栈，避免重复。用匹配 ELF、启动起始的填充记录或任务高水位测最低剩余字节。FR8029D 主从版 FreeRTOS BLE 任务沿用至少 512 B 门槛。MSP、Idle 和其他目标各用自己的限制，未定门槛只记实测数值。上表历史数值见[旧镜像及负载](../../devices/firmware/fr8029d-bringup/test-matrix.md#历史镜像与实测范围)。

**L4-07 首次确认期间断电。** [原验收计划](../../devices/firmware/fr8029d-bringup/README.md#nor-忙时真实断电验收)列出两版各一次擦除和一次正文编程。此前 v2 忙时复位全程保持供电。V1.0 增加提交标记写入中、提交完成后两个阶段，裸机和 FreeRTOS 各四个阶段，共 8 个验证点，均待真实断电。

每轮从同一前提开始。旧槽已确认，新槽已试启动且“已尝试”记录有效。首次确认写入另一日志扇区。按[日志写入顺序](../../devices/crates/moteframe-ota/src/journal.rs)识别断电点，复电后按[启动策略](../../devices/firmware/fr8029d-bringup/src/boot_policy.rs)核对实际选槽。

| 断电阶段 | 断电点证据 | 复电通过条件 |
|---|---|---|
| 擦除确认记录的目标扇区 | 4 KiB 扇区擦除，WIP=1 | 原“已尝试”记录仍有效，启动旧槽 |
| 写入确认记录正文 | 88 B 正文页编程，WIP=1，尚未写提交标记 | 新记录未提交，启动旧槽 |
| 写入独立提交标记 | 扇区偏移 256 的 8 B 标记页编程，WIP=1 | 新确认记录完整有效且为最新一代时启动新槽。新记录无效、原“已尝试”记录仍为最新有效记录时启动旧槽 |
| 提交完成后 | WIP=0，确认记录和标记均已回读校验成功，再断电 | 最新确认记录保留，启动新槽，代次和镜像摘要不变 |

前三个阶段同步记录目标操作、WIP=1 和 NOR 供电轨实际跌落。第四阶段记录提交完成及随后掉电。未命中目标阶段的轮次单列，不计通过。复电后读取两个日志扇区，检查 `MFJC` 标记、标记与正文 CRC 一致、正文校验及状态解码，按代次回绕规则选出最新有效记录。先据此确定预期槽，再核对实际运行槽和试前记录的镜像摘要。无有效记录、代次冲突、选槽错误、无法启动、复位循环或 FlashEnv、配置 A/B 与试前逐字节比较不一致，均判失败。

**其他断电场景。** v1 ROM 搬运已做真实断电。L4-08 可以先在页间暂停再断电，记录掉电点并核对复电后的配置 A/B 和槽外数据。页间断电不能证明页编程中失电的行为。

**停止条件。** 未能证明槽位归属、备份不匹配、写保护不符、出现越界、复位循环或达到磨损预算时，停止后续破坏性轮次，保存首错及现场。恢复按 [仓库实测归档规则](../../AGENTS.md#debug-logs-and-firmware-evidence)执行。FR8029D 台架测试前记录 1 MiB 备份摘要和空闲 SR1/SR2，恢复 SDK v0.3.6 后复位，独立全片回读并逐字节比较，空闲 SR1/SR2 按全字节核对 0x7C/0x02。其他型号使用自身基线。

## 6. L5 产品场景模板（14 个示例）

全部为下游待确认需求，本次没有检查产品仓库。下表优先级为建议，产品团队按实际启用的功能、硬件和发布策略裁定。MoteFrame 交付能力与复用入口，最终业务断言留在产品项目。未选功能记录不适用的依据。

| 编号 | 维度 | 优先级 | 场景 | 框架提供 | 产品项目负责的验收 |
|---|---|---|---|---|---|
| L5-01 | D1/D2 | P1 | 戒指首次绑定 | L3-14 认证与会话 | 账号归属、换机、解绑后旧凭据失效 |
| L5-02 | D5 | P1 | 睡眠时手机离线 8 小时 | L4-03 持续采集、L3-33 有界缓冲与覆盖计数 | 核算持久化容量，验证跨日与时区、复位恢复、重连补传和业务记录完整性 |
| L5-03 | D4 | P1 | 重连同步历史，同时继续采集 | L3-33 重取与确认机制 | 断点、去重、端到端记录数一致 |
| L5-04 | D4 | P1 | 多传感器采集 | L3-38 总线调度与缓冲 | 产品采样计划、传感器同步和算法输入 |
| L5-05 | D2 | P1 | 传感器断线、重接 | L2-11 超时与恢复 | 降级提示、异常值隔离、恢复采集 |
| L5-06 | D4 | P1 | 充电时升级 | L3-16 至 27 支持的升级路径 | 插拔电源、温度与升级准入策略 |
| L5-07 | D3 | P1 | 低电量临界点 | 电源接口与升级拒绝路径 | 阈值上下及回差，拒绝时不启动升级 |
| L5-08 | D5/D6 | P2 | 连续佩戴 | L4-15 能耗与 L4-16 趋势记录 | 实物续航与数据质量 |
| L5-09 | D1 | P1 | 显示终端自动连接目标 | L3-02 扫描和发现 | 多个同名设备中正确选取绑定对象 |
| L5-10 | D1/D3 | P1 | 实时数据显示 | L1-04 渲染与 L3-36 联测 | 单位、边界、旧值失效提示 |
| L5-11 | D2 | P1 | 对端断开后恢复 | L3-06、07 恢复机制 | 页面切换、恢复后第一笔新值 |
| L5-12 | D4 | P1 | 手机接管维护 | L3-04 单连接切换 | 用户授权、取消后恢复原外设 |
| L5-13 | D1/D3 | P2 | 触摸输入 | L1-04 坐标与输入事件 | 边缘触点、误触和页面行为 |
| L5-14 | D5/D6 | P2 | 持续刷新 | L3-36 联合计时 | 最低帧率、响应时延、显示功耗与续航 |

**离线保存责任（L5-02、03）。** [MIC1 参考实现](../../devices/firmware/fr8029d-bringup/README.md#m3-板载-mic1-采集)的 32 项 RAM 缓冲满后覆盖最旧样本。框架按选用的采集路径验证缓冲、覆盖计数和排空行为。L3-28 保存的是 2 B 配置，不能作为历史数据留存证据。要求离线保存的产品按峰值记录频率、每条大小和 8 小时离线期核算容量，另计索引、对齐及恢复空间。离线跨日并中途复位，再重连补传，按记录标识与独立预期清单核对，无遗漏、无重复，时间归属正确。

## 7. 从一次改动选出必要测试

| 变更点 | 最小回归选择 | 哪些证据要重取 |
|---|---|---|
| 通用编解码、公共 API、数据格式 | L1 对应用例、L3 消费者、旧例包和旧数据读取 | 被影响的通道、升级兼容性及下游调用 |
| 系列驱动或 FreeRTOS 桥接 | L2 受影响型号、运行时和对应 L3 | 每个受影响配置的目标链接、关键中断与栈 |
| 扫描、角色或主从切换 | L3-01 至 14 中相关路径，L4-01、04、13、14 | 裸机和 FreeRTOS 各检查仅从机与主从版。主从切换在 dual 上验，仅从机验广播、连接和维护入口 |
| BLE 缓冲或调度 | L3-01 至 14 中受影响路径、L4-01、04、09、11 至 14 | 裸机和 FreeRTOS 各跑短包、长包 GATT，分别核对边界、链路恢复、链接占用和栈余量 |
| 分区、写保护、接收器或启动链 | L1-03、07、08，L3-15 至 30 按版本选择，L4-06 至 08 | 分别证明拒绝、确认、回退和保留区，不能跨布局继承 |
| 依赖、Rust 工具链、链接参数 | 受影响工作区与目标矩阵、L4-12 至 14 | 新 ELF、摘要与最坏负载，旧镜像仅作为对照 |
| 纯产品业务 | L5 实际流程及受影响的 L3、L4 | 最终产品板、锁文件、量产参数和产品验收记录 |

**FR8029D 组合选择。** 对照[固件清单](../../devices/firmware/fr8029d-bringup/Cargo.toml)与[仓库验证要求](../../AGENTS.md#verification)，多类改动取并集，按实际配置去重。

- 角色变更覆盖 `ble-peripheral` 和 `ble-dual-role`，签名路径另选对应的 `-signed` 版本。每种角色都分别验证裸机与 FreeRTOS。
- 缓冲或调度变更覆盖 GATT XIP 的四个基本组合。以 `ble-gatt-xip` 为基础，短包关闭 `ble-gatt-dle`，长包开启它，FreeRTOS 加 `ble-gatt-freertos`。按影响补轮询与事件驱动路径。当前 dual 固定 1M 短包。独立 GATT 长包与仅从机签名长包分别验证。
- 升级相关结论另用启用对应 OTA 入口的镜像。目标链接、实机行为和运行栈水位分别记录，缺实测时保留待验状态。

从仓库根运行 Rust 变更必需的 `make check`。按影响使用 `make check build`、依赖变更的 `make supply-chain` 和[设备工作流](../../.github/workflows/check.yml)对应步骤。设备共享组件使用 [devices/Cargo.toml](../../devices/Cargo.toml)，各固件使用自己的 manifest。Mac 工具自测、主机回放、目标链接和上板验证分开报告。需要真实镜像夹具的忽略项另记是否显式执行。

## 8. 验收记录与证据继承

每个执行实例记录以下字段。相同组号允许不同执行条件，复测新增记录并指向原失败。

| 字段 | 示例 L3-04 |
|---|---|
| 场景、优先级、责任方 | 主从切换，P1，MoteFrame 参考固件 |
| 被测版本 | `1be7e6b`，记录合入 `4a76cd8`。FR8029D DEV0.2，裸机和 FreeRTOS 分开记 |
| 配置 | v2 槽 A，dual，Flash release，固定 LE 1M 短包。同一 Mac 与 J-Link |
| 前置 | 首轮发现、读 FR29READ、写入、回显成功，板端累计 1 成功、0 失败 |
| 动作 | 应答至 4,110 B 时请求退出，4,410 B 后断开再请求退出，重连从 4,096 B 续传，4,621 B 后断开并显式取消 |
| 判据 | 两次普通退出均留在维护，取消后恢复扫描，修改服务表再完成两次读写和回显。提前退出、丢失进度或任一轮误报即失败 |
| 实际与范围 | 两版各通过一次切换，各累计 3 成功、0 失败。未发 FINISH，未采集实际 ATT 句柄和运行栈。裸机额外映射读取失败，不对取消后备用槽残留内容下结论 |
| 证据 | [验收记录、镜像 SHA-256 和恢复结果](../../devices/firmware/fr8029d-bringup/README.md#下载中退出维护与主动取消2026-12-16)。私有运行编号 `fr29-handoff-1be7e6b-Jh7DfLBx` |

执行时再绑定工具链、目标三元组、锁文件、功能图、局部补丁、时长、注入点、仪器、日志摘要、异常及恢复结论。复用前逐项比较相关输入。相同的提交名或工作流绿灯不足以复用其他配置的实测结果。公开文档只保留去标识的摘要和运行编号，凭据、用户数据、厂商资料、原始日志、镜像和转储保留在各自私有归档。

## 9. 维护位置与实施顺序

V1.0 在本文件集中维护场景与判据。[FR8029D 整机矩阵](../../devices/firmware/fr8029d-bringup/test-matrix.md) 和对应 README 继续作为板测结论的来源。后续拆分时按下表分工。

| 计划位置 | 唯一维护内容 |
|---|---|
| `docs/architecture/testing-strategy.md` | 五层、六维、验收术语和责任分界 |
| `docs/testing/README.md` | 测试索引、按改动选测试、版本映射 |
| `docs/testing/{framework,driver,integration,reliability}-matrix.md` | L1 至 L4 场景编号、判据和基准负载 |
| `docs/testing/product-template.md` | L5 空白模板和通用示例 |
| `devices/firmware/<目标>/test-matrix.md` | 按板型、运行时和镜像记录状态及证据链接 |
| 对应固件 README、下游产品验收文档 | 实测方法、结果、问题、适用边界和复测依据 |

新增公开文件需依次核对[公开文件清单](../../scripts/check_boundary.py)和链接。拆分后保留原编号，旧条目链接到当前维护处，避免复制状态。

| 阶段 | 交付与退出条件 | 硬件需求 |
|---|---|---|
| T1 | 核准编号、责任、优先级和证据。把每个“已验”关联到可复核用例或原始记录，未知项留待核 | 无 |
| T2 | 优先补 P1 离线反例和故障夹具。失败路径能稳定复现，验证脚本能识别错误 | 无 |
| T3 | [旧版短包](#仅从机签名实机)和[签名长包](#仅从机签名长包)已验两版 A→B、续传、独立复位、回退、分区与栈。待补拒绝路径、反向和跨角色 | FR8029D、Mac、J-Link、测试签名及专用镜像 |
| T4 | E0、读取反例、扫描故障后实际上传、配置和采集交接。区分现成入口与待开发组合 | 同上，部分需注入工具 |
| T5 | 先短测再长测，报告每轮分母、失败、资源趋势和首错。达到风险停止条件立即中止 | 台架与测量工具 |
| T6 | 实触、外接传感器、真实失电、功耗及显示按条件独立验收 | 人员、器件、仪器或目标板 |
| T7 | 下游按最终硬件和选用能力裁剪 L5，产品负责人确认不适用项、阈值与验收证据 | 产品项目独立安排 |

执行前由产品负责人确定各项 P1 的发布适用范围和 L4 负载、门槛。缺少组合入口时，参考固件的通用验证由框架团队补齐，产品专用组合由下游实现。方案定稿不改变 CI 范围，也不授予硬件操作权限。

## 10. T1 证据核对

2026-12-17，核对 `ff19a13` 中 31 个含“已验”字样的场景组。其中 22 组至少有一格以“已验”开头（合计 33 格），另 9 组仅子项已验。按行核对所有适用列后，86 个框架组中 18 组在表列范围内已有完整依据，**47 组 P1、21 组 P2 仍有缺口**。例如 L2-05 在 FR8029D 通过，另外两款仍需板测。L5 的 14 个示例由产品团队裁定，未计入以上统计。

- 18 组为 L1-01、03、04、07、08 和 L3-01、02、03、04、06、08、15、21、23、24、28、32、33。L2 按三个型号分别判定，L4 按整项负载判定。具体缺口见[待补测顺序](#待补测顺序)。
- **复跑** 表示本次执行主机断言。**回查** 表示核对历史文件，只支持原板型和镜像。**摘要** 表示有文字结论但尚未匹配原始输出。无实物操作，无新增板测通过项。
- 回查 9 份 FR8029D 运行清单，按清单重算 SHA-256，1,138 个引用全部相符，其中 83 个指向 SDK 基线内容。FR8029DP 的 GPIO、资源预检两份清单另核对 27 和 34 项。文件相符只证明归档内容一致，清单也包含失败轮和复用文件。
- 下面的运行编号用于定位私有归档。方括号链接指向公开的断言、工具或记录。除明确说明外，旧工具与当前源码是否逐字相同未核准，不能直接沿用为新镜像验收结果。

### 离线复跑

从仓库根目录运行 `cargo test --offline --locked`，非根清单追加 `--manifest-path <清单>`，再追加表内参数。使用独立临时目标目录、`CARGO_INCREMENTAL=0` 和 `CARGO_PROFILE_TEST_DEBUG=0`。D 代表 `devices/Cargo.toml`，F 代表 `devices/firmware/fr8029d-bringup/Cargo.toml`，U 代表 `examples/ui-low-memory/Cargo.toml`。

| 清单 | 参数 | 通过次数 |
|---|---|---:|
| 根 | `-p moteframe-core -p moteframe-input -p moteframe-assets -p moteframe-storage --all-features --tests` | 77 |
| U | `--test render`，再加 `--features ui-low-memory` 复跑 | 14 + 14 |
| D | `-p moteframe-ota --all-features --test release` | 4 |
| D | `-p ble-host-trouble --no-default-features --features dual-role --test host` | 6 |
| D | `-p fr802x-common --features i2c --lib` | 20 |
| D | `-p fr8026d-chip --all-features --test qspi` | 2 |
| D | `-p fr8029dp-chip --all-features --test board_resources` | 9 |
| F | `--features ota-release-auth --test ota_ab --test ota` | 18 |
| F | `--features ble-dual-role-runner,ota-release-auth --test dual_runner` | 6 |
| F | `--features ble-central-board,ble-gatt-event-driven --test board_radio` | 16 |
| F | `--features ble-gatt-event-driven,ble-gatt-dle --test gatt` | 9 |
| F | `--features mic1-acquisition --test mic-session --test capture-demo` | 7 |

Rust 合计 202 次通过、0 失败。不同配置重复执行分别计数。[OTA A/B](../../devices/firmware/fr8029d-bringup/tests/ota_ab.rs) 默认忽略 4 个依赖构建产物的用例，分别涉及双向镜像、角色回退、发布包布局和签名续传。本次未提供配套 ARM 产物，未计通过。另运行 `tclsh devices/firmware/fr8029d-bringup/tools/test_flash_trial.tcl`，主机 NOR 恢复模型通过。

### 通用库与驱动

| 场景 | 用例与判据 | 核对结果与限制 |
|---|---|---|
| `L1-01` | [HAL 适配](../../crates/moteframe-core/tests/hal.rs)的 `delay_forwards_zero_and_maximal_milliseconds_without_multiplication`、`pin_preserves_levels_errors_and_owned_identity`、`spi_finishes_once_and_keeps_first_error` | 复跑。毫秒边界转换、引脚电平及错误传递、SPI 收尾与首错均符合断言 |
| `L1-03` | [快照](../../crates/moteframe-storage/tests/snapshot.rs)的 `reboot_selects_a_until_b_is_committed` | 复跑。每次重新打开，B 提交前选 A，提交后读到新版本和内容 |
| `L1-04` | [矩形四角旋转](../../crates/moteframe-input/tests/coordinate_map.rs)、[字节序与分段解码](../../crates/moteframe-assets/tests/raster.rs)、[像素和写入上限](../../examples/ui-low-memory/tests/render.rs) | 复跑。两档渲染均通过，面板电气时序另验 |
| `L1-07` | [发布拒绝用例](../../devices/crates/moteframe-ota/tests/release.rs)及 `signed_ab_release_binds_the_inactive_slot_and_requires_readback_digest` | 复跑。区分授权前拒绝与载荷写入后摘要不符，后者不得发布试启动。签名实物见 L3-18 至 20 |
| `L1-08` | 快照的 `interrupted_updates_can_retry_with_different_bytes` 和 `matches_v1_golden_and_refuses_oversize_without_erasing` | 复跑。512 B 连续中断后换载荷成功，513 B 拒绝时擦除和编程均为 0 |
| `L2-01` | 第 3 节的清标记、断电、读 VTOR 和独立供电广播试验 | 摘要。未定位早期 `cold-power-on.log` 原件。两个试验不能拼成一次完整启动 |
| `L2-02` | [GPIO 输出](../../devices/chips/freqchip/fr802x/fr8029dp/src/gpio_output.rs)的寄存器故障注入 | 回查 `fr29dp-gpio-output.wScGG6oi` 的 `register-model.log`。仅 DP 三组端口输出，缺输入态和实物 |
| `L2-05` | [恢复模型](../../devices/firmware/fr8029d-bringup/tools/test_flash_trial.tcl)与[三次中断](../../devices/firmware/fr8029d-bringup/README.md#待写数据校验与安装中断恢复实测2026-11-27) | 复跑并回查 `integrity-board-EqEkcv`。WREN、应用页、启动头三轮最终全片与 SDK 一致，保护均为 `7C/02`。运行中保留区另见 L3-24 |
| `L2-13` | [射频回归](../../devices/firmware/fr8029d-bringup/tests/board_radio.rs)的两条 `passive_scan_timeout_` 用例 | 复跑并回查 L3-06 同一批注入，只计一次。其他型号未继承 |
| `L2-14` | [FR8026D 分区和映射边界](../../devices/chips/freqchip/fr802x/fr8026d/tests/qspi.rs) | 复跑 2 项。第 3 节的跨页拒绝、零修改命令只有 ARM 模型摘要，需找回原输出或重放 |
| `L2-15` | [资源冲突断言](../../devices/chips/freqchip/fr802x/fr8029dp/tests/board_resources.rs)与编译期冲突注入 | 复跑 9 项。回查 `fr29dp-board-resources.oXFbFOfC`，四配置各四种冲突，均在编译期被拒。嵌套 IRQ 仍待验 |

另回查第 3 节两个 DP 模型。L2-11 对应 `fr29dp-i2c-recovery-window.su47bmBG` 的 8 份恢复日志，L3-36 对应 `fr29dp-touch-digit.IvQG34s2` 的 4 份本地联测日志。前者只验证模型恢复，后者只验证模拟显示与 BLE 的协同。实物总线、面板和刷新时限均未核验。

### 集成与整机

| 场景 | 用例与公开记录 | 私有运行编号与核对结果 |
|---|---|---|
| `L3-01` | [GATT 断开清订阅](../../devices/firmware/fr8029d-bringup/tests/gatt.rs)与[连接工具](../../devices/scripts/ble_connect.swift) | `fr29-m2-nSroaB` 的 `bare-1`、`rtos-1`。两版各两轮重新订阅，两轮写值不同，各自收到当轮值 |
| `L3-02` | [Host 重连与读值断言](../../devices/crates/ble-host-trouble/tests/host.rs)、[Mac 外设](../../devices/scripts/ble_peripheral.swift)与[逐轮结果](../../devices/firmware/fr8029d-bringup/README.md#主机逐轮读取校验2026-12-16) | `fr29-read-0fe1dc6-lmJiIEPv`。两版各 12/12，读 `FR29READ`、订阅、写 20 B、回显。错值等四类仅主机回放 |
| `L3-03` | 连接工具的写入和通知逐字节对照及[长包记录](../../devices/firmware/fr8029d-bringup/README.md#可选的-251-字节长包) | 普通 20 B 见 L3-01。`resources-vwb2v3qo` 的两版 `candidate-full-event` 日志各两轮 244 B 一致。长包该组两轮数据相同，只证明长度与内容 |
| `L3-04` | [交接断言](../../devices/firmware/fr8029d-bringup/tests/dual_runner.rs)与[取消记录](../../devices/firmware/fr8029d-bringup/README.md#下载中退出维护与主动取消2026-12-16) | `fr29-handoff-1be7e6b-Jh7DfLBx`，按第 8 节核对两次拒绝退出和取消后两轮读写。与 L3-02 对应运行时镜像摘要一致 |
| `L3-05` | [兼容工具](../../devices/scripts/ble_sdk_compat.swift)和[固定回复定义](../../devices/firmware/fr8029d-bringup/README.md#sdk-v036-外设服务) | `fff3-fix-C2oDzd/fixed`。裸机 `fff0-1.log` 至 `fff0-8.log` 全通过，`echo.log` 仅两轮。原“已验”改为“部分”，两工具未形成连续八组对照 |
| `L3-06` | L2-13 两条断言与[两次独立注入](../../devices/firmware/fr8029d-bringup/README.md#被动扫描超时恢复复测2026-12-08) | `fr29-scan-recovery-3c67d07-DQQnHYxK` 两版分别恢复发现并读写、进入维护并发现可写特征。未执行 L3-13 |
| `L3-08` | 射频回归的 `central_acl_waits_for_baseband_ack_and_disconnect_releases_the_radio` 与[断链注入](../../devices/firmware/fr8029d-bringup/README.md#20-b-带响应写入在链路层-ack-前断开2026-12-08) | `fr29-ack-loss-8ed57f6-zHPINQxZ`。两版首发前抑制 23 个时隙，旧写 0 成功、新写 1 成功。对端已执行的情形见 L3-09 |
| `L3-15` | [ROM 搬运模型](../../devices/firmware/fr8029d-bringup/tests/ota.rs)与[断电记录](../../devices/firmware/fr8029d-bringup/README.md#ota-搬运断电实测2026-11-27) | `fr29-ota-power-cut.HY47By`、`fr29-ota-rtos-mid-block.TazHGw`。启动后 `0x2000` 起分别匹配 65,824 / 68,856 B 载荷。两轮保留区及恢复后全片均匹配试前备份 |
| `L3-16` | `both_directions_can_resume_and_confirm_or_fall_back` 与下表 | 裸机正向分段，反向同轮。FreeRTOS 两向同轮。仅限预置摘要 |
| `L3-17` | [确认及回退记录](../../devices/firmware/fr8029d-bringup/README.md#ota-续传与-ab-回退实测2026-11-28)及下表 | 两版另有故意不确认的回退记录，缺正常确认后独立复位再选槽 |
| `L3-21` | `old_begin_restarts_and_a_reboot_has_no_resume_checkpoint` 与[复位对照](../../devices/firmware/fr8029d-bringup/test-matrix.md#历史镜像与实测范围) | `fr29-matrix-879920f-Zaweynaz` 的 `v1/bare`、`fr29-rtos-v1-reset-3c67d07-OgdURd3b`。4,302 B 后复位，旧偏移 4,096 被拒，擦写断点未命中，前 8 KiB 一致。从零重传的 65,448 / 68,104 B 与应用回读一致。裸机未证具体 ATT 错误码，前一批 FreeRTOS 失败记录保留 |
| `L3-23` | [工具](../../devices/scripts/ble_ota.swift)与[满槽重试](../../devices/firmware/fr8029d-bringup/README.md#ota-v2-满槽上传与-finish-重试实测2026-11-30-至-12-01) | `fr29-mr2-board.KvH62h` 的 `bare`、`bare-short`、`rtos-fixed2`、`rtos-short`。四份日志均从 65,536 续传，应答 221,184 后丢弃成功回调，仅重发 FINISH 并成功。未覆盖反向满槽 |
| `L3-24` | [入口与运行时对照](../../devices/firmware/fr8029d-bringup/README.md#ota-后自动恢复写保护实测2026-11-27) | `fr29-ota-protection-9XyGbR/retry` 两版 `entry.log` 到 `postboot.log` 均为 `00/02 → 7C/02`。搬运前后保留区一致，恢复后全片一致 |
| `L3-28` | [延后保存回放](../../devices/firmware/fr8029d-bringup/tests/mic-session.rs)、[客户端](../../devices/scripts/ble_mic1.swift)与[长测](../../devices/firmware/fr8029d-bringup/README.md#m3-flash-版长时间采集与重连) | `fr29-m3-deadline-7YuFnU` 两版依次激活 6、12、8 并待保存。`slots.log` 记录 A 第 1 代为 8，B 空白。`reload.log` 复位后 8 且无待保存。仅 2 B |
| `L3-31`、`L3-34`、`L4-03`、`L4-10` | 同批 `600s.log` 与 L3-28 的配置回读，按第 4.3 节区分硬件与软件 | 裸机 15,006、FreeRTOS 15,010 项生成与接收相等。仅证明约 600 秒软件交付及参数回读。分段速率、硬件漏采、24 小时及组合压力均未确认 |
| `L3-32` | 同批采集工具按轮重连并恢复采集 | 两版各 `round-1` 至 `round-10` 均有 `MIC1_PASS`，不把长测另算一次重连 |
| `L3-33` | [批次重放](../../devices/firmware/fr8029d-bringup/tests/capture-demo.rs)、[慢客户端](../../devices/scripts/ble_m4.swift)与[采集计数](../../devices/firmware/fr8029d-bringup/test-matrix.md#历史镜像与实测范围) | `fr29-matrix-879920f-Zaweynaz` 的 `m4` 两版 SRAM 均通过，取回末 32 项，尾序号分别为 265、244。仅应用层丢弃 |

### 双向回读对照

按[启动策略](../../devices/firmware/fr8029d-bringup/src/boot_policy.rs)和[提交标记](../../devices/crates/moteframe-ota/src/journal.rs)核对两份日志扇区。逐份检查标记、正文 CRC、有效代次、槽号、长度和 SHA-256，再按长度将目标槽与该轮载荷逐字节比较。下表仅展示摘要前 12 位。各确认记录均无待试启动项，`0x3C000..0x42000` 与各自试前备份一致。

| 运行编号与方向 | 源槽 → 待启动 → 已确认 | 载荷与 SHA-256 前缀 | 判定 |
|---|---|---|---|
| `fr29-ota-v2-board.QdSM7k` 裸机 A→B | A 第 1 代 → 第 2 代 → B 第 4 代 | 78,600 B · `e4bddd4d810f` | `bare/fault-pending.bin` 与 `bare-replay/candidate.bin` 整片相等。中间恢复 SDK 并重装，两段可对照，连续升级待测 |
| 同组 `bare-replay` 裸机 B→A | B 第 4 代 → 第 5 代 → A 第 7 代 | 73,080 B · `0b4923f94502` | BLE 从 4,096 B 续传，同轮确认及两轮回显 |
| `fr29-ota-v2-fix.jCG6GO/rtos-fixed2` FreeRTOS A→B | A 第 1 代 → 第 2 代 → B 第 4 代 | 82,152 B · `273d5c590906` | 同轮确认及两轮回显 |
| 同组 FreeRTOS B→A | B 第 4 代 → 第 5 代 → A 第 7 代 | 82,152 B · `95e9d9d0d623` | 同轮确认及两轮回显 |

另核对裸机 `bare-fault/fallback.bin` 第 3 代和 FreeRTOS `watchdog-fallback.bin` 第 9 代。两者已确认槽均为 A，B 保留已尝试状态。故意不确认后的回退和正常确认后独立复位使用不同判据。

### 待补测顺序

以下为 T1 快照，T2 之后的缺口见[第 11 节](#11-t2-离线回归)和[第 12 节](#12-t2-边界与资源)。按 P1、P2 分组，组内先做不依赖硬件的准备。每个未完整覆盖的框架组只列一次。型号和运行时沿用原表，已验列仅在相关输入变化时重测。需要器材的 P1 保持原优先级，可与其他场景并行准备。

| 优先级与阶段 | 场景 | 最先补的证据 |
|---|---|---|
| P1 · T2 离线 | L1-02、L1-06、L1-09、L1-11 | 逐命令固定例包、非法帧前后状态、分片上限、迟到或重复跨会话回放 |
| P1 · T2 离线 | L1-05、L1-13、L2-14、L4-09、L4-12 | 总线首错和不确定写入、依赖及分配检查、找回或重放 FR8026D 跨页拒绝、队列耗尽后恢复、逐个 ELF 核预算并注入超限。实板项保留 |
| P1 · T3 可用参考板 | L3-16、L3-17、L3-22、L3-25、L3-26 | 先补裸机不中途重装的 A→B，再给两版各做确认后独立复位。反向补复位、满槽和损坏包，分别核对确认代次与原槽可启动性 |
| P1 · T3 需签名夹具 | L3-18、L3-19、L3-20、L3-27、L3-30 | 准备配套 ARM 产物，先复跑 4 项忽略用例。签名正反例、重连撤权、跨角色升降与回退按第 4.2 节实测，分段计时和测栈 |
| P1 · T4 参考板与故障注入 | L2-01、L2-03、L2-04、L2-12、L3-13、L3-14、L4-13、L4-14 | 冷启补非空段和时钟，补定时唤醒、连接时序及 QSPI 两类忙。先做扫描超时后真升级，穿戴另测重认证。两版用匹配镜像测最小余栈 |
| P1 · T4 先补组合入口 | L3-29、L3-34、L3-35、L4-10、L4-11 | 约定停采与 Flash 写者互斥，记录分段速率、保存代次、维护取消后恢复和 IRQ 叠加下的排队时间 |
| P1 · T5 长测 | L4-03、L4-04、L4-05、L4-06、L4-16 | 先做短轮故障点复现和磨损预算，再做 24 小时采集、100 次切换和 20 轮升级。按相同空闲点检查资源趋势 |
| P1 · T6 外部条件 | L2-05、L2-06、L2-10、L2-11、L2-13、L2-15、L3-09、L3-38 | 其他型号补 QSPI、角色能力、PSRAM 和 IRQ。外接器件核真实总线恢复和读数归属。用可控对端区分已执行写入后丢 ACK 和首发前断开 |
| P1 · T6 供电与夹具 | L4-07、L4-08 | 首次确认按四阶段同步测 NOR 电压，另用 300 / 512 B 夹具连续中断后换载荷。不用软件复位替代失电 |
| P2 · T2 离线 | L1-10、L1-12、L1-14 | 边界回绕、可复现随机序列、单开关资源增量 |
| P2 · T4 参考板 | L3-05、L3-07、L3-10、L3-11 | 两版逐轮配对跑固定回复与自定义回显各 8 次，再测 E0、四种错误读取、协商边界与重组 |
| P2 · T5 稳定性 | L2-16、L4-01、L4-02 | 驱动反复启动停止、100 轮主机读写、8 小时连接，各记首错和总尝试数 |
| P2 · T6 人员、器件及仪器 | L2-02、L2-07、L2-08、L2-09、L2-17、L3-12、L3-31、L3-36、L3-37、L3-39、L4-15 | 按条件分开验证引脚与显示、已知输入和转换计数、触摸与短鸣、对端配合切速、时延和功耗 |

T7 由下游按第 6 节的优先级独立登记。框架交付回放入口、边界声明和参考板数据，产品团队补实际硬件、业务行为与最终镜像的验收记录。

## 11. T2 离线回归

2026-12-17 · `ff19a13` 加本轮工作区修复 · Rust 1.100.1 · 主机 `aarch64-apple-darwin`。共 5 类、9 个 P1 场景组。L1 的 6 组满足本节范围内的单元验收，L2-14、L4-09、L4-12 仍有型号、负载或镜像缺口。本地证据编号 `t2-offline-ff19a13-PgxhosL2`，含本轮变更文件摘要、修复前反例、复跑输出和 ELF 引用。本轮没有连接开发板，也没有新增实测水位。

| 类别 | 场景 | 新增证据与结论 |
|---|---|---|
| 协议 | L1-02、06、09、11 | [双向固定帧](../../devices/crates/moteframe-wearable-protocol/tests/session.rs)覆盖认证和 01–05 类 33 对控制请求与成功回复。业务数据由夹具提供，设备编码回复，客户端校验。逐对破坏请求和回复 CRC，核对零分派或保留等待，再收有效回复。另测超长请求、错误电量字段、超时重连后的旧回复、[乱序和重复历史分片](../../devices/crates/moteframe-wearable-protocol/src/history/client_tests.rs)。隔离依赖断链时清状态，不保证能辨别在新连接上人为重发的同内容同命令 |
| 总线 | L1-05 | [SPI 首错](../../crates/moteframe-core/tests/faults.rs)覆盖 16 组组合及写入、排空、释放同时失败。只执行首写，仍尝试释放片选，同总线第二设备也被锁止。[FR802x SPI](../../devices/chips/freqchip/fr802x/common/src/spi/tests.rs)忙尾超时不重发。[I²C0](../../devices/chips/freqchip/fr802x/common/src/i2c/tests.rs)发完两字节后 STOP 超时，首次恢复失败时连另一地址也拒绝，显式恢复成功后只发新数据 |
| NOR | L2-14 | [分区检查](../../devices/chips/freqchip/fr802x/fr8026d/tests/qspi.rs)遍历全片和子分区首末页各 256 个偏移。[ARM 入口](../../devices/firmware/fr8026d-bringup/qspi_replay.rs)在 [M33 模型](../../devices/firmware/fr8026d-bringup/check_qspi.py)中对未对齐擦除、跨页、非 SRAM 源、上下界越界和区外擦除返回 Bounds。6 次仅有读命令，映射仍可读。正例在分区两端各写 2 B、擦末扇区。每例核对 1 MiB 模型内容和保护状态，授权区为模拟的半开区间 `[0x3000, 0x5000)` |
| 缓冲与队列 | L4-09 | [控制器](../../devices/crates/ble-controller/tests/controller.rs)填满 4 个发送额度，第五次被拒。20 B 写请求未获 ACK 就断开，旧连接无完成事件。重连后再次填满，旧令牌不释放额度，新令牌重复 ACK 只完成一次。接收池和事件队列分别耗尽并超时，按序排空后重连能收新帧。[GATT](../../devices/firmware/fr8029d-bringup/tests/gatt.rs)短包、长包均覆盖回复和 Notify 池耗尽后接入新客户端。控制器完成事件只证明链路层处理 |
| 依赖与资源 | L1-13、L4-12 | [可移植库检查](../../scripts/check_portable_modules.py)核对 8 个根库的 no_std、禁止 unsafe 声明、ARM 运行依赖与 feature，全部同时链接时不提供全局分配器，主动引入 alloc 的对照必须因缺分配器而失败。范围不含下游、主机工具及 FreeRTOS 内核。[XIP 预算](../../devices/firmware/fr8029d-bringup/tools/check_gatt_budget.py)见下表 |

**发现并修复。** [历史客户端](../../devices/crates/moteframe-wearable-protocol/src/history/client.rs)曾把容量不足时的空批次成功回复当作结束，提前退出同步。04/04 的成功回复要求容量至少为 `5 + 2 × (4 + 记录长度)`。心率记录为 6 B，24 B 时必须拒绝错误成功回复，25 B 才能接受空批次。另拒绝记录数超过末号与游标之差的回复。修前反例返回 `Ok(None)`，修后返回 `Format`，检查点和等待状态保持，收到合法的 `Unsupported` 后可从原游标转为单条读取。合法空批次仍按已存条数判断完整或部分完成。

**通道边界。** [容量回归](../../devices/crates/moteframe-wearable-protocol/tests/channels.rs)核对控制帧总长 20 B，21 B 拒绝。原始数据和 OTA 分别以 20、21、100、243、244、512 B 输入上限，实际 GATT 值最多 244 B。原始数据每包 6 B 开销、每样本 5 B，超限不推进序号。OTA Data 扣除 5 B 后最多 239 B，另验偏移加长度溢出。251 B 为链路层上限。

### 离线复跑入口与计数

沿用第 10 节的根、D、F 和离线测试参数。下表共 560 次 Rust 测试通过，包含同一用例在不同配置和不同测试入口的重复运行，未累加整仓检查、模型和链接次数。

| 清单 | 追加参数 | 通过次数 |
|---|---|---:|
| 根 | `-p moteframe-core -p moteframe-i2c -p moteframe-ble --all-features` | 62 |
| D | `-p moteframe-wearable-protocol` 默认、另加 `--all-features` | 44、57 |
| D | `-p moteframe-ota --all-features`、`-p moteframe-gx112 --test temperature` 分开跑 | 13、4 |
| D | `-p fr802x-common --features i2c,spi-master --lib`、`-p fr8026d-chip --features qspi --test qspi`、`-p fr8026d-chip -p fr802x-common --all-features` 分开跑 | 31、3、122 |
| D | `-p ble-controller` 默认、另加 `--all-features` | 26、84 |
| D | `-p ble-controller -p ble-host-trouble --no-default-features --features ble-host-trouble/central`，再将 central 换为 dual-role | 46、50 |
| F | `--test gatt --features ble-gatt-event-driven`，再追加同一 feature 列表中的 `ble-gatt-dle` | 9、9 |

根目录 `make check build` 通过。D 的控制器及穿戴协议全功能主机和 ARM Clippy 通过。穿戴协议和 OTA（`moteframe-ota/sha256`）按 CI 的 release 配置交叉构建到 `thumbv8m.main-none-eabi` 与 `riscv32imac-unknown-none-elf`，FR8026D 芯片库全功能 ARM 构建通过。芯片清单仍有 lints 继承、部分配置未使用依赖的警告。寄存器模型从根目录执行 `uv --offline run --no-project --with unicorn==2.1.4 --with pyelftools==0.32 python -B devices/firmware/fr8026d-bringup/check_qspi.py`，依赖需已缓存。

### FR8029D 事件驱动 GATT XIP

[构建入口](../../devices/firmware/fr8029d-bringup/build-radio.sh)使用 release、`thumbv8m.main-none-eabi`、`ble-gatt-xip,ble-gatt-event-driven`。长包加 `ble-gatt-dle`，FreeRTOS 加 `ble-gatt-freertos` 和本地锁定的 V11.2.0 内核。从根目录执行 `sh devices/firmware/fr8029d-bringup/build-radio.sh --offline --features "$features"`。每次将目标目录下的 `thumbv8m.main-none-eabi/release/fr8029d-ble-adv` 复制为下表文件名，四份放在同一个独立目录，再执行 `python3 -B devices/firmware/fr8029d-bringup/tools/check_gatt_budget.py "$images"`。

| ELF | Flash 载荷 / 上限 B | .text B | .data + .bss + RAM 对齐 B | 静态 RAM / 上限 B | 栈预留合计 B | ELF SHA-256 |
|---|---:|---:|---|---:|---:|---|
| bare-short.elf | 68,024 / 69,632 | 67,139 | 548 + 52 + 4 | 604 / 4,096 | 22,272 | `38a8c7012e2d71e2fa6e83d5d89fe56ed1b9655f99275518eb9ed8d0c819b3b1` |
| bare-long.elf | 74,136 / 77,824 | 73,367 | 432 + 1,108 + 0 | 1,540 / 5,632 | 22,272 | `a28b6be660f3a04c6c3d48c65a71e0ec0f80b6d87feb2b50ebafe6ed0d95e736` |
| rtos-short.elf | 71,296 / 73,728 | 70,408 | 552 + 396 + 0 | 948 / 1,024 | 19,200 | `3905c916bccf348f53a46e071cccb0a19bb00225b0c4b5cee99871f6542051f2` |
| rtos-long.elf | 77,384 / 81,920 | 76,612 | 436 + 1,452 + 4 | 1,892 / 2,560 | 19,200 | `6859ed148f5011af5005c7df724bfb8593c7d88dc35a59c0fbcaa384a0fe4675` |

- 两次构建输出的四份 ELF 摘要分别一致。Flash 载荷含向量 320 B、代码与只读数据、异常索引 16 B、对齐及 .data 初值。XIP 从 `0x10002000` 开始，结束不得越过 `0x1003C000`。每版另留诊断区 256 B。裸机栈全为 MSP，FreeRTOS 预留 MSP 1,792 B、BLE 16,384 B、空闲任务 1,024 B。
- 用 Clang 生成测试对象，rust-lld 按固件的[链接脚本](../../devices/firmware/fr8029d-bringup/link.x)执行链接。4 个预算恰满样例通过，Flash 或静态 RAM 各多输入 1 B 的 8 例均按对应区域拒绝，另有 2 例任务栈预留少 4 B 被拒。固定运行时仅开启长包，裸机 Flash 增 6,112 B、静态 RAM 增 936 B，FreeRTOS 分别增 6,088 B 和 944 B。FreeRTOS 短包静态区仅余 76 B，不能据此推算栈余量。

**后续顺序。** P1 先按 T3 准备签名夹具。T4 验证实机收发资源耗尽后恢复、最坏负载栈水位，T6 在对应板型验证 NOR 及真实总线，产品和其他固件配置各自核对 ELF。

## 12. T2 边界与资源

2026-12-17 · `ff19a13` 加本轮工作区改动 · Rust 1.100.1 · 本地证据 `t2-p2-ff19a13-S9caZ8qF`。3 个 P2 均满足 L1 离线判据。沿用第 10 节整组口径，两轮 T2 共补齐 9 组，86 个框架组中 27 组有完整依据，41 组 P1、18 组 P2 仍有缺口。未增加实机通过项。

### L1-10 时钟、序号与代次

**修复历史同步超时。** [历史客户端](../../devices/crates/moteframe-wearable-protocol/src/history/client.rs)原先用饱和减法计算等待时间。时钟退回 0 后，若起点在 `u64::MAX` 前不足 5,000 ms，本次等待永远达不到阈值。修前批量与分片回归均未拿到重试帧。现在单调时钟倒退即判本次等待到期，批量沿原游标重试，分片只补缺口。未提交的数据不推进检查点。正常计时 4,999 ms 仍等待，5,000 ms 到期，最多重试两次，第三次到期标为部分完成。

| 入口 | 边界与结果 |
|---|---|
| [控制与认证](../../devices/crates/moteframe-wearable-protocol/tests/session.rs) | 时钟回绕令未完成的控制请求失效，断开复位后可重新发起。挑战 9,999 ms 有效，10,000 ms 或回绕后拒绝 |
| [刷新](../../crates/moteframe-ui/tests/pacing.rs)和[采集](../../devices/firmware/fr8029d-bringup/tests/capture-demo.rs) | 截止点恰好为最大值可执行。刷新回绕报错且保留待绘帧，下一拍可画。采集无法表示下一周期时停止，末批仍可确认，再次启动可采样 |
| [原始样本](../../devices/crates/moteframe-wearable-protocol/tests/channels.rs)和[采集缓冲](../../devices/firmware/fr8029d-bringup/src/capture_buffer.rs) | 16 位序号 65,535 处入队失败不前移，重发两样本后下一号为 1。32 位批次从最大值减一开始，跨零取 5 个样本，余下样本首号为 3 |
| [配置快照](../../crates/moteframe-storage/tests/snapshot.rs) | 64 位代次从最大值减一提交到最大值。同内容不重复写，新内容报 Exhausted，擦除和编程计数均不变，重开读回最后成功值 |
| [A/B 启动日志](../../devices/firmware/fr8029d-bringup/src/boot_journal.rs) | 32 位代次按环序比较，最大值后 0 生效。持旧记录写入报 Stale，介质逐字节不变。以新记录再提交到 1。半圈歧义和同代冲突均拒绝 |

### L1-12 固定种子回放

两组均使用 xorshift32，移位顺序为左 13、右 17、左 5。种子为 `0x00000001`、`0x8029D00D`、`0xDEADBEEF`、`0xFFFFFFFF`。每个种子从新实例开始，每步完成断言后才发回执。共 3,072 步，按独立序列计一次。

- [历史协议与存储回执](../../devices/crates/moteframe-wearable-protocol/src/history/client_tests.rs)每种子 256 步。混合坏校验、到期、保存失败、重连和重复批次，核对重试请求、已存记录、游标及完成状态。四个种子合计走到第三次超时 14 次。
- [定时采集与 BLE 命令](../../devices/firmware/fr8029d-bringup/tests/capture-demo.rs)每种子 512 步。用独立的样本序号区间核对环形缓冲，混合连续生产 1～40 个样本、重复读、覆盖、有效及重复 ACK、重复启动与错号 ACK。逐步核对队首数据、队深、生成量、覆盖量及漏采计数。
- 失败时测试输出保留用例、种子和从 1 开始的首错步数。按原种子运行至该步就是同一序列的最短失败前缀。单步 5 秒无回执报 Timeout，属于主机测试保护。用临时副本在采集第 7 步分别注入断言失败和 7 秒停顿，两次均定位到种子 1、前缀 7，缩到前 6 步均通过。故障注入未写进固件。

### L1-14 单开关增量

根目录执行 `python3 -B devices/firmware/fr8029d-bringup/tools/check_feature_cost.py "$images"`。指定尚不存在的输出目录、独立的绝对路径 `CARGO_TARGET_DIR` 和已缓存的 `FREERTOS_KERNEL_DIR`。工具复用第 11 节的构建入口，逐个保留 ELF，标准输出每行 JSON 包含请求开关、展开后的固件 feature、绝对值、增量和 SHA-256。每版用自己的 compact 载荷作为 OTA v1 目标。裸机与 FreeRTOS 各 11 份 ELF 与独立命令构建的同名文件逐字节一致。另将短包 ELF 错配为长包、另一运行时、M4、MIC1 和 OTA，5 例均被拒绝。

**读表方法。** 每格按 Flash 载荷 / .text / 静态 RAM / 栈预留列出相对左侧父配置的变化，单位 B。short 为第 11 节各自短包基线。每次只增加一个显式开关，计入其依赖和链接布局的变化。不同父配置的增量不能直接相加。

| 父配置 → 子配置 | 新增开关 | 裸机 Δ B | FreeRTOS Δ B |
|---|---|---:|---:|
| short → long | `ble-gatt-dle` | +6112 / +6228 / +936 / 0 | +6088 / +6204 / +944 / 0 |
| short → one | `ble-gatt-1m-only` | -980 / -980 / 0 / 0 | -980 / -980 / 0 / 0 |
| short → compact | `ble-gatt-xip-compact` | -2944 / -2944 / 0 / 0 | -3192 / -3192 / 0 / 0 |
| compact → touch | `touchkey-feedback` | +1232 / +1232 / 0 / 0 | +1248 / +1248 / 0 / 0 |
| touch → m4 | `m4-peripherals` | +2352 / +2352 / 0 / 0 | +2352 / +2352 / 0 / 0 |
| compact → mic | `mic1-acquisition` | +1788 / +1784 / +100 / 0 | +2004 / +2000 / +108 / 0 |
| mic → config | `mic1-config-layout-v1` | +3820 / +3812 / +8 / 0 | +3820 / +3812 / +8 / 0 |
| compact → i2c | `i2c0-probe` | +1808 / +1808 / 0 / 0 | +1816 / +1816 / 0 / 0 |
| compact → ota | `ble-gatt-ota` | +4944 / +4936 / +8 / 0 | +4960 / +4952 / +8 / +3072 |
| ota → otalong | `ble-gatt-dle` | +5940 / +6056 / +936 / 0 | +7220 / +7336 / +944 / 0 |

- [GATT 缓冲断言](../../devices/firmware/fr8029d-bringup/tests/gatt.rs)验证本表短包和长包的 Host 池分别为 4 × 27 B、4 × 251 B，载荷容量多 896 B。链路数据上限从 27 B 变为 251 B，各自再加 1 B 被拒，控制包上限仍为 27 B。池容量已含在镜像的资源统计中。M4 模拟采集与 MIC1 分别使用 32 × 2 B 样本环，每批最多 5 个样本，M4 由前台实例持有，[MIC1](../../devices/firmware/fr8029d-bringup/src/mic_session.rs)由前台轮询填入静态 CAPTURE。静态 RAM 增量为 0 不代表运行时无需缓冲。
- 22 份 ELF 均在各自链接预算内。Flash 最紧的是裸机 m4，68,664 / 69,632 B，余 968 B。静态 RAM 最紧的是 FreeRTOS ota，956 / 1,024 B，余 68 B。该版 BLE 栈从 16,384 增到 19,456 B，总栈预留 22,272 B。未测运行水位、时序或功耗。此表不涵盖签名、双角色或产品组合。

### 本轮复核

根目录 `make check build` 通过，含启用功能后的 pacing 5 项、snapshot 7 项。以下沿用第 10 节的 D、F 清单和离线参数。共 243 次通过，含配置间重复，不重复计入第 11 节或整仓检查。

| 清单 | 参数 | 通过次数 |
|---|---|---:|
| D | `-p moteframe-wearable-protocol` 默认、另加 `--all-features` | 49、62 |
| F | `--features boot-supervisor --lib --test capture-demo --test mic-session` | 19 + 9 + 2 |
| F | `--features wearable-product-ota --test ota`、`--features wearable-guest-probe,ble-gatt-event-driven --test gatt` | 9、10 |
| F | `--features ota-ab,qspi-config,ble-gatt-event-driven --lib --test gatt --test ota_ab` | 19 + 13 + 9 |
| F | `--features ota-ab,ble-gatt-event-driven,ble-gatt-dle --test gatt --test ota_ab` | 13 + 9 |
| F | `--features ble-gatt-event-driven --test gatt`，再追加 `ble-gatt-dle` | 10、10 |

两次 ota_ab 各跳过相同的 2 项 ARM 槽位及角色镜像夹具测试，未计入通过，已在 [T3](#13-t3-签名与回退) 显式补跑。穿戴协议与 OTA 的 ARM、RISC-V 交叉构建通过。控制器和穿戴协议主机及 ARM、采集与长包 GATT 主机 Clippy 通过。第 11 节的 4 份基础 ELF、4 个恰满和 10 个预期链接拒绝均复核通过。

## 13. T3 签名与回退

2026-12-17 · `ff19a13` 工作树（含 T1、T2）· 记录 `t3-offline-ff19a13-wO6RczPU`。Rust 1.100.1，`thumbv8m.main-none-eabi` release，FreeRTOS V11.2.0（`0adc196d`）。链接启动管理器、20 份基础及预置摘要应用、16 份签名应用。主机在 1 MiB NOR 模型运行接收器、启动日志和选槽策略，未在 ARM 上执行镜像。第 4.2 节的板测状态保持不变。

### 四项夹具复跑

[ota_ab.rs](../../devices/firmware/fr8029d-bringup/tests/ota_ab.rs) 的 4 个忽略项已显式执行。旧版 4 项均通过，但两组反例也通过。修正用例和构建流程后，正确夹具 4/4 通过，反例均能拦住。以下按用例名计数，重复配置不累加。

| 用例 | 复核结果与边界 |
|---|---|
| `built_images_upgrade_in_both_directions` | 旧测试把翻转末位后的目标包重新当作可信输入。现检查源镜像内的长度、CRC-32、SHA-256 共 40 B 与对侧基础包一致。裸机及 FreeRTOS 各测短包、长包、仅从机、主从四种源配置，A↔B 各测确认和回退，共 32 条。接收回放使用 15 B 数据块，不代表长包空口传输 |
| `built_role_images_update_and_roll_back_in_each_slot` | 8 份角色载荷，32 条选槽回放。模型为各目标注入对应摘要，验证启动状态机。源固件实际预置的是对侧基础包摘要，此项不能证明它能直接接收另一角色包 |
| `release_packager_matches_device_layout_for_all_roles_and_slots` | 对两套角色夹具分别核对 8 份序号 2 的 72 B 发布正文。另核对全部 16 份签名 ELF 的角色、槽、运行时、类别、序号和载荷。更改发布序号重新打包均被拒绝 |
| `signed_role_images_resume_and_roll_back_in_each_slot` | 旧用例用两份序号 2 的包、手填当前序号 1 并在主机另签，连无签名夹具也能过。[新用例](../../devices/firmware/fr8029d-bringup/tests/common/signed_images.rs)核对源与目标内嵌公钥及配套签名。序号 1→2 的同角色 16 条、跨角色 16 条全部通过。替换签名、源镜像冒用序号 2 或换成无签名源均被拒绝 |

### 故障与恢复

| 编号 | 离线断言与实机缺口 |
|---|---|
| `L3-16、17、18、27` | 试启动前先持久化尝试记录。确认时日志再前进一代，重读选择新槽并拒绝序号 1。未确认时重读选择旧槽，仍可重新授权序号 2。核对所选槽摘要、原槽、FlashEnv、配置 A/B 及其他保留区。发布序号取自匹配镜像的签名清单，日志代次单独核对。实机覆盖范围见下文 |
| `L3-19、20` | 8 组同角色夹具各测错签、同序号、类别不符、运行时不符，32 次均在首次擦写前拒绝。写到 4,500 B 后断连，未重授权、改动签名或偏移 4,097 B 均不能续传。重放原凭据后从 4,096 B 恢复。[主从入口](../../devices/firmware/fr8029d-bringup/tests/dual_runner.rs)与仅从机入口另做主机回归。Mac 离线自测通过，另用临时 Swift 夹具验证 16 个 136 B 包的签名、05/06 各 8 片重组及末位损坏拒绝，未测 ATT 响应 |
| `L3-22、25` | `reset_discards_offset_then_full_slot_resumes_and_finishes_once` 双向使用 221,184 B 合成向量镜像。4,500 B 后重建接收器，旧偏移被拒且擦写计数不变。从零重传后模拟断连，拒绝超前检查点，从 65,536 B 续传。重复 FINISH 不增加擦写或日志代次，逐字节核对满槽及确认后选槽 |
| `L3-26` | 两个方向均拒绝错槽向量与超限 1 B，零擦写。提前结束或载荷错 1 bit 时不发布试启动，原确认槽仍被选中。满槽和错误包均为共享接收器模型，未分运行时上板 |
| `L3-30` | 离线阶段只获得 ELF 静态预留。仅从机签名 A→B 的分段计时和栈水位见下文 |

### 资源和复跑

下表为启用签名长包前的链接基线。签名配置按两个槽、两个序号取范围，单位 B。Flash 为槽内载荷，静态 RAM 为 `__ebss - __sdata`，不含诊断区和各栈。启动管理器单独链接，Flash 10,208 B、静态 RAM 1,024 B、MSP 4,096 B。

| 配置 | Flash | 静态 RAM | MSP 预留 | BLE 任务栈预留 | 空闲栈预留 |
|---|---:|---:|---:|---:|---:|
| 裸机仅从机 | 116,420–116,428 | 2,048 | 38,656 | — | — |
| 裸机主从 | 149,700–149,708 | 2,052 | 46,848 | — | — |
| FreeRTOS 仅从机 | 119,460–119,476 | 2,392 | 1,792 | 37,888 | 1,024 |
| FreeRTOS 主从 | 152,740–152,804 | 2,396 | 1,792 | 46,080 | 1,024 |

按[工作流](../../.github/workflows/check.yml)的 `Verify BLE OTA into both layout-v2 slots` 和 `Link signed FR8029D Peripheral and dual-role images in both slots` 分别准备两个目录。后者使用一次性 P-256 测试密钥，源文件名加 `-old`，目录包含公钥、槽载荷、清单及其 DER 签名。私钥不归档。两目录存在同名文件，不能混用。从 `devices/firmware/fr8029d-bringup` 运行，`images` 和 `lab` 为上述步骤各自生成的绝对路径。

```sh
FR29_AB_TEST_IMAGES="$images" cargo test --locked --offline --features ota-ab --test ota_ab -- --include-ignored
FR29_AB_TEST_IMAGES="$lab" cargo test --locked --offline --features ota-release-auth --test ota_ab -- --ignored release_packager_matches signed_role_images
cargo test --locked --offline --features boot-supervisor --lib
```

### 仅从机签名实机

2026-12-17 · `t3-board-ff19a13-yuNhuXeD` · [镜像、断点、分段计时与全片核对](../../devices/firmware/fr8029d-bringup/README.md#t3-签名升级实测)。同一台 Mac 和 J-Link，两版各上传一次 A→B。两条结果分支共用当轮 FINISH 产生的待试记录。

- **L3-17、18。** 第 4 代确认 B，签名清单和对应 ELF 发布序号为 2。独立系统复位后 VTOR 仍指向 B，启动日志不变。只重放原待试日志，在 B 入口阻止确认，看门狗自行退回 A，最新为第 3 代已尝试。FlashEnv 和配置 A/B 均未变。每版测完恢复 SDK，写保护和 1 MiB 回读通过。
- **L3-20。** 传至 4,500 B 断开，复核原凭据后自 4,096 B 续传。未在板上绕过复核尝试写入，拒绝证据仍限离线。
- **L3-30。** 裸机 / FreeRTOS 单次验签约 1,092 / 1,411 ms，首次确认约 40.12 / 40.73 ms。上传至 FINISH 后，裸机 MSP / FreeRTOS BLE 任务栈分别剩 11,124 / 10,312 B。首次确认后分别剩 16,604 / 15,828 B。验签用相同包独立计时。裸机上传后曾因临时探针回读长度未对齐触发 HardFault，选槽前已重新核对整片。

待补 L3-19 和 L3-20 的拒绝路径、同角色反向、主从版、L3-27 跨角色、L3-16 预置摘要版裸机连续 A→B 及反向故障。系统复位不计为真实断电。

### 仅从机签名长包

2026-12-17 · `t3-signed-dle-ff19a13-X7CslVi7` · [镜像摘要、栈水位及恢复](../../devices/firmware/fr8029d-bringup/README.md#t3-签名长包实测)。上节数据保留为旧版短包基线。

- **L3-17、18、20。** 裸机和 FreeRTOS 签名 A→B 各一次，实测双向 2M、251 B 链路层接收和 239 B DATA。4,541 B 后断开，重连复核后从 4,096 B 续传。确认后独立复位仍在 B，重放待试日志并阻止确认后由看门狗回到 A。保留区一致。两次均恢复 SDK、核对写保护和全片。
- **L3-30。** 含一次续传的上传分别为 85.666 / 88.990 s，FINISH 4.683 / 4.731 s。裸机 MSP / FreeRTOS BLE 任务栈至 FINISH 剩 8,116 / 7,304 B，首次确认后剩 13,816 / 13,040 B。长包版未单测验签耗时。
- **离线。** [Host 回放](../../devices/firmware/fr8029d-bringup/src/gatt_runner/maintenance/tests/link.rs)用两次连接将 ATT MTU 从 247 改为 23，核对分片重组、单次交付和 Write Response。[签名接收器](../../devices/firmware/fr8029d-bringup/tests/ota_ab.rs)覆盖 15→15、15→239、239→15、239→239 续传及损坏载荷拒绝。[PHY 回放](../../devices/firmware/fr8029d-bringup/tests/connection.rs)覆盖降速和恢复。仅支持 1M 或小 MTU 的对端、传输途中 PHY 回退仍待实测。
