# MoteFrame 嵌入式 Rust Skills 设计与评审

十八项指南已纳入 MoteFrame，供框架贡献者、板级移植者和下游固件开发者使用。按下表的任务选择指南，点名称查看操作步骤。仓内测试覆盖软件行为，产品交付还需核对实际板型和候选镜像的验收记录。

## 维护位置与使用者

[AGENTS.md](../../AGENTS.md#find-the-relevant-embedded-guide) 提供任务索引及全仓的授权、保密、验证和归档规则。各指南位于 `.agents/skills/<name>/SKILL.md`，由 MoteFrame 维护。[通用规范](../standards/README.md)按任务选读。每份指南用 `name` 和 `description` 标识任务，正文说明所需输入、操作、失败场景和验收依据。具体命令以对应版本的仓库脚本为准。

| 谁在使用 | 开始前确认 | 应交付的结果 |
|---|---|---|
| MoteFrame 贡献者 | 源码归属、工作区、锁文件、受影响的运行时 | 框架或驱动测试，必要的独立固件链接。Rust 变更沿用 make check，依赖变更沿用 make supply-chain 和设备 CI |
| 板级移植者 | 芯片封装、板号、原理图、时钟、引脚和目标三元组 | 芯片后端与板级接线映射、能启动的板级镜像、匹配该镜像的观测 |
| 下游固件开发者 | 固定的上游版本、自己的 manifest、运行时、分区和预算 | 在产品工作区组合驱动和策略。用产品锁文件链接最终 ELF，按自己的硬件条件验收 |

上游回归在产品锁定版本的 MoteFrame 检出运行。例如在本文验证的提交上，从仓库根运行下方 D 命令，使用 GX112 自己的 temperature 测试。产品验收进入自己的工作区，使用自己的 Cargo.lock、板级装配测试和发布 bin。Cargo 不会在消费依赖时自动运行依赖的集成测试。下方 U 给出了独立消费者的可复跑例子。上游能链接 FR8029D 只能作为移植参照。未来 rust-lib-template 有嵌入式生成入口时，再按固定 MoteFrame tag 或提交引用或分发指南，保留许可、来源及可解析的链接。公开回归只用公开输入、合成载荷和测试夹具。硬件资料在本地读取，原件和提取结果不入库。私有转储、产品身份和真实凭据留在受控归档。

## 十八项范围与验收矩阵

| Skill 与触发示例 | 适用层、输入与操作 | 关键失败场景与验收 |
|---|---|---|
| [embedded-architecture](../../.agents/skills/embedded-architecture/SKILL.md)「GX112 接新板放哪层」 | 按调用方向标出器件、总线、芯片、板级、产品责任。 | 防止厂商类型进入可移植接口。运行边界检查和 GX112 首错回放。 |
| [embedded-module-manager](../../.agents/skills/embedded-module-manager/SKILL.md)「关闭日志后还有没有占用」 | 对照消费者默认项、依赖树、启停和 ELF。 | 另一路重新启用依赖。比较 FR8026D 两份目标树，检查服务冲突和资源预算。 |
| [embedded-port-contract](../../.agents/skills/embedded-port-contract/SKILL.md)「超时后能归还缓冲区吗」 | 记录完成点、所有权、取消与恢复。 | SPI 故障后拒绝复用，资源隔离直到明确恢复。异步晚到另验。 |
| [embedded-sdk-adapter](../../.agents/skills/embedded-sdk-adapter/SKILL.md)「升级 SDK 如何对照旧行为」 | 固定源码与工具链，核对 ABI、时钟、中断和回退入口。 | MH1902T 时钟错误时不改引脚，串口异常不重发。主机模拟与原厂执行分列。 |
| [embedded-no-std](../../.agents/skills/embedded-no-std/SKILL.md)「把可移植总线逻辑抽成库」 | 公共 crate。输入目标、允许的依赖与分配策略。把主机工具和测试依赖留在 host 侧，检查 FFI 和 unsafe 前提、临界区范围、源码中的 std、alloc 和全局分配器，查看目标 normal/features 依赖树。参考 [core](../../crates/moteframe-core/src/lib.rs)。 | 主机测试通过但设备 feature 拉入 std。执行 N 的 host 测试、目标构建并检查依赖来源。无堆要求还需审查活动代码和最终镜像的分配路径，单靠 no_std 或 cargo tree 不能证明无堆。 |
| [embedded-peripheral-drivers](../../.agents/skills/embedded-peripheral-drivers/SKILL.md)「给可穿戴设备接 GX112」 | 器件驱动。输入料号、手册、地址规则、总线事务与输出单位。GX112 先写温度寄存器指针，再单独读两字节，按格式位还原带符号的 1/16 °C。SPI 器件则按其 CS、flush 和释放要求设计夹具。参考 [GX112 事务测试](../../devices/crates/moteframe-gx112/tests/temperature.rs)。 | 指针写 NACK 后必须返回原错误，不能继续读或上报旧值。D 检查正负、扩展格式和半次读取失败。实板另验地址脚、上拉、电压与实际读数。 |
| [embedded-schematic-reader](../../.agents/skills/embedded-schematic-reader/SKILL.md)「J7 接哪两个 GPIO」 | S1 从板图提取位号、管脚、网络和条件连接，保留图页与未知项。 | 同行的两个电路不能直接相连。区分 J7、U7 和 J2，跳线状态待现场确认。 |
| [embedded-spec-reader](../../.agents/skills/embedded-spec-reader/SKILL.md)「从产品定义提取需求与待确认项」 | S2 按工作表、单元格和附件位置保留出处。区分需求、计划与验证结论。 | 不把附件行判作空白，不把测试条件当作额定值。[离线核对](#产品规格书解析) |
| [embedded-datasheet-extractor](../../.agents/skills/embedded-datasheet-extractor/SKILL.md)「哪些引脚实际引出」 | S3 对照选型表、封装、复用表、SDK。 | 防止 FR8029DP 的 P 跨行后误取其 PSRAM。按列读取复用值，保留不同出处的地址。 |
| [embedded-circuit-check](../../.agents/skills/embedded-circuit-check/SKILL.md)「I²C0 和 USB 能否一起用」 | S4 核对 S1 与 S3、当前板级和芯片常量及本次并用的功能。 | 分开验证映射一致、资料待核、同时占用冲突、输入无效。[离线记录](#硬件资料交叉验证) |
| [embedded-board-bringup](../../.agents/skills/embedded-board-bringup/SKILL.md)「同一板型支持裸机和 FreeRTOS」 | 芯片负责寄存器及时钟能力，板包负责引脚和接线，固件选入口、分区、中断与调度。输入具体板号、封装、原理图和启动图。见[硬件分层](../architecture/hardware-support.md)、[EVB](../../devices/boards/fr8029d-evb/README.md)、[运行时](../../devices/runtimes/freertos)。 | 某配置能编译，但链接到错误入口或挤占保留区。B 分别链接两种运行时的短包和长包镜像，检查向量、装载地址、`.data` 初始化和栈区。再按板号验证时钟、中断唤醒及复位启动。 |
| [embedded-verification](../../.agents/skills/embedded-verification/SKILL.md)「判断长包新增后 RAM 或栈是否超预算」 | 跨层的测量任务。输入基线镜像、工具链、目标、feature、预算和负载。保留各版 ELF，用 V 区分 Flash 装载字节、静态 RAM、链接预留和运行峰值。对齐板号、提交、镜像摘要、场景与采样方法。参考[验收规则](../../AGENTS.md)及[仓库验证入口](../verification.md)。 | 把 FreeRTOS 的栈段大小当剩余栈。链接报告列预留，设备报告列同一负载下的任务栈高水位及 ISR 栈。时序用时间戳/边沿，功耗记录供电条件、采样率和测量窗口。 |
| [embedded-ble-protocol](../../.agents/skills/embedded-ble-protocol/SKILL.md)「重连后读写、订阅、20 B Notify」 | [控制器](../../devices/crates/ble-controller) 管链路和 HCI，[TrouBLE 适配](../../devices/crates/ble-host-trouble) 管 Host/GATT，[穿戴协议](../../devices/crates/moteframe-wearable-protocol/tests) 管帧、会话、命令。输入角色、特征属性、协商长度和认证策略。先测编解码与长度边界，再测新连接的身份和订阅。 | 重连继承旧连接认证，或客户端仍把上次订阅当有效。L 检查会话及通道。实链上用新连接检查权限，按产品绑定策略确认 CCCD，重新订阅并核对本轮独有载荷、写响应及通知。 |
| [embedded-flash-storage](../../.agents/skills/embedded-flash-storage/SKILL.md)「采集结束后保存最后一版配置」 | [通用存储](../../crates/moteframe-storage/tests) 管双槽提交和回读，芯片后端管 Flash 忙和错误，固件管配置槽归属、采集/BLE 窗口。输入介质几何、分区和容许阻塞时长。S 先验证延后及双槽，再验证整段擦除范围。 | B 槽写到一半失败。重建实例应读到 A，随后能保存不同载荷并读回，回读一致才报已保存。真实 NOR 掉电需切断实际供电并观察其电压。复位、模型注错和真实掉电分别记录。 |
| [embedded-ota-recovery](../../.agents/skills/embedded-ota-recovery/SKILL.md)「漏一块，重连后能否续传或回退」 | [通用接收与发布校验](../../devices/crates/moteframe-ota/tests) 管接收边界和校验，[固件安装模型](../../devices/firmware/fr8029d-bringup/tests/ota_ab.rs) 管槽位、安装、试启动和确认。输入发布身份、长度、摘要、分区及 checkpoint 策略。 | 传输中断后的处理取决于接收器状态：已挂起时可恢复，活动传输收到错序 DATA 或提前 FINISH 时会终止，须重新 BEGIN。接收通过须连续到声明长度。校验通过须匹配身份和内容。发布前校验槽位。试启动后读到新身份，确认后重启仍选新槽，故意不确认则回到旧槽。O 验软件阶段，实机核对启动和保留区。 |
| [embedded-display-input](../../.agents/skills/embedded-display-input/SKILL.md)「缩小绘制缓冲且保留触摸交互」 | [低内存消费者](../../examples/ui-low-memory/README.md) 分配真实 RGB565 缓冲，[UI](../../crates/moteframe-ui) 绘制，[显示适配](../../crates/moteframe-display) 传输，[输入](../../crates/moteframe-input/tests/coordinate_map.rs) 做坐标映射。输入分辨率、方向、像素格式和传输容量。 | 一次显示写失败后丢失脏区，或旋转后触点偏移。U 比较像素、写次数、失败重试和坐标。64×8 例子中，32→8 像素使 scratch 从 64 B 降到 16 B，整帧写由 16 次增至 64 次。面板刷新时间与触摸到显示延迟须实测。 |
| [embedded-log-analysis](../../.agents/skills/embedded-log-analysis/SKILL.md)「把 Mac 错误和板端记录对齐」 | 离线核对完整性、运行时、方向、计数、应答与回读。按尝试编号保留重测前的失败。 | 缺少 SWD 采样时不能用 Mac 通用错误推断板端拒绝。用六组归档核对角色、计数与恢复。 |
| [embedded-bench-workflow](../../.agents/skills/embedded-bench-workflow/SKILL.md)「离线回放通过后上板验收」 | 独占台架，按授权检查基线、运行故障注入、恢复和独立校验。使用[验收入口](../../devices/scripts/bench_workflow.py)。 | 历史证据不完整时不连接设备。安装或运行异常时进入恢复，恢复未确认时阻止下一轮。 |

## 可复跑的仓内入口

以下作为一个独立 sh 脚本从 **MoteFrame 根目录**执行。首次失败即退出。测试用 Mac 主机目标，使用 manifest 的默认 feature 并按命令显式追加。交叉编译使用 release 和所列 target。本轮工具链为 Rust 1.100.1。离线前须已取得锁定依赖。B 的 FreeRTOS 使用与 CI 对应的 V11.2.0 内核目录，可通过 FREERTOS_KERNEL_DIR 指定。各阶段使用同一组运行条件时才比较资源。

```sh
set -eu
ROOT=Cargo.toml
DEV=devices/Cargo.toml
FW=devices/firmware/fr8029d-bringup
UI=examples/ui-low-memory/Cargo.toml
ARM=thumbv8m.main-none-eabi

# N — 主机错误路径与 ARM 库
cargo test --locked --offline --manifest-path "$ROOT" -p moteframe-core --test faults
cargo tree --locked --offline --manifest-path "$ROOT" -p moteframe-core --target "$ARM" --no-default-features -e normal,features
cargo build --locked --offline --manifest-path "$ROOT" -p moteframe-core --lib --no-default-features --release --target "$ARM"

# D、L — 器件事务、穿戴协议会话与通道
cargo test --locked --offline --manifest-path "$DEV" -p moteframe-gx112 --test temperature
cargo test --locked --offline --manifest-path "$DEV" -p moteframe-wearable-protocol --test session --test channels

# S、O — 通用配置与固件分区，通用 OTA 与固件安装
cargo test --locked --offline --manifest-path "$ROOT" -p moteframe-storage --features config-store --test deferred --test snapshot
cargo test --locked --offline --manifest-path "$FW/Cargo.toml" --features qspi-config --test qspi_config
cargo test --locked --offline --manifest-path "$DEV" -p moteframe-ota --features release-auth --test receiver --test release
cargo test --locked --offline --manifest-path "$FW/Cargo.toml" --features ota-release-auth --test ota_ab

# U — 进入独立消费者工作区，使用它自己的 Cargo.lock、测试目标与库
(
  cd "$(dirname "$UI")"
  cargo test --locked --offline --test render
  cargo test --locked --offline --features ui-low-memory --test render
  cargo build --locked --offline --release --target "$ARM" --features ui-low-memory --lib
)
cargo test --locked --offline --manifest-path "$ROOT" -p moteframe-input --test coordinate_map

# B、V — 仓内 FR8029D 固件亦是独立消费者。链接自己的发布 bin 并核对 ELF。
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
for packet in short long; do
  for rt in bare rtos; do
    features=ble-gatt-xip,ble-gatt-event-driven
    if [ "$packet" = long ]; then features="$features,ble-gatt-dle"; fi
    if [ "$rt" = rtos ]; then features="$features,ble-gatt-freertos"; fi
    CARGO_TARGET_DIR="$out/target" sh "$FW/build-radio.sh" --offline --features "$features"
    cp "$out/target/$ARM/release/fr8029d-ble-adv" "$out/$rt-$packet.elf"
  done
  python3 -B "$FW/tools/gatt_notify_memory.py" compare "$out/bare-$packet.elf" "$out/rtos-$packet.elf"
done
```

## 跨模块评审

| 从用户任务出发 | 指南衔接与交接物 | 整体验收 |
|---|---|---|
| GX112 接到一块板 | 外设指南交付地址、事务、单位和可测驱动。板级指南确认具体 I²C 控制器、引脚、电源和上拉，由固件传入设备地址。 | 现有四项驱动测试覆盖事务和错误。模块到位后核对真实温度、断开返回的错误及重接后的新样本。 |
| BLE 断连后保存，复位再读 | BLE 把断连事件交给固件。固件确认采集已停、窗口足够，再让存储提交最新 RAM 版本。重连后按协议返回实际状态。 | 分项检查已有。整体验收要在连接中连续改三次，核对零擦写，断连后检查只新增一代，复位后从新连接读回最后的值。 |
| OTA ① 正常断链 | 传输挂起后，以同一发布身份重连。RESUME 偏移须同时对齐检查点和擦除边界，且不能超过已收到的连续长度。 | 已收 4500 B 后断链，拒绝偏移 4097，允许从 4096 重传；FINISH 后核对试启动，分别验确认和回退。 |
| OTA ② 活动连接错序或提前结束 | 跳过一块发送后续 DATA，或长度未满就 FINISH，接收器返回 Invalid 并终止活动传输。旧 RESUME 应被拒绝。 | 两种错误分别核对安装日志代数与已确认槽不变，再重新 BEGIN，从零传完并 FINISH，才新增一代安装记录。见[接收器](../../devices/crates/moteframe-ota/src/lib.rs)及[A/B 模型](../../devices/firmware/fr8029d-bringup/tests/ota_ab.rs)。 |

三条跨模块任务按上表分工。板级指南负责产生可链接镜像，验证指南负责解释资源及物理观测。BLE 只把已接收的数据与会话状态交给存储或 OTA。这样配置持久化、安装策略和测量方法各有一个维护入口。

## 开发规范与指南回归

以 `c08f648af21cb3b7f1e220e4ccccaedb9d3553ea` 加本次指南及检查工具为候选。使用锁定依赖，分别在框架根目录执行上表四项新增指南与 `embedded-no-std` 的示例。主机测试共通过 25 次，其中资源管理的两个用例各跑了两种配置。

| 任务 | 本轮离线证据 | 仍需单独验证 |
| --- | --- | --- |
| 架构 | GX112 的 4 项用例通过，指针选择失败时没有继续读。 | 实板电气与读数 |
| 模块 | FR8026D 最小目标依赖树没有服务库，开启 resources 后出现。三项服务组合的 5 项用例通过。 | 其他服务组合及产品启停顺序 |
| 端口 | 共享 SPI、恢复和仅启用资源管理的用例共 8 项通过。另有 1 项 BLE 旧 ACK 用例通过，旧事件没有减少新队列，重复确认只完成一次。 | 异步 DMA 停止及晚到回调 |
| SDK 适配 | MH1902T 外设模拟 5 项通过，最小芯片库在 thumbv7m-none-eabi 上完成 release 构建。 | 原厂代码执行与实板时序 |
| Rust 运行库 | core 故障用例 2 项通过，目标普通依赖仅含 embedded-hal。core 最小库和三项服务组合库在 thumbv8m.main-none-eabi 上完成 release 构建。 | 最终产品 ELF、分配器与外部调用约束 |

仅比较 FR8026D 裸机 `fr8026d-bare`，Rust 1.100.1，release，thumbv8m.main-none-eabi，关闭默认项，固定 resources、diagnostics。按 PT_LOAD 装载范围及 .data 起点到 .bss 末尾核对 ELF。关闭 logging 后装载减少 308 B，静态 RAM 减少 32 B，与 BOOT 符号从 48 B 降至 16 B 相符。此镜像装入 SRAM，以下两列分开报告，栈预留不代表运行水位。

| logging | SRAM 装载 B | 静态 RAM B | MSP 预留 B | ELF SHA-256 |
| --- | ---: | ---: | ---: | --- |
| 开 | 1260 | 68 | 2048 | `5eabcf72539c40526cff80d81597c984072263d6295a76aa6f2c550bf9b351a1` |
| 关 | 952 | 36 | 2048 | `5258f77d9912b37a967415f9b66b879ee136be13ace96e27d20a9d5e2d0eef83` |

另核对 OTA 条件编译，receiver、release、ota_ab 分别通过 9、4、11 项。ota_ab 的 4 项外部 ARM 镜像和签名夹具测试按原条件跳过，未纳入通过数。

在只含候选公开文件的副本中用空 Cargo 缓存运行 `make skills`。分别改动正文、测试目标、索引路径、文档链接、上游版本、OTA 测试所需 feature、来源许可和索引链接的可见性，八次均拒绝，恢复原件后通过。检查器用固定清单查询 Cargo 元数据，不会调用示例脚本。动态 shell 分支、硬件行为和远端 CI 结果不由该检查器判定。

## 离线验证基线

以下为历史离线结果。验证时在提交 `a3ddb931be3ba268fe785f8b9d469bfdec3b06ee` 的代码上运行上述仓内入口。N 通过 1 项，目标依赖树仅含 embedded-hal，ARM 库构建通过。D 通过 4 项，L 通过 4 项，S 通过 13 项，O 通过 23 项，U 两档渲染各 14 项、坐标映射 3 项，独立消费者的低内存 ARM 库构建通过。共 76 项通过。O 另有 4 项依赖 ARM 构建矩阵的槽位、角色及签名输入，常规测试明确跳过。

另用临时 A/B NOR 夹具回放了正常断连续传，以及活动连接错序、提前 FINISH 后重新 BEGIN。两项测试通过，后者分别检查了两种错误情况下旧 RESUME 被拒、安装记录不变，以及从零重传后才新增一代。该补充回放未计入上述 76 项。对文档脚本注入不存在的测试目标，实际以 101 退出，紧随其后的标记命令未执行。

B/V 在相同提交、release 目标、事件驱动和 XIP 配置下，只切换 FreeRTOS 与 ble-gatt-dle。下表均为字节。Flash 为 PT_LOAD 的文件载荷，静态 RAM 包含 .data、.bss 和中间对齐；预算取各 ELF 的 __image_length 和静态 RAM 链接窗口。本组四份镜像各另预留 256 B 诊断区。

|运行时及包型|Flash 使用 / 预算|静态 RAM 使用 / 预算|栈预留（MSP / BLE / idle）|ELF SHA-256|
|---|---:|---:|---|---|
|裸机短包|68024 / 69632|604 / 4096|22272 / — / —|38a8c7012e2d71e2fa6e83d5d89fe56ed1b9655f99275518eb9ed8d0c819b3b1|
|裸机长包|74136 / 77824|1540 / 5632|22272 / — / —|a28b6be660f3a04c6c3d48c65a71e0ec0f80b6d87feb2b50ebafe6ed0d95e736|
|FreeRTOS 短包|71296 / 73728|948 / 1024|1792 / 16384 / 1024|3905c916bccf348f53a46e071cccb0a19bb00225b0c4b5cee99871f6542051f2|
|FreeRTOS 长包|77384 / 81920|1892 / 2560|1792 / 16384 / 1024|6859ed148f5011af5005c7df724bfb8593c7d88dc35a59c0fbcaa384a0fe4675|

启用长包使裸机 Flash 增加 6112 B、静态 RAM 增加 936 B；FreeRTOS 分别增加 6088 B、944 B。两种运行时各自的栈预留不变。实际栈余量仍待在对应镜像、同一 BLE 负载下测水位。

## 产品规格书解析

参考 [embed-ai-assist 的 S2](https://github.com/eroblue/embed-ai-assist/blob/d844ed63552d91c00756463504a09ec78c1852aa/skills/spec-reader/SKILL.md)，把原文提取、需求解读和引用校验分开。无原理图也可先梳理产品需求。收到板图和芯片资料后，用 S1、S3、S4 核对硬件依据。产品项目决定选型、交互和验收条件，框架维护共用能力。

[本地工具](../../devices/scripts/product_spec.py)只用 Python 3.9+ 标准库。按 [S2 指南](../../.agents/skills/embedded-spec-reader/SKILL.md)在仓外私有目录操作。支持带“规格、指标”或“测试项目、测试条件、判定标准”表头的 XLSX。只读单元格原值，不计算公式或还原显示格式，不跟随外链。图片和嵌入对象只登记位置。其他版式、合并单元格含义、附件内容及跨文档矛盾需人工复核。

| 阶段 | 产物和判据 |
|---|---|
| prepare | spec.json 分开保留规格行、测试计划和对象。spec_trace.json 记录来源。uncovered.json 标出未解析项。编号仅在同一输入摘要内有效。 |
| 解读 | 在 review.json 关联功能域、规格行、测试计划、附件页码和待定项。保留严格不等式、单位、模式与禁止项。 |
| check | 用原件重算三份提取结果，验证人工解读的摘要、功能覆盖和引用。退出 0 表示结构一致，2 表示输入或引用无效，3 表示仍需核对。工具不裁决文档内容，也不授予产品验收结论。 |

**公开离线验证**。在仓库根执行 `python3 -B -m unittest discover -s scripts/tests -p test_product_spec.py`，13 项合成回归通过。覆盖列顺序变化、零值、空白、公式、嵌入对象、出处变更、功能域漏项和无效引用。缺少解读或有待确认项时返回 3，原件变更或追溯记录被改写时返回 2。真实产品资料、来源摘要与评审结果只在仓外私有目录保存。

## 硬件资料交叉验证

参考 [embed-ai-assist 的 S1、S3、S4 分工](https://github.com/eroblue/embed-ai-assist/tree/d844ed63552d91c00756463504a09ec78c1852aa/skills)。S1 从板图读连接，S3 从芯片资料读可选功能，S4 再对照当前启用的功能和 Rust 实现。三个指南覆盖其他厂商的人工核对流程。[命令行工具](../../devices/scripts/hardware_review.py)的自动提取范围限于下列版本，尚不支持其他版式、扫描件或原生 EDA 文件。

在仓库根使用 Python 3.9+ 和 Poppler 的 pdftotext。MATERIALS 指向 FR802X 资料包 ZIP，SDK 指向 v0.3.6 SDK ZIP。也可以按 S1、S3 指南传独立文件。输入 SHA-256 不符时停止自动提取，新增资料需重核版式和样例。OUT 为仓外新建的私有临时目录。解析结果只用于本地核对。

```sh
set -eu
umask 077
OUT=$(mktemp -d)
tool=devices/scripts/hardware_review.py
python3 -B "$tool" schematic "$MATERIALS" > "$OUT/board.json"
python3 -B "$tool" chip "$MATERIALS" "$SDK" > "$OUT/chip.json"
moteframe_review_routes() {
  python3 -B "$tool" check "$OUT/board.json" "$OUT/chip.json" --use "$@"
}
moteframe_review_routes touch led swd uart
rc=0
moteframe_review_routes i2c0 touch led swd uart buzzer || rc=$?
test "$rc" = 3
rc=0
moteframe_review_routes usb i2c0 || rc=$?
test "$rc" = 1
```

**离线复核记录**（`fa52eed` 加本轮工具，FR8029D DEV0.2，Poppler 26.06.0）。从原 ZIP 和分开的四份 PDF、一份头文件两种方式提取，两个 JSON 均逐字节一致。第 7 页原理图、封装图、选型表和冲突地址另按渲染图核对。

| 入口 | 实际结果 | 边界 |
|---|---|---|
| S1 开发板手册 V0.1（2026-01-08）第 7 页 | U7 的 42 个 GPIO 和 3 个 MIC 引脚，J7/J8 共 42 个信号位置，J2 七对跳线。PA5 经 R52 接 D7，PC2、PC3 经 R56、R58 接 TK2、TK6。 | PDF 文字坐标只给候选连接，未推断实物跳线、通断或上电电压。 |
| S3 选型表 2025-12 第 6 页、QFN68 参考设计 V1.2 第 1 页、参考手册 V1.5 第 609～610 页 | FR8029D 为 144 MHz、8 Mbit Flash、96 KB RAM，无 PSRAM。系列表含 48 行 GPIO，QFN68 图中未引出 PB8～PB13。 | FR8029DP 的 P 在下一行。未把它的 2 MB PSRAM 算给 D。仅提取部分复用列，未列出的功能待核。 |
| S4 同时选择双键、D7、SWD、调试串口 | 退出 0。45 个物理脚号一致，7 个路由端点匹配。板图 TK2、TK6 分别对应 PC2、PC3 和[芯片通道 4、5](../../devices/chips/freqchip/fr802x/common/src/touchkey.rs)。 | 板级常量与芯片复用匹配。SWD、串口按建议路由核对，未验证运行时配置。 |
| S4 再加入 I²C0、蜂鸣器 | 退出 3。10 个端点无冲突。J7 第 1、2 脚为 PA0、PA1，复用 2。PA4 为 PWM4，复用 5。 | 待核基地址、原生 USB 隔离、上拉电压和 J2 第 1、2 脚短接状态。 |
| S4 同时选择原生 USB 和 I²C0 | 退出 1。PA0、PA1 各报一次独占冲突。 | 此处只检查指定的同时启用组合，USB 转串口使用另一组引脚。 |

**I²C0 资料冲突**。参考手册第 46 页给出 `0x50003000`，第 166 页给出 `0x50020000`。SDK v0.3.6 的 `fr802x.h` 中 `I2C0_BASE` 和[现有 Rust 驱动](../../devices/chips/freqchip/fr802x/common/src/i2c/hardware.rs)均为 `0x50030000`。手册第 48 页和 SDK 的 IRQ 均为 30。保留两处手册差异，改寄存器前需查勘误或实机核实。本次未改驱动，未连接设备。

公开回归在仓库根执行 `python3 -B -m unittest discover -s scripts/tests -p test_hardware_review.py`，使用合成输入和仓内源码。退出 2 表示输入、版本或解析失败，不可作通过依据。离线核对不代替板型、实装和电气验证。

## 第四至第六阶段

- 第四阶段用目标依赖树、服务符号、资源增量和受控主机测试核对模块裁剪与示例。静态指南检查不执行测试。
- 第五阶段验证独立产品与启动失败回收，将工作区密钥扫描、依赖策略和拼写纳入现有三项 CI。
- 第六阶段用合成记录比较 SDK 和回放异步生命周期。V3 锁定配套资源，按事件和分支取消旧流水线，设置作业超时，分开检查 Python 3.11 和 3.14。见[离线验收入口](../standards/README.md#离线验收入口)。

## 第七至第九阶段

- 第七阶段对照最终依赖与符号、共享资源及故障回滚。四组 OTA 夹具按完整名称执行，零命中、跳过或缺失镜像均不通过。
- 第八阶段在同一缓存切换合成 SDK，核对 14 份 MH1902T 和 16 份 FR8029D、FR8029DP 业务镜像。原有 40 份服务预算单独验收。
- 第九阶段保持 18 个入口，V4 增加任务必查项、成对离线回归和配套工具摘要。下游产品索引及升级比较只在本地读取。见[验收入口](../standards/README.md#第七至第九阶段)和[产品索引](../standards/downstream.md#本地产品索引)。

### V4 离线验收

基于 `debfc1d` 的本地候选，Rust 1.100.1。四组镜像夹具执行 6 次精确筛选，均命中且通过。另将两种运行时的普通 OTA 与仅从机短包镜像互换，4 次均因维护标识不符被拒。合成 SDK 在同一缓存内完成 A/B/A 切换，混入旧头文件时按预期编译失败。

30 份参考 ELF 的部分对比如下。每格依次为 Flash、静态 RAM 的增量，单位 B。无线使用 A 槽。完整分组、栈预留、诊断区和镜像摘要由[验收入口](../standards/README.md#第七至第九阶段)逐次生成。

| 对照 | 裸机 | FreeRTOS |
| --- | --- | --- |
| FR8029D 预置摘要 OTA 短包到长包 | +5748、+512 | +5764、+512 |
| FR8029D 签名仅从机到主从 | +34744、+4 | +34736、+4 |
| FR8029DP 仅从机到主从 | +34144、+164 | +34104、+160 |
| MH1902T 五项外设全关到全开 | +3916、+8 | +3912、+8 |

以上仅为离线回放和链接检查，未测运行时水位、射频、真实 SDK 切换或产品接线。

## V3 离线验收

基于 `23238b3` 的本地候选，Rust 1.100.1，Apple Silicon，FreeRTOS-Kernel V11.2.0。测试使用公开夹具和合成参数，未更改固件。V3 复用 18 份指南与两份索引，另锁定 12 份配套资源。

- 主机与工具。Python 3.11 的全量工具回归通过，Python 3.14 复跑指南与关联反例。五条受控 Rust 测试各执行一次，无跳过。合成 SDK 的单位、回调上下文变化和生命周期未知均被识别。异步回放验证两次归还和一次旧回调丢弃，拒绝提前或重复归还。九份清单的依赖审计、拼写和工作区密钥检查通过。扫描沿用单文件大小上限。
- 独立产品。默认与显式最小配置均无服务，完整配置在第二或第三步失败后按逆序释放。独立 FR8029DP 产品同时开启 peripheral、dual 被预期的角色检查拒绝。用 `thumbv8m.main-none-eabi`、`gatt`、A 槽、peripheral 链接，裸机 ELF SHA-256 为 `d7e3124a2dd07a3c08e8a06a81f4f5865444d8d3abdb660cbbbe188e5c834495`，增加 freertos 后为 `05ca1ed635d8002944d47aeacccc40498c397bec3fea3399488264adbd24feef`。本地候选检查前后源文件指纹一致，严格模式拒绝未提交改动。
- 资源。两轮 `make firmware-budget` 的 40 对 ELF 与装载内容 SHA-256 分别一致。服务全关、resources、logging、diagnostics、三项全开五种选择均符合依赖、符号和空间限制。相对全关，三项全开时裸机静态 RAM 增加 56 B，FreeRTOS 增加 64 B。FR8029D 的 256 B 诊断区单列。
- 覆盖边界。本地验收不包含 GitHub 托管环境、厂商 SDK 自动解析、真实 DMA 停机、栈水位或板上运行。下游仍需固定具体框架提交，复测自己的发布组合。

<details>
<summary>四款参考芯片的装载内容 SHA-256</summary>

使用 release。FR8026D 和 FR8029DP 用 SRAM 心跳，FR8029D 用 ble-gatt-event-driven 与 ble-gatt-xip，MH1902T 用 sdk-reference。前三款目标为 `thumbv8m.main-none-eabi`，MH1902T 为 `thumbv7m-none-eabi`。FreeRTOS 版在 FR8029D 追加 ble-gatt-freertos，其余追加 freertos。按物理地址升序拼接 ELF 中有文件内容的连续 PT_LOAD 段，对应 JSON 中的 `payload_sha256`。

| 芯片 | 运行时 | 服务 | SHA-256 |
| --- | --- | --- | --- |
| fr8026d | bare | off | `ff0324cca8d792dcd3741d8f77b19474b49b9187473c32c0e578dff57ddb93ff` |
| fr8026d | bare | resources | `f82467b96f3d131f93c05a3e680a0a7e7d29133e38f4d5b7bba8c3c65ef9a42d` |
| fr8026d | bare | logging | `a3f98e60987f6c13cbaaf0dca5f88db8d736a5464b9b3e825027c1f306772743` |
| fr8026d | bare | diagnostics | `2ea235dea3618ec05a03bc4f86afa596ba2c5a2214c0d23fd50553e7feabff7d` |
| fr8026d | bare | resources,logging,diagnostics | `845d37c5c0007aa6ba31b4a0bb8e02e8b53f730dac16d7f52db1e27095f26feb` |
| fr8026d | freertos | off | `71cc4fe57597d6543dcee3edf339aafdcb2da9a22756f10c12e1e13d9070c94c` |
| fr8026d | freertos | resources | `b2bc81d9fa9ecaec762797758cabb1c2de8bf9cbfc884990ff923eb37d2df740` |
| fr8026d | freertos | logging | `ecd725ab6a117d23dd0594da76e30925fd906197ff8c446428baaeb602930cde` |
| fr8026d | freertos | diagnostics | `0981ff36676cee4c952198488ca1aab9e6db353fe3c27991bbe91528f8b07bed` |
| fr8026d | freertos | resources,logging,diagnostics | `3e2b31092ed5b1a25034a146620c0678ea05632307a61a2007b29e01860d52bc` |
| fr8029dp | bare | off | `1aa97ff9a947f4a63bfe7eff94dd0466843e797860e275994eb879e438251584` |
| fr8029dp | bare | resources | `e9500a729d62b172fac399bf8df8b49fe154dfd22d8ced4a2b07b9d9627564e4` |
| fr8029dp | bare | logging | `18965cba9c42e807497da5d30abc3c76cf62f69c8515f8bf5cf41039701680e9` |
| fr8029dp | bare | diagnostics | `73a07d21c853f1af227a0639d3a9fe7b2825c2bcba500b06603253cd1ad44479` |
| fr8029dp | bare | resources,logging,diagnostics | `147d52ddd041c7845a48e4f9b6296b21bf0ffe9a292a93222c4f338f2e251351` |
| fr8029dp | freertos | off | `2d831dd3d4c889d79f91224a13a077a3d45577ba4ca75a7cb1a511919b1bebe9` |
| fr8029dp | freertos | resources | `98b00eb44642b9b950a0ed59e3fecededb6454751fbe44e56b106e62392d5b3c` |
| fr8029dp | freertos | logging | `58a64b5c80735f799e45dff39bdbb5771bf3e3a6a55ff923381548e3157f91ed` |
| fr8029dp | freertos | diagnostics | `cdb4af688bb48b01f5b518bf92c7fdfcd08cc5aacc5551e4c9328686223832af` |
| fr8029dp | freertos | resources,logging,diagnostics | `0c92b9678823a4ce26497687cef331fe826393eacf973e9c8b90fa189bd3ffcb` |
| fr8029d | bare | off | `537031a2d2a68c63a7a98916e36661c8f2e82f7e810d9e55c5a064462fafff11` |
| fr8029d | bare | resources | `1443d66de67337461fff7857a1fd2624db3a7383e162bb1954928ac81a107771` |
| fr8029d | bare | logging | `a4b1ce2499fdc621f3cb1fbbd4e642d37c396e980feb09c8ffecc6010add6539` |
| fr8029d | bare | diagnostics | `cf5fc5aac64cda4c976ac25667b05c20cc5c516312760d8ff671af67730e3679` |
| fr8029d | bare | resources,logging,diagnostics | `fdd0eedbad17683f24423d1982484e30b2e52602637ca79ed4061fd870d53b9f` |
| fr8029d | freertos | off | `f76fe5ed6f6fbc12c0b0c996c4d160c4aafee4612f7933bc806f99f3c6f16cba` |
| fr8029d | freertos | resources | `9bb17839aeafd6a3965bdfa884d675ef4594d43293bd9261b423a816281b3572` |
| fr8029d | freertos | logging | `29fb8d50f2294ae1d6c97fdc7361ed152260de673cc6d9291bd65143cb709d9c` |
| fr8029d | freertos | diagnostics | `afa907666652779ab10c8a038783f40a076ecc8d5c7d2e73ce7223a0cf389c22` |
| fr8029d | freertos | resources,logging,diagnostics | `e5d74751bf74cc151d5a952c211fe968dc6d26e76ce2aa04839472932bfc0a4b` |
| mh1902t | bare | off | `bc43ec505335302c37284e17f7856a40b9a26534d9803513b49d3722bd62fc64` |
| mh1902t | bare | resources | `88dcedef97bcaddbe2ef0c7eca7d54891a7fce0c6e2b457f5073cde004d4634e` |
| mh1902t | bare | logging | `7ba003957bddbc0f33418d51666f134be8978b42e9487b4ce1201c15d5207ce9` |
| mh1902t | bare | diagnostics | `3165714cb3787bea68cf8fca07543a7f20749b569c05c48f9ddb6e60f5e22961` |
| mh1902t | bare | resources,logging,diagnostics | `3446aa095181d9a07270ca21b7636b78577a8f67aa071ef0d392d54a24d3a549` |
| mh1902t | freertos | off | `3eb98640fcaed384c51be4b945a88a9e920980af7dee280db1ed90481c171b5d` |
| mh1902t | freertos | resources | `a66ed2cebff0f13abf8f533ac72a419a68a688a8f2992d068495b3e135b92b90` |
| mh1902t | freertos | logging | `c7cf67422456e0bcb07a3a365448063278e20c319cf48a4fc78ac36523dc95ca` |
| mh1902t | freertos | diagnostics | `f509a4d11c4baec548d23f6850bec9893bc5746f51b60a7a698b78607d4ebc02` |
| mh1902t | freertos | resources,logging,diagnostics | `fbb0e3554f42701c70045e796e80db61fbbe8003d7cee51fccfdd0a6164f0a88` |

</details>

## 维护与验收

前三阶段的锁文件格式为 V2，保留 18 份指南的字节摘要和上游版本。两张索引按指南名关联任务、标题和触发示例。用 `python3 -B -m unittest scripts.tests.test_skills scripts.tests.test_boundary` 复核，66 项通过。反例覆盖长围栏、未闭合的注释、链接内插入标记、互换台架与日志入口、测试程序参数冒充 Cargo feature、异常路径回显。调换完整行的顺序、有效的 `-- --exact` 和含行内代码的标题均保留。测试采用本地夹具，不执行指南中的设备命令。

- 运行 [Skills 校验器](../../scripts/check_skills.py) 的入口为 `make skills`。参考来源与本地适配分开记录，升级与离线核对见[维护指南](../standards/README.md)。具体行为按每份指南的示例和反例验证，禁止将 Markdown 当成可执行脚本。

- 更新指南时，核对目录名和 `name`、任务描述、[入口索引](../../AGENTS.md#find-the-relevant-embedded-guide)及上表的相对链接。按受影响的 N、D、B、V、L、S、O、U 入口复跑示例，同时检查对应的失败场景。两项台架指南在仓库根运行 `python3 -B -m unittest discover -s scripts/tests -p test_bench.py`。真实记录回放和受控台架操作按[预置摘要 B→A](../../devices/firmware/fr8029d-bringup/README.md#t3-pinned-ba)分开执行。
- [公开文件检查](../../scripts/check_boundary.py)按完整路径放行本设计和十八份指南。[边界回归](../../scripts/tests/test_boundary.py)覆盖未评审指南、额外文件及指南符号链接。在仓库根执行 `python3 -B -m unittest discover -s scripts/tests -p test_boundary.py` 和 `make boundary`。
- 下游集成时验证固定版本的链接和任务选择。自动加载取决于使用方的宿主配置。实板接线、BLE 会话、启动回退、栈水位、时序、功耗、真实掉电和面板表现，按硬件及镜像单列。

## 第十至第十二阶段

- 第十阶段检查下游例外变更、产品限额与框架参考镜像的配置完整性。
- 第十一阶段验证 C 与 Rust 双向调用、不同构建模式及共享电源的停机恢复。
- 第十二阶段将职责回归纳入 V5，并分开执行 C 端消毒器和 Rust 回调的 Miri 专项。

### V5 离线验收

基于 `cc38329` 的本地候选。保留原 18 个入口和 36 条用例，V5 新增 8 条职责检查。命令和前置依赖见[离线验收](../standards/README.md#第十至第十二阶段)。以下仅记录合成输入和公开参考镜像。

| 范围 | 离线结果 |
| --- | --- |
| 例外复审 | 更改期限、原因、保护、退出或范围时，单独更新证据或审批均被拒。 |
| 预算 | Rust 1.100.1 重建 40 份服务和 14 份 MH 外设镜像。对照未变的设备源码，复用并校验 16 份无线 ELF 与打包载荷。70 个组合按独立清单核对，缺项、重复及错配反例被拒。 |
| 双向 FFI | Debug、Release 均完成 A/B/A、布局校验和同步回调。旧头及旧库分别被编译和运行检查拒绝。Clang ASan、UBSan 覆盖合成 C 端。 |
| 停机与电源 | 合成记录阻止 3 次休眠、丢弃 1 次晚到回调、完成 1 次唤醒恢复、停止 2 个会话。 |
| 下游限额 | 示例恰好达到增长上限时通过，超出 1 B、栈预留不足及重复键被拒。 |

主机与独立消费者均使用本地候选。18 个指南对应的 24 条 Rust 和 20 条 Python 用例逐项执行，均命中且通过。独立消费者验证默认、最小和完整配置下的 Debug、Release 行为，FR8029DP 两种运行时均链接，冲突角色被拒。

三组评审分别复查预算、FFI 和电源回放。补充同数量配置错位、服务项混淆、独立绝对限额、首个非法事件和汇编边界的反例。逐一移除 10 处电源保护时，测试均能检出。临时将回调移入 C 断言后，Release 检查失败。让旧库在校验前先读一次，调用计数检查也按预期失败。

主机使用 Apple Silicon。Miri 专项由 CI 执行，本轮本地没有解释器结果。未运行原厂 SDK、未测真实耗电、DMA 时序或实机栈水位。

## 第十三至第十五阶段

基于 `fc3095a` 的本地候选，保持 18 项指南，新增[执行检查及反例](../standards/README.md#第十三至第十五阶段)。验收只涉及主机、离线回放与参考 ELF。

| 阶段 | 优先级 | 验收对象与判据 |
| --- | --- | --- |
| 13 | P2 | 核对四芯片装载区与运行区、任务栈、MSP 和诊断区。篡改 MH1902T FreeRTOS 镜像副本的任务栈地址或数据段长度均被拒。 |
| 13 | P2 | 核对 16 个设备成员的本地依赖方向和运行时选择，反向边被拒。 |
| 14 | P2 | 验证作业步骤和执行结果。条件跳过、忽略失败、遗漏成功输出不能作为通过依据。 |
| 14 | P2 | 用独立产品夹具核对目标、bin、依赖与特性，拒绝关闭例外复用证据、禁用 bin、错误特性及仅开发依赖。 |
| 15 | P3 | 生命周期样例处理 2 个事件，拒绝 3 个请求，其中满队列 1 个。 |
| 15 | P3 | 同一时间线释放 2 次，阻止休眠 1 次，忽略晚到通知 1 次，恢复 1 次。 |
| 15 | P3 | 主机探针使用真实资源租约，覆盖隔离、拒绝竞争和重新申请。Miri 留给 CI。 |
| 15 | P3 | 八个可移植库的外部调用样例检查代表性符号、签名、默认项与失败后的状态。 |

参考预算重建 40 份服务和 14 份外设镜像，复核 16 份既有无线镜像及其打包载荷，原汇总逐字节一致。未重新构建无线固件。没有实板、真实耗电或栈水位结论。

三组评审复核地址与依赖边界、下游和 CI、回放与接口。新增工作区条款编号检查，保留原预算条款 MOD-06。补入装载截短、运行段进入 MSP、特性转发、Cargo 配置覆盖、过程宏、旧回滚证据、命令被替换和重复投递编号等反例。在隔离副本中分别删除 BLE 方法、改变签名及改变满槽返回值，消费者均能检出。

## 第十六至第十八阶段

沿用 18 项指南，增量检查见[验收入口](../standards/README.md#第十六至第十八阶段)。不改变固件和硬件流程。

| 阶段 | 优先级 | 反例及通过条件 |
| --- | --- | --- |
| 16 | P2 | RAM 段尾超出节、物理别名重叠须拒绝。分开的空闲区不能合成连续空间。 |
| 16 | P2 | 等量替换设备成员、通过间接依赖或不同拼写引入运行时须拒绝。 |
| 16 | P3 | 默认或关闭默认时，额外转发的功能须在实际目标图中检出。 |
| 17 | P2 | 密钥扫描、Python 和 Swift 子步骤缺失、替换、跳过或重复均须检出。 |
| 17 | P3 | 同名入口换源、同尺寸换镜像、旧资源量表与旧审批不能沿用。 |
| 17 | P3 | 围栏或注释中出现的示例编号不能作为继承依据。 |
| 18 | P2 | 停机先拒绝新请求再排空，覆盖截止前后、恰好到期、回绕、迟到与重复消费。 |
| 18 | P3 | 外部消费者实际调用图像描述、面板初始化、输入队列和布局分配并验证失败状态。 |

### 离线验收与复审

本次在 90b4d08 基线上验证工作区候选。Python 3.11 运行 368 项，3.14 专项 100 项，18 项指南对应 44 项离线用例。Mac 本地逐项执行 13 个 Swift 步骤。独立产品、SDK 切换、ASan、UBSan 和联合回放通过。GitHub 执行凭证只在本地检查结构和缺失反例，固定 Nightly Miri 留给 CI。

重建 40 组服务和 14 组外设，复核既有 16 组无线 ELF 与载荷，评审修复前后预算表一致。对 MH1902T 裸机及 FreeRTOS 的 ELF 内存副本扩大运行段 1024 B，均拒绝。用真实参考镜像复算产品预算，逐项篡改四个资源数值均拒绝。独立 Cargo 夹具更换同名 bin 的源文件被拒绝。未验证私有产品发布或实机表现。

三组复审补查预留节分配标志、单独芯片的特性转发、跨步骤重复命令、顶层执行器覆盖、缺失初始化载荷、跨行示例、跨票据计时与未消费结果。隔离副本去掉面板失效处理或加入隐式重试时，外部调用断言均失败。

## 第十九至第二十一阶段

沿用 18 项指南和三个 CI 作业。按[离线入口](../standards/README.md#第十九至第二十一阶段)分开验收。

| 阶段 | 优先级 | 回归判据 |
| --- | --- | --- |
| 19 | P2 | A 的例外在 B 关闭后回到 A，复用审批或依据任一项均拒绝。 |
| 19 | P2 | 使用独立镜像预算，任务栈漏列、同数量替换和运行时误标均拒绝。 |
| 20 | P2 | 五组设备检查独立出具回执。删除、替换、跳过和子命令失败均检查。 |
| 21 | P3 | 空闲或纯软件队列可正常停机，不能跳过排空和中断确认。 |
| 21 | P3 | 本地原厂头文件验证支持候选指纹、固定摘要和目标 ABI 核对。 |

### 离线验收与复审

以 f62778d 为基线，在工作区候选运行 Python 3.11 共 378 项、3.14 专项 110 项及 18 份指南的 44 个离线用例。专项和全量有重叠。合成 SDK 切换、ASan、UBSan 和停机回放通过。使用本地 MH1902T 原厂头文件的当次快照验证 UART0 头文件契约，基地址与返回类型变异被拒绝。没有独立供应商版本认证、原厂库链接或硬件结论。

用既有 MH1902T 参考 ELF 复算裸机与 FreeRTOS 预算。任务栈分别为 0 和 2048 B。最低预算设为 1024 B 时，漏报一项或误标裸机均被独立清单拒绝。使用既有 ARM 夹具单独运行 FR8029D 摘要、签名和清单三组测试，覆盖常规测试默认跳过的四个不同用例。

五组设备检查的 32 条命令逐项模拟失败，均未出具通过回执。签名准入、角色、维护切换和 Flash 恢复四组实际通过。MH1902T 的默认及全功能主机测试、目标检查通过。本机缺少 ARM QEMU，未签发整组回执。另核对裸机和 FreeRTOS 的 36 份参考与回放 ELF 链接、布局，单独通过 7 项无需模拟器的故障检查。完整模拟、其余 10 项故障、远端执行回执和 Miri 留给 CI。

三组评审后补查同版本回滚的两份历史依据、设备组的子命令顺序与环境、零会话的空时钟表，以及寄存器宽度缩窄但偏移不变的反例。合成头文件使用真实 Clang 编译检查。未修改固件，未操作开发板。

### 第十九至第二十一阶段的 CI 补记

[提交 a412cb043b8f597af69cd8acdf3436e907d37583](https://github.com/byx-darwin/moteframe/commit/a412cb043b8f597af69cd8acdf3436e907d37583) 的[运行 51876809921](https://github.com/byx-darwin/moteframe/actions/runs/51876809921) 三项成功。[离线作业](https://github.com/byx-darwin/moteframe/actions/runs/51876809921/job/160386554477)通过 Miri 回调和资源所有权检查。[设备作业](https://github.com/byx-darwin/moteframe/actions/runs/51876809921/job/160386554310)通过 MH1902T 裸机和 FreeRTOS 的 QEMU 启动、坏初始化拒绝、各 9 组 IRQ9 回放及 17 项故障验证，包含本地未执行的 10 项。[Mac 作业](https://github.com/byx-darwin/moteframe/actions/runs/51876809921/job/160386554547)通过探针回归。以上只适用于该提交，不含实机结果。

## 第二十二至第二十四阶段

从 a412cb0 的工作区候选验证，沿用 18 份指南与三个作业。执行入口及限制见[离线验收规范](../standards/README.md#第二十二至第二十四阶段)。

| 阶段 | 验收结果 | 证据边界 |
| --- | --- | --- |
| 22 | 签名准入、独立角色、维护切换和 Flash 恢复四组通过。五组按命令核对名单、结果和次数，拒绝空跑、漏测、过滤、跳过及等量替换。 | 对已有 ARM 夹具分别执行 digest、signed、manifest，覆盖 4 个不同的延期用例。MH1902T 整组回执未签发。 |
| 23 | 用既有 MH1902T 裸机与 FreeRTOS ELF 配合合成预算复算。Flash 上限低 1 B、沿用旧摘要放宽 1 B、同名 bin 换板型或功能、回滚混用新限额均拒绝。恢复历史预算并给出新验收编号通过。 | 检查器只验证给定输入。另用合成回归覆盖[历史索引迁移](../standards/downstream.md#预算变更与历史记录迁移)，无产品发布或运行时水位结论。 |
| 24 | 对照上次记录的六份头文件组合摘要，本地 Clang 通过 UART0 七个成员的 ARM 检查。三个作业摘要均核对检出提交和运行尝试。 | 原厂检查只覆盖头文件。离线重放设备及离线作业的回执字段，Mac 作业使用合成字段，尚无本次候选的远端运行。 |

### 评审与本地复验

三路评审后，Python 子进程改用同一解释器。Rust 逐条检查测试汇总，对照 ARM 延期分组。NOR 主机模型的两条进度消息之后，还要检查 34 个不同中断状态的恢复和 3 次数据损坏拒绝。裁掉尾段、漏掉切点、重复状态和替换损坏位置均拒绝。增加旧预算迁移后回滚、缺失 CI 摘要和保持位宽不变的偏移反例。检查工具及清单进入公开白名单和版本锁，固件目录保持不变。

整仓 make check、ARM make build、锁定依赖审计、SDK 切换、ASan 和 UBSan 通过。最终 Python 3.11 回归 384 项、3.14 专项 116 项和指南 44 项均通过，三组有重叠。MH1902T 默认及全功能主机测试、目标静态检查和 7 项无需模拟器的故障验证通过。本机缺少 qemu-system-arm，用上一阶段 CI 日志验证双运行时及 17 项故障输出解析。另 10 项故障、完整 QEMU 和 Miri 仍需在本次候选的 CI 确认。未操作硬件。

## 第二十五至第二十七阶段

以 f4e07a0 为基线的本地候选。沿用 18 份指南与 V5 锁文件。运行方式见[开发规范](../standards/README.md#第二十五至第二十七阶段)。以下结果来自离线检查，不含远端作业或实机验收。

| 阶段 | 通过的检查 | 证据范围 |
| --- | --- | --- |
| 25 | FR8029D 签名 2 项、预置摘要 2 项、清单 1 项和 FR8029DP 1 项全部通过。分别核对 4 组独立回执和 8、4、4 份预置摘要、签名、DP 预算。 | 复用已有 ARM 夹具。用上述实际回执和其他步骤的模拟值运行设备汇总，逐一移除 OTA 回执均失败。误用签名目录运行摘要清单测试也被拒绝。 |
| 26 | 已有 MH1902T 裸机、FreeRTOS ELF 搭配合成预算，正确目标通过。每份分别改报 RISC-V、x86_64、ARM Linux、大端 ARM，同步更新预算和摘要，8 次均拒绝。 | 另重新链接 14 份 MH1902T 外设组合并核对预算。两版关闭外设组合在内存中把 ELF 机器类型改为 RISC-V 后均被拒绝。没有替换原始镜像。 |
| 27 | 独立消费者默认、最小、完整配置均运行 Debug 和 Release。完整配置验证跨订阅者退订、越权释放、上一代回调及释放均无效。未停稳时重领返回 Busy，确认空闲后仅释放一次。 | 使用真实资源租约和模拟调用身份、空闲信号。另通过 FR8029DP 两种运行时的独立链接及互斥角色拒绝。 |
| 27 | 复用前次核对的六份原厂头文件组合摘要，本地 Clang 通过 UART0 原有检查、新增 44 项寄存器偏移和宽度、数组长度下限、SPI 半字标量及 IRQ9 检查。新增 16 个布局与中断反例全部拒绝。 | 检查选定寄存器和中断编号。未链接原厂库，未执行原厂工程或访问硬件。 |

三角色复审核对了 OTA 回执、产品镜像和共享资源及 SDK 契约。修正模拟测试误写回执、慢测进度误判和数组缩短漏检，补充夹具目录混用、SPI 同宽数组、资源隔离及 ELF 机器类型反例。复核未发现遗留阻断项。

整仓 make check、make build、供应链审计、公开边界、密钥扫描、拼写检查、合成 SDK 切换、C ASan 与 UBSan、电源回放均通过。Python 3.11 回归 390 项、3.14 专项 122 项、指南 44 项，统计有重叠。设备离线准入、角色、维护切换、Flash 恢复四组均通过。MH1902T 默认及全功能主机回归、目标静态检查和 7 项无需模拟器的故障验证通过。本机缺少指定版本的 Miri 与 qemu-system-arm，未执行其余 10 项故障验证，未签发 MH1902T 整组回执。远端 CI 待推送后验证。

## 第二十八至第三十阶段

基于 15697ee。沿用现有 18 个入口和三项 CI。对应命令与判据见[维护指南](../standards/README.md#第二十八至第三十阶段)。

| 阶段 | 离线核对 | 证据范围 |
| --- | --- | --- |
| 28 | FR8029DP FreeRTOS GATT 客户端通过合成 ATT 对端回放。栈填充水位和最小 PSP 余量均为 752 B，阈值 512 B。Mac 上八项 Swift 自测各有独立输出，另五项只做编译或类型检查。 | 本地模拟和主机工具自测，未接板。 |
| 29 | 三款 FR 共享主机构建校验。隔离检出覆盖错误版本、额外文件、保留索引状态的内容变更、头文件遮蔽及恢复。产品历史覆盖快进、回退、分叉和丢失历史，回滚须匹配原预算。 | 合成产品历史及本地 FreeRTOS 检出。 |
| 30 | 本轮构建基础服务 40 项、MH1902T 外设 14 项。复用已保留的无线夹具，预置摘要 16 项、签名 8 项、DP 8 项。B 减 A 的 Flash 差值为 −48 至 +112 B，静态 RAM、MSP 和任务栈预留差值均为 0 B。另核对四组 OTA 回放的六次精确执行。 | 86 项是预算条目数。无线镜像沿用历史编译结果，本次只重新核对，并未重新验收硬件。 |

### 三角色评审与复验

- CI 与模拟。断开帧按 TX_DONE 完成记录，校验 LLID 和待发状态，最大服务间隔按微秒报告。该次模拟共 1078 次轮询，最大间隔 180 µs。省略读取或取消 PSP 观测均拒绝出具回执。Swift 自测即使输出正确，随后非零退出也不签发回执。
- 内核与下游。补查共享桥接头的缺失、符号链接与遮蔽。独立检出复用 Cargo 缓存，保持 tasks.c 时间戳且令 Git 忽略工作区变化。FR8026D、FR8029D、FR8029DP 均拒绝内容变更，恢复后各自 ELF 的 SHA-256 与变更前一致。
- 预算与来源。工具版本和 Markdown 表头分行。独立读取签名第 2 代标记及 DP 第 17 代身份。旧代签名和 DP 各 8 份均拒绝。三个无线组分别拒绝错槽和截短的打包文件。核对 86 行 ELF 摘要及表格列数。

本机检查环境为 Rust 与 Cargo 1.100.1、Apple Clang 21.0.0、Rust LLD 23.1.5。整仓 make check、make build、独立产品样例、SDK 切换、ASan 与 UBSan、电源回放、依赖审计、密钥扫描及拼写检查均通过。Python 3.11 回归 401 项、3.14 专项 133 项、指南 44 项，三组有重叠。设备准入、角色、维护切换、恢复四组通过。MH1902T 仅复查现有离线能力，包括 7 项不依赖模拟器的故障用例。未处理其独立 P1。本机无固定版本的 Miri 环境及 ARM QEMU，未运行这两项与依赖 QEMU 的 10 项故障用例。远端 CI 待后续提交验证。

## 第三十一至第三十三阶段

基于框架提交 `3ba6a66cc712e5672ff581ce14d4a5eb1fbe19a7` 的本地候选。检查方法见[执行入口](../standards/README.md#第三十一至第三十三阶段)。以下结果均来自离线环境。

| 阶段 | 验收记录 | 限制 |
| --- | --- | --- |
| 31 | MH1902T 裸机和 FreeRTOS 共 14 份参考 ELF 核对通过。在内存副本中改变架构、栈符号名称或所属节均被拒绝。FR8029D 主从 A 槽两版也通过产品镜像读取器，FreeRTOS 静态任务栈共 30,720 B。 | 只核已声明的映射和符号约定。同架构具体芯片、实际板型和运行期栈水位仍需独立证据。 |
| 32 | 临时 Git 仓库验证同提交、快进，拒绝逆向、分叉和不能证明祖先关系的截断历史。设备检查 central、fr26、mic1、secure_gatt、touch、m4 各输出一份本地回执。 | 合成输入与本地回执仅证明脚本执行。实际回退按 DS-04 验收。 |
| 33 | 八个可移植包的同一消费者分别运行 Debug 和 Release。覆盖传递依赖、引脚与能力冲突。分开回放队列已满时的正常拒绝和停机拒绝，后者只记停机，溢出为零。 | 调用样例只覆盖所选接口。联合回放使用两个等待槽。 |

### 三角色评审与复验

- 镜像与升级。补查架构字节序标志、歧义栈名、栈和内核函数所属节。用产品索引实际入口验证框架分叉也会被拒绝。
- CI 证据。分别核对短包与长包的主机 Clippy 及 25 个单功能检查。执行清单与验收清单独立，重复 GPIO 替换 OTA 也会被拒绝。核对套件内测试名，拒绝等量替换。维护回放直接使用当次构建产物，核对引导镜像和四份维护镜像。各配置均通过 12 项 STIG 回放。
- Rust 与事件。交叉核对 Cargo 产物配置和消费者执行标志。为自引用及反向排序提供独立诊断，拆开满队列与停机的单原因回归。

额外链接试验发现，FR8029D 的 HCI Central 静态检查组合直接生成独立 XIP 时，普通裸机超出 IMAGE 7,064 B，紧凑裸机和紧凑 FreeRTOS 分别超出 4,120 B 和 3,064 B。此组只报告短包 16 项、长包 25 项主机回归及 Clippy。预置摘要组按原有槽位和角色另行构建，16 份应用 ELF 和三项精确 OTA 回放通过。主从 A、B 槽各自的裸机载荷均为 117,776 B，FreeRTOS 均为 120,808 B。未改变固件或分区。

最终复核六份设备回执。central、fr26、mic1、secure_gatt、touch、m4 各核对 6、47、3、4、10、6 项，共 76 项。六组内含 296 次 Rust 测试通过，按运行次数计，跨配置有重复。逐组移除回执、重复回执或模拟跳过步骤，18 个反例全部拒绝。另在隔离目录开启 Release 库的调试断言，消费者检查按预期拒绝。

本地 make check、make build、独立产品、SDK 切换、ASan、UBSan、电源回放、9 份依赖图审计、密钥和拼写检查通过。Python 3.11 回归 418 项，3.14 专项 150 项，18 份指南的 44 个用例通过，三组有重叠。MH1902T 跑完不依赖模拟器的 7 项故障测试，独立 P1 留待专项处理。本机缺少指定版本的 Miri 环境和 ARM QEMU，未运行 Miri、QEMU 及其余 10 项故障测试。未上板，远端 CI 待验证。

## 第三十四至第三十六阶段

| 阶段 | 变化 | 验收边界 |
| --- | --- | --- |
| 34 | 补齐设备作业 13 个步骤的命令及执行回执。按独立的用例名称清单提示缺失、增加和重复。 | 六组 76 项与新增步骤分别核对。不能由 CI 配置推断执行结果。 |
| 35 | 对照 25 个单功能构建的 Cargo 库与依赖特性，分别检查各无线镜像和引导 ELF。 | 不改固件。依次拒绝截断、无装载段、错误入口、运行时或选项不符。 |
| 36 | 对比两个提交中的条款和等级，关联本地检查与三项远端作业。 | 旧日志用于解析回归。新提交、不同尝试或资料不全时不能签发合并验收。 |

复查命令及证据范围见[验收入口](../standards/README.md#第三十四至第三十六阶段)。本轮不做硬件操作，MH1902T 独立 P1 保留。

本地验收基线为 5be7aa3 加本轮改动。按工作流指定目录离线执行 13 步，逐项核对独立回执。六组 76 项包含 25 个单功能构建和 23 份链接镜像。12 组 Rust 清单共 44 套、296 次用例记录，跨配置存在重复。条款对比用 5be7aa3 与其父提交回放，检出 DS-05、MOD-08 和 RS-06 的正文变化。旧 CI 三项作业导出缺匹配的本地结果，汇总按未验处理。

三角色评审后补了改名重复步骤、清单缺组、空套件、同名异包、装载区越界、任务栈、调度向量及异常索引检查。另修复 Make 预览空跑、PR 检出混用、失败状态展示、条款注释和非提交对象。23 份参考 ELF 各自匹配，离线抽查的 373 次字段变异均被拒绝。这些内存变异只用于本轮复核，长期反例见[自动化测试](../../scripts/tests/test_profiles.py)。

本机另跑 MH1902T 无需 QEMU 的 7 项故障回归。指定的 Miri 环境、ARM QEMU 与依赖它的其余 10 项故障回归留给 CI。远端执行和硬件结果均未计入本地验收。

## 第三十七至第三十九阶段

沿用 18 项指南。按[验收入口](../standards/README.md#第三十七至第三十九阶段)核对实际测试命中、参考 ELF 架构和离线环境，合并验收时校验准备步骤、分支、专项日志与下游变更范围。对照缺失、跳过、重复、异构架构、错误分支和跨尝试日志反例。公开记录只保留汇总，设备与生产 SDK 验收另行安排。

以 11f9a48 加本轮工具改动离线验证。按工作流目录运行七个入口的 21 条直接 Cargo 测试，与该提交的设备作业逐条比对，278 个套件中通过 1,293 次、按清单延后 5 次。跨配置包含重复用例。FR8029DP 首轮只复跑直接测试，完整矩阵见下文。六组设备检查共 76 项。另用 23 份原始 ELF 回放，原件全部通过，内存中清空属性、声明 ARM 指令或改变 Thumb 标记的 92 个反例全部拒绝。

三角色复核补充了未登记命令、交叉混用日志、故障重复跳过、ISA 标记、内核子目录及设备工具变更反例。用 3ba6a66cc712e5672ff581ce14d4a5eb1fbe19a7 和 11f9a48 各自的父提交复核升级清单。历史日志可提取一次 Miri 回调检查、两版各一次模型启动和九组 SDK 回放、17 项模型故障。旧导出缺新回执标记，正式汇总拒绝。新格式只在离线夹具中验证，当前 Mac 缺少指定 Miri 和 QEMU，远端新提交仍待验证。未改固件或操作硬件，MH1902T 独立 P1 保留。

### 第三十八阶段架构属性与 FR8029DP 矩阵复核

- FR8026D、FR8029D 共 23 份既有参考 ELF 逐份通过。对内存副本分别删除 ARM、Thumb 或两个标记，同步更新属性节、厂商记录和文件记录长度。三组共 69 次均因 ISA 标记缺失被拒。另六组错误值或重复标记共 138 次均被拒。原件摘要未变。
- FR8029DP 的 15 处循环共 49 个取值。逐个删除或以同一循环的另一值替换，同步调整内存中的步骤摘要后，98 次均被组合清单拒绝。另有三项回归检查循环体忽略所选功能或时序的情况。
- 在 Mac 隔离构建目录离线执行完整 `psram` 步骤。直接执行 80 次 Cargo 构建、7 次 Clippy、2 次特性树检查和一次全特性测试。95 项通过，延后的 1 项角色与槽位用例在镜像生成后单独通过。裸机和 FreeRTOS 的仅从机、主从两种角色及 A、B 两槽均通过镜像预算检查，分别取得 `ota_dp` 回放与 `dp` 预算回执。
- 另跑 FreeRTOS GATT 客户端模拟回显与断连，模拟任务栈水位及采样 PSP 余量均为 752 B。该结果仅适用于此配置和模拟负载，未作实板测量。

## 第四十至第四十二阶段

按[任务入口](../standards/verification.md)复查统一 ELF 属性、下游功能转发、工作区变化、Python 必测命中和 Mac 独立日志。阶段演进见[历史](../standards/history.md#第四十至第四十二阶段)。硬件、生产 SDK 和 MH1902T 独立 P1 不计入本轮。

以 `afbe0c3` 加本轮维护工具、检查配置和文档为候选。以下均为离线结果。

- 40 阶段对 23 份已有 FR8026D、FR8029D 参考镜像复核，207 次属性异常均被拒绝。另复核 32 份已有无线 ELF（FR8029DP 8 份、FR8029D 签名 8 份、预置摘要 16 份）。这 32 份和 2 份本次链接的 MH1902T 镜像分别经预算和下游入口检查。每份在内存修改两个版本字段、标志、头长、两项指令集属性、合规字符串及宽字符宽度，544 次异常检查均被拒绝，原件摘要未变。重新构建的四芯片 40 组服务与 MH1902T 14 组外设预算在评审修复前后逐行一致。
- 41 阶段用独立 Git 夹具覆盖三个作业的提交错配、暂存、工作区修改、未跟踪文件及忽略文件保留。Python 3.11 全套 456 项通过，其中必测 26 项。Python 3.14 专项 188 项通过，其中必测 24 项。两套均无延后，专项与全套有重叠。清单缺项、重复、意外跳过和失败均阻断回执。
- 42 阶段在同一 Mac 离线执行 Swift 8 项自测、5 项编译或类型检查。三作业模拟日志验证通过及拒绝路径。旧作业日志仅用于兼容性回放，旧 Mac 日志虽可识别 13 个步骤，但缺本次新增的运行身份，不能计入新验收。当前候选的远端工作流、Miri 和 QEMU 仍需在对应 CI 验证。
- 多角色评审后统一了头部与可选属性值检查，覆盖独立产品链接。修复跨步骤重复成功行、回执后额外命令组和非探针步骤错误标记的误计，隔离 Git 签名设置，补齐 Tcl 准备和必测源码摘要。下游检查区分默认可达的本包功能与可能启用的依赖，弱转发不单独启用依赖。
- 整仓检查发现旧矩阵夹具只有 4 字节，已改用完整头长并模拟异常标志位。资源锁新增的扫描测试摘要触发通用密钥规则。按文件、字段和完整摘要行限定例外，并复算源文件摘要。异路径、同文件另一字段和错误长度均继续拦截。

## 第四十三至第四十五阶段

在 `03552b6` 基础上复核[回执与预算](../standards/verification.md#合并本地与远端验收)、[下游迁移](../standards/downstream.md#条款变更清单)和[条款完整性](../standards/README.md#修改编号条款)。现有 34 条编号、等级和原意保持不变。仅改维护工具、回归和文档，未修改固件或操作硬件。MH1902T 独立 P1 仍未处理。

- 43 阶段按第 42 阶段当期清单回放三份旧作业日志，分别识别 19、76、22 个执行字段。逐项移除 117 个字段之一或任一 Python 汇总，复核均拒绝。旧日志没有新预算记录，不计入本轮远端验收。合成作业验证完整报告与 JSON 导出，失败时不输出预算。
- 44 阶段补构建依赖、目标条件及四种显式入口的增删和功能门槛对照。重新构建四芯片服务 40 组、MH1902T 外设 14 组，另复用已有签名 8 组、预置摘要 16 组和 FR8029DP 8 组无线 ELF。86 条预算的七项字节数与表格一致，ELF 摘要与上阶段一致。未上传原始日志和镜像。
- 45 阶段核对 28 条必须、4 条建议和 2 条可选规范。保留历史入口，修正 12 处阶段链接及 4 处间接链接。18 个指南通过离线检查。
- 三角色评审后补测同秒错组、同一步骤工具版本混用、跨槽重复、栈及容量异常、Python 命令替换与矛盾结果、回执时段越界、不可能的本地跳过、空表格条款和非标准编号格式。按原反例复核，均未再现误判。
- 本地九项检查覆盖整仓检查、目标构建、独立产品、SDK 切换、C ASan 与 UBSan、电源回放、指南测试、供应链和密钥扫描。Python 3.11 全套 460 项（必测 30），Python 3.14 专项 192 项（必测 28），均无跳过，计数有重叠。本机未运行 QEMU 和固定 Nightly 的 Miri，须在对应提交的 CI 核对。

## 第四十六至第四十八阶段

基于 `9d61f07` 维护验收工具、回归和使用指引。硬件、生产 SDK 与 MH1902T 独立 P1 单列。

- 46 阶段复核 [Rust 测试与补验](../standards/verification.md#rust-命令与延后补验)和[预算归档](../standards/verification.md#预算归档)。构建与归档共用资源限制。
- 47 阶段核对[产品变更清单](../standards/downstream.md#条款变更清单)与新增加强条款的证据。验证路径和来源改动只在公开清单显示必要的信息。
- 48 阶段区分链接和义务变更，维护[条款验收方式](../standards/verification.md#条款验收方式)。

### 本轮离线验收

- 回放第 45 阶段的设备作业日志。21 条 Rust 命令累计通过 1,293 次，5 次延后涉及 3 个不同的 OTA 用例，均在对应的镜像步骤完成补验。对命令、时间、结果和归属做 151 次单项变动，全部被拒绝。完整报告和失败时禁止导出预算另用合成作业验证。历史日志只用于回归，本轮远端状态另查。
- 重新构建四芯片服务 40 组与 MH1902T 外设 14 组，重新读取原有签名 8 组、预置摘要 16 组、FR8029DP 8 组无线 ELF。86 组的七项资源值、ELF 摘要与检查器版本均与上阶段的本地基线一致。预算检查不提供实测栈水位。
- 用合成产品验证升级和回退，拒绝复用两段历史中的旧证据。对照上阶段提交与其父提交，`RS-05` 和 `RT-07` 仅变动链接。34 条规范均覆盖验收方式与核对入口。真实产品的证据由下游维护。
- 三角色评审后补测跨组补验、命令续行、矛盾结果、无效空闲区、回退证据、依赖改名、行内代码、空注释和实板要求降级。按原反例复核，均已拦截误判。
- 本地九项检查覆盖整仓检查、目标构建、独立产品、SDK 切换、C ASan 与 UBSan、电源回放、指南测试、供应链和密钥扫描。Python 3.11 全套 466 项（必测 36），Python 3.14 专项 198 项（必测 34），均无跳过，计数有重叠。本机未运行 QEMU 与固定 Nightly 的 Miri，未执行实板测试。

## 第四十九至第五十一阶段

基于 `285eebb` 维护离线验收、规范对照和下游迁移。未修改固件或操作硬件。MH1902T 独立 P1 另行处理。

- 49 阶段复核[预算归档](../standards/verification.md#预算归档)中相同 ELF 摘要的身份和资源值，单列跨组检查器版本差异。
- 50 阶段核对[专项日志](../standards/verification.md#测试与专项日志)中的成功与失败冲突和[下游索引](../standards/downstream.md#本地产品索引)中的跨条款旧证据、旧审批复用。
- 51 阶段在[条款变更清单](../standards/downstream.md#条款变更清单)中逐条列出验收方式、入口和判据的变化，按清单列出四项发布参数的前后值。没有改变 34 条规范的编号和等级。

### 本轮离线验收

- 用第 48 阶段三份作业日志回放专项明细与执行回执。五组 86 条资源记录与原归档一致。分别将每条摘要换成另一组不同芯片的摘要，86 次均拒绝归档。跨步骤版本差异产生提示，同一步骤内混用版本被拒。
- 向历史成功日志单独加入 3 种 Miri 和 5 种模拟或故障测试失败信息，均拒绝通过。原始记录保持不变。该回放不代表当前候选已在远端或硬件执行。
- 使用合成下游索引、规范和清单回归。覆盖跨条款及两段历史的标识复用、同轮共享证据、旧版缺表、验收方式重排、发布配置增删及未知值隐藏。实际产品的验收范围与审批由下游核实。
- 逐条变动 34 项验收方式、入口与判据，共 102 次，均只标出对应条款和字段。第 45 阶段至第 48 阶段识别到新增的 34 条验收记录。读取 34 份 Cargo 清单，其中 8 份包含 28 项直接发布设置。
- 三角色评审修复并复核全角工具版本、模拟器包装脚本失败、子测试失败与重复终态、额外的 Miri 准备命令及同版本换用旧编号。保留原样沿用、只补充新证据及普通继承条款的正常回退。复核本次变更，编号条款正文、等级及验收表未变。
- 九项本地验收通过，覆盖整仓检查、目标构建、独立产品、SDK 切换、C ASan 与 UBSan、电源回放、指南测试、供应链和密钥扫描。Python 3.11 全套 471 项（必测 41），Python 3.14 专项 203 项（必测 39），均无跳过，计数有重叠。旧运行不含本轮新增的必测项，不能作为本轮 CI 凭据。本机未执行 ARM QEMU 或指定 Nightly 的 Miri。

## 第五十二至第五十四阶段

基于 `b55ec3a` 维护离线工具、指南与规范。固件源码、设备操作与 MH1902T 独立 P1 均在本轮范围外。

- 52 阶段复核[验收汇总](../standards/verification.md#合并本地与远端验收)。回放运行 52291158180 第一次尝试的设备日志，核对 5 组设备命令、6 项配置和 12 条配置测试命令。在内存中删除、替换或重复 4 处 BLE 用例结果，逐项删除 6 条配置汇总，22 个反例都被拒绝。另对 23 条链接摘要逐项删除、改坏格式、重复，69 个反例均被拒绝。8 份原始导出文件摘要一致。另用运行 52278631435 第三次尝试和第一次尝试的元数据核对失败与缺失历史。旧日志只用于对应片段回放。
- 53 阶段补齐[服务组合和内存区间](../standards/verification.md#预算归档)。离线构建 64 组服务与 14 组 MH1902T 外设，重新测量留存的签名 8 组、预置摘要 16 组和 FR8029DP 8 组 ELF。五组共 110 条记录使用同一摘要清单核对。静态区间不能代替实测栈余量。
  - 私有离线记录编号 `phase54.DVCdeOyj`，`elf-v2.json` 的 SHA-256 为 `63e3791c38b57796848ac4a0d281244945b5e39185c370cab78ad9c485a9be71`。清单按组记录芯片、目标、裸机或 FreeRTOS、功能组合、槽位、ELF 摘要和内存区间。服务和 MH 外设用 Rust 1.100.1 离线 release 构建。与第 48 阶段重合的 86 项中，54 项重新构建、32 项使用留存镜像，各项的 ELF 摘要和七项资源值均与当时一致。新增 24 项以三开记录替代双开的反例均被拒绝。
- 54 阶段用 FR8029DP 清单的内存副本核对[自定义配置](../standards/downstream.md#条款变更清单)继承、覆盖、删除与父项异常。补齐[演进记录](../standards/history.md)及 BLE 修复索引，检查各阶段记录链接。

### 本轮离线验收

- 核对 34 份 Cargo 清单，8 份清单包含 9 个构建配置。逐一替换 31 个直接声明的参数，差异均被识别，未知值未写入公开结果。
- 三角色评审后补齐冲突终态、套件计数、命令外结果、启动和维护镜像摘要、双开镜像替换及预算超限断言。逐项核对超限原因，避免因布局错误提前退出而漏测资源上限。
- 本地九项验收通过，包含 `make check`、目标构建、独立产品、SDK 切换、C ASan 与 UBSan、电源回放、指南测试、供应链和密钥扫描。Python 3.11 全套 475 项（必测 46），Python 3.14 专项 212 项（必测 44），均无跳过，计数有重叠。未运行指定 Nightly 的 Miri 和 ARM QEMU。旧日志回放不能作为新候选的 CI 或实板结论。

## 第五十五至第五十七阶段

基于 `cffbf07` 完善离线验收与下游迁移。保留原始验收记录和固件，MH1902T 独立 P1 另行处理。

- 55 阶段按[指南与配置](../standards/verification.md#指南用例和设备命令逐项核对)核对每条命令、配置、链接结果、拒绝原因和模型输出。汇总缺项时禁止导出预算。
- 56 阶段按[预算归档](../standards/verification.md#预算归档)核对各运行区中的固定位置。构建环境与复核环境分别记录。按完整配置键对比两次归档。
- 57 阶段在[下游升级清单](../standards/downstream.md#条款变更清单)加入包级锁定差异和构建入口变化。用历史提交 `f423fe9` 复核四份锁文件中的 ecdsa 版本与校验值变化。

### 本轮离线验收

[原始运行 52309859852](https://github.com/byx-darwin/moteframe/actions/runs/52309859852/attempts/1) 为旧版工作流。以原提交与改动前核对的源码摘要回放。五组共 110 条预算与原导出一致。修改内存副本中的命令、用例、模型输出、拒绝记录和 RAM 偏移，149 个反例均阻断导出。另用合成记录逐项验证 110 种配置的静态区和栈偏移。

本地第 54 阶段清单与 CI 同键匹配 110 项，全部 ELF 摘要不同。38 项装载大小差异为 −24 至 +24 B，其余六项字节指标相同。历史清单缺少生产环境记录，不据此判定固件退化。本次回放不代表新代码已通过远端 CI 或实板验证。

三角色评审后补充跨步骤错放、冲突终态、历史工作流补填构建记录、工作目录错配、同名包换源和校验值互换等反例。离线复核四处采集入口，使用本机工具版本和模拟运行编号，未写入旧归档。复审核对 23 个步骤的实际命令区，补充保留标题但替换脚本、移除检查入口、插入环境覆盖等反例。两个版本只互换来源时，校验值和依赖选择不再误报。

本地九项验收包括整仓检查、目标构建、独立产品、SDK 切换、C ASan 与 UBSan、电源回放、指南测试、供应链和密钥扫描。三组针对性回归共 107 项通过。Python 3.11 全套 481 项（必测 46），Python 3.14 专项 218 项（必测 44），均无跳过，各组有重叠。本机未执行指定 Nightly 的 Miri 或 ARM QEMU。

### V1.0 收尾

两条反例在修复前均可复现。设备作业在保留命令原文时插入额外 RUSTFLAGS，原汇总仍通过。两份归档在同一次尝试内只改一个配置的 ELF 摘要，原对比仍给出正常差异。修复后，前者阻断预算导出，后者拒绝比较。正常的命令内标志、归档换序和不同尝试的镜像变化仍允许。后续按[稳定版维护范围](../standards/README.md)处理，MH1902T 独立 P1 保持待办。
