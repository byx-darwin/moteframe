# MoteFrame 嵌入式 Rust Skills 设计与评审

十项指南已纳入 MoteFrame，供框架贡献者、板级移植者和下游固件开发者使用。按下表的任务选择指南，点名称查看操作步骤。仓内测试覆盖软件行为，产品交付还需核对实际板型和候选镜像的验收记录。

## 维护位置与使用者

[AGENTS.md](../../AGENTS.md#find-the-relevant-embedded-guide) 提供任务索引及全仓的授权、保密、验证和归档规则。各指南位于 `.agents/skills/<name>/SKILL.md`，由 MoteFrame 维护。每份指南用 `name` 和 `description` 标识任务，正文说明所需输入、操作、失败场景和验收依据。具体命令以对应版本的仓库脚本为准。

| 谁在使用 | 开始前确认 | 应交付的结果 |
|---|---|---|
| MoteFrame 贡献者 | 源码归属、工作区、锁文件、受影响的运行时 | 框架或驱动测试，必要的独立固件链接。Rust 变更沿用 make check，依赖变更沿用 make supply-chain 和设备 CI |
| 板级移植者 | 芯片封装、板号、原理图、时钟、引脚和目标三元组 | 芯片后端与板级接线映射、能启动的板级镜像、匹配该镜像的观测 |
| 下游固件开发者 | 固定的上游版本、自己的 manifest、运行时、分区和预算 | 在产品工作区组合驱动和策略。用产品锁文件链接最终 ELF，按自己的硬件条件验收 |

上游回归在产品锁定版本的 MoteFrame 检出运行。例如在本文验证的提交上，从仓库根运行下方 D 命令，使用 GX112 自己的 temperature 测试。产品验收进入自己的工作区，使用自己的 Cargo.lock、板级装配测试和发布 bin。Cargo 不会在消费依赖时自动运行依赖的集成测试。下方 U 给出了独立消费者的可复跑例子。上游能链接 FR8029D 只能作为移植参照。未来 rust-lib-template 有嵌入式生成入口时，再按固定 MoteFrame tag 或提交引用或分发指南，保留许可、来源及可解析的链接。指南只用公开输入、合成载荷和测试夹具。私有转储、产品身份和真实凭据留在受控归档。

## 十项范围与验收矩阵

| Skill 与触发示例 | 适用层、输入与操作 | 关键失败场景与验收 |
|---|---|---|
| [embedded-no-std](../../.agents/skills/embedded-no-std/SKILL.md)「把可移植总线逻辑抽成库」 | 公共 crate。输入目标、允许的依赖与分配策略。把主机工具和测试依赖留在 host 侧，检查源码中的 std、alloc 和全局分配器，查看目标 normal/features 依赖树。参考 [core](../../crates/moteframe-core/src/lib.rs)。 | 主机测试通过但设备 feature 拉入 std。执行 N 的 host 测试、目标构建并检查依赖来源。无堆要求还需审查活动代码和最终镜像的分配路径，单靠 no_std 或 cargo tree 不能证明无堆。 |
| [embedded-peripheral-drivers](../../.agents/skills/embedded-peripheral-drivers/SKILL.md)「给可穿戴设备接 GX112」 | 器件驱动。输入料号、手册、地址规则、总线事务与输出单位。GX112 先写温度寄存器指针，再单独读两字节，按格式位还原带符号的 1/16 °C。SPI 器件则按其 CS、flush 和释放要求设计夹具。参考 [GX112 事务测试](../../devices/crates/moteframe-gx112/tests/temperature.rs)。 | 指针写 NACK 后必须返回原错误，不能继续读或上报旧值。D 检查正负、扩展格式和半次读取失败。实板另验地址脚、上拉、电压与实际读数。 |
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
cargo tree --locked --offline --manifest-path "$ROOT" -p moteframe-core --target "$ARM" -e normal,features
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

## 维护与验收

- 更新指南时，核对目录名和 `name`、任务描述、[入口索引](../../AGENTS.md#find-the-relevant-embedded-guide)及上表的相对链接。按受影响的 N、D、B、V、L、S、O、U 入口复跑示例，同时检查对应的失败场景。两项台架指南在仓库根运行 `python3 -B -m unittest discover -s scripts/tests -p test_bench.py`。真实记录回放和受控台架操作按[预置摘要 B→A](../../devices/firmware/fr8029d-bringup/README.md#t3-pinned-ba)分开执行。
- [公开文件检查](../../scripts/check_boundary.py)按完整路径放行本设计和十份指南。[边界回归](../../scripts/tests/test_boundary.py)覆盖未评审指南、额外文件及指南符号链接。在仓库根执行 `python3 -B -m unittest discover -s scripts/tests -p test_boundary.py` 和 `make boundary`。
- 下游集成时验证固定版本的链接和任务选择。自动加载取决于使用方的宿主配置。实板接线、BLE 会话、启动回退、栈水位、时序、功耗、真实掉电和面板表现，按硬件及镜像单列。
