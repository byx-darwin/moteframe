# FR8026D QFN32 SRAM 启动探针

首板验收从两份可由 SWD 装入 SRAM 的固件开始。裸机版在循环中递增心跳。FreeRTOS 版使用 Cortex-M33 内核端口，创建一个静态心跳任务和一个空闲任务。默认镜像保留双 I²C 初始化和只读 Flash 识别，两项都由调试器显式触发。裁剪镜像可单独选择其中一项，或只运行心跳。

## 离线构建与验证

在本目录执行，使用 Rust 1.96 和 `thumbv8m.main-none-eabi`。FreeRTOS 版另需支持 Cortex-M33 的 Clang 和 FreeRTOS-Kernel V11.2.0 的 Git 检出，提交为 `0adc196d4bd52a2d91102b525b0aafc1e14a2386`。可通过 `FREERTOS_CLANG` 指定 Clang 路径。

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
| 默认完整探针 | 裸机 | 1,788 B | 4 B | 24 B | 28 B |
| 纯心跳 | FreeRTOS | 3,792 B | 8 B | 2,356 B | 2,364 B |
| 心跳 + I²C | FreeRTOS | 4,580 B | 8 B | 2,364 B | 2,372 B |
| 默认完整探针 | FreeRTOS | 4,932 B | 8 B | 2,372 B | 2,380 B |

同一运行时内，加入双 I²C 初始化使裸机镜像增加 792 B，FreeRTOS 镜像增加 788 B，两版静态 RAM 都增加 8 B。此处测量的 I²C 代码仅供首板调试器初始化两路控制器。接入传感器读写后需重新链接测量。

有效载荷取各 `PT_LOAD` 段的文件字节数之和，含 `.data` 初值。FreeRTOS 的心跳任务及空闲任务各预留 1,024 B，已计入该行的 BSS。各镜像的 MSP 均单独预留 2,048 B。更改工具链、特性或依赖后可重新运行 ELF 检查；实际栈水位需要在板上测量。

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
| `fr26_jedec_request` | 写 `0x4A454449` 发起只读 JEDEC 识别 |
| `fr26_jedec_status` | 0 未执行，1 正在读取，2 成功，3 配置不符，4 超时，5 ID 无效或两次不一致 |
| `fr26_jedec_id` | 状态为 2 时有效，从最低字节起依次为厂商、类型、容量 |

I²C 初始化前先确认两对引脚的上拉、电压和独占使用条件。探针再次读取 CPU 时钟源与 APB0、APB1 分频，满足 24 MHz 条件才初始化两路控制器。状态 1 只表明控制器初始化完成。状态 3 表示锁位回读仍有效，受影响的一路保留原引脚复用。排除锁定原因后，复位 SRAM 探针可重新执行该请求。验证器件应答和总线恢复需要实际发起事务并观察 SCL、SDA。[系列后端与基址依据](../../chips/freqchip/README.md#系列驱动与板测范围)

JEDEC 识别前需确认 NOR 已供电、已唤醒、支持普通 SPI 指令，且 QSPI0 的时钟和引脚路由适配实装器件。确保所有代码、中断和数据都在 SRAM，并排除其他 CPU、DMA 或调试器对 Flash 映射区的访问。驱动检查时钟门、休眠引脚组合、指令宽度、连续 XIP、DDR 和 DMA 模式。条件满足后发送只读 `0x9F`，两次 ID 一致才返回成功。超时后探针留在 SRAM，恢复 XIP 前须独立确认控制器空闲。

终止时查看 `fr26_phase`。`0xB001..0xB006` 依次对应数据初始化、CPU 时钟、Rust panic、任务栈溢出、任务创建失败和调度器意外返回。FreeRTOS 断言记录 `0xA0000 | 行号`，未处理的异常记录 `0xE0000000 | IPSR`。
