# FR8026D QFN32 SRAM 启动探针

**可选服务离线验收**（`100ac12` 加本次工作区改动）　裸机和 FreeRTOS 的 release 镜像均通过全关、单开和全开预算。原有四个心跳配置及全开服务的 I²C + JEDEC 组合通过 Unicorn 启动回放，FreeRTOS 检查到首任务 SVC。[构建配置、资源增量与 ELF SHA-256](../../crates/moteframe-services/README.md)。本次未上板，实际栈水位和时序待测。

首板验收从两份可由 SWD 装入 SRAM 的固件开始。裸机版在循环中递增心跳。FreeRTOS 版使用 Cortex-M33 内核端口，创建一个静态心跳任务和一个空闲任务。默认镜像保留双 I²C 初始化和只读 Flash 识别，两项都由调试器显式触发。裁剪镜像可单独选择其中一项，或只运行心跳。

## 产品按需选用

下列 Cargo 功能由产品选取，裸机和 FreeRTOS 调用同一套芯片驱动。例如仅需要两路 I²C 和定时器时，使用 `fr8026d-chip` 的 `default-features = false, features = ["i2c", "timer0"]`。保留心跳探针默认配置时，只会启用 I²C 和只读 JEDEC 识别。硬件驱动源码从[型号入口](../../chips/freqchip/fr802x/fr8026d/src/lib.rs)进入。

| 用途 | 芯片 feature | 板级条件 |
|---|---|---|
| 数字输入输出、PWM、定时 | `gpio`、`pwm`、`timer0` | GPIO 类型只列 QFN32 已引出引脚。PWM4 使用 PB4 / AF5。TIMER0 使用 24 MHz。 |
| 电容触摸 | `touchkey` | 选择 1 至 8 个不同电极，PC0–PC3 与 PC10–PC13。板上需有 PP3/CMOD 的外接电容。 |
| 双 I²C、硬件随机数、工厂校准 | `i2c`、`trng`、`factory-trim` | 产品指定总线地址、上拉和器件。校准记录须来自本机。 |
| 模拟采样、电池电压 | `saradc`、`battery` | 差分麦克风输入须有匹配的偏置电路。测 VBAT 时独占空闲 ADC 和 PMU，使用本板实测 IOLDO 把原始码换算为 mV。 |
| 芯片射频、1M/2M GATT | `radio` | 提供本板校准后的事件时序，核对 24 MHz、实装 NOR、基带 ID、PA 与本机 FT。2M 切换由连接过程协商。 |
| 数据存储、A/B 更新和试启动 | `jedec`、`qspi`、`ota`、`boot-watchdog` | 写入路径限定为 JEDEC `85 60 14` 的 P25Q80。板级提供应用、启动、日志、配置及保留区域，另行授权镜像。 |

**BLE 镜像**复用 [GATT 运行器](../fr8029d-bringup/src/gatt_runner.rs)。在本目录，设置 `FR26_BLE_EVENT_TIMING` 为本板验证过的八位十六进制值后执行下列命令。CI 使用的时序值只用于离线链接。缺少配置时，启动会记录诊断值 18 并停止射频初始化。

```sh
sh ../fr8029d-bringup/build-radio.sh --bin fr8026d-ble --features fr8026d-radio
sh ../fr8029d-bringup/build-radio.sh --bin fr8026d-ble --features fr8026d-radio,ble-gatt-freertos
```

Rust 1.100.1 在 96 KiB SRAM 布局下的 ELF 链接结果如下。镜像大小取装载段的总字节数，余量取镜像末地址到装载区上限的距离。长包启用 `ble-gatt-dle`。任务栈和中断栈的运行水位需上板测量。

| 运行时 | 标准包镜像 | 标准包余量 | 长包镜像 | 长包余量 |
|---|---:|---:|---:|---:|
| 裸机 | 65,840 B | 1,232 B | 71,652 B | 1,052 B |
| FreeRTOS | 68,680 B | 952 B | 74,548 B | 204 B |

下文 24 KiB 布局和心跳表仅适用于 `fr8026d-bare` 与 `fr8026d-freertos`。功能必须在最终链接产物和对应运行时上测量，单独编译驱动无法给出产品栈水位。

