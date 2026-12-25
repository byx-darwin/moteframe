# FR8029DP 启动、PSRAM 与 BLE 探针

**可选服务离线验收**（`100ac12` 加本次工作区改动）　裸机和 FreeRTOS 的 release 镜像均通过全关、单开和全开预算。全开服务的参考 A/B 应用与独立产品夹具通过 32 组签名升级回放，覆盖双槽、两种运行时和两种角色。[构建配置、资源增量与 ELF SHA-256](../../crates/moteframe-services/README.md)。本次未上板，实际栈水位和时序待测。

裸机和 FreeRTOS 共用启动入口。独立角色探针装载至片内 SRAM，双角色的离线验收 ELF 采用 Flash 映射布局。固件运行 100 ms 周期心跳，调试器通过 ELF 符号观察进度和栈水位。FR8029D/FR8029DP QFN68 RD V1.2 的参考最小系统使用 24 MHz 晶体、PB6/SWCLK 和 PB7/SWDIO。实际产品板接线以自己的原理图为准。

仅构建心跳或 PSRAM 时，链接范围采用《FR802x_FR803x 参考手册》V1.5 §2.3 给出的 SRAM0 区域，沿用系列 SRAM 探针的上部 24 KiB 布局。

| 片内 SRAM 范围 | 用途 |
| --- | --- |
| `0x20002000–0x20004fff` | 512 B 对齐的向量表、代码、常量与初始化数据的载入副本 |
| `0x20005000–0x200077ff` | 运行期静态数据，FreeRTOS 含两个静态任务栈 |
| `0x20007800–0x20007fff` | 2 KiB 主栈和异常栈 |

探针需要特权 Thread mode 从 `Reset_Handler` 进入，调试器按 ELF 的物理加载地址写入各个载入段。启动代码接管向量、确认 Cortex-M33 和 24 MHz 不分频时钟并检查数据初始化。心跳用 SysTick，板级活动从 SWD 观察。

## 构建与观测

在本目录运行。FreeRTOS 版使用同一上游 V11.2.0 固定版本，`FREERTOS_KERNEL_DIR` 指向该 Git 检出目录。

```sh
cargo test --locked --offline --lib --all-features
cargo build --locked --offline --release --target thumbv8m.main-none-eabi --bin fr8029dp-heartbeat
cargo build --locked --offline --release --target thumbv8m.main-none-eabi --bin fr8029dp-heartbeat --features freertos
```

裸机加 PSRAM 时用 `--features psram`。FreeRTOS 加 PSRAM 时用 `--features freertos,psram`。

| ELF 符号 | 含义 |
| --- | --- |
| `fr29dp_phase` | 1 是裸机心跳，2 是即将启动调度器，3 是 FreeRTOS 任务已启动。0x100 是 CPU 不匹配，0x101 是时钟不匹配，0x102 是 SRAM 初始化失败，0x103 是 Rust panic，0x104 至 0x106 是 FreeRTOS 运行失败。 |
| `fr29dp_heartbeat` | 外层心跳每 100 ms 增加一次，长时间 BLE 服务未返回时会暂停。 |
| `fr29dp_msp_free_bytes` | 上次心跳采集的主栈余量，单位字节。 |
| `fr29dp_task_free_bytes`、`fr29dp_idle_free_bytes` | 上次外层心跳采集的 FreeRTOS BLE 和 Idle 任务栈余量，单位字节。 |


## 可选 BLE 1M 被动扫描

裸机用 `--features ble-scan`，FreeRTOS 用 `--features freertos,ble-scan`。可追加 `psram`。四种带扫描的镜像含 18 KiB 装载区（`0x20002000–0x200067ff`）及 4 KiB 数据区（`0x20006800–0x200077ff`），MSP 仍为 2 KiB。从机和主机 OTA 的 Flash 分区与此 SRAM 入口无关。

首次使用前，核对实物是 FR8029DP，24 MHz 和 APB0 时钟、模拟供电及板级时序符合对应参考设计，并停止原固件的射频调度。通过 SWD 写入本机原始版本 2 RF 工厂记录（160 B）至 `fr29dp_scan_trim`，写入这块板的时序字至 `fr29dp_scan_timing`。时序字无默认值。最后将 `0x4e414353` 写入 `fr29dp_scan_command`。探针在片内 SRAM 校验输入、芯片基带版本和 PA，复用系列的校准及 1M 被动扫描，不经 QSPI0 取校准数据。运行 8 个窗口，每个窗口 12.5 ms，间隔 25 ms。该诊断期间由心跳前台独占射频。

| 观测项 | 含义 |
| --- | --- |
| `fr29dp_scan_status` | 0 等命令，1 运行中，6 完成扫描批次。3 时钟锁存失败，4 超时，5 窗口未完成，12 FT CRC 错，13 FT 校准不兼容，14 时钟配置不符，15 调度器故障，16 基带复位失败，17 不支持的 PA 或无效 RX 描述符，18 板级时序缺失或错过提交，19 基带版本不匹配。 |
| `fr29dp_scan_observations` | 7 个 32 位字，依次为提交窗口数、完成窗口数、有效广播数、Mac 测试服务匹配数、丢弃数、调度故障值、复位故障码。调度异常时尝试复位。第 7 字非零时，需复位设备后才能重新执行探针。 |
| `fr29dp_scan_peer` | 3 个 32 位字。第 0 字为结果，0 表示没有可连接候选，1 表示唯一候选，2 表示本轮看到不同地址或地址类型。第 1、2 字仅在结果为 1 时有值，格式与下节建链请求的第 0、1 字一致。 |

Mac 测试端可运行现有 [BLE 测试外设](../../scripts/ble_peripheral.swift)，用相同服务 UUID 广播。观察到窗口全部完成且匹配数递增才证明探针收到测试广播。空口三个广播信道的覆盖仍待实机验收。主动建链的离线验收见下节。

等待本次命令执行完且 `fr29dp_scan_status=6`，再读回 `fr29dp_scan_peer`。候选取自携带测试服务 UUID 的可连接 `ADV_IND`。同一地址及类型重复广播只算一个候选。非连接广播或旁听到的扫描响应仍可增加匹配计数。新一轮开始会清空上轮地址，扫描失败或存在多个候选时两个地址字均为零。

| 扫描构建 | SRAM 装载内容 | 静态 RAM | FreeRTOS 心跳任务栈预留 | ARM 模型最低栈余量 |
| --- | ---: | ---: | ---: | ---: |
| 裸机 | 9,812 B | 212 B | — | 984 B（MSP） |
| 裸机加 PSRAM | 13,832 B | 228 B | — | 928 B（MSP） |
| FreeRTOS | 13,024 B | 3,596 B | 2,048 B | 992 B |
| FreeRTOS 加 PSRAM | 16,952 B | 3,612 B | 2,048 B | 936 B |

4 份带扫描的实际 Cortex-M33 ELF 共通过 40 个指令与寄存器模型场景，覆盖匹配广播、坏包、校准和时钟拒绝、PA/基带版本不符、RX 描述符异常、超时及复位失败。两份叠加 PSRAM 的镜像另通过 14 个 PSRAM 模型场景。FreeRTOS 模型执行实际心跳任务，调度和水位查询由夹具接管。运行编号为 `fr29dp-scan-tFTGL3zv`，四份 ELF 的 SHA-256 与构建信息随该离线记录保留。

地址读回复测 `fr29dp-scan-peer-c6sd_u7y`。四份扫描镜像共通过 84 组，覆盖公共与随机地址、重复广播、多个设备、地址类型冲突、坏包，以及第二轮无匹配或失败时清空旧结果。对照同一工作树，裸机扫描镜像的 SRAM 装载内容增加 168 B，静态 RAM 增加 12 B。

## 可选 BLE 1M 主动建链

裸机选择 `--features ble-central`，FreeRTOS 选择 `--features freertos,ble-central`。可以追加 `psram`。此功能也包含被动扫描，和 FR8029D SRAM 探针共用 CSA1 建链、首个 ATT 交换及断开流程。

主动建链镜像的载入区为 `0x20002000–0x20008fff`，数据区为 `0x20009000–0x2000a7ff`，MSP 为 `0x2000a800–0x2000b3ff`。按照《FR802x_FR803x 参考手册》V1.5 §2.3 和 §3.4.17，装载前由调试器保持 `SOCCLKEN` 其他位并使能 SRAM1（`0xe005300c` bit 3），再按 ELF 物理装载地址写入。复位入口在切换栈和初始化数据之前再次使能并回读该位。

和被动扫描一样，提供本机工厂 RF 记录与板级时序。然后按下列顺序配置 `fr29dp_central_request` 的五个 32 位字。请求取走后会清空，下一轮须重新提供数据。

| 字序 | 内容 |
| --- | --- |
| 0 | 对端地址的前四个空口字节，小端装入。 |
| 1 | 低两字节是对端地址剩余两字节。第 2 字节是地址类型（0 公共地址，1 随机地址），第 3 字节填 0。 |
| 2 | 本次连接的数据访问地址，通过 LE 1M 地址规则校验。 |
| 3 | 本次连接的 24 位 CRC 初值。 |
| 4 | 板级核对的 LE 1M RX 时间戳校正量，单位 µs，非零。 |

最后将 `0x4d315854` 写入 `fr29dp_scan_command`。运行中可把 `0x504f5453` 写入 `fr29dp_central_cancel`。探针匹配指定对端后发起连接，等待首个有效数据包，以本地 ATT MTU 23 发请求，再等断开帧获确认。该路径在调试诊断期间独占射频。正常和异常路径都会尝试清理基带。复位失败后保留故障标记，设备复位前拒绝再次启动扫描或建链。

`fr29dp_central_status=6` 表示完成；21 表示对端参数错误，22 表示连接参数或时间戳校正量错误，23–26 对应发起和首帧失败，27 表示取消，28 表示 MTU 交换失败，29 表示断开确认超时，30 表示对端主动断开，31 表示 TX 描述符不合法。`fr29dp_central_observations` 的下标 22–26 分别记录 TX 提交数、ACK 数、对端 ATT MTU、主动断开确认和对端断开原因。下标 11 记录清理时的复位错误。

| 主动建链构建 | SRAM 装载内容 | 静态 RAM | FreeRTOS 心跳任务栈预留 | ARM 模型最低栈余量 |
| --- | ---: | ---: | ---: | ---: |
| 裸机 | 19,245 B | 348 B | — | 1,232 B（MSP） |
| 裸机加 PSRAM | 24,205 B | 364 B | — | 1,076 B（MSP） |
| FreeRTOS | 22,352 B | 4,756 B | 3,072 B | 1,240 B |
| FreeRTOS 加 PSRAM | 27,372 B | 4,772 B | 3,072 B | 1,084 B |

四份实际 ARM 镜像各通过 25 个指令与寄存器模型场景，覆盖正常建链、MTU 响应与 ACK 分先后、错误响应、取消、无回包、TX 描述符异常、对端断开及非法参数的零射频写入。FreeRTOS 模型执行实际心跳任务，调度和栈水位查询由夹具替代。运行编号为 `fr29dp-link-poll.vqT4uzPf`。

连接后的驱动按一次提交或一次完成推进，只有收到匹配的基带事件才归还 TX 令牌。重复包可维持链路监督，载荷只交付一次。板级 SRAM 探针继续用该接口验证 MTU 和断开。下节的 GATT Client 复用该链路接口，把连接后的真实基带事件交给 `ble-controller`。[共享链路收发](../../chips/freqchip/fr802x/common/src/radio/hardware/central_probe/link.rs) · [共享 GATT Client](../../crates/ble-host-trouble/src/central_probe.rs)

## 可选 BLE 1M GATT Client 验收

从本目录构建 `ble-gatt-client`。它使用独立的 `gatt` 优化配置和 SRAM 布局。选择 `freertos,ble-gatt-client` 即为 FreeRTOS 版。两版都可以追加 `psram`。

```sh
cargo build --locked --offline --profile gatt --target thumbv8m.main-none-eabi \
  --bin fr8029dp-heartbeat --features ble-gatt-client
```

代码和初始化数据预留裸机 72 KiB、FreeRTOS 74 KiB，从 `0x20002000` 开始。末端为 `0x20018000`。裸机的静态数据区及 MSP 分别预留 4 KiB、12 KiB。FreeRTOS 的静态数据区及 MSP 分别预留 12 KiB、2 KiB，10 KiB BLE 验收任务栈计入静态数据区。GATT Client SRAM 镜像与 FR8029D 共用[精简的 C 和 Arm EABI 内存例程](../../runtimes/cortex-m/compact_memory.s)。

复位入口按参考手册 V1.5 §2.3、§3.4.17 使能 SRAM1 和 SRAM2，并回读确认。SDK v0.3.6 头文件的时钟位域顺序与该手册有差异。首块 DP 板须由调试器在装载前独立确认两块 SRAM 的时钟和地址读写，用 `0x20008000`、`0x20010000` 的独立测试字核对两块区域。模型使用手册位图。

使用主动建链一节的五字请求、工厂 RF 记录和板级时间戳校正，最后把 `0x31435447` 写入 `fr29dp_scan_command`。探针只连接指定对端。测试外设可用 [Mac BLE 外设](../../scripts/ble_peripheral.swift)。控制器通过 HCI 把连接、ACL 和发送确认交给 TrouBLE，依次发现测试服务及特征、读取并逐字节核对 8 B 的 `FR29READ`、写 CCCD 订阅、验证 20 B 带响应写入回显和再一次写入触发的 20＋7 B 两条连续通知。最后等待断开完成。同一启动中下轮命令须重新提供五字请求和新种子。

同一次启动内，每次进入 GATT 回显都取下一个 8 位序号，20 B 写入值和 `A1` 请求使用同一个序号。序号从 1 开始，按 256 回绕，来自上一轮的回显会在当前字节比对时触发 GATT 错误。主从版的验收回显跨角色切换使用同一计数器。

同一个 SRAM GATT Client 镜像也支持 `SCAN`。发现唯一候选后，把 `fr29dp_scan_peer` 的第 1、2 字原样复制到 `fr29dp_central_request` 的第 0、1 字，再填本轮访问地址、CRC 初值和接收校正量，从 `GTC1` 启动连接。随机地址更新后重新扫描取值。四份 GATT Client 镜像均在 Cortex-M33 模型中完成公共、随机两类地址的「扫描 → 复制 → 建链 → 订阅 → 回显 → 断开」联测。模型故意让建链事件结束晚于首个数据窗口时，探针报告 33。实际空口建链时机由板测确认。

`fr29dp_gatt_phase` 的 1、2、3、4 分别表示开始连接、GATT 交换、回显完成并等待断开、本地主动断开获确认。`fr29dp_central_status=6` 表示整轮通过。32 为 Host 或 HCI 错误，33 为连接失败，34 为服务发现、写入或通知失败，35 为断开超时，36 为 DWT 不可用或停止，37 为事件容量错误，38 为当前后端不支持的操作，39 为连接未按本地确认的路径终止。其他射频错误沿用主动建链一节。取消用原 `STOP` 指令。

| GATT Client 早期基线 | SRAM 装载内容 | 静态 RAM | BLE 任务栈预留 | ARM 模型最低栈余量 |
| --- | ---: | ---: | ---: | ---: |
| 裸机 | 67,235 B | 564 B | — | 3,880 B（MSP） |
| 裸机加 PSRAM | 70,435 B | 580 B | — | 3,816 B（MSP） |
| FreeRTOS | 70,484 B | 11,632 B | 9,728 B | 1,328 B |
| FreeRTOS 加 PSRAM | 73,624 B | 11,648 B | 9,728 B | 1,264 B |

四份实际 Cortex-M33 ELF 各通过 16 个指令和寄存器模型场景。覆盖不同特征句柄、同一次启动重新建链、MTU 响应先于链路 ACK、服务缺失、回显错误、通知超时、断开 ACK 丢失、取消、非法配置、DWT 回绕和卡停。FreeRTOS 以 6 KiB 试跑时在建链阶段覆盖栈边界，增加到 9.5 KiB 后最重配置保留 1,264 B 模型余量。初测编号为 `fr29dp-gatt-model.hYhPCVeK`，本表对应加入从机代码后的复测 `fr29dp-peripheral-model.kR5qS2kS`。实机水位待测。

后续复测 `fr29dp-fresh-echo-8v5l6fok`。独立主机的裸机和 FreeRTOS，各自启用或关闭 PSRAM，四份 Cortex-M33 镜像都在一次启动中完成 10/10 次重新建链、重新发现和订阅。模型每轮更换特征句柄，核对不同的 20 B 载荷及 20＋7 B 通知。第二次连接注入上一轮的 20 B 回显，四份镜像均报告 34，第三次连接用新序号重新通过。主从版四份镜像均验证主机→从机→主机后，两次主机回显的序号分别为 1 和 2。以同一工作树对照，独立主机裸机版的 SRAM 装载内容增加 28 B，静态 RAM 增加 4 B，模型栈余量为 3,880 B。实际 Mac 空口和连续重连仍需板测。

完整设备矩阵复测 `fr29dp-device-workflow.iPk34t9B` 重现了三种 GATT Client 加 PSRAM 的 SRAM 链接超限。改用共用的精简内存例程，并在 GATT 驱动内部直接构造射频状态后，最重的 FreeRTOS、PSRAM 与 BLE 计时组合从 78,656 B 降为 74,284 B，符合原 74 KiB 装载区。FreeRTOS GATT Client 任务栈增加 512 B 至 10 KiB，最重组合的静态 RAM 为 12,216 B，计入对齐后在原数据区剩余 68 B。5 份镜像各通过 18 项 GATT 指令模型，最低余量为裸机 2,824 B、FreeRTOS 760 B。另通过 21 项 PSRAM 容量、留存及故障回归和 2,250 项精简内存例程对照。高速空口时序和实际栈水位待板测。

设备 CI 为最重的 GATT Client 构建运行 [任务栈回归](tools/check_gatt_client_stack.py)。模型执行 ELF 中的启动和 GATT 任务，模拟 FreeRTOS 首次调度与 ATT 对端。服务发现、读取 `FR29READ`、订阅、20 B 回显、连续 20＋7 B 通知及主动断开全部完成后，取实时 PSP 和填充值水位估算中较小的余量，门槛为 512 B。用 CI 相同版本的 `pyelftools==0.32` 和 `unicorn==2.1.4` 可复跑。

```sh
cargo build --locked --offline --profile gatt --target thumbv8m.main-none-eabi \
  --bin fr8029dp-heartbeat --features freertos,psram,ble-gatt-client,ble-service-timing
python3 tools/check_gatt_client_stack.py target/thumbv8m.main-none-eabi/gatt/fr8029dp-heartbeat
```

复测记录 `fr29dp-ci-stack-check.HubR47AA` 用同一个检查入口核对两个已链接的 ELF。当时 10 KiB 任务栈的两种估算均为 760 B。原先 9.5 KiB 的对照镜像完成 GATT 交换后测得 248 B，脚本按门槛返回失败。最终产品镜像的 FreeRTOS 调度、空口时序和栈水位仍需在板上采集。

2026-12-16 在 `0fe1dc6` 加逐轮读取校验的工作树上，按上述命令复跑，10 KiB 任务栈的填充值和实时 PSP 估算余量均为 752 B，通过 512 B 门槛。ELF SHA-256 为 `2d1a000b3b6acedf5db6cc44bb621d4b45abbaa84c15cf5c4d542c53762066a3`。此结果仅来自 FR8029DP 离线模型。

### Mac 主机重连验收

从仓库根运行。让板端在同一次启动里连续执行十轮 `GTC1`，每轮等到主动断开确认再提供下轮建链参数。

```sh
swift devices/scripts/ble_peripheral.swift --timeout 180 --rounds 10 > mac-central.log
```

Mac 对同一个 Central 逐轮核对偏移为 0 的 8 B 读取响应、新订阅、20 B 写入及回显、`A1` 写入及 20＋7 B 通知提交、取消订阅事件。各轮从当前序号继续递增，允许 255 回绕到 0。对端可接收的通知值不足 20 B 时提前拒绝。Mac 完成十轮后输出 `central_rounds=10/10 result=passed`，未完成或序号错误时返回失败。板端还须逐轮读到 `fr29dp_central_status=6`、`fr29dp_gatt_phase=4`，确认收到了完整回显和本地主动断开确认。首次联调同时核对 macOS 在本地主动断开后的取消订阅事件。

离线记录 `fr29dp-central-mac-rounds.upKrF4y6` 从四份当前 Cortex-M33 镜像提取十轮实际 ATT 写入，并通过同一 Swift 队列和逐轮判定回放。四组均通过。每组的旧序号、最后一段未提交和最后一轮缺少取消订阅事件均未通过。另在四份板端模型中丢弃主动断开确认，结果均为状态 35、阶段 3。Mac CoreBluetooth 和射频实测待产品板验收。

这是独占前台的 SRAM 验收入口。搜索指定广播和建链使用有界同步步骤，连接态每次只推进一个基带事件。可取消扫描和主从切换由双角色入口验证。产品维护入口、事件唤醒、OTA 和空口行为待验收。[DP HCI 适配](src/ble_scan/central/gatt.rs) · [共享 GATT Client](../../crates/ble-host-trouble/src/central_probe.rs)

### Mac 长通知断线验收

使用 `ble-gatt-client` SRAM 镜像和同一台运行 [Mac BLE 外设](../../scripts/ble_peripheral.swift) 的电脑。Mac 只传 `--timeout 180`，接受 `A2` 首段测试。两条命令各消耗一份五字建链请求。进入第二轮前，等待第一轮断开和基带清理完成，再提供新种子。

| 顺序 | 写入 `fr29dp_scan_command` | 板端校验 |
| --- | --- | --- |
| 1 | `0x32435447`（`GTC2`） | 发现、核对 `FR29READ` 并订阅后发送 `A2` 和一字节序号，校验返回的 20 B 首段，主动断开并等链路确认。 |
| 2 | `0x31435447`（`GTC1`） | 重连并重新发现、核对 `FR29READ`、订阅，用新序号做 20 B 回显，再发送 `A1` 校验新的 20＋7 B 通知。 |

两轮均须读到 `fr29dp_central_status=6` 和 `fr29dp_gatt_phase=4`。第一轮的成功表示首段与主动断开确认通过。两次成功合起来才确认断线前的残片没有参与新一轮校验。第一轮首段缺失或字节错误报告 34，断开帧未获确认报告 35。

离线记录 `fr29dp-partial-notify-8t3m9e6a`。裸机和 FreeRTOS 分别启用、关闭 PSRAM，共 4 份 Cortex-M33 镜像。首段断开后使用同一特征句柄重新订阅，新序号的 20＋7 B 数据均通过。每份镜像还注入首段缺失、首段错误和断开确认丢失。连同原有场景，独立主机跑完 88 组，主从版跑完 28 组。

| SRAM 主机镜像 | 装载内容变化 | 静态 RAM | 最低模型栈余量 |
| --- | ---: | ---: | ---: |
| 裸机 | +68 B | 568 B | 3,848 B |
| 裸机加 PSRAM | +8 B | 584 B | 3,792 B |
| FreeRTOS | −12 B | 11,632 B | 1,296 B |
| FreeRTOS 加 PSRAM | +16 B | 11,648 B | 1,248 B |

镜像比较基线为上一节的回显序号修复。共享 Host 回归用同一个交换入口验证两轮采用不同句柄的情况。Mac 外设的队列和分片离线测试已通过，真实断开、重新订阅和空口通知由实机运行确认。

## 可连接从机 GATT 验收

从本目录选择 `ble-gatt-peripheral`。追加 `freertos` 生成 FreeRTOS 版，两个运行时都可以追加 `psram`。从机沿用 GATT Client 一节的 SRAM 布局和板级预检。

```sh
cargo build --locked --offline --profile gatt --target thumbv8m.main-none-eabi \
  --bin fr8029dp-heartbeat --features ble-gatt-peripheral
```

按被动扫描一节填入本板的 `fr29dp_scan_trim` 和 `fr29dp_scan_timing`，再向 `fr29dp_scan_command` 写入 `0x31505447`（`GTP1`）。探针在三个主广播信道发送可连接广播，扫描响应名为 `FR29DP-P`。用 Mac 扫描服务 `2f8029d0-7ff7-48b0-a64e-d6ebc735b251` 并连接，订阅特征 `2f8029d1-7ff7-48b0-a64e-d6ebc735b251`，用带响应写入发送 20 B，核对自动回显及读回。主动断开后重新扫描和连接，订阅需要重新开启。

探针独占前台最多 30 秒。向 `fr29dp_peripheral_command` 写入 `0x504f5453`（`STOP`）可提前结束。`fr29dp_peripheral_status=6` 表示本轮正常退出且至少一条 Notify 已收到链路层 ACK，40 表示结束前还没有收到该 ACK。32 为 Host 或 HCI 错误，36 为 DWT 不可用或停止，37 为事件错误。`fr29dp_peripheral_observations` 的五项依次记录开始广播、接受连接、成功写入、收到 Notify 的链路层 ACK 和断开连接。

### Mac 重连续测

从仓库根运行。SRAM 从机探针有 30 秒的运行窗口，快测从两轮开始。使用 A/B 联合镜像时，让设备保持从机维护、OTA 空闲，并在整轮保持同一设备。

