# MH1902T 无蓝牙移植

**[UART0 实机验收](#uart0-实机验收)**　裸机与 FreeRTOS 最小参考镜像均通过周期发送验证。见[启动标志与故障回放](#串口心跳离线核对)。

**[外设回滚离线验收](#外设回滚离线验收)** 记录裸机与 FreeRTOS 的故障回放范围及镜像增量。

**历史可选服务验收**（`100ac12` 加当时工作区改动）　裸机和 FreeRTOS 的 release 镜像均通过全关、单开和全开预算。参考启动和 M4 全开均通过 QEMU 回放。故障 40 请求未知资源，确认拒绝时模拟时钟门控值与 UART 发送计数为零，日志与诊断首错一致。另通过 17 项故障回归。[构建配置、资源增量与 ELF SHA-256](../../crates/moteframe-services/README.md)。当时未上板，实际栈水位和时序待测。

目标为《MH1902T 芯片简介 V1.4》§1.2 的 SC300 / ARMv7-M，使用 `thumbv7m-none-eabi`。裸机和 FreeRTOS 共享[芯片驱动](../../chips/megahunt/mh1902t/src/peripherals.rs)及[参考启动流程](src/reference.rs)。默认只依赖本固件和 MH1902T 芯片包。可选驱动按需引入依赖，无 BLE。本次上板使用最小 `sdk-reference` 导出的测试 HEX。两种模型仅供模拟，三种 ELF 均不可直接作为产品固件。

| 必选配置（三选一） | 产物 | 验证范围 |
|---|---|---|
| `offline-model` | `mh1902t-model` | [通用模型](model.x)，零地址启动，64 KiB 镜像、64 KiB RAM、16 个内核向量，QEMU 验证内核调度 |
| `sdk-reference` | `mh1902t-reference` | [参考布局](reference.x)，访问 MH1902T 真实寄存器地址。各配置均做离线链接检查，仅最小配置另验实机心跳 |
| `sdk-replay` | `mh1902t-replay` | 同一参考布局和入口，[模拟外设](src/replay.rs)配合 MPS2 Timer1 驱动 IRQ9，QEMU 验证中断和异常 |

## M1～M3 实现与限制

- M1 启动与时钟。参考 SDK 的 `ModuleDemo/Flash` 链接示例、`startup_mhscpu.s`、`mhscpu.h` 和 `mhscpu_sysctrl.c`。假定引导程序以特权线程模式移交，镜像起点 `0x01001000`，映射区起始 4 KiB 留空，镜像预算 32 KiB，RAM 从 `0x20000000` 起取 64 KiB。[复位入口](src/reference.s)设置 MSP、VTOR，清理遗留中断及睡眠状态，复制数据并清零 BSS。16 个内核向量后保留 33 个外部槽至 DAC，未使用槽进入异常处理。沿用移交时的 PLL，复读 HCLK、PCLK 毫秒计数，拒绝不稳定、越界和波特率误差超过 3% 的配置。只打开所需 APB 门控，复位 UART0 和整个 TIMM0，启动必须独占该定时器模块。
- M2 外设。对照 `mhscpu_gpio.c`、`mhscpu_uart.c`、`mhscpu_timer.c` 与 `ModuleDemo/SysTick`。GPIO 支持输入、上拉、推挽、原子置位和复位。IODR 高 16 位为实际输入，低 16 位为输出锁存。基础配置按 `ModuleDemo/UART/UART_Polling` 先将 PA0、PA1 复用为 UART0 RX、TX，再写入分频值，清除并复核 DLAB，配置 115200 8N1。不驱动未知板级负载。每次心跳尝试接收一个字节并计数，发送一个点号，发送前后分别限时检查 TEMT。写后超时禁止自动重发。当前接收仅供低频验证。TIMM0 通道 0 停用时清 EOI、选周期模式，再装入 PCLK 对应的 100 ms 计数并启动。随后清 NVIC 挂起位、启用 IRQ9，优先级 12。中断内读 EOI 并确认挂起位解除，不调用内核。
- M3 调度。裸机使用最低优先级的 1 kHz SysTick 和 WFI。FreeRTOS 使用同一 HCLK 计数计算节拍，采用 V11.2.0 GCC/ARM_CM3 和[静态任务桥](../../runtimes/freertos/moteframe_freertos.h)，接管 SVC、PendSV、SysTick，禁用动态分配。心跳任务延时 100 tick，空闲任务执行 WFI。若任务连续 6 次定时器中断未推进则终止。两个计时源同时停摆仍需独立看门狗兜底。

参考入口在失败时写入 `DIAGNOSTIC` 并停止，回放以半主机输出相同编号。真实寄存器入口不使用半主机。

### 串口心跳离线核对

`6618a79` 的最小参考镜像在首个 100 tick 等待及一次接收检查之后才发送。模拟首次出现一次接收溢出或线路中断时，旧镜像报 18，发送 0 字节。停掉 SysTick 也能复现无输出。单独屏蔽 IRQ9 时仍发出三个点号，随后报 20。单凭串口无数据无法确定实机停在哪一步。

本次仅在未启用 M4 五项外设的参考入口增加启动标志，裸机与 FreeRTOS 共用。UART0 就绪后、启动 TIMM0 和调度前只发一次 `55`（ASCII `U`），随后每 100 tick 发 `2E`（`.`）。启动标志不计入心跳。接收检查在标志前及首次心跳时合计只容许一次残留线错，`BOOT_RX_ERROR` 保存首次错误位，仅在错误与数据就绪同时出现时读走一个可疑字节。正常字节留给接收计数，不回显。持续、重复或后续检测到的线错仍报 18。开启任一 M4 外设时不加标志，保留原来的严格接收与初始化失败静默策略。

| 只收观察（115200 8N1，无流控） | 如何判读 |
|---|---|
| 上电前已监听，仍无字节 | 先核对引导移交、时钟计数、复用、分频和 TX 线路。早期失败仍可能没有输出 |
| 只有 `55` | 已执行启动发送，检查 TIMM0 初始化、SysTick 或任务唤醒、第一次收发 |
| 有 `2E`，随后停止 | 仅三个点不能证明 IRQ9 正常。应持续观察多个三拍窗口，约 10 秒应见约 100 个点。晚开串口可能错过 `55` |

下表为 `6618a79` 加本次修复的本地 release 链接结果。使用 Rust 1.100.1、`thumbv7m-none-eabi` 和下文默认特性构建命令，FreeRTOS 追加 `,freertos`。Flash 计入初始化数据，静态 RAM 含任务栈，不含单独预留的 2,048 B MSP。两版静态 RAM 均与旧版相同。

| 最小参考镜像 | Flash 旧 → 新（B） | 静态 RAM（B） | 新 ELF SHA-256 |
|---|---:|---:|---|
| 裸机 | 1,508 → 1,704 | 32 | `9cae672bc2786b6adf897c35b0623c7aa0efdd7f55f885bd5b2806cffa98cd76` |
| FreeRTOS | 4,476 → 4,652 | 2,384 | `8089e7f366b6b533796e5dbb69e5b177174dc0f7363f6e8650fc2df789b7087f` |

本次使用本地 SDK 头文件核对寄存器与向量，另用 Unicorn 执行两版 ARM 镜像，以软件模拟时钟、异常和外设。两版均验证启动发送、单次线错后继续心跳、持续错误停止及不确定写入不重试。

**标准 QEMU 补验（2026-12-30）**　在 macOS arm64 使用 QEMU 11.1.4（`mps2-an385`），从仓库根目录运行 `python3 -B scripts/assurance.py device mh1902t`。裸机和 FreeRTOS 各链接 19 个配置，通用启动及各 9 个参考回放全部通过，17 组故障回归全部通过，无跳过。两版各 18 个基础串口与时钟场景均核对了诊断与收发计数。正常回放和单次启动线错均观察到一个启动标志和三个点，重复线错保留首次错误位并报 18。

QEMU 执行 `offline-model` 和 `sdk-replay`。两版最小 `sdk-reference` 分别导出 Intel HEX，逐条校验记录并与各自 ELF 的加载内容逐字节核对。两版向量表基址均为 `0x01001000`，复位入口均为 `0x010010C5`。

### UART0 实机验收

2026-12-30，在同一块 MH1902T 成品主板（PCB 修订号未确认）上验证 UART0 周期发送。基于 `6618a79` 加本次修复，使用上表两份 release ELF，五项 M4 外设和可选服务均关闭。整机主电源断开，经 DOWNLOAD 四线连接 CH340。由操作者用 Windows 原厂 ISP 手动下载，断开 ISP 后用 SSCOM 只收，115200 8N1，无流控，关闭定时发送。

| 运行方式 | ISP 下载成功时间 | 应用载荷与末地址（含） | HEX 文件 SHA-256（Mac 与 Windows 一致） |
|---|---|---|---|
| 裸机 `sdk-reference` | 09:07:56 | 1,704 B，`0x010016A7` | `cbb517549218d10f5c663282e2dc9d483b5ff410eb33cfe20fa07b259e1938cc` |
| FreeRTOS `sdk-reference,freertos` | 09:23:37 | 4,652 B，`0x0100222B` | `8df90147e4fab1233f049f7bc687e27396d0e77ec8a422f73bc3e71641c62919` |

FreeRTOS 首次下载在 09:23:19 报固件头发送超时，原因未确定。重新连接后，ISP 报告首包 4,096 B、结束包 556 B，合计与载荷一致。两版心跳字节相同，按所选 HEX、下载成功记录和随后新增的接收计数区分。FreeRTOS 取清零后重新打开串口的独立窗口。

| 运行方式 | SSCOM 观察窗口（本地时间） | 接收计数 R（B） | 新增（B） | 平均间隔 | 结论 |
|---|---|---:|---:|---:|---|
| 裸机 | 09:08:56.328 至 09:09:28.136 | 100 → 419 | 319 | 99.71 ms | 通过 |
| FreeRTOS | 09:24:19.543 至 09:25:50.495 | 59 → 971 | 912 | 99.73 ms | 通过 |

两个窗口分别为 31.808 秒和 90.952 秒。各观测点发送计数 S 均为 0，抽查的接收字节均为 `0x2E`。按每拍 1 B，以观察时长除以新增字节数估算周期，符合约 100 ms 的预期。上位机时间戳含 USB 缓冲和界面刷新误差，不能据此判断逐字节零丢失或 IRQ9 的精确周期。

本次未捕获上电瞬间的 `0x55`，未确定旧版无输出的唯一原因。实机结论仅覆盖以上两份镜像的持续发送。接收与错误处理只做了离线验证。电气时序、运行栈水位、其他外设和整机功能待测。未做全片回读、写保护核对或原厂恢复。

私有验收记录编号为 `mh1902t-uart0-6618a79-20261230-090756`（裸机）和 `mh1902t-freertos-uart0-6618a79-20261230-hql4H24k`（FreeRTOS）。原始资料、镜像和本地观测记录保留在仓库外。

## M4 可选外设

芯片包的五个特性默认关闭，可分别启用。固件的同名特性会启用芯片驱动，并在[参考心跳入口](src/optional.rs)执行下表操作。仅支持 `sdk-reference` 和 `sdk-replay`，与 `offline-model` 混用会拒绝构建。两种运行方式使用相同的驱动和引脚计划，FreeRTOS 下由唯一的应用任务独占，未新增任务、堆或中断。产品可只依赖芯片包，自行选择启动顺序与外部设备地址。

| 特性 | 本次接入范围 | 参考固件启用后的行为 |
|---|---|---|
| [i2c](../../chips/megahunt/mh1902t/src/peripherals/i2c.rs) | I²C0 主机，PB0 / PB1，100 kHz，普通 7 位地址 | 参考目标 `0x48`，直接读两字节。需外部上拉，具体器件待确认 |
| [spi](../../chips/megahunt/mh1902t/src/peripherals/spi.rs) | SPIM0，PB2 时钟、PB3 软件片选、PB4 输出、PB5 输入，模式 0、8 位、最高 1 MHz | 拉低片选，交换一个 `0xFF`，等空闲再释放。接板前确认该命令对目标器件安全 |
| [pwm](../../chips/megahunt/mh1902t/src/peripherals/pwm.rs) | TIMM0 通道 4，PA4，ALT2 | 连续输出 1 kHz、25% 占空比，不复位 TIMM0，保留通道 0 心跳 |
| [watchdog](../../chips/megahunt/mh1902t/src/peripherals/watchdog.rs) | CPU 复位模式，按 PCLK 计算重载值 | 其他探测成功后才启用 3 秒看门狗，启动时刷新一次，每三次健康心跳再刷新。拒绝接管已运行的看门狗 |
| [adc](../../chips/megahunt/mh1902t/src/peripherals/adc.rs) | ADC0 内部 CHARGE_VBAT 通道，125K 档，轮询单次采样 | 按字节读取出厂校准值，减去有符号偏移后限幅至 0～1023，返回码值，未换算为电压。保留 PC0～PC4 调试引脚 |

按原厂 SDK 的 `mhscpu.h`、I²C / SPI / TIM / WDT / ADC 驱动以及 `SPI_Master_Polling`、`Timer_PWM`、`WDT_Polling`、`ADC` 示例核对。PWM 两相分别写入周期拍数减一。SPI 控制寄存器按半字访问，ADC 校准按字节读取。板级移植还需核对时钟、OTP 可读性、电压域和实际负载。

- I²C 自动引入 `moteframe-i2c/controller`，支持写、读、重复起始的写后读，各阶段 1～255 字节。中间阶段出现 STOP 立即终止，最后一个读字节可与 STOP 同时到达。若 STOP 在 FIFO 状态采样之后才出现，在原等待预算内重新检查末字节，不重复发送读命令。失败后丢弃部分数据，显式恢复前拒绝复用。恢复会重置控制器并检查两根线都已释放，不会给被拉低的线路强送时钟。
- SPI 自动引入 `embedded-hal 1.0.0` 的 `SpiDevice<u8>`。每次事务保留首个错误，退出时尝试释放片选，失败后须重建驱动。两种总线都不重发结果不明的写请求。I²C、SPI 和 ADC 探测每次等待上限为 16,384 次轮询，实际超时长度取决于时钟。
- 参考探测只在进入心跳时执行一次，结果写入 `I2C_SAMPLE`、`SPI_SAMPLE`、`ADC_SAMPLE`。任一失败立即停止后续初始化。若看门狗已启动，停止喂狗后预期硬件复位，QEMU 只验证寄存器和喂狗判据。


### 外设失败后的处理

[两版共用入口](src/reference.rs)屏蔽可屏蔽中断，以 `DIAGNOSTIC` 保留第一次失败。先前已启动的输出按逆序停用，禁止继续初始化、重发不确定的写入或将资源让给其他使用方。静态路由保留到复位，不清空共享时钟或复位整个 TIMM0。

- [清理逻辑](src/optional.rs)只处理已进入的阶段。PWM 只停通道 4，独立尝试将参考引脚 PA4 切为无上拉输入。该状态能否使产品负载安全须由产品板确认。SPI 停用控制器，核对空闲、PB3 复用、方向、片选锁存和实际输入。已发出停止请求时仅核对结果。
- I²C 和 ADC 的一次性操作在返回前请求停止。若异常打断事务，终止路径只核对状态，未确认停止的外设保持隔离。已经运行或可能已启动的看门狗不再喂狗、不尝试关闭。未发生复位时固件停留在终止路径。
- `CLEANUP` 的位 0～7 记录清理失败，位 8～15 记录残留或不确定状态。两组掩码中 `01` 为 I²C，`02` 为 SPI，`04` 为 ADC，`08` 为 PWM，`10` 为看门狗，`20` 为 PA4。首次清理失败但稍后读回正常时保留低位。清理中再遇异常时置位 31，位 16～23 标出被打断的阶段 1～5（I²C、SPI、ADC、PWM、看门狗），其余位不能证明清理完成。诊断保存在 RAM 中，复位时清空。

## 接线前检查

以下是表 2-6、2-7 中两种封装共有的一组候选路线。UART 顺序为 RX、TX，SPI 顺序为时钟、片选、MOSI、MISO。ALT 表示手册列号。板型、供电、焊接和实际接线待定。

| 路线 | 引脚 | ALT | QFN68 脚号 | QFN88 脚号 |
|---|---|---|---|---|
| UART0 | PA0、PA1 | 0 | 14、15 | 18、19 |
| UART1 | PD4、PD5 | 0 | 20、21 | 24、25 |
| UART2 | PC13、PC15 | 3 | 37、35 | 50、48 |
| I²C0 SCL、SDA | PB0、PB1 | 0 | 18、19 | 22、23 |
| SPI0 / SPI3 | PB2–PB5 | 0 / 3 | 22–25 | 26–29 |
| SPI1 | PC13、PC12、PC14、PC15 | 0 | 37、38、36、35 | 50、51、49、48 |
| SPI2 | PB12–PB15 | 0 | 27–30 | 31–34 |
| PWM0–5 | PB0–PB5 | 2 | 18、19、22–25 | 22、23、26–29 |
| PWM4、PWM5 备选 | PA4、PA5 | 2 | 1、2 | 1、2 |
| JTAG 时钟、模式、输出、输入、复位 | PC4–PC0 | 0 | 49–53 | 63–67 |

板级代码应创建一个 `PinPlan`，先用 `reserve` 保留下载和调试路线，再申请外设，独立 GPIO 用 `reserve_pad`。每次申请失败都保持原计划。示例见[资源回归](../../chips/megahunt/mh1902t/tests/resources.rs)。同一计划内 SPI0 与 SPI3 互斥，SPI1 与 UART2 互斥，PWM4、PWM5 各只能选一路。预检只处理表中资源，不操作寄存器或检查电气连接。

保留 PA0、PA1 供核对串口下载，QFN88 的 30 脚 IO_VCC 供 PB2–PB5 使用。区分 JTAG 的 TRST 和芯片 RST_N（QFN68 第 32 脚、QFN88 第 41 脚）。调试接口为受控 JTAG-DP，接板前核对调试开放条件。

## 离线复现

从 MoteFrame 根目录运行。先备好仓库 Rust 工具链、`thumbv7m-none-eabi` 标准库、支持 ARM 的 Clang、Python 3、QEMU 的 `qemu-system-arm` 和干净的 FreeRTOS-Kernel V11.2.0 Git 检出（`0adc196d4bd52a2d91102b525b0aafc1e14a2386`）。可复用已有的内核检出。脚本不下载 SDK、不连接硬件。

```sh
set -eu
fw=devices/firmware/mh1902t-bringup
export FREERTOS_KERNEL_DIR="${FREERTOS_KERNEL_DIR:-$PWD/devices/target/fr8029d-freertos/kernel}"
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --all-features
python3 -B "$fw/check.py"
python3 -B "$fw/check_faults.py" -v
```

单独链接裸机参考镜像时可省略内核，只需运行以下命令。单开 I²C 用 `--features sdk-reference,i2c`。五项全开并使用 FreeRTOS 时用 `--features sdk-reference,i2c,spi,pwm,watchdog,adc,freertos`。其他配置切换到 FreeRTOS 加 `,freertos`，保留两份 ELF 时分别指定不同的 `CARGO_TARGET_DIR`。

```sh
cargo build --frozen --manifest-path devices/firmware/mh1902t-bringup/Cargo.toml \
  --release --target thumbv7m-none-eabi --features sdk-reference
```

[芯片回归](../../chips/megahunt/mh1902t/tests/resources.rs)共 8 项。另有 5 项[外设回归](../../chips/megahunt/mh1902t/tests/peripherals.rs)，覆盖时钟、引脚保留、输入与锁存电平相反、UART 失败阶段和定时器清中断。引脚用例核对 17 条路线的信号顺序、ALT 和两种封装脚号，遍历 289 种有序申请组合。冲突时核对第一个冲突资源、原有占用和未申请成功的引脚。PWM4、PWM5 分别从 PA 和 PB 两侧先占用通道，连续两次申请另一条路线都应报同一通道冲突。随后应能将备选引脚单独申请为 GPIO。

[回归入口](check.py)检查两版均拒绝未选配置的构建，并拒绝配置冲突，逐配置核对运行依赖，执行 Clippy 并核对 ELF 向量、静态 RAM 和栈。MSP 必须在 RAM 顶部、按 8 B 对齐且至少预留 2,048 B。FreeRTOS 的两个静态任务栈各至少 1,024 B，地址按 8 B 对齐且互不重叠。

通用模型的两版均从复位向量执行，复制初始数据，清除预写非零值的 BSS。模拟时钟 25 MHz，SysTick 使用内核时钟，重装值 24,999。连续 3 次心跳每次相隔 100–101 tick，另由 MPS2 的 APB Timer 0 核对每次间隔为 98–102 ms 模拟时间。QEMU 开启 `-icount`，不使用主机墙钟判断。临时 ELF 的 `INITIALIZED` 改错 1 bit 后，仅退出码 1 且只输出 `FAIL INIT_DATA_ERROR` 才算正确拒绝。

FreeRTOS 各配置每次构建都检查固定提交、暂存区、工作区、额外文件和参与编译的内核源文件及头文件原始字节。即使复用已有目标目录且源码时间戳不变，也会重新检查并编译 4 个 C 文件。裸机模型仍沿用 Cargo 缓存。请使用独立干净的内核检出，避免在其中保存构建产物。

Clang 优先搜索固定内核的 `include` 和 `portable/GCC/ARM_CM3`。为防止带引号的包含语句先选中本地文件，构建前还会检查固件 `freertos/`、共享桥 `devices/runtimes/freertos/` 和 `freertos/freestanding/`。这些目录只要出现与内核或端口同名的头文件，即使内容相同也会被拒绝。

[故障注入](check_faults.py)只改临时副本，共 17 组。两版均拦截 16 B MSP、参考计时器停摆、HardFault 和跳过 BSS 清零。裸机拦截 SysTick 周期翻倍。FreeRTOS 拦截错误时钟配置、任务延时翻倍、心跳任务栈减半和内核检出异常。内核组包括源码修改、额外头文件、暂存区异常及被索引标志隐藏的头文件修改。另有两组分别验证保留文件大小和时间戳的修改，以及在上述 3 个目录分别放入 `task.h` 和 `portmacro.h` 的 6 种冲突。恢复干净输入后均能重新构建。

M1～M3 的 5 组参考入口故障覆盖以下情形。两版拦截参考入口侵占启动保留区、遗漏 BSS 清零和 IRQ9 指错，并在各自的回放程序中执行下表 18 个场景。除诊断外，逐次比对启动标志、点号、接收寄存器读取、有效接收计数和启动错误位。FreeRTOS 另测将参考内核时钟错设为 50 MHz，预期诊断 17。每次核对指定故障码和退出状态，超时或其他异常都不能算通过。

| 回放场景 | 预期诊断或结果 |
|---|---|
| 核心时钟为零、UART 分频误差过大、引脚复用未生效 | 12、13、14 |
| 启动发送前忙、点号写后未确认、持续接收线错 | 19、23、18 |
| IRQ9 完全缺失、仅漏第三次、EOI 未清、SysTick 停摆 | 20、20、7、22 |
| 启动时有一个坏字节、首拍一次溢出、第二拍线错 | 前两项各发一个标志和三个点，末项发一个点后报 18 |
| 标志写后未确认、首个点发送前忙、定时器装载失败 | 23、19、15，均只提交一个标志 |
| 启动时已有有效字节、启动线错后首拍再次出错 | 前者接收一次且不回显，后者保留首次错误位，报 18 且无点号 |

M4 增加 17 项[主机回归](../../chips/megahunt/mh1902t/tests/optional.rs)。新增一组[外设故障回放](src/optional_replay.rs)，裸机和 FreeRTOS 各覆盖以下 24 种故障。除退出状态和首错外，主机还逐项比对 17 个观测值，包括清理诊断、寄存器原值、停止及喂狗次数、通道 0 和 UART。

| 故障 | 预期诊断 |
|---|---|
| I²C 地址 NACK、首个读字节伴随提前 STOP | 31 |
| SPI 忙未解除、接收就绪伴随 TXERR | 32 |
| PWM 高电平计数回读错误 | 33 |
| 看门狗重载回读错误、运行中模式改变 | 34、36 |
| ADC 无完成信号 | 35 |
| 看门狗使能后状态异常、拒绝接管已运行的看门狗 | 34，保留潜在看门狗状态 |
| PWM 停止卡住、重复清理、PA4 隔离失败 | 34，分别检查清理次数、停止写次数和残留位 |
| SPI 停止失败、I²C 禁用失败、ADC 停止失败 | 34、31、35 |
| PWM 使能失败、SPI 使能失败、PB3 实测为低、SPI 首次禁用卡住 | 33、32、32、32 |
| PWM 清理中重入、SPI 清理中重入 | 34、32，额外核对中断阶段 |
| SPI、PWM 停止写入被异常打断 | 7，禁止再次写入 |

全开回放选择器为 11～34。每版另测仅 `pwm,watchdog` 的 9 个相关故障，以及三项服务一并启用时的 11～21。后者将扩展故障留给独立驱动回放，以适配 MPS2 保留启动区后的 12 KiB 空间。每个组合都有正常对照，另验证上次启动的陈旧状态在切换向量表前已清空。

`sdk-replay` 用零地址两字引导向量转入参考程序，模拟 HCLK 25 MHz、PCLK 24 MHz。三次心跳必须有三次有效中断应答，启动清 EOI 不计入。真实入口允许窗口边界有一次相位差，三次心跳检查 2～4 次中断，仅作粗检。两种参考配置禁止同时启用，检查脚本按独立可执行文件名及回放标志核对身份。

## 外设回滚离线验收

基线为 `66f9784`，对比同机修复后的 `sdk-reference`。Rust 1.100.1、Apple Clang 21、`thumbv7m-none-eabi`、release、同一份锁定内核。表中为本次加载量和静态 RAM，括号内是相对相同配置修复前的增量，单位 B。静态 RAM 含 FreeRTOS 两个 1,024 B 任务栈，另留 MSP 2,048 B。栈预留未变，实际水位待测。

| 特性 | 裸机加载 | 裸机静态 RAM | FreeRTOS 加载 | FreeRTOS 静态 RAM |
|---|---:|---:|---:|---:|
| 五项全关 | 1,508 (+0) | 32 (+0) | 4,476 (+0) | 2,384 (+0) |
| `i2c` | 2,784 (-1,560) | 40 (+8) | 5,712 (-1,596) | 2,392 (+8) |
| `spi` | 3,008 (-1,116) | 40 (+8) | 5,944 (-1,136) | 2,392 (+8) |
| `pwm` | 2,172 (-664) | 40 (+8) | 5,104 (-696) | 2,392 (+8) |
| `watchdog` | 1,656 (-968) | 40 (+8) | 4,580 (-1,000) | 2,392 (+8) |
| `adc` | 1,800 (-1,552) | 40 (+8) | 4,732 (-1,548) | 2,392 (+8) |
| `pwm,watchdog` | 2,356 (-756) | 40 (+8) | 5,284 (-784) | 2,392 (+8) |
| 五项全开 | 4,976 (-448) | 48 (+8) | 7,912 (-476) | 2,400 (+8) |
| 五项及三项服务全开 | 5,460 (-184) | 112 (+8) | 8,408 (-160) | 2,464 (+8) |

两个 32 位状态字分别保存启动阶段和清理诊断。关闭所有可选外设时不引入这两个字，两个参考 ELF 的摘要与基线一致。启用时内联寄存器地址和访问宽度判断，减少重复分派。三项服务为 `resources,logging,diagnostics`。参考镜像的预算用 `python3 -B scripts/profile_budget.py mh` 校验，模拟器的影子寄存器和故障代码不计入参考镜像。

<details>
<summary>参考镜像完整 ELF SHA-256（含符号）</summary>

| 特性 | 裸机 | FreeRTOS |
|---|---|---|
| 五项全关 | `9bebd52261da4c0866fca8aeeea34573d7922fe3ebd5860709939f7ba61bf738` | `f07bb5af5d95c7e2cf01d0b9ccc8593e5e5c5138116b73c45b8dd34dd22e7b1b` |
| `i2c` | `bfd342048590586522dcf8c9c589edae1a7d38402c73198ed0bd8fb4b1596552` | `b51d4d01141a4a0609896a13a45f666f155c31e8b09d5d76f243aa80b729e2c9` |
| `spi` | `022f3c41989ebcd6db5fb43192c4b19a5fa63b1982fd141f5360fdf72802460c` | `0143fb93f99496b5976b1cf9c180a8d1342d3d728997358170e21028cd09410b` |
| `pwm` | `15821f52eb57290791301141a7f79d17e74b7a152cbbb7772681d1df2dc835bc` | `f17001b64f38a99ce9a7da8dbeb028a643be39e17c2c73e8775f42b22cc8113a` |
| `watchdog` | `341f7c6c67ba4a70352721da98eeedbb7449454390d0a797365db0ea1c36fe3b` | `4723b5cd28a59e9b935ebc8e50810ec832c395633aa4fd85bfb829002cc58552` |
| `adc` | `c464a498c5fca2c15546023f115406bab5c97b39aebb2a8caa361d8a7fd94642` | `cb786b984bdbfd35c5f6d9dcf1ef099c121869b21a91badea3dfc07e82733f11` |
| `pwm,watchdog` | `b54dcafc1baefc305321178f93b70be997bfa2ad4deb173863612516564ffe08` | `74fa289ad3fa653191b645f5d3f5ba1bf47e03f7d00360ffd3e1d6d411e2c5ca` |
| 五项全开 | `79e349dd89cb303de22a885379ae71efb60940c93b13868fb9d56d5ddddc7c02` | `69ca331889e8a8b6d0df2b619c988e65d6b46e75ac08bd2aa4a48ce99a09501b` |
| 五项及三项服务全开 | `edeb3af24bb456cbff41a3feb650aaa0cb3e415e4d75102eda78d99d5a3a0d27` | `1f3948328c4118cca55565b789319b258f6e0b75304416570113a62063cc3ecd` |

</details>

本地芯片默认 13 项，全特性 debug 和 release 各 30 项。7 组构建与输入故障直接运行。其余 10 组使用临时 Unicorn 2.1.4 环境执行相同 ARM 镜像和用例断言，模拟异常进出、NVIC 和定时器，保留 FreeRTOS 调度器、SVC、PendSV 和 SysTick。上述检查均通过。当时本机缺少 `qemu-system-arm`，结果只覆盖上述模拟执行。

**后续 CI 核对。** `2adb39b` 已修复初始化失败时的回滚、清理诊断与资源隔离。[`3ca3c39` 的设备回归](https://github.com/byx-darwin/moteframe/actions/runs/52424845167/attempts/1)通过标准 QEMU 流程。裸机与 FreeRTOS 各通过通用启动及 9 种参考回放配置。17 组故障回归全部通过，包含上面单列的 10 组。真实时序、电平、断电、看门狗复位及量产 SDK 适配仍待实机验证。

## 历史 M4 离线结果

基于 `61209b5` 加本轮 M4 工作区改动，Rust 1.100.1、Apple Clang 21、QEMU 9.2.4、`thumbv7m-none-eabi` release。全特性芯片测试 30 项通过。两版各链接 15 种配置，含通用模型 1 种、参考入口及参考回放各 7 种。16 份模型与回放镜像均通过正常启动和异常初始化拒绝检查。14 份参考入口镜像仅做离线链接和静态检查。

下表统计 `sdk-reference`。加载量为有文件内容的已分配区段合计，含初始数据，括号内为相对本版五项全关的增量。静态 RAM 含对齐及 FreeRTOS 的两个 1,024 B 任务栈。两版另留 MSP 2,048 B。栈均为预留，尚无实测水位。增量包含参考探测与共用初始化，不能将单项直接相加。

| 功能 | 裸机加载量 B | 裸机静态 RAM B | FreeRTOS 加载量 B | FreeRTOS 静态 RAM B |
|---|---:|---:|---:|---:|
| 五项全关 | 1,508 (+0) | 32 | 4,476 (+0) | 2,384 |
| `i2c` | 4,344 (+2,836) | 32 | 7,308 (+2,832) | 2,384 |
| `spi` | 4,124 (+2,616) | 32 | 7,080 (+2,604) | 2,384 |
| `pwm` | 2,836 (+1,328) | 32 | 5,800 (+1,324) | 2,384 |
| `watchdog` | 2,624 (+1,116) | 32 | 5,580 (+1,104) | 2,384 |
| `adc` | 3,352 (+1,844) | 32 | 6,280 (+1,804) | 2,384 |
| 五项全开 | 5,424 (+3,916) | 40 | 8,388 (+3,912) | 2,392 |

完整 ELF 的 SHA-256 含符号。

| 特性 | SHA-256 |
|---|---|
| `offline-model` | `a8defff55d99a47d6f25c9afe3e7ff213b6d844acb472a65af8815375dc500a6` |
| `sdk-reference` | `9bebd52261da4c0866fca8aeeea34573d7922fe3ebd5860709939f7ba61bf738` |
| `sdk-replay` | `8558071c391c72326082df2c17130b5d531f727ff713e47dd077642f1d626c35` |
| `sdk-reference,i2c` | `83995969419c633e5a48c49e4e51e0dcfc9f81b0f9a4290edc676dc6a88827f2` |
| `sdk-replay,i2c` | `ce45df0263876dc4409a2d37477b9fd797a3eb36a8b4d30e595ddbc6843cc4de` |
| `sdk-reference,spi` | `eec42a44100e3bfb20ac7a7bcaef42098ce00c19e20cae5f7bf27988868f09b3` |
| `sdk-replay,spi` | `ec9499610a973b342174ef9c5acacd98ce824c4179a664b782e1a2f0c918ecf4` |
| `sdk-reference,pwm` | `3f5c28cb105bcf23e94834e00f7ec559021e29ba7839cffd6a72dba63b6c78da` |
| `sdk-replay,pwm` | `1796803a7959e82f8f347a7176beca5e7fd9f2eaeb8ff4e5ea8abf1d67df1c27` |
| `sdk-reference,watchdog` | `2e92a0a2200894835239b643b191395a254637cfa0cf321ac4e37f68ec8fc88c` |
| `sdk-replay,watchdog` | `55e5ab386a50f966d0bef9b1cee76347611b8ef8b5e7b669a20230e5e2b97a79` |
| `sdk-reference,adc` | `e362b8fcd966d14daa33cbadda100fe9bcfe5ba2ee990ae77334c3d917bded3d` |
| `sdk-replay,adc` | `b7b8409d42547c973cc6308c2eb58eed1e330fe2e943af40eccd02289c12189b` |
| `sdk-reference,i2c,spi,pwm,watchdog,adc` | `ef111e7a02cd6e0fd3ef3d204fad02b1965c4a26ac02aa13b74a17c1960d1570` |
| `sdk-replay,i2c,spi,pwm,watchdog,adc` | `520b11462aaf962d6f856cb9442e6e67f3c4235d38d0805d6b5964879d5c1a3e` |
| `offline-model,freertos` | `d8250d182ac210279f695ae5446d3b5ba31dee076fea4a0d1d6c4a9a55995c6f` |
| `sdk-reference,freertos` | `df96352764fb221afac2b4d09009b50b0a21ca380044be894ca88304b969f839` |
| `sdk-replay,freertos` | `975a4afd698e3412c3efcf6b4f1aac6cb96a8ec39c23bf00f71ea0b0e8d4b503` |
| `sdk-reference,i2c,freertos` | `7ccb48471631886059713860a9b68bf2f36bcc9825e582186b1416c543955214` |
| `sdk-replay,i2c,freertos` | `5c666ba490686bdc11d6c0254a8575e98f085e445a2a76044e346a0939333010` |
| `sdk-reference,spi,freertos` | `be18830014e687b31719bbc7357ba7ca40ad413471f70496a24151b7cb27b8ad` |
| `sdk-replay,spi,freertos` | `1c5182c99f0eb1b2466f4a351a0988a8d67b5cd73b1469f69df859fe03e61d4c` |
| `sdk-reference,pwm,freertos` | `f2a5ccc4371989b95bfeee505d8af64c31ab266213712f515720cf311328bcd1` |
| `sdk-replay,pwm,freertos` | `e5ee1eb493785f0ce7cd8934c8e814366f68c8107a9df3957d91c315143ccc78` |
| `sdk-reference,watchdog,freertos` | `b5843a5d595698288dacc3efc4df3f013b278a2e89eade573dec7df273a00cdd` |
| `sdk-replay,watchdog,freertos` | `1626c12ceb652895834f3af330446254f3cd7f2014917db119afd29f286b65ac` |
| `sdk-reference,adc,freertos` | `d41261639e09dd0bfb99b3bb8a90fa1d91a09afdf96493cfbe1401f1f6fab35b` |
| `sdk-replay,adc,freertos` | `5d4835cafcb24685ee8360211d4207345682abb70a1d908edf4cb566f1cff255` |
| `sdk-reference,i2c,spi,pwm,watchdog,adc,freertos` | `64b82efddff5de3524af2ae0839b761772d191dbe4990440850d35714755c809` |
| `sdk-replay,i2c,spi,pwm,watchdog,adc,freertos` | `9e985e43aa57b2ff56391829a05075e8057ff6549e79dafc678c83243343664d` |

仓内构建输入清单的 SHA-256 为 `70672823db6bce71de0caf790d001a7867b3c5457cfa1502be79ec392a748bae`。从仓库根目录按以下顺序复核，外部内核单独按上述提交核对。

```sh
export LC_ALL=C
fw=devices/firmware/mh1902t-bringup
chip=devices/chips/megahunt/mh1902t
shasum -a 256 devices/Cargo.toml devices/runtimes/freertos/moteframe_freertos.h \
  "$chip/Cargo.toml" "$chip/src/lib.rs" "$chip/src/peripherals.rs" "$fw/Cargo.toml" "$fw/Cargo.lock" \
  "$chip"/src/peripherals/*.rs crates/moteframe-i2c/Cargo.toml crates/moteframe-i2c/src/*.rs Cargo.toml \
  "$fw/src/optional.rs" "$fw/src/optional_replay.rs" "$fw/build.rs" "$fw/model.x" "$fw/reference.x" "$fw/src/lib.rs" "$fw/src/main.rs" "$fw/src/reset.s" \
  "$fw/src/reference.rs" "$fw/src/reference.s" "$fw/src/replay_main.rs" "$fw/src/replay.rs" \
  "$fw/freertos/FreeRTOSConfig.h" "$fw/freertos/heartbeat.c" \
  "$fw/freertos/freestanding/stdlib.h" "$fw/freertos/freestanding/string.h" | shasum -a 256
```

## 后续实机验证

1. 核实成品封装、板图、PA0/PA1 与串口下载复用、DTR/RTS 是否连接复位、IO 电压和可安全驱动的测试点。确认引导移交状态、实际 SRAM 档位与保留区、QSPI 映射、启动头、签名封装和原厂恢复路径。
2. 在授权的板卡上补测时钟计数、UART 电平与波形、启动标志、接收和错误处理、GPIO 输入与输出、TIMM0 中断周期、FreeRTOS 上下文切换和运行栈水位。MPS2-AN385 的 Cortex-M3 近似模型无法验证 SC300 实板行为、物理时序或功耗。
3. 验证 I²C 应答与总线释放、SPI 片选和时序、PWM 频率与占空比、看门狗停喂后的复位原因、ADC 读数与参考仪表。SPI1～3、其他 PWM 输出、外部 ADC 和存储仍按产品需要另接。厂商 SDK、产品原理图、私钥和设备转储保留在公开仓库之外。