### 可选的 A/B 维护固件

产品使用独立维护分区、两个应用槽、一个只读批准清单分区和两个启动日志扇区。所有 Flash 范围使用 NOR 物理偏移和不含末端的边界。产品提供绝对路径 `FR26_PRODUCT_MAP`，格式和带两个最小应用的离线示例见[维护验收脚本](check_maintenance.sh)。其中地址、时间和 BLE 事件时序是用于测试的合成值。实板须使用自己的电路和分区配置。

| 构建入口 | 职责 |
|---|---|
| `fr8026d-boot`，`product-ota` | 由产品启动链装入 SRAM 的监督器。校验应用、向量和启动日志，持久记录试启动，再启用看门狗并转交应用。 |
| `fr8026d-pack-manifests`，`product-tools` | 在电脑上读取两个最终应用镜像，输出独立的批准清单和两份初始启动日志。由产品工厂流程保护批准清单。 |
| `fr8026d-ble`，`fr8026d-maintenance` | 驻留独立 Flash 分区的 BLE 维护固件。裸机和 FreeRTOS 使用同一 GATT 服务。需配置经过验证的 `FR26_BLE_EVENT_TIMING` 和受保护工厂记录的 NOR 偏移 `FR26_MAINTENANCE_CREDENTIAL_OFFSET`。FreeRTOS 另加 `ble-gatt-freertos`。 |

App 在加密连接上完成认证和升级授权，发送 BEGIN、DATA、FINISH。重连需重新认证，再按已确认的扇区断点 RESUME。维护端按协商 MTU 接收，ATT 值最多 244 B，其中 DATA 载荷最多 239 B。Flash 时间窗口连续不足约 24 秒时返回可重试错误。只有经过摘要和回读验证的镜像才进入待试启动状态。App 收到 FINISH 的 Write Response 后再写单字节 `05`（ACTIVATE），收到应答后主动正常断连。维护固件随后请求系统复位。丢链时可重连、认证并重新发送 FINISH。新应用自检通过后调用确认入口，未确认复位时由监督器选回原槽。

工厂 BLE 记录长度为 132 B。各偏移均从零起算，UUID 和静态随机地址使用蓝牙小端表示。写入者先写并回读 0–127 字节，最后单独写入 128–131 的提交标记。记录完整性校验使用 IEEE CRC-32。凭据和批准清单的可信来源及区域写保护由出厂流程保证。

| 字节 | 内容 |
|---|---|
| 0–3、4–9 | ASCII `M26A`、6 B 设备静态随机地址 |
| 10–25、26–41 | 16 B 每设备 App 根密钥、16 B 获准升级的安装标识 |
| 42–121 | 五个互异的 128 位 UUID，依次为认证服务、控制写入、控制通知、OTA 服务和 OTA 写入 |
| 122–123、124–127、128–131 | 版本 1、保留字节 0、前 124 B 的小端 CRC-32、ASCII `DONE` |

在本目录运行 `sh check_maintenance.sh` 可使用合成分区构建裸机和 FreeRTOS 的标准包、长包维护镜像，生成初始日志，并在 Cortex-M33 模型中验证 JEDEC/OTP 命令成功和超时后退出 SRAM 例程的位置。产品须验证每次上电和看门狗复位都会重新进入监督器、NMI/HardFault 在 NOR 忙时完全驻留 SRAM，以及板上 BLE 收发、电源、NOR 写保护和运行栈水位。

## 离线构建与验证

TrouBLE 更新至 `91bb97c` 后，在缺少 `chacha20 0.10.2` 的独立 Cargo 缓存中执行了[设备依赖预取](../../README.md)，再离线运行 `check_maintenance.sh`。裸机、FreeRTOS 各自的标准包和长包镜像均通过链接和 12 项 Cortex-M33 SRAM 指令回放。板端配对与运行栈水位仍待实测。

<details>
<summary>本轮 SRAM 回放使用的维护镜像（ELF SHA-256）</summary>