```sh
swift devices/scripts/ble_connect.swift FR29DP-P --rounds 2 --timeout 25
swift devices/scripts/ble_connect.swift FR29DP-O --rounds 10 --writes-per-round 12 --interval-ms 100 --timeout 180
```

Mac 根据广播的服务 UUID 和名称选中设备。两种镜像都在 `2f8029d0…b251` 回显服务下测试 `2f8029d1…b251` 的 Write Request 和 Notify。每轮重新订阅，每笔 20 B 含当次运行编号和跨连接递增的序号。收到成功的写响应和字节完全一致的 Notify 后才发下一笔。默认等待 100 ms，可用 `--interval-ms` 更改。错误、重复、旧序号、超时或意外断开均结束并返回失败。

每次主动断开完成后，`echo_round_verified` 记录首尾序号、通过笔数和 Mac 最长交换耗时。最后一行 `complete` 的 `completed_rounds` 和 `verified_writes` 应等于请求值。联测时让显示和触控回调与回显同时运行。探针启动后、Mac 开始连接前，用当前 ELF 的符号读取 `fr29dp_peripheral_observations`，最后一次断开后再读一次。核对接受连接数和断开数的增量等于 Mac 的轮数，成功写入数和 Notify 链路 ACK 数的增量等于 Mac 的通过笔数。若窗口跨计数器清零，重新开始采样。启用 `ble-service-timing` 时，最后一次断开后结束探针，核对板端最大间隔与预设门槛。Mac 耗时包括写入至两个客户端回调完成的时间。[板端服务间隔](#fr8029dp-固件计时)

#### Mac 日志与板端计数对账

用同一块板、同一次 GATT 运行和对应的 ELF。启动 GATT 计时窗口前设置 `fr29dp_ble_gap_limit_us` 为本轮验收门槛。单板自动启动镜像可在调试器中停在计时窗口开启前配置。把 Mac 工具的标准输出重定向到 `mac.jsonl`，由 J-Link 按符号地址导出原始二进制。

| 文件 | 何时读取 | 符号及长度 |
| --- | --- | --- |
| `before.bin` | GATT 已开始广播、Mac 尚未连接 | `fr29dp_peripheral_observations` · 20 B |
| `after.bin` | 最后一轮正常断开且 GATT 退出后 | 同一计数结构 · 20 B |
| `timing.bin` | 与 `after.bin` 一起读取 | `fr29dp_ble_service_timing` · 16 B |
| `echo-receipt.bin` | 与 `after.bin` 一起读取 | `fr29dp_peripheral_echo_receipt` · 12 B |
| `status.bin` | 与 `after.bin` 一起读取 | 仅从机取 `fr29dp_peripheral_status`，主从版取 `fr29dp_dual_status` · 4 B |

```sh
python3 devices/scripts/check_fr8029dp_ble.py mac.jsonl before.bin after.bin timing.bin \
  --status status.bin --echo-receipt echo-receipt.bin \
  --profile FR29DP-O --rounds 10 --writes-per-round 12 --limit-us "$ble_gap_limit_us"
```

把 `ble_gap_limit_us` 设为本轮预先确定、与固件一致的微秒数。使用 SRAM 从机探针时传 `--profile FR29DP-P`，轮数和每轮笔数与 Mac 命令一致。脚本检查同一 Mac 运行内的连接、订阅、主动断开及序号，核对板端计数、正常退出和最终间隔。通过时输出一行 JSON，异常时返回失败和原因。采样记录仍须注明板号、镜像及起止时间，工具的通过结果用于 BLE 回显和服务间隔两项。启用 `ble-service-timing` 时，板端在回显 Notify 收到链路层 ACK 后记录 Mac 的 64 位运行编号及从 1 开始的连续序号。12 B 回读由编号低 32 位、高 32 位和最后序号组成。跳号或重复会使本次板端记录失效。新一轮验收应核对 JSON 的 `echo_receipt_verified=true`。旧记录省略 `--echo-receipt` 仍可核对计数，输出该字段为 `false`。

离线记录 `fr29dp-mac-echo.jCqmXCjl` 从 Swift 测试代码生成 120 个测试载荷，用模拟对端发送给基于 `14cbf18` 的四种 Cortex-M33 A 槽镜像。每种组合完成 10 轮连接、订阅和主动断开，每轮 12 笔。板端写入和 Notify 链路 ACK 都是 120，断开 10 次，NOR 全片一致。前两轮在显示和触控联测中开始交换，后八轮验证连续重连。启用计时后，模型最长服务间隔为仅从机 120 µs、主从镜像处于从机维护时 180 µs。分别用等于实测模型值和低 1 µs 的门槛重跑，得到通过和超限。Mac CoreBluetooth 空口、产品板时序仍需实测。

离线对账记录 `fr29dp-joint-log-check.JLv46cvt` 从同一批镜像的寄存器模型导出四组二进制计数，并让模拟对端生成 Mac 工具格式的逐轮日志。四组均通过 10 轮、120 笔对账。主机回归验证混入其他运行、序号缺口、异常退出、丢一个 ACK、计数清零和间隔超限都返回失败。实际 Mac 耗时与板端间隔按首板采样记录。

记录 `fr29dp-echo-receipt.ej9CLmti` 用四份实际 Cortex-M33 镜像验证运行编号。仅从机和主从各用裸机、FreeRTOS 在显示及触控联测后完成 10 轮连接、120 笔带响应写入和 Notify。四组读回的编号与 Mac 格式日志一致，最后连续序号为 120。只改回读编号的 1 bit、保持计数和时序一致时，对账拒绝。四组均通过 180 µs 的模型门槛。仅从机的两份对照镜像关闭编号追踪后仍测得 180 µs，120 µs 组在开启前后均超限。型号对应的实板门槛由实际连接参数和并发时序决定。

同配置的仅从机对照中，编号诊断增加 608–616 B Flash、12–16 B 静态 RAM。四组模型的最低剩余栈为 11,044 B。四种关闭计时诊断的标准镜像均无该编号符号。整仓检查和构建、16 项对账用例及 DP 主机测试通过。此轮使用合成对端、面板和触控输入，实板未接入。

[Mac 工具及其离线用例](../../scripts/ble_connect.swift)

| GATT 从机构建 | SRAM 装载内容 | 静态 RAM | BLE 任务栈预留 | ARM 模型最低栈余量 |
| --- | ---: | ---: | ---: | ---: |
| 裸机 | 67,143 B | 452 B | — | 3,180 B（MSP） |
| 裸机加 PSRAM | 70,391 B | 468 B | — | 3,140 B（MSP） |
| FreeRTOS | 70,368 B | 11,520 B | 9,728 B | 636 B |
| FreeRTOS 加 PSRAM | 73,560 B | 11,536 B | 9,728 B | 588 B |

四份 Cortex-M33 ELF 各通过 10 个指令和寄存器模型场景，覆盖服务发现、20 B 写入和回显、重连后清除订阅、ACK 延迟导致的原包重传、无效连接请求、监督超时、时钟回绕、连接参数和频道映射生效。运行编号为 `fr29dp-peripheral-model.kR5qS2kS`。真实空口时序和实机栈水位待测。这个 SRAM 探针使用 LE 1M 和默认 ATT MTU 23，产品的双角色运行器与 OTA 单独验收。[从机探针](src/ble_scan/peripheral.rs) · [FR802x 从机射频后端](../../chips/freqchip/fr802x/common/src/radio/hardware/peripheral.rs)

## 双角色 GATT 切换验收

`ble-gatt-dual` 在一个 TrouBLE Host 和一个 HCI 控制器上切换主机与从机。两边共用静态随机地址和一条连接资源。独立主机、独立从机及双角色是三个互斥的验收构建选项。独立角色仍可从 SRAM 装载。

```sh
cargo build --locked --offline --profile gatt --target thumbv8m.main-none-eabi \
  --bin fr8029dp-heartbeat --features ble-gatt-dual
```

可追加 `freertos`、`psram`。双角色代码超出 SRAM 装载预算，验收 ELF 按 FR8029D 参考 XIP 入口 `0x10002000` 链接，数据及栈放在 SRAM。该地址用于当前模型和链接验收。DP 的实际 Flash 映射、ROM 启动头和 A/B 插槽须核定后打包。

填入同一组 RF 工厂记录和时序字，再向 `fr29dp_scan_command` 写入 `0x31445447`（`GTD1`）。`fr29dp_dual_role_request` 默认是 2，从机使用上一节的测试服务和特征。切到主机前填入主动建链一节的五字请求和新的接入地址、CRC 种子。一次主机进入消耗一份请求。

| `fr29dp_dual_role_request` | 操作 |
| --- | --- |
| 1 | 结束从机广播或连接，主机连接指定外设，执行 GATT Client 的写入、通知和主动断开。 |
| 2 | 停止主机扫描或建链。若已连接，先请求断开，再用 `FR29DP-P` 广播测试服务。 |
| 3 | 结束当前角色和探针，归还射频。 |

`fr29dp_dual_phase` 的 1、2、3、4 分别表示主机、从机、主机退出中、从机退出中。对于 Host 已接收的连接，会先尝试正常断开，500 ms 内未完成则本地收尾。旧角色和 HCI 观测清空后才开始新角色，2 秒仍未清空时退出并报 41。`fr29dp_dual_central_result=6` 表示当次主机完成 GATT 交换及断开确认。`fr29dp_dual_status=6` 表示探针正常停止。核对从机写入及回显还需读 `fr29dp_peripheral_observations`。

四份 Cortex-M33 ELF 各通过 7 个指令和寄存器模型场景，覆盖主机→从机→主机、扫描或建链中暂停、ATT 进行中断开、对端未确认断开时本地收尾、找不到对端后转从机，以及直接启动从机。每轮从机接收 20 B 写入，并等待 Notify 的链路层 ACK。运行编号为 `fr29dp-dual-model.4uTisZqn`。

| 双角色构建 | Flash 映像 | 静态 RAM | 验收任务栈预留 | ARM 模型最低栈余量 |
| --- | ---: | ---: | ---: | ---: |
| 裸机 | 93,587 B | 596 B | — | 5,396 B（MSP） |
| 裸机加 PSRAM | 96,755 B | 612 B | — | 5,348 B（MSP） |
| FreeRTOS | 96,852 B | 16,268 B | 14,336 B | 3,364 B |
| FreeRTOS 加 PSRAM | 99,900 B | 16,284 B | 14,336 B | 3,308 B |

Flash 映像为向量、代码、异常索引和初始化数据各段大小之和。静态 RAM 包含 FreeRTOS 任务栈。裸机预留 16 KiB MSP，FreeRTOS 另有 2 KiB MSP。探针在前台轮询，从机提供 LE 1M、20 B 的 GATT 回显。启用 `ble-ab-ota` 后，同一从机路径也提供 OTA 服务。[双角色入口](src/ble_scan/dual.rs)

## A/B 候选布局与镜像打包

当前 1 MiB 参考布局编号为 2，空口 OTA 协议版本独立维护。试链的验签启动管理器占 38,704 B，比旧布局预留的 16 KiB 多 22,320 B，因此将启动区扩至 48 KiB，并把 A 槽移到高地址。两个应用槽仍各为 216 KiB。B 槽、FlashEnv、配置 A/B 和启动日志保持原地址。布局 1 镜像和签名包仅用于历史验证。迁移已按布局 1 预置的测试设备时，须重新预置布局 2 的启动管理器、应用与签名日志。正式启用前需在产品板核对 NOR、ROM 安装头及保留区。

地址为物理 Flash 字节偏移，右端点不包含。

| 范围 | 用途 |
| --- | --- |
| `0x00000–0x02000` | ROM 启动头与安装标记保留区 |
| `0x02000–0x0E000` | 启动管理器，48 KiB |
| `0x3C000–0x40000` | FlashEnv 保留区 |
| `0x40000–0x42000` | 配置 A/B 各 4 KiB |
| `0x42000–0x78000` | 应用 B 槽，216 KiB |
| `0x7C000–0x7E000` | 两个独立的启动日志扇区 |
| `0x80000–0xB6000` | 应用 A 槽，216 KiB |

表中空档和末尾空间保留。应用范围检查从**已确认的运行槽**推出对侧槽，限制应用读取、整扇区擦除和整页编程的地址。启动日志写入独立校验扇区和页内地址。镜像向量表必须在目标槽起点，初始栈必须落在允许的片内 SRAM，Thumb 复位入口必须留在目标槽的已链接代码范围内。[布局和写入边界](src/ab_layout.rs)

```sh
FR29DP_AB_SLOT=B FR29DP_RELEASE_SEQUENCE=17 cargo build --locked --offline \
  --profile gatt --target thumbv8m.main-none-eabi --bin fr8029dp-heartbeat \
  --features ab-slot,freertos,ble-gatt-dual
cargo build --locked --offline --features ab-tools --bin fr8029dp-ab-pack
elf=target/thumbv8m.main-none-eabi/gatt/fr8029dp-heartbeat
target/debug/fr8029dp-ab-pack payload B "$elf" > fr29dp-b.bin
target/debug/fr8029dp-ab-pack manifest B "$elf" > fr29dp-b.manifest
```

去掉 `freertos` 构建裸机版，换成 `ble-gatt-peripheral` 构建仅从机版。两种模式在 A、B 槽分别链接。这里的 `payload` 和 `manifest` 用于导出验证制品，也支持未启用 OTA 的探针。硬件类别、布局、运行时、角色、目标槽与发布序号来自镜像内的身份字段，正文另绑定镜像长度、CRC-32 和 SHA-256。正式 OTA 待签名制品走下文的 `ota-candidate` 入口。[打包入口](tools/ab_pack.rs)

| 角色 | 裸机镜像 | FreeRTOS 镜像 |
| --- | ---: | ---: |
| 仅从机 | 67,620 B | 70,844 B |
| 主从 | 93,832 B | 97,096 B |

裸机和 FreeRTOS 的两种角色均通过布局 2 的 A、B 槽链接与打包。布局 1 的 ARM 模型曾从各槽复位入口验证基础 GATT，四份从机各通过 10 个场景，四份主从各通过 7 个场景。历史运行编号为 `fr29dp-ab-slot.6Hek8F0b`。

### ROM 参考启动镜像

用下节的同一份发布公钥重新构建 `fr8029dp-ab-supervisor`，再用 `ab-tools` 导出首板主启动镜像。打包要求 ELF 带当前布局的启动管理器标识。

```sh
target/debug/fr8029dp-ab-pack rom-image \
  target/thumbv8m.main-none-eabi/gatt/fr8029dp-ab-supervisor > fr29dp-rom.bin
```

打包器核对布局 2 的启动管理器标识、Thumb 入口、SRAM0 初始栈和 Flash 装载范围。输出从物理偏移 0 开始。第一个扇区前 48 B 是 SDK v0.3.6 主启动头，第二个扇区填零。启动管理器代码和 SRAM 初始化载荷从 `0x2000` 开始，结束地址不超过 `0xE000`。启动头 CRC 覆盖前 36 B，载荷 CRC 覆盖这段实际装载字节。应用槽和已确认启动日志单独打包。[ROM 镜像导出](tools/ab_pack.rs)

离线记录 `fr29dp-rom-image.CGzo0NjQ` 用同一份实际 Cortex-M33 载荷，经 SDK `components/toolchain/post_process.py` 的 `fill_header` 和 Rust 分别生成镜像，两个 47,232 B 文件逐字节相同。启动管理器载荷为 39,040 B，独立标识增加 24 B，SRAM 装载段的内存范围一致。单比特改动分别在启动头或载荷的 CRC 校验被拒绝。将新镜像和首条签名日志放入 NOR 模型后，8 个槽位、运行时及角色组合均完成交接，24 个应用或日志故障场景均拒绝，模拟 NOR 全片一致。该模型从启动管理器复位入口执行。原厂 ROM 对实际 NOR 的启动配置、供电和断电上电仍应在首板核对。

### 首次预置的启动日志

布局 2 的空启动日志需要一条已确认记录。先用 `manifest` 导出目标槽的 72 B 正文，由发布流程签名并封装成 136 B 文件。文件由原正文与定长 64 B P-256 签名组成，签名按大端 `r || s` 编码。启动管理器、应用和下列命令使用同一份 65 B 非压缩 SEC1 发布公钥。

```sh
target/debug/fr8029dp-ab-pack initial-journal A "$app_elf" "$signed_envelope" "$release_public_key" > fr29dp-startup-journal.bin
```

命令重新从 ELF 提取应用，核对目标槽、签名、身份、向量和镜像摘要。它在空白 NOR 模型上调用固件的预置与选槽入口，仅在确认可以启动该槽时向标准输出写出 `0x7C000` 的完整 4 KiB 扇区。第二个日志扇区 `0x7D000` 应保持擦除态。首板实际预置前，需先核对本机 NOR 布局、ROM 安装头，并确认两个日志扇区均为空。用于首次预置的应用、日志与启动管理器应在写入后分别回读核对。已有启动日志的设备沿用 OTA 更新流程。[初始日志导出](tools/ab_pack.rs)

离线记录 `fr29dp-initial-journal.6shhp5KD` 覆盖裸机与 FreeRTOS、仅从机与主从、A 与 B 槽共八份布局 2 ELF。每份生成的首条记录均能在 Cortex-M33 启动管理器模型中选中对应槽。应用内容错 1 bit、日志正文错 1 bit，或日志只有正文缺少提交页时均拒绝交接，合计 32 个场景的模型 NOR 全片一致。CLI 另验错槽和签名被改动时标准输出为 0 B。该回放从启动管理器的复位入口开始，实际 ROM 安装头及首板断电启动仍待验收。

### 一次生成首板制品

用同一份发布公钥重新构建启动管理器和带 `ble-ab-ota` 的应用。新 ELF 都在身份字段后放置固件实际使用的 SEC1 公钥，链接时固定位置。为实际应用 ELF 的目标槽签出完整 136 B 发布包，再运行下面的命令。

```sh
target/debug/fr8029dp-ab-pack first-board A "$supervisor_elf" "$app_elf" \
  "$signed_envelope" "$release_public_key" "$new_output_directory"
```

打包器先核对两个 ELF 内置的公钥与指定公钥，再核对目标槽、签名和初始化日志。通过后才创建新目录，生成以下制品。文件按 4 KiB 扇区对齐，末尾以擦除值 `0xFF` 补齐。最后生成 `manifest.tsv`，记录布局、槽位、运行时、角色、发布序号、公钥 SHA-256 及各文件的偏移、长度和 SHA-256。已有目录会被拒绝，缺少清单的目录视为输出未完成。

新版 `ble-ota-unit-start` 镜像将启动实际使用的时序字、静态地址和本机 FT 摘要放在受镜像签名覆盖的 `.dp_unit_profile`。该镜像生成第 2 版首板清单，其中 `factory_trim_sha256` 来自已签名载荷。无此记录的既有镜像继续生成第 1 版清单，用于原有 NOR 回读流程。

| 文件 | 物理 Flash 偏移 |
| --- | --- |
| `primary-boot.bin` | `0x00000` |
| `application.bin` | A 槽 `0x80000` 或 B 槽 `0x42000` |
| `initial-journal.bin` | `0x7C000` |

板级先验收 NOR、ROM 启动配置和两个日志扇区的擦除态。实际预置时先核对应用和日志回读，再发布 ROM 启动区，回读后逐项核对清单。FlashEnv、配置 A/B、第二日志扇区和工厂 OTP 按实板方案保留，使用测试片时按该板记录备份和写保护。[首板制品工具](tools/ab_pack/provision_files.rs)

离线记录 `fr29dp-first-board.1Ng2zfuM` 用八种实际 ELF 分别生成首板制品。独立脚本核对每份清单及三个文件。错槽、错误签名、指定公钥错误、启动管理器内置公钥错误和应用内置公钥错误都在创建目录前被拒绝，应用误用其他公钥时即使签名有效也会被拒绝。再次指定成功目录会拒绝覆盖。Cortex-M33 模型将制品按清单偏移装入模拟 NOR，从启动管理器复位入口运行。正常条件下八种组合均启动到首次广播，FT CRC 错误时均停在板级自检，16 轮的模拟 NOR 全片一致。原厂 ROM、真实工厂参数、上电和空口仍待首板验收。

### 首板 NOR 全片回读检查

`check-first-board` 用打包时的两个 ELF、签名包和发布公钥重算制品，逐字节核对清单与三个文件。备份与回读均使用同一台板的 1 MiB NOR 全片文件。单板镜像各阶段都必须传入该板 P25Q80 第一安全区 `0x1000` 起的 160 B 原始 OTP 文件。工具复用启动时的校准解析，核对 CRC、支持的校准字段与镜像绑定的 SHA-256。用预检输出的 `backup_sha256` 填入本轮验收记录，后续两步传入该记录值。

```sh
check_first_board() {
  target/debug/fr8029dp-ab-pack check-first-board A "$supervisor_elf" "$app_elf" \
    "$signed_envelope" "$release_public_key" "$package_directory" "$backup" \
    --factory-trim "$factory_trim_capture" "$@"
}

check_first_board
check_first_board staged "$backup_sha256" "$staged_readback"
check_first_board installed "$backup_sha256" "$installed_readback"
```

| 阶段 | 验收条件 |
| --- | --- |
| 预置前 | 两个日志扇区均为擦除态，记录备份 SHA-256。 |
| `staged` | 应用与首条日志和制品一致，其余每个字节与备份一致，包括原 ROM 启动区。 |
| `installed` | ROM、应用和日志三段均和制品一致，其他字节与备份一致。 |

任何字节差异报告物理 Flash 偏移。通过时输出回读 SHA-256。先采集安装回读，再验证断电启动。NOR 型号、OTP 工厂参数和写保护寄存器单独记录在实板验收中。[回读校验](tools/ab_pack/readback.rs)

第 2 版清单通过时也输出 `factory_trim_sha256`。原始 OTP 文件按本机私有验收资料保存。使用第 1 版清单时，省略示例中的 `--factory-trim`。跨板筛查使用实际采集的本机 OTP，电压、写保护与空口仍按板级步骤验收。

离线记录 `fr29dp-provision-readback.tfAXFiEo` 用八份已签名的首板制品和模拟 1 MiB 捕获，各执行预检及两次回读，共通过 24 次检查。116 个拒绝用例覆盖提前发布 ROM、未写 ROM、备份摘要不符、截断捕获、日志非空、清单或制品被改动，以及目标区或 FlashEnv、配置 A/B、另一应用槽、第二日志扇区和 Flash 末尾的单字节差异。模型文件逐次核对只读输入，实板回读仍待采集。

记录 `fr29dp-factory-preflight.yBPUPw2A` 对裸机与 FreeRTOS、仅从机与主从、A 与 B 槽的八份实际 ELF 各做三阶段校验。24 次匹配全部通过，48 次缺少 OTP、长度错误、CRC 错误或 CRC 正确但板卡摘要不同的检查均拒绝通过。单独修改清单的 FT 摘要也被拒绝。旧第 1 版制品仍能校验 NOR。对应的 24 轮 ARM 启动模型中，八份匹配记录均开始广播，其余 16 轮在校准检查停止，NOR 全片一致。标准单板镜像比较使用同一发布配置，四种组合各减少 40 B Flash，静态 RAM 无变化。实际 OTP 采集和断电上电仍待首板验收。

## 签名 OTA 与启动状态的离线验证

`ab-ota` 库复用现有 P-256 签名、短包接收器及双扇区启动日志。维护入口先用设备配置的发布公钥验证签名。已授权的连接重放同一签名包后才开放写入。断连即关闭写入，重连可从 4 KiB 检查点续传。每次读取、擦除和编程前由板端提供时间预算。完成时重新读回镜像，核对嵌入身份、SHA-256、CRC-32 与末页填充，通过后提交试启动记录。FINISH 应答丢失后可重发，接收器仅回读已提交镜像。

FR8029DP 的 BLE OTA 在 FINISH 回读第二页时，核对候选镜像的发布公钥和 `.dp_ota_device`。后者保存实际广播用的 8 B 设备编号。单板启动镜像还要求候选完整保留本机的 `.dp_unit_profile`，其中有射频时序、静态地址和 FT 摘要。字段缺失或不符时，FINISH 拒绝提交启动日志，设备继续从已确认槽提供维护服务。候选数据此前可能已暂存到备用槽。

同一台板的两种角色和 A/B 槽镜像使用同一个 `FR29DP_OTA_DEVICE_ID`、发布公钥和板级参数。已有固件可用原编号升级到带新记录的版本。新固件收到缺少编号记录的旧构建会拒绝安装。A/B 启动管理器仍可回退到它已确认的旧镜像。

记录 `fr29dp-ota-image-binding.X1lROtTy` 用真实 ARM 镜像验证裸机仅从机 A→主从 B、FreeRTOS 主从 B→仅从机 A。两轮均从 4,096 B 续传到 FINISH，试启动确认后重新广播。每种运行时还分别上传三份签名有效的候选，覆盖内置公钥错误、FT 摘要错误及缺少单板配置。六轮都在 FINISH 返回 ATT `Value Not Allowed`，启动日志和保留区不变，设备未复位。主机回归验证了拒绝后重连可换用正确包继续；用 16 份实际镜像跑完 32 轮换版、确认及回退。与上一轮同口径比较，仅从机增加 136 B、主从增加 56 B Flash，静态 RAM 无增量。两条完整 ARM 上传路径的最低模型栈余量分别为 20,420 B 和 11,580 B。

记录 `fr29dp-ota-device-id.LKr5VE84` 在 `14cbf18` 开发工作树上比对了裸机仅从机 A→主从 B、FreeRTOS 主从 B→仅从机 A。修复前，两种运行时都会接受签名有效但 OTA 设备编号错 1 bit 的升级包。修复后，编号错 1 bit 和未嵌入编号记录各测两次，四轮均在 FINISH 返回 ATT `Value Not Allowed`，不改启动日志或保留区，不复位。两种修复版均从 4,096 B 续传完成，试启动确认后仍广播原编号，试启动自检失败时均由看门狗回退到上一已确认槽。两种旧版也分别验证了可按同编号升级到修复版。16 份实际镜像均核对了编号记录，32 轮签名升级 NOR 回归通过。完整上传路径的最低模型栈余量为裸机 20,412 B、FreeRTOS 11,636 B。与修复前的四种同配置制品相比，Flash 增加 32–64 B，静态 RAM 无变化。真实空口和上电仍待首板验收。

启动日志分别持久保存已确认镜像和候选镜像的签名。启动选择先核验回退槽；候选也通过验签和全镜像回读后，先持久提交「已尝试」，再允许试启动。运行槽以实际向量表地址独立核对，自检通过后方可确认。未确认再复位则选择上一已确认槽。应用升级和启动日志的地址许可彼此独立。

使用从两种运行时、两种角色及 A/B 槽编出的布局 2 序号 16、17 镜像，在 1 MiB NOR 模型跑了 32 轮升级，覆盖两槽双向、四种角色组合、断连续传、确认与回退。签名由测试密钥生成。另测了错槽、旧布局、错签名、过旧版本、错向量零擦写，镜像身份或摘要错误禁止发布，日志提交中断，以及临时读取失败后重试。布局 2 运行编号为 `fr29dp-supervisor.2XM8CCGL`，布局 1 历史运行编号为 `fr29dp-ab-ota.C6wCeaEe`。[接收器](src/ab_ota.rs) · [启动决策](src/ab_ota/boot.rs) · [NOR 回归](tests/ab_ota.rs)

CI 用 `ble-ota-unit-start` 编出 16 份带 BLE OTA 的应用。发布序号 16 从参考固件构建，17 从单独的 [`fr8029dp-product-link`](tests/product-link/Cargo.toml) 包构建。两代分别覆盖裸机、FreeRTOS、仅从机、主从和 A/B 槽的八种组合。产品包通过 Cargo 直接依赖复用启动汇编、链接参数和可选的 FreeRTOS 桥接。打包后，NOR 回归先核对每份镜像的发布公钥，再用实际 payload 验证 32 轮续传、试启动确认及回退。诊断版另外用 `ble-service-timing` 链接 A/B 两槽，覆盖仅从机和主从、裸机和 FreeRTOS。离线记录 `fr29dp-ci-ota-images-bwmm5xw7` 包含 CI 步骤与镜像校验，并验证了即使长度、CRC 和摘要匹配也会拒绝嵌入错误公钥的测试镜像。签名和板级参数使用离线夹具，真实射频和 NOR 时序由板测验收。[设备 CI](../../../.github/workflows/check.yml)

记录 `fr29dp-product-link-ci.PTnbHV1g` 在 `14cbf18` 开发工作树上本地执行上述 CI 打包与回归段。在带空格的构建目录生成 8 份参考镜像和 8 份独立产品候选，逐份核对清单长度、载荷 SHA-256 及运行时、角色、槽位。32 轮签名升级通过。参考仅从机和独立 FreeRTOS 仅从机的依赖图均排除扫描和 Central。整仓 `make check build`、DP 主机测试和产品 ARM Clippy 通过。

## A/B 启动管理器

`ab-supervisor` 独立构建，两种运行时和 BLE 角色共用一份。启动管理器以 `0x10002000` 为参考 XIP 入口，载入匹配发布公钥，恢复 QSPI 空闲保护并检查启动日志。在候选槽试启动前持久写入尝试记录，核实看门狗已经启用才移交。看门狗启用失败时先核实已关闭，再重新核验并启动上一确认槽。无法确认看门狗状态时停在启动管理器。应用 OTA 的允许写入区域排除启动管理器。

```sh
FR29DP_RELEASE_PUBLIC_KEY=/path/to/release-public.sec1 \
  cargo build --locked --offline --profile gatt --target thumbv8m.main-none-eabi \
  --bin fr8029dp-ab-supervisor --features ab-supervisor
```

布局 2 下，启动管理器实际占用 Flash 39,016 B，距 48 KiB 上限余 10,136 B。`.data` 与 `.bss` 合计 848 B，只在 SRAM0 预留 16 KiB MSP，移交后该栈空间由应用按自身链接布局接管。ARM 模型最低 MSP 余量 7,644 B。

八份 OTA 应用各跑九个启动模型场景，共 72 个。测试从实际启动 ELF 的复位向量运行，覆盖已确认槽启动、候选交接、模拟复位后回退、看门狗启停失败、镜像错 1 bit 和空闲写保护恢复。确认槽使用实际应用 ELF，试启动故障路径使用带正确向量和签名的测试候选，并在应用入口检查 MSP 与 VTOR。模型只映射 SRAM0，并替代 QSPI SRAM 命令、PMU 和复位触发，逐字节核对两个日志扇区以外的 Flash。本轮运行编号为 `fr29dp-activation.aOWgCfrx`，此前基线为 `fr29dp-supervisor.2XM8CCGL`。[启动入口](src/boot.rs) · [看门狗与回退](src/ab_ota/boot.rs)

试启动应用收到本地 `GTP1` 或 `GTD1` 后，先完成上电检查、工厂校准记录检查、时基和射频初始化。它核实当前 VTOR，重新核对签名和镜像，再调用 [`BoardWork::check_trial`](src/board_work.rs)。自检通过才持久确认新槽、回读看门狗已关闭，随后开放 GATT。自检失败时在角色状态中报告 61，保留尝试记录和已启用的看门狗，由下次启动选回原槽。已确认镜像走维护启动时跳过试启动专用检查。看门狗状态仍须核实。

产品板可在同一份 `BoardWork` 中持有面板、PSRAM 和触控资源，按实际产品要求检查必需功能。检查应在试启动看门狗的剩余时间内结束，QSPI0 和看门狗仍由启动路径管理。参考板对象没有接入具体显示器件，沿用 CPU、时钟、NOR 和射频检查。可选单板启动镜像从本机 NOR 读取出厂记录，自动走同一条确认路径。实际 ROM 安装头、板级自检耗时和看门狗复位仍待板测。

记录 `fr29dp-trial-board-check.AMfvy3rB` 在裸机和 FreeRTOS 的 A→B、B→A 角色换版上各跑四个场景。通过路径只在板级检查通过后写入确认并关闭看门狗。板级回调报告失败时，候选应用没有新增擦写，模拟看门狗复位后回到原槽。供电预检失败时未进入板级回调。确认后再启动时，板级试启动输入即使给出失败，仍可进入维护且无 NOR 擦写。这批试启动输入来自真实签名应用与构造的待安装记录，回调成败由模型注入。另用真实 PSRAM、SPI、I²C 指令和模拟器件在四种组合复测已确认槽的显示、触控和 10 轮 BLE 重连，每组核对 120 笔 20 B 回显。

记录 `fr29dp-product-psram-trial.qMT1CEHE` 用独立产品工程的签名镜像验证了具体外设故障。设备在试启动的 `BoardWork::check_trial` 中执行实际 QSPI1 指令，冷校准 PSRAM 并在装载显示素材前检查 2 MiB 容量。四组完整 OTA 覆盖裸机、FreeRTOS、两槽方向及角色互换。正常回读时新版通过自检并确认。模拟 PSRAM 末端读回错 1 bit 时，试启动返回状态 61，候选应用零 NOR 擦写。模拟看门狗复位后，模拟 BLE 对端用 OTA 目标特征读到旧版 17、原运行槽及原角色，读前后全片一致。两种结果均用全片验签核对，未确认日志和错版清单均被拒绝。FreeRTOS 模型运行了内核启动和任务切换，最低模型 BLE 任务栈余量为 10,772 B。实际 PSRAM 接线、看门狗复位及断电恢复待产品板验收。

## BLE OTA 与射频窗口

`ble-ab-ota` 把签名接收器接到仅从机和主从两种参考固件。构建时配置 `FR29DP_AB_SLOT`、`FR29DP_RELEASE_SEQUENCE`、`FR29DP_RELEASE_PUBLIC_KEY` 和 `FR29DP_OTA_DEVICE_ID`。公钥文件采用 65 B 非压缩 SEC1 格式，构建时校验 P-256 曲线点。设备 ID 为 16 位十六进制。此前的 `GTP1` 和 `GTD1` 调试器入口启动本轮维护，要求当前槽已有经过验签的确认或试启动日志。正式产品需要把设备自己的本地维护授权和板级初始化接到参考固件的维护接口与单板启动入口。

出厂打包时二选一。仅从机版选 `ble-gatt-peripheral`，能够广播、连接手机或 Mac 并做 OTA。主从版选 `ble-gatt-dual`，增加扫描、主动建链和 GATT Client。两种镜像共用签名 A/B 布局和从机 OTA 服务，后续可用同一运行时的签名包在两种镜像之间换版。

主从版进入升级前停止扫描和建链，断开已连接的外设，等旧角色交回射频后才广播从机 OTA 服务。升级断线后继续广播等待续传，并保持外设业务暂停。安全取消或新版确认后按日常配置重新连接外设。试启动失败时使用上一已确认镜像的角色配置。客户端选包读取的是镜像内置角色，即使主从版当前作为从机广播，常规升级仍选主从版升级包。[角色打包和换版方案](../../../docs/architecture/fr8029dp-display-platform.md#按角色打包)

构建 OTA 镜像时，从固件目录选择槽位、运行时和角色。以下命令生成 FreeRTOS 主从版的 B 槽待签名制品。仅从机用 `ble-gatt-peripheral`，打包参数用 `peripheral`。裸机省去 `freertos` 特性，打包参数用 `bare`。

```sh
release_public_key=/path/to/release-public.sec1
FR29DP_AB_SLOT=B FR29DP_RELEASE_SEQUENCE=18 \
FR29DP_RELEASE_PUBLIC_KEY="$release_public_key" FR29DP_OTA_DEVICE_ID=0123456789abcdef \
  cargo build --locked --offline --profile gatt --target thumbv8m.main-none-eabi \
  --bin fr8029dp-heartbeat --features ble-ab-ota,freertos,ble-gatt-dual
cargo build --locked --offline --features ab-tools --bin fr8029dp-ab-pack
elf=target/thumbv8m.main-none-eabi/gatt/fr8029dp-heartbeat
target/debug/fr8029dp-ab-pack ota-candidate B freertos dual 18 "$elf" \
  "$release_public_key" fr29dp-b-freertos-dual-18
```

打包工具先核对槽位地址、镜像边界、运行时、角色、发布序号和内置 OTA 公钥。通过后创建新目录并输出 `firmware.bin`，最后发布 72 B 的 `firmware.manifest`。输入不符时不会创建目录，已有目录也不会被覆盖。目录中出现最终文件名 `firmware.manifest` 后，才把本对文件送去签名，签名仍以定长发布包格式交付。产品首板可按同一入口打包带 `ble-ota-unit-start` 的镜像，并使用该板的时序、地址和校准摘要。[OTA 打包入口](tools/ab_pack.rs)

离线记录 `fr29dp-ota-candidate.jxE2hsLh` 用两代发布序号、两槽、两运行时和两角色生成 16 份 ARM 待签名制品，逐份独立校验清单和载荷。32 条签名 OTA 回归通过，覆盖断连续传、试启动确认和回退。错槽、错运行时、错角色、错序号、错公钥及缺少 OTA 的真实 ELF 都在创建输出目录前被拒绝，重复指定已有目录时两份文件的 SHA-256 保持一致。

OTA 版广播名为 `FR29DP-O`，沿用 `2f8029e0-7ff7-48b0-a64e-d6ebc735b251` 服务和 `2f8029e1-7ff7-48b0-a64e-d6ebc735b251` 带响应写入。Mac 工具可用 `--signed-proof`、`--max-data 15` 和 `--upload-only` 验收。签名包最后一片的 ATT 回复收到链路层 ACK 后，固件断连并等待射频空闲再验签。验签通过后立即保留从机维护角色，即使客户端还在重连、尚未发出 `BEGIN`。重连需重放签名包。`fr29dp_ota_proof_status` 的 1、2 分别表示验签通过、拒绝。`fr29dp_ota_finish_acked` 只在 FINISH 写回应收到链路层 ACK 后增加。

打包或上传前，可让 Mac 读取当前设备的升级目标。设备须已切到从机维护。

```sh
swiftc devices/scripts/ble_ota.swift -o /tmp/ble_ota
/tmp/ble_ota FR29DP-O --inspect-target --device-id 0123456789abcdef
```

例如读到 `runtime=freertos role=dual runningSlot=A targetSlot=B release=17`，就选 FreeRTOS 的 B 槽镜像，发布序号大于 17。`role=dual` 表示已装的固件带主从能力，读取信息时设备正在以从机角色提供 OTA。常规升级选当前角色配置的镜像。需要增减主机能力时，显式选另一种角色配置的镜像。正常上传时，Mac 会先比对签名正文中的硬件类别、布局、运行时、目标槽和发布序号，匹配才发送签名包。旧固件缺少目标特征时，普通上传沿用板端准入。设备仍独立验签和检查写入范围。

只读特征 `2f8029e2-7ff7-48b0-a64e-d6ebc735b251` 返回 10 B。字段按顺序是格式版本 `1`、布局 `u16 LE`、运行时、角色、当前槽、已确认发布序号 `u32 LE`。运行时 `1` 裸机、`2` FreeRTOS，角色 `1` 仅从机、`2` 主从，槽位 `1` A、`2` B。数据来自通过签名校验的已确认运行记录。它供选择制品，升级授权仍以板端验证的签名为准。

记录 `fr29dp-ota-target-info.mXP5lpYs` 验证了四份 Cortex-M33 镜像从 GATT 读出目标信息，覆盖两种运行时、A 槽主从和 B 槽仅从机，读取期间 1 MiB 模拟 NOR 零改动。两种运行时另各完成一轮先查目标再从 A 槽主从升级到 B 槽仅从机，包含重连续传、正常确认和供电自检失败回退。旧版主从镜像在相同查询点返回特征不存在。Mac 离线测试覆盖错类别、错布局、错运行时、错槽、过旧序号和两种合法角色。八个 ARM 构建组合及 Clippy、整仓检查、32 轮 NOR 回归均通过。

相较上一轮同配置镜像，主从版增加 608 B Flash，仅从机版增加 512 B，静态 RAM 一致。本轮主从 OTA 的模型最低栈余量为裸机 17,740 B、FreeRTOS 11,604 B。实际 Mac 与 DP 板间的 GATT 查询和升级仍待上板验收。

主从版首次进入主机或退出 OTA 维护前，核对接收器空闲、ATT 回复已经处理、P25Q80 空闲保护为 `SR1=0x7C` 和 `SR2=0x02`，以及 A/B 日志的已确认签名身份与当前运行槽一致。已经开过维护连接时，先清理旧 Host 和射频活动再回读 NOR。校验失败时保持或恢复从机广播，`fr29dp_dual_handoff_denied` 加一。故障解除后须重新请求切换。已发布的待安装记录保留给 FINISH 重放或下次启动。

验签后还没开始上传，或上传中途断线时，可在断连后置 `fr29dp_ota_abort_request=1`。固件只处理该请求一次。读到 `fr29dp_ota_abort_status=1` 后可退出维护，客户端下次升级需要重新提交签名并验签。读到 2 表示本次请求未生效，例如仍有连接或没有已接受的更新。已提交安装的记录继续按 A/B 流程处理。

### OTA 重启后读取已确认版本

上传完成并收到 `FINISH_OK` 后，等设备复位并重新广播。如果主从版按本地配置进入主机角色，先切到从机维护。用此次升级包对应的 72 B `firmware.manifest` 检查同一设备。

```sh
/tmp/ble_ota FR29DP-O --verify-installed "$new_firmware_manifest" --device-id 0123456789abcdef
```

该命令读取设备的已确认启动信息。布局、运行时、角色、运行槽和发布序号都匹配才输出 `INSTALLED_OK` 并返回 0。发现不符时，输出设备实际身份及清单期望身份，再返回失败。它要求设备提供 OTA 目标只读特征，可单独运行。

做故意不确认或看门狗回退验收时，复位后用上一个已确认版本的清单执行同一命令。旧清单应通过，新清单应报告不符。保留升级前后的读取记录、板端试启动结果，以及 FlashEnv、配置 A/B 和写保护回读。

离线记录 `fr29dp-installed-check.TwzuHh77` 用裸机和 FreeRTOS 的已上传快照回放 A 槽主从版 17 升至 B 槽仅从机版 18。正常确认后读取 B 槽 18，供电预检失败并模拟看门狗复位后读取 A 槽 17。将四条模型 GATT 回读分别交给新版和旧版清单比较，结果各为四次匹配和四次拒绝。读取前后的模拟 NOR 均一致。实际 CoreBluetooth 扫描、复位时序和板端保护回读仍按首板流程验收。

### OTA 前后全片回读

开始 OTA 前，记录同一台板的已确认槽，并回读 1 MiB NOR 和 SHA-256。新版确认或回退后，在下一轮升级开始前再独立回读 1 MiB。从本固件目录运行当轮比对。示例的 `A` 是升级前的已确认槽。

```sh
cargo build --locked --offline --features ab-tools --bin fr8029dp-ab-pack
target/debug/fr8029dp-ab-pack check-ota-readback A \
  "$before_nor" "$recorded_before_sha256" "$after_nor" \
  --confirmed "$expected_firmware_manifest" "$release_public_key"
```

工具先核对两次回读长度和升级前已登记的 SHA-256，只允许备用槽、两个启动日志扇区发生变化。上一已确认槽、ROM 启动头、启动管理器、FlashEnv、配置 A/B 和其他保留区域均逐字节比对。成功时输出原槽、允许写入的槽和两份摘要，保留区有差异时报告首个违规 Flash 偏移。`--confirmed` 使用发布公钥验证两次回读中的已确认日志和应用槽内容。输入预期版本的 72 B 清单。正常升级用目标镜像的清单，验收回退用上一版清单。工具核对升级前槽位，并逐字节核对升级后已确认的清单，同时验证该槽完整签名镜像。待试启动或未确认时会拒绝。通过时另输出 `confirmed_slot`。只检查保留区时可省略该选项。用 Mac 的 `--verify-installed` 另核对设备实际运行版本，写保护用板端空闲时的寄存器回读核对。两份全片文件保存在同一轮私有验收记录中。

离线记录 `fr29dp-ota-nor-audit.OfPEcJiL`。在 `14cbf18` 开发工作树上验证新工具，复用四组已归档 Cortex-M33 应用镜像，从 OTA 前重放到试启动确认及供电预检失败回退。裸机和 FreeRTOS 都覆盖 A→B、B→A，以及仅从机与主从互换。八组模型全片比对均通过，另有 17 个错误输入或保留区单 bit 变化均被拒绝。DP 主机测试与整仓 `make check build` 通过。实际 FR8029DP 的前后全片回读待首板验收。

记录 `fr29dp-ota-confirmed-nor.XIJoFrBu` 复用这四组模型的原始全片文件。正常确认和回退后的 8 次验签均匹配预期清单。20 次反例覆盖未确认的日志、选择另一版清单、填错升级前槽位和已确认应用只改 1 bit，均被拒绝。当前工作树的 DP 主机测试、32 轮签名 NOR 模型、8 份角色与槽位 ARM 构建、启动管理器构建及整仓 `make check build` 通过。

#### 核对一次实际的回退

验收故意拒绝确认时，在升级前和回退完成后各读一次全片。在启动管理器登记试启动后、回退前，只采集两个启动日志扇区的 8 KiB。QSPI0 空闲且已恢复 XIP 映射时，J-Link 可用 `savebin trial-journal.bin, 0x1007C000, 0x2000`。同轮记录候选槽的 VTOR、自检失败及看门狗复位结果，以核实运行与复位原因。

```sh
target/debug/fr8029dp-ab-pack check-ota-readback A \
  "$before_nor" "$recorded_before_sha256" "$after_rollback_nor" \
  --rolled-back "$trial_journal" "$candidate_firmware_manifest" "$release_public_key"
```

命令按日志代数核对升级前的已确认旧版、已尝试的签名候选及回退后的同一旧版。回退后重新验签并回读两个应用槽，同时核对 FlashEnv、配置 A/B 和其他保留区。输出尝试槽、恢复的已确认槽和中间日志摘要。只收到 FINISH、尚未登记试启动或拿升级前备份充当回退回读，都会失败。看门狗是否触发以同轮实机记录为准。

离线记录 `fr29dp-rollback-audit.4ZTDSs7T` 用四轮已归档的 Cortex-M33 模型回读复验，覆盖裸机、FreeRTOS、两种角色互换和 A/B 双向。4 份回退记录通过，44 个反例均被拒绝，包括旧备份冒充回退、日志提交标记错 1 bit、已尝试槽的镜像错 1 bit，以及配置 A/B 内容变化。正常升级的 `--confirmed` 核验通过。整仓检查、DP 主机回归、四种角色与运行时 ARM 构建和签名 OTA 矩阵通过。

### 主从版的本地维护接口

主从 OTA 运行器在前台调用 `BoardWork::local_control`，与板级自检、显示和触控使用同一个板级对象。首轮回调在试启动已确认或核对现有槽后、首个角色启动前执行。有有效的已选对端配置和本次新生成的链路种子时，可用 `Control::request_gatt` 直接进入主机模式。缺少有效配置或用户请求维护时，从机可以先广播。参考板对象沿用从机维护作为启动入口。运行中，`BoardWork::step` 在空闲窗口读取输入，`local_control` 再消费已经授权的本地事件，通过 `Control::request(Role::Maintenance)` 发起维护。用 `Control::status()` 区分请求角色、当前阶段、OTA 进度、角色移交拒绝次数和取消结果。进入维护后，客户端再扫描并连接 `FR29DP-O`。

OTA 状态 `Suspended` 包括验签后等待 `BEGIN` 和上传中途断线两种情况。断连后，收到放弃本次升级的本地动作时调用 `request_abort()`。观察到 `AbortStatus::Applied` 后，可以提交新的主机建链请求。仍在连接、已经提交安装或没有已接受的更新时，此次取消会返回 `Ignored`。运行器继续执行旧角色清理和 Flash 回读。回调只处理有界的本地事件和状态采样，耗时的显示、存储和总线动作交由各自的调度路径。

链路及待回复处理结束后，若 OTA 在等续传或 `BEGIN`，主从版给同一板级对象单独提供 `BoardWork::maintenance_input`。它可通过 `WorkWindow::run` 读取一次本地取消键或触控输入，并把事件交给下一轮 `local_control`。预算不足时延后采样。屏幕刷新、面板切换和存储继续等待常规 `step` 恢复。若客户端在处理取消前已重新连接，`request_abort()` 仍按当前链路状态决定是否接受。

离线记录 `fr29dp-suspended-input.nE6uA1Li` 在上传过程中设置模拟本地输入，实际等链路断开、OTA 进入挂起状态后才采样。旧版漏掉该输入。修复后裸机和 FreeRTOS 均只采样和处理一次，随后恢复主机扫描。从识别挂起到完成取消无额外 NOR 擦写，旧槽和启动日志不变。未触发取消的两轮对照均从 4,096 B 续传至 FINISH，备用槽逐字节一致，保留区不变。上述路径模型最低栈余量为 17,692 B 和 11,556 B。签名单板启动的标准主从镜像各增加 96 B Flash，静态 RAM 与上一轮相同。仅从机镜像的 Flash 和静态 RAM 都与上一轮相同。实际触控器件的读取时序和取消动作待板测。

整轮回显验收可调用 `request_central(peer, receive_delay_us, seed)`。产品业务调用 `request_gatt(peer, receive_delay_us, seed, profile)`。两者均传入按空口字节顺序排列的公开或静态随机对端地址、板级 LE 1M 接收时间校正，以及由产品随机源为本次建链预备的 7 B 种子。前 4 B 生成 Access Address，后 3 B 生成 CRC 初值。板端复用射频编码器校验参数，通过才排队并请求切换。已有排队请求、地址或链路参数不合规时返回错误。切换被拒绝或本地再次请求维护时，排队的参数作废。重试时重新提供种子。

`Control::status().central` 报告最近一次尝试的状态。收到 `Succeeded` 或 `Failed(code)` 时，产品可在主机模式直接提交新请求。尝试仍在运行、正清理旧角色或正在进入维护时，重试返回 `Busy`。如果维护请求打断正在运行的尝试，结果为 `Interrupted`。运行器丢弃旧 GATT 客户端并排空 Host、HCI 和射频记录，再用新连接重新发现服务和订阅。旧业务写入的结果由调用方按产品协议核对。

#### 产品主机 GATT 会话

`CentralGatt` 接收 `GattEndpoint::new(service_uuid, characteristic_uuid)`，两项 UUID 均支持 16 位或 128 位。配置 `connect_ms` 作为打开连接的期限，`operation_ms` 分别限制 GATT Client 初始化、发现并订阅这一组操作，以及每次带响应写入。发现并订阅同一个具备 Write 和 Notify 属性的特征后，`Control::gatt().state()` 变为 `Ready`，会话继续接收通知，直到产品请求关闭、对端断开或需要退出当前角色。

| 回调操作 | 行为 |
| --- | --- |
| `queue_write(bytes)` | 复制一次最多 20 B 的负载，串行提交带响应写入。上一笔尚未完成时返回 `Busy`。 |
| `write_outcome()` | ATT 写响应记为 `Acknowledged`，ATT 错误记为 `Rejected(code)`。尚未交 Host 就结束时记为 `Cancelled`。已经交 Host 且结果未知时记为 `Uncertain`。调用方按产品协议核对业务结果。 |
| `take_notification()` | 按到达顺序取出最早的一条完整通知，最多缓存两条。队列满时丢弃新到的通知，超长值也会拒收，两者都计入 `dropped_notifications()`。该计数只覆盖此接口见到的通知。断线后丢弃旧连接中尚未交付的通知。 |
| `request_close()` | 等当前已交给 Host 的写入返回或超时，然后结束连接。OTA 请求可提前打断会话，释放旧订阅。 |

本入口使用 ATT MTU 23。写入超时后结束本轮会话，保留待核对的写入结果供回调读取，重连后重新发现并订阅。主机尝试的附加结果码为 53 初始化失败、54 服务发现失败、55 特征发现失败、56 属性不匹配、57 订阅失败、58 初始化或发现订阅超时、59 写入结果未知、60 客户端收到链路结束。

裸机和 FreeRTOS 共用此回调。正在扫描或尝试建链时，基带归还当前窗口后也采样一次本地事件。此处应只读取已收集的本地事件和提交意图，确保赶在下一窗口前返回。设置页或物理维护键、对端选择规则、随机源和电源条件由实际产品板接入。调试器仍可用既有状态符号及 `fr29dp_central_request` 做参考固件验收，旧取消命令经过同一请求处理入口。

基于 `14cbf18` 的板级本地控制变更通过 67 项 DP 主机测试。仅从机和主从配置各通过裸机与 FreeRTOS 构建，对每组分别构建普通 GATT 和签名单板启动镜像。两种角色同时选中时构建拒绝。签名单板启动镜像的 A 槽资源如下。Flash 为打包出的应用大小，静态 RAM 为 `.data` 和 `.bss` 之和，包含 FreeRTOS 的静态任务栈。

| 运行时 | 仅从机 Flash | 主从 Flash | 仅从机静态 RAM | 主从静态 RAM |
| --- | ---: | ---: | ---: | ---: |
| 裸机 | 116,180 B | 150,780 B | 1,148 B | 1,316 B |
| FreeRTOS | 119,428 B | 153,980 B | 35,256 B | 35,420 B |

离线运行 `fr29dp-board-local-control.h834ZcSs` 在裸机和 FreeRTOS 中分别用同一个模拟板级对象完成上电直进主机、GATT 发现和订阅。对端收到一笔带响应写入后暂不回复。一次模拟维护事件先由 `step` 采集，再由 `local_control` 消费。两版都先退出主机、清理旧链路，将未收到响应的写入报告为 `Uncertain`，随后才以从机开始 OTA 广播。签名上传断开后从 4,096 B 续传，首次 FINISH 即完成并触发复位。备用槽镜像逐字节一致，FlashEnv 和配置 A/B 保持不变。此路径模型最低栈余量为 17,708 B（裸机）和 11,572 B（FreeRTOS）。

用两份安装后的 NOR 快照分别再跑三种启动条件。有效对端配置时，新槽持久确认并关闭看门狗后，首个射频事件为主机扫描。未配置对端时，新槽同样确认，首个事件为从机广播。注入供电预检失败时，候选槽未确认、未提交主机请求，模拟看门狗复位后回到旧槽。实际板上的触控入口、空口、上电及栈水位待测。

记录 `fr29dp-local-maintenance.tFMWDRz7` 执行了带模拟本地输入的两种 ARM 镜像。主机只完成一个扫描窗口便进入从机维护，随后完成签名包的断连续传与 FINISH。有效连接期间提交的取消请求被忽略，上传仍能完成。断连后重新发出取消时，两版都恢复主机扫描，当前槽和启动日志回读一致。两份候选各验证一次正常确认和一次模拟供电自检失败回退，全部八份 NOR 快照的 FlashEnv 和配置 A/B 回读一致。

标准主从单板启动镜像为 145,316 B（裸机）和 148,540 B（FreeRTOS），各比维护退出回归增加 592 B。静态 RAM 分别为 1,300 B 和 35,404 B，与上轮一致。带模拟输入镜像的模型最低栈余量为 19,356 B 和 13,220 B。根仓库检查、DP 的裸机和 FreeRTOS 构建、FR8029D 主机回归及签名双角色构建、FR8026D BLE 构建通过。

记录 `fr29dp-local-peer.DTBYfgfI` 在两种运行时完成“主机问答、从机维护、取消挂起上传、选另一对端再跑主机问答”。两次建链参数由产品回调提供，模型逐字检查了对端地址和 `CONNECT_IND` 的种子字段。每轮均完成服务发现、带响应写入与 Notify。两版分别注入无效种子，确认仍处于从机维护，NOR 零擦写。另两次从主机扫描切入维护，完成签名包续传、FINISH、正常试启动确认及模拟自检失败回退。六份完整 NOR 模型快照的 FlashEnv 和配置 A/B 回读一致。

加入对端请求后，标准主从单板启动镜像分别为 145,460 B 和 148,692 B，增加 144 B 和 152 B，静态 RAM 与上一轮一致。双向切换模型的最低栈余量分别为 19,276 B 和 13,140 B。

记录 `fr29dp-central-retry.OJkTVXs9` 对裸机和 FreeRTOS 分别验证了正常断开、找不到对端，以及服务发现、订阅和带响应写入期间的对端断线。各场景直接重试并重新发现特征、写入和接收 Notify。重连后的特征句柄改变，注入的旧句柄 Notify 被忽略。两版另测了重试排队时、旧连接收尾时进入维护，以及运行中的主机尝试报告 `Interrupted`。随后又通过了 OTA 续传、FINISH、试启动确认和模拟失败回退。

加入原角色重试后的标准主从单板启动镜像分别为 145,484 B 和 148,708 B，增加 24 B 和 16 B。静态 RAM 仍为 1,300 B 和 35,404 B。原角色重试时模型最低栈余量分别为 19,284 B 和 13,148 B。

记录 `fr29dp-product-gatt.qAediyQS` 用带测试回调的两份 ARM 镜像分别运行八种场景。两种 UUID 各完成一次从外设主动通知、连续两次带响应写入，到每次写入后接收通知的会话。另覆盖服务缺失、属性不匹配、订阅失败、拒写后继续写入、响应超时，以及写入等待响应时切到 OTA 广播。八种场景和原有回显重试均保持 NOR 不变。两种运行时从主机扫描进入维护后也通过完整签名上传、断连续传、FINISH、试启动确认及模拟自检失败回退。OTA 模型快照的 FlashEnv 和配置 A/B 回读一致。

| 主从版资源 | 裸机 | FreeRTOS |
| --- | ---: | ---: |
| 标准启动镜像 | 149,812 B（+4,328 B） | 153,036 B（+4,328 B） |
| 标准镜像静态 RAM | 1,300 B（+0 B） | 35,404 B（+0 B） |
| 带测试回调的模型最低剩余栈 | 18,020 B | 11,884 B |

镜像变化与上一轮原角色重试基线比较。模型栈包含这轮主机会话和 OTA 场景，实机还需测最终应用与显示、触控并发时的水位及对端行为。

记录 `fr29dp-notify-burst.RjocFwRx` 复测同一个连接事件收到 ATT 写响应和 20 + 7 B 两条 Notify。故意延后产品读取时，修复前两版均丢第一条，修复后按序交付完整 27 B，队列丢弃计数为零。另在旧连接收到第一片、产品尚未取走时让对端断开。新连接重新发现、订阅后，产品只收到新一组 27 B。主机等待写响应超时、维护抢占和签名 OTA 断连续传、确认、回退均复测通过。

| 通知有序缓冲复测 | 裸机 | FreeRTOS |
| --- | ---: | ---: |
| 标准主从启动镜像 | 149,844 B（+32 B） | 153,076 B（+40 B） |
| 标准主从镜像静态 RAM | 1,300 B（+0 B） | 35,404 B（+0 B） |
| 本轮 ARM 模型最低剩余栈 | 17,996 B（−24 B） | 11,860 B（−24 B） |

增量与前一轮产品会话比较。仅从机两版的镜像大小和静态 RAM 与前一轮相同。模型覆盖的六份 OTA、确认和回退后 NOR 快照中，FlashEnv 和配置 A/B 与初始模拟内容逐字节一致。

### FINISH 确认与复位

板端只在对应 FINISH 回应收到链路层 ACK，并完成 Host 退场与射频调度清理后，请求软件复位。对端不确认终止时，由控制器有界停止旧连接。若 FINISH 丢 ACK，保持待安装记录并允许原签名包重放。即使 Host 已退出再重新进入维护，也只读回原候选来完成 FINISH，禁止新擦写。外部断电或复位若发生在安装日志提交后，启动管理器仍会按待安装记录试启动。

QSPI0 复用 FR802x 的 P25Q80 后端，命令和故障向量放在 SRAM，单次擦写前检查连接事件的时间窗口。参考预算为 80 ms 擦除、112 ms 日志写入。两项时间需在 DP 实板重新测量。

| 完整镜像换版 | 应用包 | 在线上传回归 | 新槽入口与回退 |
| --- | ---: | --- | --- |
| 裸机 A→B，仅从机→主从 | 141,768 B | 续传、FINISH、软件复位 | 自检通过后确认并再次广播。工厂校准校验失败时保持试启动，模拟看门狗复位后回 A。 |
| FreeRTOS B→A，主从→仅从机 | 118,788 B | 续传、FINISH 丢 ACK 后重连重放、软件复位 | 自检通过后确认并再次广播。工厂校准校验失败时保持试启动，模拟看门狗复位后回 B。 |

本轮回归共 26 个 GATT 模型场景和 4 个完整镜像启动交接场景。包括响应或终止未获 ACK、短窗口零擦写，以及重建维护实例后的 FINISH 零擦写重放。运行实际 ARM 镜像，模型替代射频、QSPI 命令、PMU、复位触发和 FreeRTOS 任务切换。记录编号 `fr29dp-activation.aOWgCfrx`。[OTA GATT 入口](src/ble_scan/ota.rs) · [FR8029DP OTA 回归](tests/ab_ota.rs)

| OTA 构建 | Flash 镜像 | 静态 RAM | ARM 模型最低栈余量 |
| --- | ---: | ---: | ---: |
| 裸机仅从机 | 115,524 B | 1,312 B | 21,156 B |
| FreeRTOS 仅从机 | 118,788 B | 35,420 B | 15,020 B |
| 裸机主从 | 141,768 B | 1,456 B | 19,404 B |
| FreeRTOS 主从 | 145,016 B | 35,560 B | 13,268 B |

静态 RAM 含 FreeRTOS 的 32 KiB 验收任务栈。裸机 OTA 镜像预留 38 KiB 主栈，FreeRTOS 另留 4 KiB 主栈。实际看门狗复位、供电中断和空口升级需继续验收。

### 可选单板启动

将 `ble-ota-unit-start` 与 `ble-gatt-peripheral` 或 `ble-gatt-dual` 一起编译。正常应用入口的首个心跳自动启动 BLE 运行器。两种参考镜像均以从机提供升级服务。接入实际板级对象的主从镜像可在第一次本地控制回调选用主机角色。主从版仍可在验收时按原调试入口切到主机。配置须随同一台设备的裸机或 FreeRTOS 镜像保留。

| 构建输入 | 要求 |
| --- | --- |
| `FR29DP_BLE_EVENT_TIMING` | 8 位十六进制，来自该板已验证的事件时序。禁止用空白、全 0 或全 1。 |
| `FR29DP_BLE_STATIC_ADDRESS` | 常规地址显示顺序的 12 位十六进制。每台分配一个有效静态随机地址，并复核分配表。 |
| `FR29DP_OTA_DEVICE_ID` | OTA 客户端用来重新找到本机的 16 位十六进制编号。换版、换角色和切换目标槽位时沿用同一个值。 |
| `FR29DP_FT_SHA256` | 本机 P25Q80 第一安全区 `0x1000` 起连续 160 B 原始 FT 记录的 SHA-256，64 位十六进制。 |

给每台设备编译时传入独立的发布公钥和编号。启动时先识别 P25Q80 并核对空闲写保护，再用 SRAM 命令只读 OTP。记录 CRC 错时报 12，FT 布局或参数不兼容时报 13，校验通过但与镜像绑定的摘要不匹配时报 46，NOR 配置、型号或保护状态不符合要求时报 42。任一失败都会阻止射频初始化和试启动确认。若控制器忙状态无法解除，停在 SRAM 故障入口，等看门狗或外部复位。

启用前需验证 ROM 或产品启动阶段已完成 CP/FT 相关的模拟供电初始化，并确认晶振、Flash 和射频板级参数。SDK v0.3.6 在应用入口前执行 `trim_cp_config`、`trim_ft_config` 和 `pmu_init`。首板需从真实断电上电验证这些前置条件，再检查实际广播、更新及回退。放量所需的单位身份分配和长期留存由产品的出厂流程管理。

运行 `fr29dp-unit-bound.5oiXFbF6` 使用裸机和 FreeRTOS、仅从机和主从、A/B 槽共 8 份实际 ARM ELF，执行 48 个启动模型用例。有效记录均从复位入口自动广播。错误 NOR 型号、异常保护、损坏 CRC、CRC 正确但摘要不符，以及 QSPI 持续忙均阻止广播。模型执行了 SRAM 命令指令，匹配记录固定发起 40 条 OTP 读命令，并核对所有启动用例的全片 NOR 一致。

裸机仅从机 A→主从 B 的 142,148 B 和 FreeRTOS 主从 B→仅从机 A 的 117,828 B 镜像各完成一次完整上传。6 个试启动模型用例覆盖两条路径的自动确认、CRC 错误回退和摘要不匹配回退。完整上传的模型最低栈余量分别为 20,812 B 和 13,268 B。

| 单板启动镜像 | Flash | 静态 RAM |
| --- | ---: | ---: |
| 裸机仅从机 | 114,556 B | 1,144 B |
| FreeRTOS 仅从机 | 117,828 B | 35,248 B |
| 裸机主从 | 142,148 B | 1,292 B |
| FreeRTOS 主从 | 145,348 B | 35,396 B |

### 单板启动的供电预检

FT 摘要匹配后、射频初始化前，通过 eFuse SISO 读取本机 CP 字。按 SDK v0.3.6 的 FR802x 参考电压档位换算基准、PKVDD/SRAM_PKVDD、BUCK/SYS_LDO 和 DLDO 配置，再只读比对 8 个 PMU 模拟寄存器。预检只操作所需的外设时钟和只读事务控制。除活跃的超时事务外，退出时恢复原时钟状态。依照 SDK 的访问约束，受 PWR 写使能门控制的寄存器留到板级供电验收。

| 首次错误码 | 含义 |
| --- | --- |
| 47 | eFuse 或 PMU 时钟未启用 |
| 48 | eFuse 正忙，或完成标志无法清除 |
| 49 | eFuse 读取超时 |
| 50 | CP 数据为空或参考电压字段不合法 |
| 51 | PMU 事务未完成 |
| 52 | PMU 配置与参考校准值不符 |

预检失败时跳过广播和试启动确认。试启动的看门狗按原约定保留。该检查覆盖参考档位的寄存器状态，CP/FT 初始化由 ROM 或产品启动阶段完成，实际电压和切换时序由首板测量。


运行 `fr29dp-power-check.85PzLpVj` 使用两种运行时、两种角色、A/B 槽共 8 份 ARM ELF，执行 96 个冷启动用例。匹配的 CP 和 PMU 配置可进入广播。时钟、忙、超时、CP 无效和两类 PMU 故障均阻止广播，各用例的全片模拟 NOR 内容一致。

裸机仅从机 A→主从 B 上传 142,764 B，FreeRTOS 主从 B→仅从机 A 上传 118,556 B。两轮分别覆盖断连续传和 FINISH 回包丢失后的重连；完整上传的模型最低栈余量分别为 20,804 B 和 13,268 B。8 个试启动用例覆盖两条路径的正常确认，以及 FT CRC 错误、FT 摘要错误和 PMU 校准不匹配引起的看门狗回退。栈水位与上电结果来自 ARM 寄存器模型。

| 单板启动镜像 | Flash | 较加入供电预检前 | 静态 RAM |
| --- | ---: | ---: | ---: |
| 裸机仅从机 | 115,308 B | +752 B | 1,144 B |
| FreeRTOS 仅从机 | 118,556 B | +728 B | 35,248 B |
| 裸机主从 | 142,764 B | +616 B | 1,292 B |
| FreeRTOS 主从 | 145,964 B | +616 B | 35,396 B |

### 角色打包复测

仅从机版从依赖图和 ELF 裁掉被动扫描探针、主动建链和 GATT Client。独立 `ble-scan` 探针和主从版继续编译扫描。两种运行时的 A、B 槽共 8 份签名镜像均可导出，选择两个角色同时打包时构建拒绝。

| OTA 构建 | Flash 镜像 | 相比上轮 | 静态 RAM | OTA 模型最低栈余量 |
| --- | ---: | ---: | ---: | ---: |
| 裸机仅从机 | 114,000 B | −1,524 B | 1,308 B | 21,020 B |
| FreeRTOS 仅从机 | 117,152 B | −1,636 B | 35,412 B | 14,908 B |
| 裸机主从 | 141,760 B | −8 B | 1,456 B | 19,404 B |
| FreeRTOS 主从 | 145,016 B | 0 B | 35,560 B | 13,268 B |

本轮记录 `fr29dp-role-packaging.Ds8QtRxX`。23 个 ARM OTA 模型用例和 4 个完整镜像试启动用例通过。裸机仅从机 A→主从 B 上传 141,760 B，FreeRTOS 主从 B→仅从机 A 上传 117,152 B，覆盖断连续传和 FINISH。两条路径分别验证正常确认和自检失败后的看门狗回退。模型同时核对目标槽和启动日志之外的 Flash，以及空闲写保护。运行栈水位和复位结果为模型数据，空口和供电仍待实机验收。

#### 两种出厂配置的容量核对

基于 `14cbf18` 和当前开发工作树，使用 `ble-ota-unit-start` 重新构建两种角色、两种运行时在 A、B 槽的序号 16、17，16 份均通过候选打包及清单长度、CRC-32 和 SHA-256 核对。32 轮 NOR 模型升级通过，覆盖角色换版、断连续传、确认和回退。另通过 11 项打包测试和 6 项本地维护测试。离线记录为 `fr29dp-role-ota.uDqQhrS7`。

| 参考镜像 | Flash 应用包 | 216 KiB 单槽剩余 | 静态 RAM | MSP 预留 | BLE 任务栈 / 空闲任务栈预留 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 裸机仅从机 | 116,276 B | 104,908 B | 1,148 B | 38 KiB | — |
| 裸机主从 | 150,892 B | 70,292 B | 1,316 B | 38 KiB | — |
| FreeRTOS 仅从机 | 119,524 B | 101,660 B | 35,256 B | 4 KiB | 32 KiB / 1 KiB |
| FreeRTOS 主从 | 154,092 B | 67,092 B | 35,420 B | 4 KiB | 32 KiB / 1 KiB |

表中为序号 17，A、B 槽大小一致。Flash 取打包后的应用载荷，静态 RAM 为 ELF 的 `.data` 和 `.bss` 之和，已包含 FreeRTOS 的两个静态任务栈。MSP 另行预留。栈水位、外设断开后的真实 OTA 重连和升级后的外设恢复仍由 FR8029DP 首板验收。

离线复测 `fr29dp-ota-role-pause.4NTFoSzy` 从参考镜像 16 升到独立产品入口夹具镜像 17。16 份 A/B 待签名制品均可导出，32 轮 NOR 模型覆盖同角色升级、两种角色互换、断连续传、确认和回退。仅从机的参考及产品配置依赖均排除扫描和主动建链，两种角色同时选中时构建拒绝。共用的 ROM 首启动镜像也已导出。主机退场和恢复已有指令模型记录，实际射频和 ROM 上电交接待首板验收。

#### 首板运行栈余量

用本轮实际运行的未剥离 ELF 生成读回命令。完成本轮负载后，在同一次停核中读取应用阶段、VTOR 和各栈区域。保留同轮 BLE、显示或 OTA 验收结果以及镜像和 ELF SHA-256。测试含复位时分段采集，复位后的栈填充会覆盖上一段水位。BLE 服务尚未返回时，外层心跳的水位变量可能仍是进入服务前的值。

```sh
stack_tool=devices/firmware/fr8029dp-bringup/tools/stack_watermark.py
nm=$(xcrun --find llvm-nm)
# FreeRTOS. These three minima come from the acceptance plan for this image.
limits=(--min-msp-bytes "$msp_min" --min-ble-bytes "$ble_min" --min-idle-bytes "$idle_min")
python3 "$stack_tool" "$elf" --nm "$nm" "${limits[@]}"
python3 "$stack_tool" "$elf" --nm "$nm" "${limits[@]}" --capture-dir "$captures"
```

第一条 Python 命令输出本 ELF 的 J-Link `savebin` 命令。在新的验收目录中执行对应的读回命令，再用第二条 Python 命令核对。工具从 ELF 确定预留区，核对 VTOR 是否指向本应用的向量表，以及应用是否处于裸机或 FreeRTOS 正常阶段。裸机读取 MSP。FreeRTOS 另读取 BLE 与 Idle 任务栈。报告给出每个栈的预留、仍保持填充值的低地址字节数及栈回读的 SHA-256。

独立产品固件沿用库的 `startup_status::record`。裸机初始化后、进入产品前台前记录 `BareRunning`。FreeRTOS 启动调度器前记录 `StartingScheduler`，进入应用任务后才记录 `FreeRtosRunning`。终止前由 `fr29dp_fail` 记录 `Fault(code)`。设备 CI 在两种运行时、两种角色和 A/B 槽的参考与独立产品 ELF 上都生成读回计划。[独立产品入口](tests/product-link/src/main.rs)

裸机只传 `--min-msp-bytes`。门槛以完整 4 B 字计算，在生成读回命令和核验回读时使用同一组数值。FreeRTOS BLE 任务最低 512 B，可以按产品预算提高。省略参数时沿用 BLE 512 B、MSP 与 Idle 各 4 B 的基础检查。计划和结果均列出 `minimum_free_bytes`，供验收核对。截短、完全未用过、已耗尽、低于所设门槛、运行槽错误或故障阶段的回读都会失败。回读对应的负载与覆盖时间以同轮日志为准。

离线记录 `fr29dp-stack-watermark.89ll8hTn` 用四份参考 ARM ELF 重跑显示、触控、PSRAM 和 BLE，每种完成 10 轮重连及 120 次写入和 Notify。裸机仅从机、主从的 MSP 模型余量为 21,692 B、17,380 B。FreeRTOS 仅从机、主从的 BLE 任务栈模型余量为 15,556 B、11,236 B。FreeRTOS 夹具执行真实的任务创建和 BLE 任务，调度由夹具接管，Idle 回读只涵盖初始化。另将一份回读的第 512 个填充字节改掉，工具报告 508 B 并拒绝通过。以上数值用于复核工具，产品实机水位待首板采集。

记录 `fr29dp-stack-thresholds.d15kt7QK` 重新核验了四次历史 ARM 模型的原始栈回读。各栈门槛等于回读余量时四组均通过，分别将任意一项抬高 4 B 时，八组均被拒绝。另用新链接的一份裸机 ELF 和一份 FreeRTOS ELF 生成读回计划，配合合成的栈字节复核命令行。同一门槛下少一个填充字节即少一个完整字，四项均被拒绝。

记录 `fr29dp-product-stack.K4Viclk9` 在 `14cbf18` 开发工作树复现了旧独立产品 ELF 缺少 `fr29dp_phase` 的问题。共享标记后，16 份实际 ARM ELF 都能生成栈读回计划。Cortex-M33 模型核对了裸机的运行阶段、FreeRTOS 的调度前和应用任务入口阶段，以及各镜像进入故障处理时记录的故障码。补测 POSIX `nm` 省略链接标签大小时的解析，以及缺少实际栈对象大小时的拒绝。整仓检查、两种角色的签名 OTA 续传确认与回退回归通过。最重的 FreeRTOS GATT Client 模型仍剩 760 B。产品板实际水位留待首板测量。

### 完整签名 OTA 矩阵

运行 `fr29dp-full-ota-matrix.CdZmLw0l` 使用实际 Cortex-M33 签名应用和启动管理器，覆盖两种运行时、A→B / B→A、当前与目标各为仅从机或主从的 16 种组合。每条路径在 4,500 B 处断连，重连后从 4 KiB 检查点续传到完整镜像。B→A 额外丢弃 FINISH 写响应的链路层 ACK，验证重连后重放。

16 条上传各从同一份完成态 NOR 分别试启动两次。正常路径持久确认新版并重新广播。PMU 预检失败路径保留未确认状态，再由模拟看门狗复位回到上一确认槽。裸机和 FreeRTOS 另各通过一条从主机扫描切到从机再完成 OTA 的联测，广播前确认原扫描槽已停。

裸机和 FreeRTOS 分别从新版确认后的 NOR 开始再次升级，也分别从看门狗回退后的 NOR 重试，4 条后继路径均完成上传、试启动确认和重新广播。独立回读检查覆盖 58 份 1 MiB 模拟 NOR 快照，FlashEnv 与配置 A/B 均保持原始字节。模型还检查了当前槽、保留区及恢复后的空闲写保护。

| 运行时 | 上传最低栈余量 | 正常确认最低栈余量 |
| --- | ---: | ---: |
| 裸机 | 19,404 B | 21,292 B |
| FreeRTOS | 13,268 B | 15,156 B |

整仓 `make check build`、显示默认和低内存联测、Mac 外设模型均通过。上述 OTA 和栈数据来自指令与寄存器模型。FR8029DP 实板的空口、上电及看门狗复位、NOR 耗时和栈水位仍需测量。

#### 主机正在写外设时进入 OTA

运行 `fr29dp-active-client-ota.0moaYFQY`（基于 `14cbf18` 的开发工作树）。裸机和 FreeRTOS 分别先发现服务、订阅并收到外设通知，再发送一笔 20 B 带响应写入。对端接收写请求但暂不返回 ATT 响应，此时由本地维护回调请求升级。主机尝试记为 `Interrupted`，原写入记为 `Uncertain`。每轮只观察到一笔原写入和一次旧链路终止，NOR 到 OTA 开始广播时仍与初始内容一致。

四轮 A→B 签名上传均在 4,500 B 处断线，再从 4 KiB 检查点续传。换到仅从机的两轮在首次 FINISH 后复位，保留主从的两轮丢弃首次 FINISH 响应的链路层 ACK，重连重放后复位。每份上传完成的快照都分别验证 B 槽确认并广播，以及模拟供电自检失败后由看门狗流程回退 A。12 份 1 MiB 模拟 NOR 快照独立核对启动区、FlashEnv、配置 A/B 和原 A 槽，均逐字节一致。模型的主从 OTA 最低剩余栈为裸机 17,396 B、FreeRTOS 11,260 B。实际空口、看门狗复位和栈水位仍由实板验收。

### OTA 维护退出回归

记录 `fr29dp-ota-handoff.9oIZWank` 执行实际的裸机与 FreeRTOS 单板启动镜像。每种运行时分别验证正常进入主机、旧应用带待安装记录重新进入运行器时拒绝启动主机和停止维护，以及旧射频角色释放后才发现写保护异常或待安装记录的情形。拒绝时继续广播 `FR29DP-O`，独立回读 1 MiB NOR 确认零擦写。解除注入条件后，重新请求可退出维护。

在连接仍有效时发出的取消命令立即清除，随后仍可断连续传整个签名镜像并完成 FINISH。另一次在上传挂起且连接已清理后发出取消，保留当前槽、启动日志和配置区。七个场景分别在两种运行时通过。

运行 `fr29dp-ota-offer-role.hgZSDkzo`（基于 `14cbf18` 的开发工作树）补验签成功到首个 `BEGIN` 之间的角色抢占。旧版裸机和 FreeRTOS 镜像在这段时间收到主机请求都会退出维护，客户端无法继续。修复版在相同注入时机保持从机，重连后上传并在 4,500 B 处再次断线，从 4 KiB 检查点续传至 `FINISH`。分别从完成态快照验证 B 槽试启动确认，以及供电自检失败后的看门狗回退。两种运行时在验签后、上传前本地取消均可退出维护，模拟 NOR 全片逐字节一致且零擦写。主机测试补验取消后旧签名重放被拒绝，重新提交并验签后可以开始上传。

| 运行时 | A 槽主从 Flash | 静态 RAM | 从机升级包 | 主从 OTA 模型最低剩余栈 |
| --- | ---: | ---: | ---: | ---: |
| 裸机 | 150,196 B | 1,316 B | 115,628 B | 17,940 B |
| FreeRTOS | 153,396 B | 35,420 B | 118,876 B | 11,804 B |

静态 RAM 包含 FreeRTOS 的 32 KiB 任务栈。测试使用实际链接的 ARM 镜像，射频、NOR、供电和复位由模型替代。整仓 `make check build`、DP 主机测试和现有 32 轮签名升级回归通过。两种角色和运行时的 DP ARM Clippy 通过，FR8029D 两种角色和运行时的签名构建及 A/B 回归通过。

两种运行时也各跑了一次从主机扫描转入维护，模型确认旧扫描已停止，设备随后广播 OTA 服务并完成完整签名包的续传和 FINISH。

用本轮镜像重跑完整签名矩阵，16 条上传和 32 个首次启动结果均通过。已经确认和回退后的后继升级各两条，也完成上传与确认。独立核对 60 份模拟 NOR 快照，FlashEnv 和配置 A/B 均保持原数据。根仓库 `make check build`、DP 全特性离线测试及各角色裸机和 FreeRTOS ARM 构建通过。FR8029D 签名 OTA 和 FR8026D BLE 的兼容构建也通过。

| 单板启动镜像 | Flash 应用包 | 静态 RAM |
| --- | ---: | ---: |
| 裸机仅从机 | 115,516 B（+208 B） | 1,148 B（+4 B） |
| FreeRTOS 仅从机 | 118,756 B（+200 B） | 35,256 B（+8 B） |
| 裸机主从 | 144,724 B（+1,960 B） | 1,300 B（+8 B） |
| FreeRTOS 主从 | 147,948 B（+1,984 B） | 35,404 B（+8 B） |

差值以完整签名 OTA 矩阵相同构建的 A 槽 ELF 为基线。静态 RAM 为 `.data` 与 `.bss` 之和，含 FreeRTOS 的 32 KiB 任务栈。维护退出回归的模型最低栈余量分别为裸机 19,380 B 和 FreeRTOS 13,244 B。实测仍由产品板验收。

## 可选 PSRAM 接口

在已核对供电和 QPI PSRAM 接线的 FR8029DP 上，构建启用 `psram` 的独立诊断镜像，通过调试器写入 `fr29dp_psram_command`。两条命令都会改写测试区域，须在装入素材或其他数据前运行。启用 `psram-display` 的镜像将 QSPI1 交给板级持有者，编译时移除调试器的 PSRAM 命令、状态及服务。Cargo 同时启用这两个特性时也执行这项隔离。

| 命令 | 执行内容 | 通过状态 |
| --- | --- | --- |
| `0x4d525350` | 冷校准，然后检查 2 MiB 容量、首尾地址及地址线别名。 | `fr29dp_psram_result = 2` |
| `0x57525350` | 冷校准后在可用区首尾写入并回读不同哨兵。关停 QSPI1 时钟，在下一个心跳恢复 QSPI1、重新校准并回读首尾。 | `fr29dp_psram_result = 10` |

`fr29dp_psram_result` 为 0 时等待命令，1 表示开始，7 表示首尾已回读确认且 QSPI1 时钟已关停。3 表示 DWT 计时不可用，4 表示冷校准失败，5 表示容量探测失败，6 表示探测或哨兵回读不一致，8 表示休眠准备失败，9 表示恢复或重新校准失败。控制器报告硬件故障时，`fr29dp_psram_fault` 保留原始故障位。`fr29dp_psram_gated_us` 用片内 DWT 记录停钟期间经过的 CPU 周期折算时间，按正常心跳调度完成一次间隔。冷校准、容量探测、休眠准备及恢复各用 20 ms 截止时间和 120,000 次轮询。休眠准备的哨兵写入、回读与关钟等待共用同一份上限。唤醒校准与两处哨兵回读也共用同一份上限。

该留存命令保持 PSRAM 供电，只门控 QSPI1。产品的系统深睡、PSRAM 供电保持及显示 DMA 排空需按板级接线另行验收。

QSPI1 驱动在系统时钟寄存器回读门控位。休眠关钟未生效时返回时钟错误，诊断状态为 8，缓冲访问关闭。冷初始化只在确认关钟后写入并回读时钟源及分频，重新开钟确认后才访问 QSPI1 控制器。产品可在故障解除后用原所有者冷初始化并重载素材。

记录 `fr29dp-psram-clock-readback.Br04T7KW` 在基于 `14cbf18` 的开发工作树复现了裸机及 FreeRTOS 的旧探针误报。模拟忽略关钟写入后，旧版先报告关钟完成，再报告留存成功。新版在休眠准备阶段拒绝，同一原实例在 Host 模型解除故障后可冷恢复。两份 Cortex-M33 ELF 共通过 22 轮，覆盖正常留存、冷启动关钟或分频写入未生效、休眠关钟未生效和唤醒开钟未生效。两版 SRAM 装载内容均增加 48 B，静态 RAM 分别为 28 B 和 2,388 B，正常路径的模型栈余量分别为 1,688 B 和 680 B，两项与修前一致。DP 主机和 ARM 构建、签名 OTA 与最重的 FreeRTOS GATT Client 栈回归通过。物理门控时序、PSRAM 供电留存及功耗继续按首板流程验收。

离线记录 `fr29dp-psram-shared-budget.rRAwhmSp`（基于 `14cbf18` 的开发工作树）。仅从机和主从的裸机、FreeRTOS 各跑正常留存和停钟故障两条路径。故障路径先用 8 次轮询耗尽准备预算，确认 QSPI1 保持启用。再用 40 次轮询在暖校准和首个哨兵读完后用尽恢复预算，确认第二个哨兵没有发起读取。两处超时后缓冲都不可访问。同一 PSRAM 实例冷恢复、重载素材后，四种镜像均完成局部绘制、触控和两轮 20 B BLE 写入及 Notify 回显。四种镜像还通过留存哨兵损坏后加载替代素材，以及读取超时后保持原像素的回归。独立 PSRAM 命令的裸机和 FreeRTOS 镜像另通过 14 个寄存器模型场景。小轮询额度用来验证边界，实际停钟及板级时序由实机验收。

记录 `fr29dp-psram-display-owner.KsAZ3i73` 在旧镜像中向裸机、FreeRTOS 分别提交两种调试命令，四个场景均覆盖预置素材的首尾字。新镜像在模型中持续运行三个心跳，素材首、尾及中间的测试字保持一致，未出现 QSPI1 复位或门控。独立诊断镜像复跑原有 14 个场景。设备 CI 检查两种运行时的独立诊断 ELF 含四个调试符号，叠加 `psram-display` 后四个符号全部移除。

四种仅从机／主从 × 裸机／FreeRTOS 的 A 槽联测镜像同时启用两个特性，均完成 PSRAM 素材绘制、触控恢复、10 轮 BLE 连接及 120 笔 20 B 写入和 Notify。对照仅启用 `psram-display` 的同配置参考镜像，同时启用两个特性后 Flash 可装载段差值为 −8 至 +8 B，静态 RAM 增量为 0 B。FreeRTOS 主从联测版本的最低模型栈余量为 11,060 B。

同一记录另跑了裸机仅从机和 FreeRTOS 主从的完整签名 OTA。两组均在断开后续传并确认 FINISH 后触发复位。上传、挂起和提交期间的显示与触控待办均未启动，备用槽和本次日志扇区之外的模型 NOR 区域逐字节一致。

### 从 PSRAM 读取显示素材

固件可用 `psram-display` 启用 `PsramSource`，由板级代码独占 QSPI1，初始化 PSRAM 并填充素材范围。板级绘制通过 `ReadAt` 借用已填充的范围，校准字位于可用范围之外。每个绘制分块根据当前射频窗口创建一份绝对截止时间和轮询预算，同一分块内的所有读取共用这份预算。

接入空闲熄屏时，可选用 [`PsramAssets`](src/panel_probe/psram_assets.rs) 管理一段独占素材区。`AssetLayout::new` 在编译期核对该区与两个留存检查字的位置。从 `start_reload` 开始按偏移连续提交 `write_next`。一块写入和逐字回读共用一份时限与轮询预算，只有全区逐块核对一致后才允许借用 `source`。调用方提供重载源和每次提交的大小。

面板完成休眠后可在独立射频窗口调用 `prepare_sleep`。唤醒时，供电确认且两个留存检查字匹配即可复用当前素材。供电未知、检查字不符或总线超时后，从偏移零冷重载。板级把 `is_ready()` 加入 `IdlePanel` 的 `PanelWork::Draw` 准入。重载期间可先推进面板命令与等待，首帧绘制和开背光等素材可用后再继续。单次预算须包含源读取、PSRAM 写入和回读，绘制预算须包含 PSRAM 读取、解码和 SPI 提交。

若 `prepare_sleep` 返回时钟错误，面板可维持熄屏，板级将素材标记为待冷重载。收到唤醒后，在射频窗口内调用原所有者的 `start_reload` 并分步写入和回读。通过 `is_ready()` 后才准入首帧绘制。素材待恢复时继续处理 BLE，重连和重新订阅可先完成。

需要逐字节确认留存时，板级调用 `wake_for_verification`。`Wake::Retained` 表示供电条件和两处检查字通过，此时素材仍不可借用。用原始素材的稳定副本，从偏移 0 在每个可用的射频窗口调用一次 `verify_next`。验证只读 PSRAM，覆盖整段后 `is_ready()` 才允许绘制首帧。遇到内容不符或超时，关闭素材访问并从偏移 0 冷重载。同一个窗口内的预算需包含原始素材读取与 PSRAM 核对。

离线记录 `fr29dp-verified-assets.3gIunnV0` 将素材区接到空闲熄屏、PSRAM 留存和 BLE 联测。仅从机和主从各用裸机、FreeRTOS 跑三种情况，共 12 轮。留存正常时复用原素材。留存字错 1 bit 或供电保留未知时冷重载替代素材，全区回读后才允许提交首帧。模型逐像素检查背光点亮前的画面。每轮在唤醒等待中断开并重新发现服务，NOR 全片一致。FreeRTOS 主从的最低模型任务栈余量为 13,308 B。Host 测试另验证块回读失败和写入、绘制预算耗尽会撤销素材。在实际产品板上还需按素材大小测量重载耗时和射频窗口。

记录 `fr29dp-retained-asset-verification.9fvUmpNB` 在两种角色和运行时的 Cortex-M33 联测中各跑四组。留存正常时只读核对全部 246 B 后重画。两处检查字完好、素材偏移 100 B 处有 1 bit 损坏时，分段检查拒绝旧素材，冷重载并回读验证后才开始首帧。检查字损坏和供电未知也走冷重载。16 组均逐像素核对唤醒首帧及开背光顺序，在唤醒等待中断开并重新发现 BLE 服务，NOR 全片一致。素材大小和每次 16 B 的核对块用于模型，产品预算按源介质、素材大小和实板射频窗口确定。

记录 `fr29dp-panel-gate-recovery.Je9W7MFQ` 用独立产品入口链接仅从机和主从的裸机、FreeRTOS 四份 ARM 镜像。每份在从机角色复跑正常留存、检查字损坏、供电未知、素材内容损坏和关钟未生效，共 20 轮。每轮逐像素核对冷启动和唤醒首帧，完成一次重连、重新发现和订阅，以及 3 笔带响应的 20 B 写入与原样 Notify。关钟故障的四轮均在素材不可借用、背光仍关闭时先回显，再用原 PSRAM 所有者冷重载。回读全部替代素材并完成首帧后才开背光，随后再回显一笔。模型 NOR 全片一致。触摸和射频对端由模型提供，FreeRTOS 调度由夹具接管。

| 独立产品联测镜像 | Flash 应用载荷 | 静态 RAM | 模型最低栈余量 |
| --- | ---: | ---: | ---: |
| 裸机 · 仅从机 | 125,084 B | 1,140 B | 21,908 B |
| 裸机 · 主从 | 160,916 B | 1,384 B | 19,484 B |
| FreeRTOS · 仅从机 | 128,276 B | 35,240 B | 15,764 B |
| FreeRTOS · 主从 | 164,052 B | 35,484 B | 13,340 B |

板级可用 [`RetentionProbe::new`](src/psram_probe.rs) 声明两个独占的 4 B 检查字及全部在用缓冲区。地址和缓冲区范围都从校准字之后的可用区算起。构造函数可在编译期检查对齐、越界、重复和重叠。释放当前 `PsramSource` 后，用同一个 PSRAM 所有者调用 `prepare` 写入和回读检查字，再关 QSPI1 时钟。确认 PSRAM 供电留存时调用 `wake`，同一份预算覆盖暖校准和两个检查字的回读。板级无法确认供电留存时传入 `Retention::UnknownOrLost`，返回 `Wake::ContentsLost` 后冷启动并重载素材。检查字用于抽查留存。固定地址的独立探针用于初始硬件验收。

记录 `fr29dp-retention-layout.ks0YxFt6` 在可用区首尾都放置素材，在两侧另选独占检查字。仅从机和主从的裸机、FreeRTOS 联测镜像各跑五种场景。正常留存后首尾素材一致，两个检查字分别损坏 1 bit 时均拒绝旧缓冲并冷启动重载。供电留存不明时跳过暖校准。绘制读到一半超时时保留原像素。20 组均通过触控、10 轮连接及 120 笔 20 B BLE 写入和 Notify，模型 NOR 全片一致。与上一轮同类联测夹具相比，Flash 增加 608–688 B，静态 RAM 增量为 0 B，FreeRTOS 主从最低模型栈余量为 11,060 B。独立诊断镜像的 14 个寄存器模型场景也通过。板级实际供电和恢复耗时待实测。

先把一个分块解码到调用方缓冲，读完并核对成功后才能提交 SPI。任一读取失败时丢弃该分块的解码结果。留存回读不一致或 QSPI1 超时会撤销驱动的缓冲访问权。板级使用原持有者重新冷初始化和填充素材，之后才能建立新读源。板级需要实测分块读出、解码、SPI 提交和超时恢复的耗时，并按操作安排射频窗口。

离线记录 `fr29dp-psram-display.15Wl20is` 在裸机和 FreeRTOS 的仅从机、主从 ARM 镜像上各跑三条路径。停钟后读取原素材并绘制四个像素。留存哨兵被改错 1 bit 时，确认缓冲无法再借用，再冷初始化并绘制新载入的四个像素。读取到一半时注入 QSPI1 超时，像素区保留原样。每条路径继续处理 I²C 地址 NACK、两次轻点及两轮 20 B BLE 写入和通知，模型中的 NOR 全片一致。

仅开启 `psram-display` 的 A 槽签名 OTA 参考镜像比同配置增加 24–40 B Flash，静态 RAM 增量为 0 B。下表测量实际使用 PSRAM、SPI 和 I²C 的同一离线夹具。FreeRTOS 栈水位来自 Heartbeat/BLE 任务，调度由模型接管。

| 离线联测镜像 | Flash | 静态 RAM（含 FreeRTOS 任务栈） | 模型最少剩余栈 |
| --- | ---: | ---: | ---: |
| 裸机仅从机 | 125,084 B | 1,148 B | 22,164 B |
| 裸机主从 | 161,052 B | 1,376 B | 17,532 B |
| FreeRTOS 仅从机 | 128,212 B | 35,256 B | 16,028 B |
| FreeRTOS 主从 | 164,268 B | 35,484 B | 11,396 B |

## 可选 SPI 显示传输

面板规格确认使用四线 SPI 后，板级 crate 可启用 `fr8029dp-chip/spi-master` 和 `fr8029dp-chip/gpio-output`。固件的 `spi-panel-probe` 已包含两项。裸机和 FreeRTOS 共用 [FR802x SPI0/SPI1 后端](../../chips/freqchip/fr802x/common/src/spi.rs)，依次接入 `moteframe_core::SpiWrite`、`panel_probe::GuardedSpiPanelBus` 和 `DcsDisplay`。板级依据面板规格定义供电、复位、片选和命令/数据引脚，并提供 SPI 时钟源和独立微秒计时。面板资料决定 SPI 模式、最高总线频率、地址偏移和命令序列。选择并口或 RGB 面板时，需接入对应总线后端。

QFN68 的 SPI0 写屏路径可直接用 [`Spi0WriteRoute`](../../chips/freqchip/fr802x/fr8029dp/src/board_resources.rs)。用 `Spi0WriteRoute::new(sck, mosi)` 声明一次引脚，编译期用同一对象的 `resources()` 做冲突检查。板级先安装 `critical-section` 实现并让 GPIO 片选保持非选中，再用该对象的 `claim` 启用 SPI0。入口选用 24 MHz 时钟源，设定分频和复位，等发送器配置通过后才将 SCK、MOSI 切为 AF3。板级提供独立微秒计时器、面板允许的总线速率、SPI 模式与超时。对象返回的 `Master` 可直接交给 `GuardedSpiPanelBus`。

片选和 D/C 使用同一套 [`OutputGpioRoute`](../../chips/freqchip/fr802x/fr8029dp/src/board_resources.rs) 声明并纳入板级 `validate`。板级为低有效片选先调用 `cs.claim(true)`，再接管 SPI0。用 `dc.claim(false)` 将 D/C 初始化为命令态，把两个输出和 `Master` 交给 `GuardedSpiPanelBus::new`。GPIO 驱动先释放输出、写入安全电平并回读，再设为推挽 GPIO 并打开输出。写入使用单 bit 原子置位和清零，回读时核对时钟、锁、复用、输出方向及锁存值。错误会沿 SPI 面板驱动返回。外部上拉和实际 CS 电压由产品板验收。

离线记录 `fr29dp-gpio-output.wScGG6oi` 在 Cortex-M33 寄存器模型中对 A、B、C 各验证 18 个正常和故障场景，核对相邻位与安全电平预装顺序。另模拟一次 CS 拉高失败。驱动报告锁存失败，下一条命令及像素写入均零 GPIO 和 SPI 访问。显式恢复 CS 并重建总线后，发送成功。

离线记录 `fr29dp-spi0-route.Py7Su4gJ` 覆盖四种镜像各六个场景。PA2/PA4 与 PA12/PB2 均通过寄存器回读、PSRAM 素材绘制、触控局部刷新与两轮 20 B BLE 写入和通知。测试核对同端口其余复用字段以及 I²C 后续接管。另注入时钟选择未生效、复位位不清、无效超时和控制器忙，四种镜像均在选中面板及改写 SCK/MOSI 复用前拒绝。复位等待最多 64 次轮询。

发送器启用前回读主控制、分频、DMA、发送位掩码和 SPI 中断使能。DMA 和中断须关闭，发送位掩码须为零。任一项不符时返回 `Spi0SetupError::Controller(Error::Configuration)`，不启用发送器，也不切换 SCK、MOSI 复用。SPI0 先回读 SCK、MOSI 的上拉、输入和开漏设置，再切换复用并回读。任一字段不符时返回 `Spi0SetupError::Pad`，并尝试还原本次修改的引脚字段。初始化失败后，若能确认 SPI0 门控已关闭，则恢复 SPI0 原先的时钟源和分频。若上一次复位仍在进行，重试会先等复位位清零，再发新的复位请求。板级在成功接管前保持片选为非选中。

离线记录 `fr29dp-spi-pad-readback.uLrkBlOr` 对四种 Cortex-M33 镜像各复跑十个场景。清除复用写入故障后重新接管，两条选脚路线均完成屏幕绘制、触控和两轮 20 B 回显。补充记录 `fr29dp-panel-route-retry.BfnVK6Qj` 注入时钟选择、门控、复位、发送控制器及引脚写入故障。七种场景在故障解除后均可重新接管，模型也核对了邻近寄存器字段、超时后待完成的复位和复用切换顺序。产品板还需测实际引脚波形和恢复时序。

记录 `fr29dp-spi-claim-check.hwxwdxP1` 在 Cortex-M33 上执行实际 SPI0 接管代码。正常轮询和非使用位回读非零的两组均能启用。RX DMA、TX DMA、发送位掩码或 SPI 中断关不掉的四组均在发送器未启用、引脚未切换时返回配置错误，模型回读确认 SPI0 已门控，原时钟源和分频已恢复。清除故障后在同一次运行重试，四组均完成接管。裸机、FreeRTOS 的仅从机和主从共四种显示构建通过。

与前一轮同类 PSRAM 显示夹具比较，接入实际 SPI0 选脚和初始化后增加 336–376 B Flash，静态 RAM 增量为 0 B。FreeRTOS 主从模型的任务栈最低余量仍为 11,396 B。该次尺寸对照由夹具提供片选、D/C 和背光。实际电气、启动和刷新时序由产品板验收。

一次写入等到 RX 排空、TX FIFO 空且移位器空闲才返回，随后由 `GuardedSpiPanelBus` 释放片选。驱动是同步轮询，单次调用有时限。超时后停止控制器并清空两侧 FIFO，板级重新取得总线并初始化面板后再刷新。片选保护以板级 CS 驱动返回的错误为依据。若片选释放报错，首次返回原事务的第一个错误。下一次命令或像素写入在访问 SPI、CS、D/C 前返回 `GuardedSpiError::RecoveryRequired`。板级关背光，收回控制器和引脚，确认片选回到非选中状态，再重新初始化并重绘完整首帧。选择 SPI 频率和刷新分块时，需在板上核对最长 BLE 服务间隔。

离线记录 `fr29dp-spi-expired-fifo.76jnJvSY` 在返回 FIFO 状态时推进时钟到截止时间，旧版随后还入队 1 字节。修复后在写入前复查截止时间，8 和 32 像素两种 Cortex-M33 模型均确认没有超时入队，片选释放，重新初始化后完整重画。正常绘制和部分像素发送后停顿超时也各通过两种分块。夹具 ELF 的 `.text` 增加 16 B，静态可写段仍为 0 B，模型栈峰值由 3,896 B 增至 3,904 B。裸机和 FreeRTOS 的两种角色均通过显示配置交叉构建。实际片选波形、射频窗口和产品栈水位待首板核对。

离线记录 `fr29dp-panel-select-recovery.UxUqlZZC` 用 8 和 32 像素缓冲各跑五种 Cortex-M33 场景，涵盖正常刷新、首帧和局部刷新的 SPI 超时，以及首帧和局部刷新的片选释放失败。四个片选失败场景都确认故障期间未切换 D/C、未发送后续命令或像素，背光关闭，板级恢复后完整首帧通过逐像素比对。同一模型夹具只更换传输适配器，可装载段增加 28 B，静态可写段大小相同。裸机和 FreeRTOS 的仅从机、主从四种固件均完成带 SPI 显示和 PSRAM 的构建。

熄屏时由板级关闭背光，再用 `DcsDisplay::suspend` 执行已验证的面板休眠序列。需要较长的稳定等待时，由运行时安排等待期间的 BLE 服务。唤醒时执行面板初始化或唤醒序列，重绑刷新会话并完成一帧重绘后再打开背光。触控若丢失当前接触，板级应先上报取消事件。

寄存器模型覆盖复位后的接管、SPI 模式与分频、计时回绕、截止时刻和超时，以及 RGB565 DCS 窗口和跨块传输。[显示与通信联测](../../../examples/device-foundation/tests/panel.rs)用 DCS 命令和 RGB565 数据重建模拟显存。单独改变选中项时，32 × 16 示例只刷新包住数字和色块的 30 × 10 区域。休眠时清空显存并取消旧触摸，唤醒后重绑会话并重绘首帧。默认和低内存配置均检查在两次像素写入之间接纳一条通知，以及休眠和唤醒等待期间处理收发。实际面板、触控、背光时序和 BLE 服务间隔待上板测量。

在 Cortex-M33 上链接同一合成示例时，增加数字和局部刷新后的 Flash 占用为默认 8,995 B、低内存 8,745 B，分别增加 328 B、316 B。示例持有的 RAM 仍为 860 B、652 B，最大单函数栈帧仍为 2,688 B、2,152 B。数据来自 `make device-foundation` 生成的 `target/device-foundation/report.json`。产品固件的任务栈水位由实机联合测试测量。

```sh
cargo test --locked --offline --manifest-path devices/Cargo.toml -p fr802x-common --features spi-master --lib spi::tests
cargo test --locked --offline -p moteframe-display --test stream
cargo test --locked --offline --manifest-path examples/device-foundation/Cargo.toml --test panel
cargo test --locked --offline --manifest-path examples/device-foundation/Cargo.toml --test panel --features small-memory
```



### 板级显示验收图案

参考固件库可启用 `spi-panel-probe`。板级按实际面板规格配置电源、复位、SPI 与控制脚，再经 `Master`、`GuardedSpiPanelBus` 接到 `DcsDisplay`。由板级向 `initialize` 提供确认过的命令和等待时间。图案入口复用同一个已初始化的显示对象，裸机轮询和 FreeRTOS 任务可共用。

- `Job::bars` 绘制整面八色条和四角方向标记。左上红、右上黄、左下青、右下品红，可同时检查色序和方向。
- `Job::fill` 向指定 (x, y, width, height) 区域写入纯色，可用于核对局部窗口和面板偏移。
- 每次 `step` 写一段单行像素，取调用方缓冲容量和 32 像素中较小值。每次返回后可以先处理 BLE，再继续下一段。显示写入报错会停止该绘制过程，此时重置传输并重新初始化面板，再从整帧重画。
- 只验收图案时，由调用方控制开关灯。板级背光和唤醒联测使用同一特性的 `BacklitPanel`，复用同一个分块绘制实现。

离线运行 `fr29dp-panel-wire.cp69bqoz` 将实际 FR802x SPI0 寄存器驱动、DCS 传输和图案入口链接到同一份 Cortex-M33 ELF。模型使用带偏移的 41 × 3 显存和合成的面板命令。4 个用例覆盖 8 / 32 像素分块各自的正常执行和部分写入超时恢复。两次完整图案和局部区域均逐像素核对，背光开启前首帧已经完成。

| 单块容量 | 独立像素缓冲 | 整帧、局部和唤醒共完成的分块 | 模型两次服务交接间最多 SPI 字节 |
| ---: | ---: | ---: | ---: |
| 8 像素 | 16 B | 39 | 27 B |
| 32 像素 | 64 B | 13 | 75 B |

SPI 字节包括地址窗口命令和像素。模型让 SPI 在部分像素出线后停滞，核对计时器回绕、超时退出、释放片选及重新初始化后的完整重画。故障板级复位和服务交接在模型里有独立事件。整仓 `make check build`、DP 离线测试和 ARM 裸机、FreeRTOS 构建、供应链检查均通过。实际 GPIO、面板显示、背光及 BLE 空口同跑仍由产品板验收。[图案入口](src/panel_probe.rs) · [离线边界用例](tests/panel_probe.rs)

局部数字验收使用 `BacklitPanel::show_digit((x, y), digit, scale)`。它在面板已亮且没有待完成绘制时排队一个白字黑底的 3 × 5 位图。每个点按整数倍放大，上一笔数字在同一范围内被覆盖。通过 `step` 按窗口分段写入，沿用现有故障关灯和重新初始化路径。矩形越界、比例计算溢出、数字不在 0–9 或面板正忙时直接返回错误。

#### 背光、熄屏和唤醒首帧

`BacklitPanel` 独占 DCS 显示对象和板级亮度回调。板级将初始背光设为关闭，并把 0 映射到关闭、1–255 映射到 GPIO 或 PWM。冷启动或唤醒时先关灯，再执行板级提供的 DCS 命令与等待。每次 `step` 最多画一段，整帧发送完成后才应用亮度。亮屏后可调用 `fill` 局部更新。熄屏先关灯再发休眠命令，待处理的分块随之取消。实际面板若要求额外等待扫描完成，由板级按该型号的时序安排背光。

显示传输失败会尝试关闭背光并停住当前探针。开灯或修改亮度失败也会尝试关闭。关闭动作若同样失败，结果保留两个错误。正常熄屏时若关闭失败，当次不发送休眠命令。恢复时调用方取回资源，确认背光关闭并重置传输，再用新探针重画。[背光探针](src/panel_probe/backlit.rs)

##### 使用产品画面作为首帧

用 `BacklitPanel::new_with_product_frame` 接入产品画面，冷启动和唤醒都沿用同一套面板命令及背光顺序。每次 `step_with_frame` 给渲染回调提供一段行坐标和等长的 RGB565 缓冲，最多 32 像素。调用方在整帧期间维持同一份画面数据，并填满每段缓冲。直接调用 `step` 时，如果还有产品像素待绘制，会返回 `FrameRequired` 并保留进度。

产品画面可从 `PsramSource` 等 `ReadAt` 来源按段读取。射频窗口预算计入素材读取、解码和 SPI 传输。素材读取或渲染返回错误时，故障分块的缓冲会被丢弃，背光保持关闭。恢复素材及板级资源后重新执行唤醒，从首段完整重画。整帧发送结束后才允许亮灯。参考色条继续用 `BacklitPanel::new`。[PSRAM 素材读取](#从-psram-读取显示素材)

离线记录 `fr29dp-product-first-frame.Au1jvY3U` 用 8 与 32 像素缓冲在 Cortex-M33 指令模型执行 8 轮，逐像素核对调用方画面。注入首帧、局部刷新 SPI 超时及渲染中途失败。渲染失败时，模型确认故障块没有拉低 SPI 片选，背光仍关闭，恢复后的首帧从第一块重画。

同一记录在裸机和 FreeRTOS 的仅从机、主从四份镜像上接通 QSPI1 → 素材解码 → SPI0。每组从模拟 PSRAM 读取两帧共 2,132 B，对应冷启动和唤醒，逐像素确认两次背光开启前的画面。每组 10 轮模拟重连和 120 笔 20 B Notify 回显均与板端 ACK 记录一致。模型最长 BLE 服务间隔为 180 µs，最低剩余栈为 11,228 B。实际面板、素材吞吐和栈水位由产品板验收。

##### 使用产品像素局部刷新

面板已亮且空闲时，用 `queue_product_patch(area)` 排队一个矩形，再在可用射频窗口内调用 `step_with_frame` 提供这一段的 RGB565 像素。回调收到的是屏幕绝对坐标。调用方在局部刷新结束前保持数据一致，并按一次素材读取、解码和 SPI 提交的耗时申请窗口。空矩形、越界和忙态请求直接返回错误。

渲染返回 `PanelError::Patch` 时查看 `partially_drawn`。为 `false` 时，原画面保留，修复素材后可重新排队。为 `true` 时，当前区域已写入一部分，固件会尝试关灯并停止绘制。若关灯也失败，错误中同时保留 `backlight_off`。由板级先恢复背光与数据来源，再从整帧重画。

离线记录 `fr29dp-product-patch.6W6bGJJM` 用 8、32 像素缓冲配置在 Cortex-M33 模型执行 12 轮，包含首块渲染失败保留画面、部分区域写入后渲染失败关灯和重画，以及 SPI 超时恢复。两条渲染故障路径均逐像素检查已有显存，并确认失败分块没有产生 SPI 事务。

同一记录在裸机和 FreeRTOS 的仅从机、主从四组签名测试镜像中，用 QSPI1 素材更新 4 像素局部区域。每组按两段写入 SPI0。模型逐像素核对局部内容和其余画面，并完成每组 10 轮重连和 120 笔 20 B 带响应写入及 Notify。最长 BLE 服务间隔为 180 µs，最低剩余栈为 11,236 B，均为模型值。

##### 可选 PWM4 背光

启用 `pwm-backlight` 后，可用 QFN68 的 PA4、PB4 或 PC4（AF5）。板级用 `Pwm4Route::resources()` 登记引脚及 PWM 单元，与 SPI0、调试接口以及外部 QSPI1 的实际 IO 一并校验。示例把 SPI0 放在 PA2/PA4、背光放在 PB4。实际接线需要确认灯驱动的有效电平、允许的 PWM 频率，以及复位和时钟丢失期间维持关闭的电路。

板级按实物传入 `BacklightConfig::new(频率上限, ActiveLevel)`，用 `Pwm4Route::claim` 初始化。入口用 24 MHz 源，在关闭状态核对 PWM 配置及选脚的电气字段，再切换并回读引脚复用。引脚回读失败时尝试还原原有字段，PWM4 保持关闭对应的电平。返回的 `Pwm4Backlight` 可由 `BacklitPanel` 的 `move |level| pwm.set_level(level)` 闭包独占。亮度 0 和 255 分别对应固定关灯与全亮，并停止这一组 PWM 计数器。中间档通过组内同步更新改变占空比。设置非零亮度前先核对 PWM 周期、分频和通道配置。中间档写完比较值后，再回读核对更新位和比较值，随后打开波形输出。请求关灯时，只要 PWM 时钟可用，就先尝试强制输出关闭电平，再回读检查。

离线记录 `fr29dp-pwm-backlight.hkSTj15m` 在四份 Cortex-M33 镜像上各测高有效、低有效和时钟无法启用。两种有效电平均核对 0、1、64、128、255 档、休眠前关灯和重新绘完首帧再开灯，并完成触控、重连及两轮 20 B 写入和 Notify。注入时钟拒绝时选脚保持原样。实际 PWM 波形、光强、熄屏功耗和背光上电行为待板级验收。[选脚声明](../../chips/freqchip/fr802x/fr8029dp/src/board_resources.rs) · [背光入口](../../chips/freqchip/fr802x/fr8029dp/src/pwm_backlight.rs)

补充记录 `fr29dp-panel-route-retry.BfnVK6Qj` 对高有效和低有效分别模拟开漏字段和 PWM 复用写入未生效。四种场景均返回引脚错误，PWM4 保持关闭，清除故障后同一选脚可重新接管。开漏字段回读失败时没有尝试切换 PWM 复用。

同一记录用 A 槽签名 OTA 镜像复跑模拟面板、触控和 BLE。仅从机与主从各用裸机和 FreeRTOS 完成 10 轮连接及 120 笔 20 B 带响应写入和 Notify。四组的板端 ACK 记录与模拟客户端一致，最大服务间隔均为 180 µs。与上一轮同类模型镜像相比，Flash 可装载段增加 576–712 B，静态 RAM 一致。FreeRTOS 主从版在这段联测中的最低剩余栈为 11,060 B。板级电气、BLE 空口和实测栈水位待首板验收。

离线记录 `fr29dp-pwm-enable-order.IefXJhkf` 用 Cortex-M33 指令与寄存器模型复现了旧驱动在周期异常时先写入全亮电平、随后才报错。修正后 30 个场景通过，覆盖高有效、低有效，全亮与 PWM 中间档，时序字段改变及比较值写入未生效。模型逐次核对故障时没有发出新的亮灯指令。原本已经亮屏时仍可请求关闭，恢复寄存器配置后可以重新设置亮度。

同一记录还用四份 A 槽参考镜像复测完整首帧、局部刷新、熄屏和唤醒。仅从机和主从各用裸机与 FreeRTOS 完成 10 轮模拟重连，每组的 120 笔 20 B 写入与 Notify 在模拟客户端和板端 ACK 记录间逐轮核对。模型最长 BLE 服务间隔为 180 µs，最低剩余栈为 11,252 B。实际面板波形和空口仍待板测。

同一套显示、触控和 BLE 离线镜像用亮度回调做对照。接入 PWM4 后，各镜像的 Flash 可装载段和静态 RAM 如下。栈余量来自 ARM 模型的对应路径，单位为 B。

| 镜像 | Flash（占位回调 → PWM4） | 静态 RAM（两组一致） | 外设角色栈余量 | 主机角色栈余量 |
| --- | ---: | ---: | ---: | ---: |
| 仅从机 · 裸机 | 126,580 → 127,988 | 1,148 | 21,636 | — |
| 仅从机 · FreeRTOS | 129,692 → 131,100 | 35,256 | 15,500 | — |
| 主从 · 裸机 | 162,924 → 163,988 | 1,376 | 19,284 | 17,412 |
| 主从 · FreeRTOS | 166,076 → 167,180 | 35,484 | 13,148 | 11,276 |

离线运行 `fr29dp-backlight-lifecycle.wiVTn5Bq` 在真实 Cortex-M33 指令上运行 FR802x SPI0、DCS、背光探针和 HCI 窗口准入，合成 41 × 3 画面。8 / 32 像素缓冲各跑正常、首帧部分写入故障和亮屏局部更新故障，共六轮。模型逐像素核对 14 次背光开启前的整帧，故障时核对先关灯再复位。累计 204 次窗口不足均未拉低 SPI 片选。GPIO 亮度及关闭失败另由 Host 测试覆盖。

同类离线夹具的可装载段合计由 6,417 B 增至 6,769 B，静态可写段均为 0 B。正常路径的模型栈触及量均为 3,864 B，新探针异常路径最大为 4,048 B。两份 ELF 都包含独立的模型 HCI 和 SPI 测试代码。正式固件的背光、电流、显示时序与 BLE 任务栈需用产品镜像实测。

##### BLE 连接期间的分步休眠和唤醒

同一前台循环可以用 `begin_sleep` 和 `begin_wake` 取得转换句柄。入口先关闭背光。此后每轮先服务 HCI 和 Host，再向句柄传入新读的单调微秒值。每次最多发一条 DCS 命令，发之前才调用准入回调。连接中可用 `hci.work_window_us() >= command_budget_us`，同时检查 OTA 和角色切换状态。预算计入该序列最长命令的 SPI、GPIO、超时清理和抢占开销。

句柄报告 `Waiting { until_us }` 时，循环可安排下一次检查并继续处理 BLE。等满后若射频窗口还不足，继续延后本条命令。完成唤醒才排队绘制整帧，绘制完才开灯。总线错误、时钟倒退或取消转换会保持背光关闭，调用方先恢复硬件再开启新序列。同步的 `wake` 和 `sleep` 仍可用于射频空闲时的板级初始化。

由 `BoardWork` 对象持有面板时，使用 `into_sleep` 和 `into_wake` 把面板及背光所有权移入 `OwnedPanelTransition`。回调每轮借用该状态推进一次，直到完成再调用 `into_panel`。准入闭包可用 `window.run(command_budget_us, || ()).is_some()` 申请本轮操作机会，申请成功后由转换对象立即发命令。等待中断线时保留转换和截止时间，重连后重新取得窗口再推进。提前取回面板会标记为故障。启动失败返回面板及原错误，便于板级收回资源。[通用分步序列](../../../crates/moteframe-display/src/sequence.rs)

离线运行 `fr29dp-stepped-panel.3Wx1KLE0` 使用带 120 ms 等待的合成 DCS 序列，并在每次回放的同一条模拟连接上处理 ACL。六轮 Cortex-M33 回放共完成 94 次 ACL 收发及发送额度归还。44 次面板命令因窗口不足而延期，模型逐次确认 SPI 片选保持空闲。还覆盖首帧和局部刷新超时后的重画。Cortex-M33 上转换句柄占 64 B。基于 `14cbf18` 的开发工作树通过整仓 `make check build`、显示回归和 DP 主从、仅从机的裸机与 FreeRTOS 构建。产品板仍需核对面板规定的等待、真实 BLE 保连及组合镜像的栈水位。

记录 `fr29dp-panel-callback.ZwPdOGAm` 将拥有面板的闭包接入四种 FR8029DP ARM 镜像。模型逐像素核对色条、局部更新、休眠及第二次完整首帧。四种组合均测试在睡着后断线，以及在第二轮唤醒命令已经发出、120 ms 等待还在进行时断线。重连后沿用原截止时间，首帧完整后背光才打开。两种运行时还验证主机保持连接时，等待期间各完成两次带响应写入和 Notify。各轮无 NOR 擦写。默认参考镜像的 Flash 和静态 RAM 无增量，接入模拟面板后的最低剩余栈为 17,764 B（裸机主从）和 11,628 B（FreeRTOS 主从）。实际面板的供电、休眠和唤醒时序仍需板测。

##### 空闲熄屏与触摸唤醒

用 [`IdlePanel`](src/panel_probe/backlit/idle.rs) 持有初始关闭的 `BacklitPanel`，传入实际面板的两条命令序列和非零空闲时限。在裸机和 FreeRTOS 的 `BoardWork::step` 中，把 `window.now_us()` 提供的本轮单调微秒时间连同新触摸事件交给 `IdlePanel::step`。板级只在收到一次新的可信输入时传 `touched = true`。持续按住和读数异常由触控层处理。

应用先更新场景，再调用 `IdlePanel::invalidate(area)`。显示层把等待中的区域合并成一个包围矩形，只在获得 `PanelWork::Draw` 窗口时提交一段像素。渲染器按当前场景填满这一段，包括不相邻的更新之间的像素。刷新进行中收到的请求留给下一次局部刷新。屏幕休眠时也可记录更新，采用产品首帧的面板会在下次唤醒时全屏重画。首段之后发生的变化仍保留给局部刷新。首个局部段渲染失败且未写屏时，可以在下一个窗口重试。SPI 失败或局部写了一部分后渲染失败，走原有熄灯、恢复和全屏重画流程。

准入闭包为 `PanelWork::Backlight`、`Command`、`Draw` 分别使用本板最坏耗时，通过 `window.run(budget, || ()).is_some()` 申请一次机会。绘制预算覆盖素材读取、分块写入和首帧完成时的开灯。一个触控事务已用掉窗口时，仍可交付事件，显示操作等下一次 BLE 回调。

如果屏模组要求写完首帧后再稳定一段时间，对 `IdlePanel` 调用 `with_first_frame_settle(NonZeroU32)`。参数是面板规定的最短微秒数。冷启动和触摸唤醒都从下一轮确认上一笔像素传输已完成时起算。等待期间照常推进 BLE，显示保持暗屏，时限到达后另用 `PanelWork::Backlight` 申请开灯窗口。窗口不足或 BLE 短时断开时保留原截止时间。空闲熄屏计时从实际开启背光开始。

首帧可见后开始计空闲时间。到期同一轮收到新触摸会刷新期限。休眠开始后先断背光，执行命令并等满面板规定的时间。中途收到的触摸会保留，休眠序列结束后再唤醒并重画整帧。出错时取回板级资源，按背光和传输恢复流程处理。

离线记录 `fr29dp-idle-panel.4NMKSPrU` 把这一入口接到四种 A 槽 ARM 联测镜像。每种分别在完全休眠后、第二次唤醒等待时模拟断连，两轮均重新建链并发现服务，模型逐像素确认两次首帧都完成后才开灯。8 轮均在首帧后达到模型设定的 30 ms 才熄屏，模拟 NOR 全片一致。FreeRTOS 主从的最低模型任务栈余量为 13,380 B。Host 回归另外覆盖到期时的新触摸、窗口不足、首帧写入故障和时钟倒退。实际触控唤醒、面板延迟、空口和熄屏电流待首板验收。

离线记录 `fr29dp-first-frame-settle.GLG7c1CJ` 在 `14cbf18` 开发工作树上，用两种运行时和两种角色的 Cortex-M33 镜像各跑两轮。模型把首帧后的最短稳定时间设为 120 ms，逐像素验证冷启动和唤醒的整帧，并核对开灯均经过下一次允许的窗口。每种组合另在第二次开灯前断连，重连后沿用原截止时间，重新发现服务。全片模拟 NOR 一致，最低 FreeRTOS 模型任务栈余量为 13,428 B。主机回归覆盖时钟倒退、截止时间溢出及到期后窗口不足。DP 主机测试、Clippy、裸机和 FreeRTOS ARM 构建及整仓 `make check build` 通过。120 ms 是模型参数，产品的等待值和背光波形仍需按屏模组验收。

离线记录 `fr29dp-coalesced-refresh.W61N64n7` 在同一基线上复测裸机、FreeRTOS 的仅从机和主从四种 Cortex-M33 镜像，共八轮。前一次局部刷新首段写完后连续提交两块变化，并拒绝接下来五个绘制窗口。模型逐次确认 SPI 没有继续传输，恢复绘制后逐像素核对合并后的区域及其外部画面。每轮随后完成 BLE 重连、重新发现服务和唤醒整帧，全片模拟 NOR 一致。模型最低剩余栈为裸机 19,540 B、FreeRTOS 13,404 B。触摸响应、实际刷新耗时、BLE 保连和最终组合镜像栈水位待产品板实测。

### 显示与 BLE 服务间隔

离线运行 `fr29dp-display-timing.ZVxsVhLa` 通过真实 `SpiPanelBus` 发送 DCS 命令，再用 SPI 显存模型核对色条和唤醒重绘。8 MHz 线速模型另给每次控制脚操作计入 1 µs。默认 32 像素分块的首帧最大 BLE 服务间隔为 89 µs，低内存 8 像素分块为 41 µs。休眠和唤醒等待每 100 µs 服务一次，两种配置均测得全程最大 104 µs。模型中恰好 104 µs 通过，注入 105 µs 就超限，时钟倒退或整轮停走也无法通过。

两种缓冲配置的计时器分别编为 Cortex-M33 ELF，各执行 6 个指令模型用例。整仓 `make check build` 和两种配置的面板测试通过。

产品联调时，将 [计时探针](../../../examples/device-foundation/src/timing.rs) 接到实际 BLE 服务入口。由板级提供连续单调的微秒读数并在开始前设置门槛，分别记录服务间隔、链路错误和对端通知序号。这里的耗时是合成 SPI 和等待模型结果。实际总线频率、CPU 时间、唤醒时序和空口尚待在产品板测量。

#### 独立产品工程接入射频运行器

产品工程将 `fr8029dp-bringup` 作为依赖，选择 `ble-gatt-peripheral` 或 `ble-gatt-dual`，并实现 `BoardWork`。在完成 FR8029DP 启动后，由裸机前台或 FreeRTOS 的单个 BLE 任务持有同一个板级对象，调用 [`radio_runtime::service`](src/radio_runtime.rs)。这个入口与本参考固件共用 BLE Host、控制器、射频和签名 OTA 路径。启用 `ble-ota-unit-start` 时，首次调用按打包角色启动 GATT。产品按同一入口传入真实显示、触控和本地维护状态。

独立固件直接依赖本包时，可转交 Cargo 暴露的启动汇编和逐行链接参数。参数带有本次选定的槽位、内存布局以及可选的 FreeRTOS 内核和桥接对象。设备 CI 使用 [独立产品夹具](tests/product-link/src/main.rs) 检查这条路径。下面是只有一个固件目标的产品工程的 `build.rs`。

```rust
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::var("DEP_FR8029DP_BRINGUP_APP_LINK_ARGS")?;
    let startup = env::var("DEP_FR8029DP_BRINGUP_APP_STARTUP")?;
    println!("cargo::rerun-if-changed={args}");
    println!("cargo::rerun-if-changed={startup}");
    for arg in fs::read_to_string(args)?.lines() {
        println!("cargo::rustc-link-arg={arg}");
    }
    println!("cargo::rustc-env=FR29DP_APP_STARTUP={startup}");
    Ok(())
}
```

产品入口用 `core::arch::global_asm!(include_str!(env!("FR29DP_APP_STARTUP")), options(raw));` 引入启动向量。产品提供 `extern "C" fn fr29dp_main() -> !` 和 `extern "C" fn fr29dp_fail(code: u32) -> !`，均以 `#[unsafe(no_mangle)]` 导出。裸机从 `fr29dp_main` 进入产品前台。FreeRTOS 从这里启动 `fr29dp_start_scheduler`，由桥接调用产品导出的 `extern "C" fn fr29dp_heartbeat_task(parameter: *mut core::ffi::c_void) -> !`。启用 A/B 后，槽位身份由依赖按构建配置放入镜像，可直接用既有工具检查和打包。

产品负责确认时钟、板级初始化和自己的任务行为。由一个前台持有射频资源。启用 OTA 时 QSPI0 与启动看门狗也归该路径管理。回调通过 `WorkWindow` 使用自己的总线资源。射频入口可能持续到验收主动断开、复位或故障。

`WorkWindow::now_us()` 返回本轮射频服务采样的 64 位微秒时间。产品可以用同一时间戳驱动熄屏、唤醒和触控超时。射频循环推进时间时，即使本轮空间不足、SPI 或 I²C 操作被延后，下一轮回调仍能获得新的时间。主机、从机及暂停上传时的取消输入使用同一时基。射频计时停止的时间不计入，重新进入服务后沿用之前的累计时间。这个时间戳只用于前台状态机，SPI 和 I²C 的操作超时仍需各自读取实时计时源。

离线记录 `fr29dp-board-service-clock.ttbASMRF` 用 `WorkWindow::now_us()` 直接驱动面板状态机。裸机和 FreeRTOS 的仅从机、主从四种镜像各回放两轮。每轮让 DWT 计数器跨过 32 位回绕点，板级时间持续递增；按模型设定的 30 ms 空闲期限熄屏、120 ms 首帧稳定时间开灯。第二组在唤醒稳定期间断线，重连后继续沿用原截止时间。8 轮均逐像素核对首帧和局部更新，FreeRTOS 模型最低任务栈余量为 13,396 B。独立产品夹具的八种运行时、角色和槽位组合均完成链接。模型中的期限与调度用于复核软件路径，实际屏幕和触控时限仍由产品板确定。

离线记录 `fr29dp-product-runner.mvzkPhjM`。在 `14cbf18` 开发工作树上，独立的裸机 ARM 工程分别链接仅从机和主从镜像，并用各自的板级计数确认 `BoardWork::step` 被调用。仅从机通过连接和重连，主从通过往返切换及主机写外设期间转入维护。参考固件另构建 8 份签名应用及启动管理器。四组完整签名上传各验证正常确认和预检失败回退，覆盖裸机、FreeRTOS、两个槽方向及两种角色互换。模型的保留区一致。DP 主机测试、ARM Clippy 和整仓 `make check build` 通过。当时只验证了独立裸机工程。

离线记录 `fr29dp-external-signed.uqsshRLq`。基于 `14cbf18` 的开发工作树，独立产品夹具从带空格的构建目录链接 8 份 ARM 镜像。裸机和 FreeRTOS 的仅从机、主从镜像各生成了两个发布序号，每种运行时及角色使用本轮指定的 A 或 B 槽。打包预检通过，FreeRTOS 中断向量指向内核处理函数。4 组完整上传覆盖两种运行时、A→B 和 B→A 以及角色双向换版。正常启动各执行一次产品试启动自检后确认，供电预检失败各回到旧槽。模型回读保护区一致。产品夹具最低模型栈余量为 FreeRTOS BLE 任务 10,788 B，实际调度、射频和板载显示仍要在产品板验收。

离线记录 `fr29dp-scheduler-model.oSarc75F` 补验了独立产品 FreeRTOS 镜像中的实际内核指令。Cortex-M33 模型提供异常入口、返回和节拍触发，镜像里的 SVC、PendSV、SysTick 和 FreeRTOS 任务选择代码正常执行。BLE 任务延时后切到 Idle，下一节拍恢复 BLE 任务。两组完整签名上传在首轮广播、首次擦除和页编程阶段各安排一次节拍，后两次均等中断解屏蔽、向量恢复到当前应用槽后才执行。A→B 和 B→A 的 FINISH 回读与前次模型逐字节一致。四组后续启动分别验证正常确认和供电预检失败回退，最低模型 BLE 任务栈余量为 10,780 B。本轮另补齐上一轮未覆盖的四个槽位配置，清单合计覆盖两种运行时、两种角色与 A/B 槽的八种组合。仅从机与主从的 FreeRTOS 固件在补测的对侧槽也通过了 BLE 任务、Idle、BLE 任务的调度验证。实板节拍、射频时序及显示触控仍待产品板验收。

#### 按射频窗口调度屏幕和触控

主机与从机连接都可以通过 [`HciController::run_in_work_window`](../../crates/ble-controller/src/hci.rs) 安排需要已连接的同步操作。主机用原生时钟计算下一次基带提交和链路监督到期中较早的期限，额外留两个粗时钟刻度给相位误差及返回射频服务。OTA Flash 操作使用这条已连接路径。

参考固件在启动时调用 `startup_board_work`，由返回的 `BoardWork` 对象持有板级待办、显示游标和独占的外设资源。裸机前台与 FreeRTOS BLE 任务共用该接口。每轮先推进 HCI、Host 及 GATT 或 OTA 应用，再在角色稳定且 OTA 空闲时调用 `step`。上传挂起、待安装和介质状态不明时暂停 `step`。主从版在断线挂起时可单独[读取本地取消输入](#主从版的本地维护接口)。已处理的角色切换请求优先于板级待办。

闭包使用 [`WorkWindow::run`](src/board_work.rs) 执行 **一段** `Job::step` 或 **一笔** I²C 写后读。它在准入时重新取窗口。等待连接或重连时，可用下一次广播提交前的空档，再预留两个粗时钟刻度。若控制器已初始化、射频和 HCI 队列均空，参考固件给一项板级操作最多 2 ms。扫描、建链同步、已提交的基带事件和等候 Host 消费的事件都不给预算。返回 `None` 就保留待办与游标。一次准入即耗尽本轮机会，操作报错也要等下一轮 BLE 服务后再试。参考固件的默认回调为空，产品板接入时提供实际总线和面板、触控配置。

预算由板级给出，计入 CPU、GPIO、总线、超时、清理和任务抢占。一个最多 32 像素的 DCS 分块可能调用六次 SPI 写入，不能直接把单次 SPI 超时当作整个分块的耗时。触控的事务上限与故障后的总线恢复分别预算。实板未测得上限前，离线模型的预算只用于验证调度边界。

离线运行 `fr29dp-display-ble-window.foIMaDgG` 将真实 Cortex-M33 指令的 HCI 准入、FR802x 主机日程和 SPI/I²C0 驱动接到合成总线。8 / 32 像素各测正常刷屏和部分写入超时，总计 118 次预算不足的分块均未触发片选。I²C0 两条引脚路由各测正常、超时、停钟，共 10 次预算不足均未启动新事务，窗口充足后可继续。SPI 故障后仍执行显式复位与整帧重画，I²C 故障后显式恢复并只生成一次新点击。

基于 `14cbf18` 的本轮工作树通过整仓 `make check build`、设备工作区默认和全部特性测试、DP 仅从机／主从／独立 GATT Client 的双运行时构建。四种仅从机／主从 × 裸机／FreeRTOS 的 B 槽 OTA 镜像也通过链接检查。12 轮独立 BLE 回放使用实际参考镜像，覆盖断开重连、Notify 重传和角色切换。实际主从连接下的时序、应用帧率、栈余量和掉线率留待产品板联合验收。


记录 `fr29dp-board-work.jw1sYpR3` 将模拟板级对象接到实际 FR8029DP ARM 固件的回调。仅从机和主从版各用裸机与 FreeRTOS 运行一次。每次先注入不足预算，分别确认没有拉低 SPI 片选和没有发起 I²C 地址阶段。预算充足后在不同 BLE 服务轮次完成一块 DCS 局部绘制和一笔 I²C0 写后读，逐字节核对像素和模拟触点数据。主机连接仍通过带响应写入及 Notify。主从两版在处理切换到 OTA 的请求后停止板级回调。四份带 SPI 模型的 OTA 固件在上传期间也停止回调，签名包断连续传、试启动确认和自检失败回退均通过。12 份模型 NOR 快照的 FlashEnv 与配置 A/B 一致。

| 固件 | 标准启动镜像 | 静态 RAM | 带测试回调的 ARM 模型最低剩余栈 |
| --- | ---: | ---: | ---: |
| 仅从机裸机 | 115,668 B（+88 B） | 1,148 B | 20,692 B |
| 仅从机 FreeRTOS | 118,916 B（+88 B） | 35,256 B | 14,556 B |
| 主从裸机 | 149,884 B（+40 B） | 1,300 B | 17,932 B |
| 主从 FreeRTOS | 153,108 B（+32 B） | 35,404 B | 11,804 B |

镜像和静态 RAM 使用标准单板启动配置比较，静态 RAM 未增加。模型栈从这轮 SPI、I²C0、BLE 及 OTA 场景取最小值。实板仍需测量屏幕操作与 I²C 的实际最坏耗时、BLE 空口和组合镜像栈水位。

##### 整帧刷新的离线预算

记录 `fr29dp-full-frame-sh18tfuw` 以 `14cbf18` 上的开发工作树为基线，用 480 × 480 的合成 SPI/DCS 面板对照两种分块。每帧 RGB565 像素数据为 460,800 B。板级仅借用 8 或 32 个像素的输入缓冲，逐行分块发送。DCS 会复用同行的行地址窗口。

| 分块上限 | 调用方像素缓冲 | 每帧分块次数 | 每帧 SPI 总字节数 | 6 MHz 纯传输时间下限 |
| ---: | ---: | ---: | ---: | ---: |
| 8 像素 | 16 B | 28,800 | 636,000 B | 848 ms |
| 32 像素 | 64 B | 7,200 | 506,400 B | 675.2 ms |

SPI 字节数包含地址窗口及写像素命令。模型的 24 MHz 输入时钟经 SPI 分频得到 6 MHz SCK。表中时间按总字节数换算，实际刷新还要计入片选切换、CPU 处理、射频避让和面板等待。模型夹具持有同一个 32 像素数组，两组使用不同长度的切片。表中缓冲大小是调用方所需像素空间，显示驱动、BLE 和其余状态另占内存。

裸机和 FreeRTOS 各运行仅从机、主从 OTA 镜像。每份镜像各测两种分块，共 8 组。主从镜像本轮处在从机角色。每组在同一模拟连接内逐像素核对冷启动色条、19 像素局部修补和熄屏唤醒后的整帧重画。背光在完整首帧后开启，片选避开已经提交的基带事件。每组 8 像素配置有 422 次 ATT 服务查询在发起它的帧内收到响应并完成基带描述符确认，另一次在该帧完成后确认。32 像素配置的 105 次均在各自帧内完成。同一组的所有请求都确认，模型 NOR 全片一致。

裸机仅从机、裸机主从、FreeRTOS 仅从机和 FreeRTOS 主从的最低模型栈余量依次为 22,300 B、19,548 B、16,156 B、13,412 B。整仓 `make check build` 通过，DP 固件离线测试 58 项通过，另有一项依赖专用镜像的回归本轮跳过。DP 芯片层相关测试 28 项通过。连接事件和确认来自离线基带模型，产品板仍需测实际面板耗时、射频并发和任务栈水位。

##### 首次连接与重连前的板级操作

记录 `fr29dp-disconnected-board.D10670nj` 使用基于 `14cbf18` 的工作树。四份 Cortex-M33 联测镜像分别跑正常时钟和广播期间原生时钟回绕。首连前完成首帧、PSRAM 素材与第一笔有效触控。对端收到一轮 20 B 回显后断开，第二次触控在重新广播期间生效。重连后重新订阅并完成第二轮回显。模型核对每次片选和 I²C 启动都避开已提交的基带事件，非升级场景 NOR 全片一致。

四份镜像均在 OTA 上传与断线挂起期间注入待处理的显示工作，SPI 提交与新增 I²C 事务均为 0。裸机仅从机和 FreeRTOS 主从镜像另完成 125,668 B 与 164,868 B 的完整签名续传，收到 FINISH 应答确认并复位，FlashEnv 和配置 A/B 回读一致。

与上一轮 SPI0、PSRAM 和 I²C 联测镜像比较，Flash 增加 224–272 B，静态 RAM 增量为 0 B。FreeRTOS 主从版在等待连接与重连的模型场景最低剩余任务栈为 13,268 B，在主机连接、触控和通知同跑时为 11,396 B，在 OTA 模型中为 11,380 B。实际总线耗时、BLE 窗口和任务栈由产品板验收。

#### FR8029DP 固件计时

在参考镜像的 GATT 角色旁选 `ble-service-timing`。例如裸机仅从机版使用 `--features ble-gatt-peripheral,ble-service-timing`，主从版改用 `ble-gatt-dual`，FreeRTOS 构建追加 `freertos`。独立 GATT Client 探针也可启用。固件记录前台每次尝试调用 `hci.service()` 的间隔，包含进入循环后的首段和退出循环前的尾段，计时跨越主从切换。开始前的启动校验和退出后的射频恢复在窗口外。

##### 主机首个数据窗口

独立 GATT Client 和主从版启用 `ble-service-timing` 后，在每次主机尝试结束时可通过 SWD 读取 `fr29dp_central_timing` 的六个 32 位字。依次是状态、触发建链的广播接收时间、基带返回的最小提前量、首个数据窗口预定时间、提交该窗口时采用的时钟、首个有效数据包的时间或同步到期时间。时间采用 28 位基带粗时钟，每刻度 312.5 µs，跨回绕按 28 位计算差值。最小提前量以 1.25 ms 为单位。

| 状态 | 含义 |
| ---: | --- |
| 0 | 本轮没有算出首个数据窗口。 |
| 1 | 已算出窗口，尚未提交。 |
| 2 | 首个窗口已提交，正在等待同步。 |
| 3 | 已收到第一个有效数据包。 |
| 4 | 同步到期前未提交首个窗口。 |
| 5 | 首个窗口已提交，同步到期仍未收到有效数据包。 |

例如，状态 4 与 5 都可能伴随 GATT 错误 33。读完最终状态后核对预定时间、提交时间和结果时间，就能区分。每次新尝试会清空这份记录，参数被拒绝的重试也会清空上一轮 GATT 阶段。记录复用射频调度已有的时钟读数。读数反映板端调度和接收，需要和实机空口结果一起对照。

离线复测 `fr29dp-first-data-timing-302a605t` 区分了及时提交并收到数据、错过首个窗口、窗口已提交但无有效数据三条路径，校验同一次启动内非法重试时清空记录、主从版切回主机时重开记录。对照同一工作树，启用该诊断的裸机 GATT Client 装载内容增加 88 B，静态 RAM 增加 24 B。

##### BLE 服务间隔

用当前 ELF 的符号，在发送既有的 GATT 启动命令前写入 `fr29dp_ble_gap_limit_us`。单位为微秒，0 表示只记录、不比较。等待 GATT 退出再读取 `fr29dp_ble_service_timing` 的 4 个 32 位字，依次为状态、当轮采用的门槛、尝试次数、最大服务间隔。门槛在进入本轮循环时锁定。运行时可观察计数趋势，最终判定以退出后的状态为准。最大间隔超过 32 位表示范围时，计数饱和，判定仍使用完整时间值。

| 状态 | 含义 |
| ---: | --- |
| 0 | 本轮尚未进入 GATT 循环 |
| 1 | 测量中 |
| 2 | 没有可测间隔或时钟无效 |
| 3 | 已完成测量，门槛为 0 |
| 4 | 最大间隔在门槛内 |
| 5 | 最大间隔超过门槛 |

由现有探针的命令结束本轮。从机向 `fr29dp_peripheral_command` 写入 `0x504f5453`（`STOP`），主从版将 `fr29dp_dual_role_request` 设为 3。参考 OTA 版的复位会清除 SRAM 计数，显示联合验收应在 OTA 空闲且可正常退出时读结果。链路送达和掉线需同时从 GATT 状态和对端通知序号核对。

离线记录 `fr29dp-hci-timing.AzUAg0ot`。裸机及 FreeRTOS 加 PSRAM 的参考镜像在 Cortex-M33 寄存器模型中通过带响应写入、Notify 回显及主从切换。注入 DWT 回绕、2 ms 服务停顿、无预算和停钟，固件的最大间隔与模型独立时钟轨迹一致。GATT Client 的非法入参也验证了旧结果会清除。两种角色的裸机和 FreeRTOS 单板 OTA 镜像均在 B 槽完成带计时开关的链接。

| 参考镜像 | 装载镜像增加 | 静态 RAM 增加 | 启用后的模型最低栈余量 |
| --- | ---: | ---: | ---: |
| 裸机仅从机 | 728 B | 20 B | 3,256 B |
| FreeRTOS 仅从机加 PSRAM | 720 B | 24 B | 664 B |
| 裸机主从 | 416 B | 20 B | 5,364 B |
| FreeRTOS 主从加 PSRAM | 432 B | 24 B | 3,276 B |
| 裸机 GATT Client | 324 B | 20 B | 3,896 B |
| FreeRTOS GATT Client 加 PSRAM | 312 B | 16 B | 1,288 B |

默认构建没有这两个统计符号。表中栈水位来自模型，产品板的实际空口、DWT 计时条件和计时开销仍按实板验收。

#### 首板显示与 BLE 联合计时

测试前按实际面板、分辨率和 BLE 连接参数确定四项时限、最少样本数和 Mac 相邻写入的最大允许间隔，记录板号、面板型号、固件 SHA-256 和测试负载。Mac 的 FR8029DP 事件同时记录运行内的 `elapsed_us` 和本机单调纳秒时间 `mac_uptime_ns`。在同一台 Mac、同一次开机中，用 `DispatchTime.now().uptimeNanoseconds` 给采集事件打点，可以直接使用纳秒时间。外部仪器使用独立时钟时，可直接提交下节的原始仪器时间。每个负载窗口须落在同一连接轮次的回显区间。Mac 从首笔带响应写入发起时开始计时，到最后一笔同时收到写响应和匹配的 Notify 为止。每轮 `echo_round_verified` 记录两份时钟的起止时间和 `max_write_gap_ns`。最大间隔取同一轮中相邻两笔请求的发起时间差，包含前一笔的写响应与回显等待、设定的发包间隔及 Mac 调度延迟。订阅后尚未写入的时间、末尾等待 250 ms 再主动断开的时间、首连前和重连等待期均单独记录。

| 测量项 | 起点 | 终点 |
| --- | --- | --- |
| `full_refresh` | 发出全屏刷新请求 | 最后一段像素写入完成 |
| `partial_refresh` | 发出局部刷新请求 | 最后一段局部像素写入完成 |
| `touch_to_visible` | 本轮触摸的触控中断或板级输入触发 | 屏幕出现对应的可见变化 |
| `wake_to_first_frame` | 唤醒源触发 | 完整首帧可见 |

SPI 传输完成可以用于前两项，后两项还需关联屏幕输出。将原始采集转换为如下两个文件。示例值用于试跑工具，产品门槛和样本数由首板验收条件确定。

`display-limits.json`

```json
{
  "full_refresh": {"max_us": 40000, "min_samples": 1},
  "partial_refresh": {"max_us": 8000, "min_samples": 1},
  "touch_to_visible": {"max_us": 50000, "min_samples": 1},
  "wake_to_first_frame": {"max_us": 180000, "min_samples": 1}
}
```

`display-capture.json`

```json
{
  "run_id": "0123456789abcdef",
  "ble_load_windows": [[220000, 500000]],
  "measurements": {
    "full_refresh": [[230000, 260000]],
    "partial_refresh": [[270000, 275000]],
    "touch_to_visible": [[280000, 305000]],
    "wake_to_first_frame": [[320000, 460000]]
  }
}
```

采集的 `run_id` 用同轮 Mac 日志的 16 位十六进制编号。上例用相对微秒时间，省略 `clock` 等同于 `"clock": "elapsed_us"`。这一轮 Mac 的首笔写入应不晚于 220,000 µs，且最后一笔回显应不早于 500,000 µs。工具还会校验该回显区间完整落在本轮订阅和请求断开之间。用同机单调纳秒时间时，在采集文件里填 `"clock": "mac_uptime_ns"`，窗口与全部样本端点写成原始纳秒整数。工具按原时间单位比对窗口，耗时向上取整到微秒再对照 `max_us`。同一项的样本和负载窗口各自按时间排序。四项里的每个样本都须完整落在单个 BLE 负载窗口内。

```sh
python3 devices/scripts/check_fr8029dp_ble.py mac.jsonl before.bin after.bin timing.bin \
  --status status.bin --echo-receipt echo-receipt.bin \
  --profile FR29DP-O --rounds 10 --writes-per-round 12 --limit-us "$ble_gap_limit_us" \
  --max-write-gap-us "$mac_write_gap_limit_us" \
  --display-limits display-limits.json --display-capture display-capture.json
```

联合检查可直接接收 Mac 工具的标准输出，包括开头的蓝牙授权记录。板端 ACK 编号、Mac 日志及显示采集须使用同一运行编号。工具输出采用的时间基准、每项样本数、最大耗时和门槛。对应时间戳缺失或倒序、负载窗口跨连接轮次、样本不足或超限均会返回失败。首板联合验收要求 `display_load_basis: echo_exchange`，同时要求 `write_cadence` 包含本轮测得的最大写入间隔和预设上限。每轮至少写两笔，原始纳秒间隔大于门槛即拒绝。这个门槛和板端 BLE 服务间隔是两项独立测量。保留原始采集、时钟对齐记录与预设门槛供复核。历史日志缺少逐轮间隔时可省略 `--max-write-gap-us` 复算。复核缺少回显起止时间的旧联合记录时，可显式加上 `--legacy-display-connection-window`，结果标为 `display_load_basis: connection`。SPI 画面内容、唤醒电气时序、功耗和实机栈水位仍按各自的首板测试检查。

离线记录 `fr29dp-joint-display-timing.yfPeYmg1` 使用此前四种镜像的 BLE 寄存器模型记录和当时的示例显示时间戳回放。四组历史 BLE 对账结果保持一致，四项显示判定均按示例门槛输出。回归覆盖缺失样本、运行编号不符、跨越断线、超出 1 µs 和时钟顺序错误。

离线记录 `fr29dp-display-mac-clock.DOHPVd4Z` 用仅从机和主从的裸机、FreeRTOS 四组 Cortex-M33 模型日志重放。每组原有的 10 轮重连、120 次写入与 Notify 确认均通过核对。在两轮连接内生成的四项示例显示测量通过。将两轮合写成单个跨断线的采集窗口后，四组均被拒绝。这一轮的显示时间戳由夹具生成，首板需采集实际屏幕事件并与 Mac 对时。

离线记录 `fr29dp-display-uptime.hh4ygTrH` 为四组 BLE 模型日志加入实际格式的授权首行及合成的单调纳秒时间。四组都用纳秒与相对微秒两种格式确认 10 轮重连、120 次写入与 Notify，四项显示判定一致。负载窗口超过请求断开边界 1 ns 时均被拒绝，专项回归也验证了耗时超门槛 1 ns 和缺失纳秒时间戳。Swift 单测核对时间在 JSON 中保留整数精度。屏幕事件与仪器同步待首板测量。


离线记录 `fr29dp-echo-load-window.BYO1ttH3` 复用四种角色与运行时的板端模型计数，给模型客户端补合成写入和回显边沿。每组仍通过 10 轮、120 笔写入和 Notify 核对。两种时钟下均接受回显区间内的刷新样本，并拒绝落在首笔之前或末笔之后的负载窗口。纳秒格式验证了相差 1 ns 即拒绝。四组旧日志仍可用连接窗口模式回放。Mac 工具单测覆盖写响应与 Notify 两种到达顺序及跨轮重置。

离线记录 `fr29dp-mac-write-cadence.2dtjNXGa` 给四组历史 Cortex-M33 模型日志加入按模拟写入时间计算的间隔。每组通过两种显示采集时钟和两种电流采集时钟的联合复核，均完成 10 轮、120 笔写入和 Notify 对账。各入口都拒绝最后一轮高于门槛 1 ns 或缺少间隔的日志，共 32 条拒绝用例。16 条原格式日志复算仍通过。Swift 回归验证了发起时间差和重连后的按轮重置。实际产品的写入间隔上限在首板测试前确定。

##### 外部仪器与 Mac 对时

采集期间保持 Mac 和仪器时钟连续运行。在采集区间前后各记录一次同步边沿，仪器保存该边沿的单调纳秒时间。Mac 用与 BLE 日志相同的 `DispatchTime.now().uptimeNanoseconds` 记录触发前和确认物理边沿已发生后的两个时间，形成同一边沿的 Mac 时间上下界。确认可来自同一路同步信号的回环。上层发送调用返回的时间只有在能证明物理边沿已发生时才可当作上界。保留两边原始记录、同步方法和时钟误差依据。

`display-capture.json` 中的 `ble_load_windows` 和 `measurements` 填仪器原始纳秒时间，`run_id` 仍用对应 Mac 日志的编号。下面的数字仅用于试跑格式。

```json
{
  "clock": "instrument_ns",
  "clock_sync": {
    "anchors": [[0, 9000000000, 9000002000], [1000000000, 10000050000, 10000052000]],
    "max_rate_error_ppm": 100,
    "edge_uncertainty_ns": 200
  }
}
```

每个锚点依次记录仪器时间、Mac 下界、Mac 上界。`max_rate_error_ppm` 是整个采集区间内两个时钟相对速率的误差上界。`edge_uncertainty_ns` 是同步边沿与测量端点各自的采样和定位误差上界，单位为仪器纳秒。工具先按这项误差扩展两个同步锚点，再换算测量端点。误差展开后的采集窗口必须在同步点之间，并完整落入同一轮 Mac 回显区间。四项延迟按可能的最长耗时向上取整判定，输出 `display_clock_sync` 便于复核测试所用误差。用上一节同一条验收命令即可。

离线记录 `fr29dp-instrument-clock.vcA82Wsp` 用四组历史 ARM BLE 回读及合成仪器时钟复测。每组保持 10 轮重连和 120 笔 Notify ACK 一致，并对同机时钟输入复验。模型为仪器加入 37 ppm 相对速率差、同步读数上下界和 200 ns 边沿误差。四组共拒绝 20 次故障输入，覆盖负载窗口误差跨越首笔或末笔、超出同步区间、锚点与速率上界矛盾及耗时上界超限。实际同步信号、采样误差和可见首帧等待产品板验收。

##### 亮屏与熄屏保连电流

板级从 [`IdlePanel::power_state`](src/panel_probe/backlit/idle.rs) 读取面板状态，状态变化时用同一采集系统记录标记。将 `LitRefresh`、`LitIdle`、`Asleep` 分别对应到亮屏刷新、亮屏静止和熄屏保连。`Unsettled` 涵盖启动、第一帧、转换和故障。亮屏刷新用重复的画面更新作为固定负载，另记录完成的帧数或 SPI 活动，便于区别排队与实际传输。测量三种状态时保持供电点、背光亮度设置和 BLE 测试节奏一致。

电流表导出 `timestamp_ns,current_ua` 的 CSV。按采集时间递增排列，保留负读数与原始记录。归档时运行 `shasum -a 256 current.csv`，把摘要随同轮运行编号写入 `current_csv_sha256`。用下面的 JSON 记录测试电压、允许的最大采样间隔和三个实际测量窗口。仪器使用独立时钟时，将 `clock` 设为 `instrument_ns` 并填前一节的 `clock_sync`。示例的摘要、时长和电压须替换为本轮值。

```json
{
  "clock": "mac_uptime_ns",
  "run_id": "0123456789abcdef",
  "current_csv_sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
  "supply_mv": 3300,
  "max_sample_gap_ns": 1000000,
  "windows": {
    "lit_refresh": [[9001000000, 9010000000]],
    "lit_idle": [[9011000000, 9020000000]],
    "sleep_connected": [[9021000000, 9030000000]]
  }
}
```

```sh
python3 devices/scripts/check_fr8029dp_power.py mac.jsonl current-capture.json current.csv \
  --profile FR29DP-O --rounds 10 --writes-per-round 12 \
  --max-write-gap-us "$mac_write_gap_limit_us" \
  --board-capture-dir "$board_captures" --limit-us "$ble_gap_limit_us"
```

`board_captures` 使用同轮 [Mac 日志与板端计数对账](#mac-日志与板端计数对账) 的五份原始回读。将 `ble_gap_limit_us` 设为固件实际采用的预设门槛，`mac_write_gap_limit_us` 与显示联测使用相同口径。功耗工具直接核对写入和 Notify ACK 数、运行编号、连续序号、正常退出、BLE 服务间隔和 Mac 写入节奏。首板报告要求 `board_ble_verified=true`、`current_trace_verified=true` 并包含 `write_cadence`。板端结果列在 `board_ble`，实际读取的 CSV 摘要列在 `current_trace_sha256`。CSV 与归档摘要不符时退出失败。缺少原始摘要的旧记录可照常复算，`current_trace_verified` 为 `false`。复算时省略板端参数会使 `board_ble_verified` 为 `false`。

工具只接受可被仪器样本完整覆盖、彼此不重叠且完全落在一轮有效回显区间内的窗口。结果给出每种状态的累计时长、按采样时钟加权的平均电流、采样峰值和实际最大采样间隔。边缘按相邻样本线性插值，单位为 µA。仪器的分辨率和校准误差随原始证据记录。实际电流以本机测量为准。

离线记录 `fr29dp-panel-power.pPEis0q9` 用四种 ARM 联测镜像验证共 8 轮状态标记。完整休眠后才出现熄屏标记，过渡中收到触摸的路径保持转换标记，再重画完整首帧。同类模型夹具增加 60–100 B Flash，静态 RAM 一致，FreeRTOS 主从最低模型任务栈余量为 13,380 B。用四组历史 BLE 数据和合成电流 CSV 在同机时钟、仪器时钟各回放一次，三种电流计算结果一致，共拒绝 32 条缺样、截断、重叠或回显窗口外的输入。板级标记波形与实际电流仍待首板采集。

记录 `fr29dp-power-board-ack.6MyBO2v8` 将四组历史板端 BLE 模型回读与同轮客户端记录配对，分别用同机和仪器时钟复算合成电流。8 组均通过 10 轮、120 个 Notify ACK 的联合核验。分别注入异轮编号、少一个 ACK、服务间隔超过门槛、退出失败和截断回执，共拒绝 40 组。两种时钟的电流计算结果与历史记录一致。

记录 `fr29dp-current-trace.YR4G78vX` 用同一批模型记录重放四种固件和两种时钟。8 组补齐原始 CSV 摘要后均通过，三种状态的统计及板端结果与旧记录一致。每组在全部测量窗口之后追加一条有效样本，8 组均因原始摘要变化被拒绝。

### 触控错误恢复

板级读取已选触控 IC，完成方向与坐标转换后，把一个可信触点交给 [`TouchTracker`](../../../crates/moteframe-input/src/touch/tracker.rs)。控制器明确报告无触点时送 `Released`。I²C 超时、触控复位、姿态切换前的接触丢失送 `Unreliable` 并记录原硬件错误。追踪期间如果收到越界的逻辑坐标，追踪器会登记取消并等待可信松手，应用按错误处理该条读数。若控制器在接触期间定期提供可信读数，用 `with_report_timeout` 配置最长报告间隔，包含实测的 BLE 调度延迟。在调用板级回调时用同一单调时钟执行 `poll_report_timeout`，无需先获得 I²C 窗口。下次读数也会先检查期限，迟到的松手只重新启用采集。队列满时保留待取消的触点和时间戳，恢复后先交付取消，再等待有效的无触点读数。

`fr29dp-touch-recovery.XbG70dSe` 的 Cortex-M33 模型把触控适配、逐块显示探针和实际 FR802x SPI0 指令联在一起。四条路径覆盖 8 / 32 像素缓冲各自的正常显示及 SPI 超时恢复。触控侧注入队列满、读数丢失、恢复时仍按住和熄屏期间丢失数据。四次均只交付「取消、一次新点击、取消」，真实的新点击只更新指定的 19 像素局部区域，唤醒后仍完整重画首帧。Cortex-M33 上 `TouchTracker` 的类型大小为 72 B，单槽事件队列为 16 B。触控 IC 寄存器、实际坐标映射、物理中断及电气超时需等产品板和触控料号确定后验收。

`fr29dp-touch-report-timeout.qQU6txCc` 用四种 Cortex-M33 联测镜像配置 60 ms 读数期限，并注入 100 ms 无新读数。各轮在发起下一笔 I²C 读取前取消一次。之后持续按住的读数保持忽略，收到松手后两次新点击正常更新数字。每版完成 10 轮重连及 120 次写入和 Notify，模型 NOR 回读一致。新 `TouchTracker` 实例占 88 B，比旧版多 16 B。与上一轮同配置的联测夹具比较，Flash 增加 248–464 B，静态 RAM 大小相同，四种镜像的模型栈余量均减少 16 B。60 ms 是夹具门槛，产品值按实际触控频率和 BLE 调度延迟确定。


记录 `fr29dp-touch-invalid-reading.MVZdgtyQ` 在裸机与 FreeRTOS 的仅从机和主从四种 Cortex-M33 联测镜像内，模拟坐标转换后收到越界逻辑点。旧手势各取消一次，数字保持 0。仍按住和第一次松手均无点击，之后两次新轻点依次更新数字 1、2。主从版以从机角色测试。四版各完成 10 轮重连与 120 笔 Notify ACK，按 180 µs 的模型门槛通过对账。Host 回归另在队列满时注入越界点，核对先交付已接受的事件，再交付取消。真实触控读数和唤醒时序由产品板验收。

#### I2C0 和坐标映射

`fr8029dp-chip/i2c0` 转发 FR802x 公用的 I²C0 驱动，裸机和 FreeRTOS 在各自的独占总线任务里使用同一接口。富芮坤《FR8029D_FR8029DP_QFN68_RD_V1.2》第 2 页和 FR802x 联合参考手册均列出以下两组复用。板级从原理图选一组，核对上拉电压、时钟和引脚冲突。

| 板级选脚入口 | QFN68 引脚 | 接线核对项 |
| --- | --- | --- |
| `I2c0Pa0Pa1Route` | PA0/SCL（3 脚）、PA1/SDA（4 脚） | 与 USB、UART0、部分 PWM 和音频功能共用管脚。 |
| `I2c0Pb0Pb1Route` | PB0/SCL（19 脚）、PB1/SDA（20 脚） | 与 SPI0 的 SCK/CS、USB、UART0 和部分音频功能共用管脚。 |

用同一个选脚常量生成资源声明并初始化 I²C0。下面是在从机或主从固件里都能复用的例子，USB 用 PA0/PA1，触控用 PB0/PB1。

```rust
use fr8029dp_chip::board_resources::{Claim, I2c0Pb0Pb1Route, UsbRoute, validate};

const TOUCH: I2c0Pb0Pb1Route = I2c0Pb0Pb1Route;
const CLAIMS: &[Claim<'_>] = &[
    Claim::new("touch", &TOUCH.resources()),
    Claim::new("USB", &UsbRoute::Pa0Pa1.resources()),
];
const _: () = assert!(validate(CLAIMS).is_ok());
```

板级把实际 SPI、背光和其他占用一并填入 `CLAIMS`。在独占 I²C0 和这对引脚、确认供电与上拉条件、启用时基并安装临界区实现后，ARM 固件通过 `unsafe { TOUCH.claim() }` 初始化。现有的 `I2c0Pa0Pa1` 和 `I2c0Pb0Pb1` 构造入口仍可使用。

普通事务和重复起始读写都可用 `set_transfer_budget` 设置共用的微秒上限和轮询上限。事务与 `recover()` 的默认等待上限均为 60 ms 和一百万次轮询。板级可以用 `recover_with_budget` 为一次恢复独立指定上限，清总线和控制器重新接管后的空闲检查共享这一次预算。

当 `i2c.needs_recovery()` 为真，板级在回调中调用 `window.run(total_us, || i2c.recover_with_budget(TransferBudget::new(wait_us, polls)))`。窗口预算 `total_us` 要覆盖等待、控制器复位、引脚切换、失败清理及中断余量，产品板测出最坏耗时后填写。窗口不足就保留恢复请求。恢复失败会尝试释放两根线并继续拒绝新事务，下个合适的窗口可用原实例重试。恢复成功后先等一次已松手读数，再接受新触控手势。触控读数按 [`CoordinateMap`](../../../crates/moteframe-input/src/coordinate_map.rs) 先转方向、再镜像和缩放，越界读数应作为不可信输入交给 `TouchTracker`。

离线运行 `fr29dp-touch-i2c0.bH33zhuD` 验证两组路由的 Cortex-M33 ELF，覆盖正常写后读、计时器回绕时达到期限、计数器停走时达到轮询上限，共六条路径。超时路径验证复位并释放当前引脚、恢复前拒绝交易、恢复后坐标映射及下一次有效点击。夹具使用合成的触控字节和 40 µs / 64 次轮询来验证边界。实际总线速度、触控 IC、坐标标定及 BLE 同跑门槛需在产品板上测量。

离线运行 `fr29dp-i2c-recovery-window.su47bmBG`（基于 `14cbf18` 及本工作树的驱动变更）。Cortex-M33 模型运行仅从机和主从的裸机、FreeRTOS 四种镜像，分别注入计时器回绕和停走，共八种。 首次恢复遇到 SCL 被拉低，在 90 µs 或 160 次轮询的模型上限退出，确认引脚释放且原 NACK 的 STOP 失败诊断仍保留。下一个可用的 BLE 回调窗口恢复成功，随后完成两次触控绘制、断开重连和两轮 20 B 带响应写入及 Notify 回显。FR802x 主机回归另覆盖引脚还给控制器后 BUS_BUSY 超时，验证清总线与这一段共用同一截止时间。FR8029D 和 FR8026D 的裸机及 FreeRTOS I²C 构建通过。模型窗口及故障注入值用于离线回归，实际触控总线、BLE 时序和 FreeRTOS 调度栈水位由产品板验收。

记录 `fr29dp-i2c-route-claim.pXY3GwKQ` 用两组声明和初始化共用常量的入口运行 Cortex-M33 触控模型。正常写后读、期限回绕、计时器停走共六个场景通过，两组都只改所选 GPIO 的寄存器，另一组未产生写入。将 PA0/PA1 同时分给触控和 USB 时，ARM 构建在常量求值阶段拒绝。与原构造入口的同配置 ARM 镜像比较，可装载段逐字节一致。芯片层离线回归、Host 和 ARM Clippy 以及两种 BLE 角色和运行时的 DP 构建通过。

##### 触控到局部数字联测

记录 `fr29dp-touch-digit.IvQG34s2` 在四种 FR8029DP ARM 镜像中接入实际 SPI0、I²C0、坐标映射、触控识别和板级回调。模型提供合成的触控寄存器读数。一次 I²C 地址 NACK 后观察到 STOP、一次取消事件和数字保持为 0。恢复后仍按住的读数、随后松手均不触发点击。再完成两次独立轻点，数字依次更新为 1、2。模型逐像素核对两个局部刷新和原有色条。触控和显示各自按当前射频窗口推进。

数字 1 和 2 的绘制中，四种镜像都分别完成两轮 20 B 带响应写入及通知。主机收外设的状态通知，从机向客户端原样回显。模型测试暂停绘制的剩余行以确认 BLE 路径能先推进，再继续完成字形。默认参考镜像的 Flash 和静态 RAM 无增量。含 SPI／I²C 联测对象的裸机主从和 FreeRTOS 主从模型最低剩余栈分别为 17,620 B 和 11,484 B。触控寄存器、错误波形、真实延迟和空口行为由产品板验收。

##### 主机断连时保留待完成的绘制

记录 `fr29dp-central-patch-reconnect.A0mwK2mj` 用当前驱动构建裸机和 FreeRTOS 的独立产品入口夹具。两版各跑一轮连接内联测，以及一轮局部数字绘制中途断链的联测。外设在第一笔 20 B 带响应写入到达后、回复前结束连接。产品回调看到 `Uncertain`，用新链路参数重连同一外设。发现的特征值句柄从 `0x000C` 变为 `0x0016`。旧句柄的模拟通知未交付，第一笔未确认写入未重发。第二笔新写入和 Notify 到达后，夹具放开剩余绘制，模型逐像素核对色条和两个数字。四轮全片 NOR 与初始镜像一致。

断链组的 FreeRTOS 夹具执行固件中的 SVC、PendSV 和 SysTick 处理。应用任务先让出 CPU 给 Idle，再由节拍唤回。随后在第一段数字写屏和重连建链各注入一次节拍，两次都从当前应用槽处理并返回。测试使用合成面板、I²C 触控和 BLE 对端。

| 主机联测夹具 | A 槽应用载荷 | 静态 RAM | 断链组最低模型栈余量 |
| --- | ---: | ---: | ---: |
| 裸机 | 158,236 B | 1,384 B | 18,020 B |
| FreeRTOS | 161,380 B | 35,484 B | 11,860 B |

Flash 和 RAM 包含模型板级对象。栈余量为指令模型回读，实际空口重连、触控和产品栈水位待首板验收。

#### QFN68 板级资源预检

`fr8029dp_chip::board_resources` 根据富芮坤《FR8029D_FR8029DP_QFN68_RD_V1.2》第 2 页、《FR802x/FR803x 参考手册 V1.5》的 GPIO 复用表，以及 SDK v0.3.6 的中断和 DMA 声明，检查板级配置。给 SPI、I²C、USB、调试、背光和外部存储登记引脚或外设，给唤醒和连续刷新登记定时器、DMA 通道与中断。共享总线由总线所有者登记一次，共享中断由分发器登记一次。

| 接口 | 预检所用的选项 |
| --- | --- |
| SPI0 写屏 | SCK 可选 PA2、PA8、PA12、PB0、PB4，MOSI 可选 PA4、PA10、PA14、PB2、PB6。CS、D/C、RESET 和背光随原理图独立声明。 |
| PWM4 背光 | PA4、PB4 或 PC4。PA4、PB4 分别与 SPI0 的 MOSI、SCK 备选路线共脚。PC4 与外部 QSPI1 IO2 共脚。 |
| I²C0 触控 | 当前 Rust 驱动支持 PA0/PA1 和 PB0/PB1 两组。 |
| 原生 USB | PA0/PA1、PA2/PA3、PB0/PB1、PB2/PB3 或 PC14/PC15。 |
| 开发调试 | SWD 的 SWCLK/SWDIO 使用参考图的 PB6/PB7，UART2 下载接口为 PC10/PC11。 |

产品板把选用项写成 `Claim`，加上实际信号脚，并在板级构建中使用 `const _: () = assert!(validate(CLAIMS).is_ok());`。Host 验收调用同一函数可看到冲突双方。SPI0 用 PB0 作 SCK 时和 PB0/PB1 的 I²C0 冲突。SPI0 用 PB6 作 MOSI 时和 SWD 冲突。USB 与触控同时选 PA0/PA1 也会被拒绝。若 BLE 唤醒与连续刷屏分别声明同一个 TIMER0，构建同样失败。

离线资源检查样例用 SPI0 的 PA2/PA4、触控的 PB0/PB1、USB 的 PA0/PA1，并保留调试和下载接口。量产板的实际接线、控制脚复用、电气和时钟源需要按产品原理图核对。[预检入口和示例](../../chips/freqchip/fr802x/fr8029dp/src/board_resources.rs) · [冲突回归](../../chips/freqchip/fr802x/fr8029dp/tests/board_resources.rs)

离线运行 `fr29dp-board-resources.oXFbFOfC` 在基于 `14cbf18` 的工作树中验了裸机、FreeRTOS 的仅从机与主从四种参考构建。合法配置的可装载段逐字节一致，静态 RAM 段大小一致。每种构建分别注入 USB／I²C、SPI0／I²C、SPI0／SWD 和 TIMER0 四种冲突，16 次均在常量求值阶段报错。Host 回归另覆盖未引出的引脚、外设实例重复占用、同一组件重复使用引脚和 DMA／IRQ 声明。

## 离线验证

基于 MoteFrame `14cbf18` 的 FR8029DP 开发分支，主机通过 6 项回归，覆盖启动、两端哨兵预检、停钟后的恢复及单比特损坏。四份 Cortex-M33 release ELF 的入口、加载地址和向量均已核对。任务栈计入静态 RAM（`.data` 加 `.bss`），主栈预留单列。装载内容为 SRAM 中的向量、代码、异常索引和初始化数据各段大小之和。

| 构建 | 装载内容 | 静态 RAM | 主栈预留 |
| --- | ---: | ---: | ---: |
| 裸机 | 782 B | 12 B | 2,048 B |
| 裸机加 PSRAM | 5,256 B | 28 B | 2,048 B |
| FreeRTOS | 4,031 B | 2,372 B | 2,048 B |
| FreeRTOS 加 PSRAM | 8,387 B | 2,388 B | 2,048 B |

两份带 PSRAM 的实际 ELF 在 Cortex-M33 指令和 QSPI1 寄存器模型中各跑 7 个场景。覆盖冷校准及容量探测、停钟后更换有效采样区间再唤醒、首尾各注入 1 bit 损坏、无有效采样点，以及首尾各一次写入未生效。预检失败时不会进入停钟阶段。FreeRTOS 模型执行实际心跳任务和 PSRAM 代码，调度和水位查询由夹具接管。模型中最低栈余量为裸机 MSP 1,672 B、FreeRTOS 心跳任务 656 B。运行编号为 `fr29dp-retention-lqSTyrev`，两份 ELF 的 SHA-256 分别为 `8f615e021af174edb0a3b97fed41499bf46dafdc6c3bf16ea05b88a5733aeab2` 和 `930e41918029ed0af03e9704e40352adebd91ba5e55a4f79b9b3ce328e122173`。

DP 实机心跳、复位、上电启动、PSRAM 留存和栈水位待测。产品冷启动仍需确定 Flash 布局及 ROM 启动约定。

### 与主分支的组合验证

离线记录 `fr29dp-integration-audit.68TLBMX7` 将基于 `14cbf18` 的 DP 开发改动与本地 `main` 的 `490a2b2` 放入临时快照验证。设备工作区重算锁文件后，只新增了主分支里的 BD1866 和 GH3026 两个工作区包条目，原有第三方包版本一致。

16 份带板级配置的签名 OTA 候选镜像通过 32 条 NOR 模型回归。裸机和 FreeRTOS 分别验证 A→B、B→A、仅从机和主从的同角色与跨角色换版，以及断连续传、试启动确认和失败回退。模型回读确认 FlashEnv 和配置 A/B 一致。仅从机包的依赖图排除了主机和扫描特性，同时选择仅从机和主从打包配置会在 ARM 构建时拒绝。表中的大小为槽内 OTA 应用载荷，A、B 槽和两个测试发布序号的大小一致。

| 运行时 | 仅从机包 | 主从包 |
| --- | ---: | ---: |
| 裸机 | 116,284 B | 150,892 B |
| FreeRTOS | 119,532 B | 154,092 B |

同一快照通过整仓 `make check build`、设备工作区默认和全特性测试、独立 BLE 角色测试与依赖审核。FR8029D 的裸机和 FreeRTOS 标准包、长包和 I²C0 均通过链接，另有 8 份 A/B 签名包通过打包和离线续传、回退回归。FR8026D 的两种运行时通过心跳、I²C、JEDEC、维护路径的构建和模型回放，并通过 4 组 BLE 标准包与长包构建。FR8029DP 的空口、实际 NOR 耗时和栈水位待实机确认。

记录 `fr29dp-device-workflow.iPk34t9B` 另在基于 `14cbf18` 的开发工作树本地重跑了当前工作流。整仓检查和 Mac 工具回归通过，设备工作流的 26 个验证步骤全部通过。DP 的参考与独立产品应用共生成 16 份 A/B 候选，用测试签名通过离线续传、确认与回退回归。FR8029D、FR8026D 使用锁定依赖和 FreeRTOS V11.2.0，构建与回归均通过。此次记录使用本机 arm64 macOS 的工具链。

复测 `fr29dp-main-recheck.s5yCudDW` 将 `14cbf18` 开发工作树的当前改动叠到与 GitHub `main` 一致的 `490a2b2` 临时快照。本机 arm64 macOS 使用锁定依赖复跑整仓 `make check build`、Mac 验收工具离线回归和设备工作流的 27 个验证步骤，全部通过。合成设备参数下生成 16 份 DP 签名候选，覆盖裸机、FreeRTOS、仅从机与主从的同角色和跨角色换版，以及 A→B、B→A、断连续传、确认和失败回退。主从版以单连接切换到从机提供 OTA，升级期间暂停主机业务。

FreeRTOS GATT Client 加 PSRAM 和 BLE 计时配置在 Cortex-M33 模型中完成回显和断开，实时 PSP 与填充值水位估算的剩余栈均为 760 B，达到 512 B 门槛。日志、候选镜像摘要和栈回归 ELF 已归档。DP 产品板的空口、ROM 冷启动、实际 NOR 时序和栈水位仍待实机确认。

在 FR8029D 基线 `8ed57f6` 上整合后，本地通过 `make check`、锁定依赖审计、设备工作区测试，以及 FR8029D 的 16 项射频回归。FR8029D 的 A 槽主从镜像和 FR8029DP 的双角色 GATT 镜像均分别以裸机和 FreeRTOS 链接通过。本轮仅做离线验证。验证日志归档号为 `main-consolidation-8GJmFGSc`。