| 运行时 | 标准包 | 长包（DLE） |
| --- | --- | --- |
| 裸机 | `396ba2ef680f6a789060f6592202adcd16de8adfc36253d099fb9f3a4f0376e9` | `935955121a94a6fd0bc69d2d20e946992a220447f34cebdf4ced3aaa297b9d07` |
| FreeRTOS | `effe2245545673cf9707855048e97d5e15109aa0d1e6f8f119920ddfe6186143` | `1db79d73ccaf775d58c01d583b3d2ee6c001ab2caee0c49f1872e6f702aa1aa1` |

</details>

在本目录执行，使用 Rust 1.100.1 和 `thumbv8m.main-none-eabi`。FreeRTOS 版另需支持 Cortex-M33 的 Clang 和 FreeRTOS-Kernel V11.2.0 的 Git 检出，提交为 `0adc196d4bd52a2d91102b525b0aafc1e14a2386`。可通过 `FREERTOS_CLANG` 指定 Clang 路径。

```sh
cargo test --locked --lib
export FREERTOS_KERNEL_DIR=/path/to/FreeRTOS-Kernel
sh check_profiles.sh
```

脚本为每个配置分别构建裸机和 FreeRTOS，ELF 保存在 `${CARGO_TARGET_DIR:-target}/profiles/<配置>/thumbv8m.main-none-eabi/release/`。也可以单独编译某个镜像：

| 配置 | 传给 Cargo 的外设选项 | 可用调试命令 |
|---|---|---|
| `heartbeat` | `--no-default-features` | 仅心跳 |
| `i2c` | `--no-default-features --features i2c` | 心跳、双 I²C 初始化 |
| `jedec` | `--no-default-features --features jedec` | 心跳、只读 Flash 识别 |
| `full` | 默认 | 心跳、双 I²C 初始化、只读 Flash 识别 |

例如，裸机纯心跳用 `cargo build --release --locked --target thumbv8m.main-none-eabi --no-default-features --bin fr8026d-bare`。FreeRTOS 心跳加 I²C 用 `cargo build --release --locked --target thumbv8m.main-none-eabi --no-default-features --features freertos,i2c --bin fr8026d-freertos`。

`check_images.py` 使用 pyelftools 0.32 核对可加载段、异常向量、初始化数据、BSS、栈预留及调度器链接。`check_startup.py` 另需 Unicorn 2.1.4 和允许 JIT 执行的主机。它先用 `0xA5` 填满 SRAM，再按 ELF 的物理装载地址载入代码，执行两个复位入口。两版各测一次继承 `SLEEPONEXIT` 和 `SEVONPEND` 的情形，核对启动后仅清除前者。仿真覆盖时钟不符时的拒绝、裸机心跳、双 I²C 初始化、任一路引脚解锁失败时的状态回报，以及 JEDEC 成功、配置拒绝、超时和无效 ID 四种结果。超时后心跳继续。FreeRTOS 检查执行到启动首个任务的 SVC 指令，并核对 SysTick 重装值 23,999。实际任务切换和中断时序留待首板验证。

| 配置 | 运行时 | SRAM 镜像有效载荷 | `.data` | `.bss` | 静态 RAM 合计 |
|---|---|---:|---:|---:|---:|
| 纯心跳 | 裸机 | 644 B | 4 B | 4 B | 8 B |
| 心跳 + I²C | 裸机 | 1,436 B | 4 B | 12 B | 16 B |
| 默认完整探针 | 裸机 | 1,808 B | 4 B | 24 B | 28 B |
| 纯心跳 | FreeRTOS | 3,788 B | 8 B | 2,356 B | 2,364 B |
| 心跳 + I²C | FreeRTOS | 4,580 B | 8 B | 2,364 B | 2,372 B |
| 默认完整探针 | FreeRTOS | 4,952 B | 8 B | 2,372 B | 2,380 B |

同一运行时内，加入双 I²C 初始化使裸机镜像增加 792 B，FreeRTOS 镜像增加 792 B，两版静态 RAM 都增加 8 B。此处测量的 I²C 代码仅供首板调试器初始化两路控制器。接入传感器读写后需重新链接测量。

有效载荷取各 `PT_LOAD` 段的文件字节数之和，含 `.data` 初值。FreeRTOS 的心跳任务及空闲任务各预留 1,024 B，已计入该行的 BSS。各镜像的 MSP 均单独预留 2,048 B。更改工具链、特性或依赖后可重新运行 ELF 检查；实际栈水位需要在板上测量。

### 外设适配主机与 ARM 回归

2026-12-03 在 `5939f1a` 基线的开发源码验证 FR8026D 的 PC1 ADC、PMU、普通 GPIO 和 QSPI 调用边界。主机故障注入覆盖 PP5 仍为输入但物理电平与输出请求相同，以及 GPIO 复用写入未生效。PP5 输入态不写数据寄存器，复用回读失败时输出保持禁用。Cortex-M33 寄存器模型另验证未对齐擦除、跨页编程和非 SRAM 源返回范围错误，已有 XIP 映射仍可读取，模型未收到介质修改命令。实物引脚、电气时序和 NOR 行为待板级验证。

从仓库根目录复跑相关测试和目标构建：

```sh
cargo test --offline --locked --manifest-path devices/Cargo.toml -p fr8026d-chip -p fr802x-common --all-features
cargo clippy --offline --locked --manifest-path devices/Cargo.toml -p fr8026d-chip --lib --target thumbv8m.main-none-eabi --no-default-features --features pc1-adc,pmu-pins,qspi -- -D warnings
cargo build --offline --locked --manifest-path devices/Cargo.toml -p fr8026d-chip --all-features --target thumbv8m.main-none-eabi --release
```

主机 83 项通过，相关特性的严格 Clippy 和全特性 release 构建通过。全特性严格 Clippy 仍会报告既有 OTP 代码的 `chunks_exact_to_as_chunks` 项。

2026-12-04 的本地候选基于 `14cbf1848d861d7c68da005c20fccb95dcb243c8`。IRQ5 的唯一分派器可通过 `IrqEntry::acknowledge_only` 确认一个自有 PMU 引脚。主机模型验证单引脚 W1C、清 CPU pending 后出现其它来源、写入或随后复查失败时保留寄存器错误。芯片与系列层合计 84 项主机测试通过，Cortex-M33 全特性 release 构建及 `pmu-pins` 特性的严格 Clippy 通过。实机仍需核对持续有效电平如何重新置位、唤醒期间的 FRSPIM 时钟与中断延迟。

## SRAM 布局与进入方式

| 用途 | 地址范围（末端不含） |
|---|---|
| 向量表、代码、只读数据、`.data` 初值 | `0x20002000..0x20005000` |
| 运行时 `.data`、BSS 和两条 FreeRTOS 任务栈 | `0x20005000..0x20007800` |
| 向低地址增长的主栈及异常栈 | `0x20007800..0x20008000` |

布局依据为 SDK v0.3.6 的 `fr802x.h`、`gcc/startup_fr802x.S`、`fr802x_mcu.sct`，以及 FR802x/FR803x 参考手册 V1.5 第 3.4.15–3.4.17 节。探针使用 SRAM0 的高 24 KiB，向量表按 512 B 对齐，包含 16 个系统槽和 51 个外部中断槽。构建不链接厂商库。

首板需先确认供电、SWD 权限和引脚归属，使 SRAM0 可读写、可执行。暂停其他总线主设备，将内核停在此端口对应安全状态的特权 Thread 模式。调试器应把每个 `PT_LOAD` 段的文件内容写到 **`p_paddr`（LMA）**，从向量 0 设置 MSP，从向量 1 以 Thumb 状态进入 `Reset_Handler`。它设置 VTOR、MSP 及其下限，关闭并清除遗留的 SysTick 和外部中断状态，清除 `SCB.SCR.SLEEPONEXIT` 以便 SVC 返回后执行首个任务，复制 `.data`，再清零 BSS。裸机轮询期间保持中断屏蔽，FreeRTOS 在启动首任务时解除屏蔽。

启动代码要求 CPU 选择未分频的标称 24 MHz 时钟。FreeRTOS 用处理器时钟驱动 1 kHz SysTick，心跳任务每次延时 100 tick。实际时钟频率由首板测量。

## 调试器操作

先观察心跳递增，再按 ELF 符号名读写下表的 32 位 SRAM 变量。各镜像仅导出所选功能的调试符号。每种请求每次复位最多执行一次。

| 符号 | 含义 |
|---|---|
| `fr26_phase` | 1 裸机循环，2 正在启动调度器，3 心跳任务已运行 |
| `fr26_heartbeat` | 裸机循环次数或心跳任务激活次数，溢出后从零继续 |
| `fr26_bus_request` | 写 `0x49324321` 初始化 I²C0（PB0/PB1）与 I²C1（PB2/PB3） |
| `fr26_bus_ready` | 0 未执行，1 两路控制器初始化完成，2 总线时钟不符，3 至少一路引脚解锁失败 |
| `fr26_battery_request` | 选择 `battery` 后写小端字 `0x54414256`（VBAT）采样一次 |
| `fr26_battery_status`、`fr26_battery_raw` | 状态 2 时可读原始 12 位码。3 表示 ADC 忙，4 超时，5 需要先恢复模拟电源配置 |
| `fr26_jedec_request` | 写 `0x4A454449` 发起只读 JEDEC 识别 |
| `fr26_jedec_status` | 0 未执行，1 正在读取，2 成功，3 配置不符，4 超时，5 ID 无效或两次不一致 |
| `fr26_jedec_id` | 状态为 2 时有效，从最低字节起依次为厂商、类型、容量 |

I²C 初始化前先确认两对引脚的上拉、电压和独占使用条件。探针再次读取 CPU 时钟源与 APB0、APB1 分频，满足 24 MHz 条件才初始化两路控制器。状态 1 只表明控制器初始化完成。状态 3 表示锁位回读仍有效，受影响的一路保留原引脚复用。排除锁定原因后，复位 SRAM 探针可重新执行该请求。验证器件应答和总线恢复需要实际发起事务并观察 SCL、SDA。[系列后端与基址依据](../../chips/freqchip/README.md#系列驱动与板测范围)

JEDEC 识别前需确认 NOR 已供电、已唤醒、支持普通 SPI 指令，且 QSPI0 的时钟和引脚路由适配实装器件。确保所有代码、中断和数据都在 SRAM，并排除其他 CPU、DMA 或调试器对 Flash 映射区的访问。驱动检查时钟门、休眠引脚组合、指令宽度、连续 XIP、DDR 和 DMA 模式。条件满足后发送只读 `0x9F`，两次 ID 一致才返回成功。超时后探针留在 SRAM，恢复 XIP 前须独立确认控制器空闲。

终止时查看 `fr26_phase`。`0xB001..0xB006` 依次对应数据初始化、CPU 时钟、Rust panic、任务栈溢出、任务创建失败和调度器意外返回。FreeRTOS 断言记录 `0xA0000 | 行号`，未处理的异常记录 `0xE0000000 | IPSR`。

## FR8026D 加密 BLE 维护固件

独立的维护分区运行 `fr8026d-ble`。它广播 `FR26-MAIN`，从板方工厂记录取得本机地址、App 鉴权信息、升级授权和服务 UUID，使用板方清单和 P25Q80 接收器更新非活动槽。正常复位后的产品 loader 负责装载并进入 `fr8026d-boot`。板方须确认独立维护入口、复位路由、NOR 写保护、SRAM 供电、射频时序和连续可用的 Flash 操作窗口。

从仓库根目录构建。先在环境中设置 `FR26_PRODUCT_MAP`（板方布局文件路径）、`FR26_MAINTENANCE_CREDENTIAL_OFFSET`（工厂记录在 NOR 中的十六进制字节偏移）及 `FR26_BLE_EVENT_TIMING`（板上测定的八位十六进制时序字）。FreeRTOS 构建使用项目固定版本的 `FREERTOS_KERNEL_DIR`。

```sh
cargo build --locked --release --target thumbv8m.main-none-eabi \
  --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml \
  --features fr8026d-maintenance --bin fr8026d-ble

cargo build --locked --release --target thumbv8m.main-none-eabi \
  --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml \
  --features fr8026d-maintenance,ble-gatt-freertos --bin fr8026d-ble
```

两种运行时共用同一个 GATT 服务。板方授权的栈区至少为 48 KiB。裸机使用整段 MSP，FreeRTOS 分给 BLE 任务 45 KiB、idle 任务 1 KiB，余下至少 2 KiB 用于中断 MSP。普通向量在维护分区，访问 Flash 命令期间使用 SRAM 向量和 SRAM 故障处理。实际栈水位、擦写上限、复位路由和掉电行为需要实机测量。

中心端先完成链路加密，订阅 control Notify，再通过 control Write Request 完成安装实例的 App 挑战应答。升级服务对每个写请求校验该连接的身份和板方升级授权。专用维护镜像拒绝需要设备交互确认的配对、OOB 和对端发起的连接参数请求。板方自建固件可以向 `Profile::serve` 提供自己的事件处理。

| OTA Write Request 值 | 中心端行为 |
| --- | --- |
| `01 + length:u32 + crc32:u32` | 开始传输清单批准的镜像。整数使用小端序。 |
| `02 + offset:u32 + data` | 连续发送。每次最多 `min(ATT_MTU − 3, 244) − 5` 个镜像字节。等当前 Write Response 再发下一次。 |
| `04 + length:u32 + crc32:u32 + offset:u32` | 断线后重新加密、订阅和鉴权，从已确认的 4096 字节边界恢复。 |
| `03` | 请设备回读并校验 SHA-256、持久发布试启动记录。回复丢失时可在重新鉴权后重复此请求。 |
| `05` | FR26 激活扩展。在同一会话收到成功的 `03` 回复后写入。收到 `05` 的 Write Response 后，中心端主动断开连接（HCI reason `0x13`），设备随后请求系统复位。 |

若间隔太短，设备向中心端申请放宽连接间隔，并逐次核对真实无线截止时间。每个带响应写请求从开始处理起共有 24 秒 Flash 工作预算，预留 6 秒传送 ATT 应答。下一个操作的最坏耗时必须能放进剩余预算。到期时，如果本次 `FINISH` 已校验至少一页，返回 ATT `0xFE`（Procedure Already In Progress）；中心端保持连接并重复 `03`，设备从下一页继续。没有进展时返回 `0x11`（Insufficient Resources），可在新的工作窗口重试。只有成功的 Write Response 才允许进入激活步骤。提交后发生意外断线时，重新鉴权并依次执行 `03`、`05` 及主动断开即可恢复激活流程。

### 用 Mac 验收维护固件

在 MoteFrame 根目录构建工具并列出附近维护设备。把目标板放在 Mac 旁，用同一台 Mac 记录列表中该板的 CoreBluetooth 外设标识。如果多块板同时广播相同名称，先单独给目标板供电以确认标识。

```sh
mkdir -p target
swiftc devices/scripts/ble_ota.swift -o target/ble_ota
swiftc devices/scripts/ble_wearable_secure.swift -o target/ble_wearable_secure
cargo build --locked --manifest-path devices/Cargo.toml --target-dir target/fr26-mac \
  -p moteframe-wearable-protocol --example bench_credentials
target/ble_wearable_secure --self-test-fr26
target/ble_ota --list
```

产品工程提供一个 JSON 文件，五个值均为工厂记录对应的 128 位 UUID，采用 Mac 显示的标准 UUID 字符串格式。以下为示例值，使用前替换为该产品的配置。

```json
{
  "appService":    "00000001-8765-4321-9876-0123456789ab",
  "controlWrite":  "00000002-8765-4321-9876-0123456789ab",
  "controlNotify": "00000003-8765-4321-9876-0123456789ab",
  "otaService":    "00000004-8765-4321-9876-0123456789ab",
  "otaWrite":      "00000005-8765-4321-9876-0123456789ab"
}
```

在环境中设置 `PROFILE`、`PERIPHERAL_UUID`、`APP_CREDENTIAL` 和 `IMAGE`。`APP_CREDENTIAL` 是板方签发的 38 B 升级安装凭据文件（设备地址 6 B、安装标识 16 B、派生密钥 16 B），文件权限设为 `0600`。`IMAGE` 选择已列入批准清单的非活动槽原始镜像。对裸机和 FreeRTOS 的维护镜像分别执行：

```sh
target/ble_wearable_secure fr26 "$PROFILE" "$PERIPHERAL_UUID" "$APP_CREDENTIAL" \
  target/fr26-mac/debug/examples/bench_credentials "$IMAGE" \
  --early-disconnect --disconnect-after 4097
```

两个断开选项均可省略。上述命令要求镜像大于 4,097 B。工具会在第一次连接后立即断开，重新扫描到同一外设才继续；收到前 4,097 B 的写应答后再断开，重新订阅后，先在 App 认证前用偏移 4,096 发送 `RESUME`，必须明确收到 ATT `0x08`（授权拒绝）。认证成功后再次发送同一帧，收到成功应答才继续上传。如果系统只报告加密失败，本次授权检查无法判定，工具会停止。若 macOS 弹出配对提示，在该 Mac 上确认。每包数据按当前连接的 ATT 写入上限切分，最多 239 B。`0x11` 连续返回时最多原样重试两次。`FINISH` 的 `0xFE` 按镜像的 256 B 页数限制重试，整个运行最多重连三次。

工具在首次发出 `FINISH` 前，将恢复记录原子写入 Mac 用户的 `~/Library/Application Support/MoteFrame/fr26-ota/`。记录绑定这台 Mac 上的外设标识、五个 GATT UUID、App 身份摘要和完整镜像的 SHA-256。每个外设同时只允许一个验收进程。进程中断后用相同参数重开，会先重新认证再核实 `FINISH`；若提交成功则继续 `ACTIVATE`。若先前应答未知且提交尚未完成，按最后一个完整扇区恢复上传。身份、配置或镜像与记录不符时，工具会在发起连接前停止。该恢复流程适用于同一台保持原工厂配置与批准清单的设备。

`FINISH_ACK`、`ACTIVATE_ACK` 和正常断开回调全部出现，工具才报告通过。新应用是否启动、是否确认新槽以及看门狗回退结果，需要另行回读启动记录核对。

#### 激活应答后 Mac 进程中断

收到 `05` 的成功写应答后，Mac 先保存 `activationAcknowledged`，再请求正常断连。若设备仍在维护模式，可用原镜像和凭据重连、重新认证并重试激活。若新版已经运行，使用下面的命令核销上一次上传的记录，再开始下一次升级。旧版工具仅存下 `FINISH` 成功应答的记录也可以这样核销。

1. 使用同一块板的可信调试连接，在新应用确认启动后暂停 CPU。在同一次暂停中回读 XIP 地址 `0x10000000` 起的 1 MiB NOR，以及地址 `0xE000ED08` 的 4 B VTOR（小端原始文件），然后继续运行 CPU。设置 `umask 077` 并保存到私有目录，全片含出厂密钥。两份回读都应采于本次激活之后，保留原始文件时间。
2. 使用构建这块板固件时的 `FR26_PRODUCT_MAP` 和 `FR26_MAINTENANCE_CREDENTIAL_OFFSET` 构建本机检查工具。传入上次上传的镜像和该设备原来的 App 凭据。

```sh
cargo build --locked --manifest-path devices/firmware/fr8026d-bringup/Cargo.toml \
  --target-dir target/fr26-mac --features product-tools --bin fr8026d-pack-manifests
target/ble_wearable_secure fr26-confirm-boot "$PROFILE" "$PERIPHERAL_UUID" \
  "$APP_CREDENTIAL" "$IMAGE" target/fr26-mac/debug/fr8026d-pack-manifests \
  "$NOR_READBACK" "$VTOR_READBACK"
```

工具核对工厂身份、五个 GATT UUID、双扇区启动日志中的已确认槽、VTOR 和该槽镜像的完整摘要。全部吻合才清除这台外设的本地记录。仍在试启动、回退到旧镜像、回读过期或内容不符时，记录保留。结果反映采样时刻的状态，回读来源由采样者确认。
