# MH1902T 参考固件

**[UART0 实机验收](#uart0-实机验收)**　裸机与 FreeRTOS 最小参考镜像均通过周期发送验证。见[启动标志与故障回放](#串口心跳离线核对)。

**[UART1 中断收发](#uart1-中断收发)**　默认关闭，裸机与 FreeRTOS 共用中断收发、环形缓冲和显式恢复。修复[分频寄存器组选择失败](#uart1-只收启动诊断)后，FreeRTOS 已通过[实机冷启动和双向通信](#uart1-实机验收)。裸机 UART1 目前通过[离线验收](#uart1-离线验收)。

**[UART2 中断收发](#uart2-中断收发)**　PC10 接收、PC15 发送，默认关闭。裸机和 FreeRTOS 均通过单开及双路共存的[离线回归与故障注入](#uart2-离线验收)。FreeRTOS 已在 JP4 分别验证[串口屏双向通信](#uart2-实机验收)和[外挂蓝牙模块双向透传](#uart2-蓝牙双向透传实测)。

**[外设回滚离线验收](#外设回滚离线验收)** 记录裸机与 FreeRTOS 的故障回放范围及镜像增量。

**历史可选服务验收**（`100ac12` 加当时工作区改动）　裸机和 FreeRTOS 的 release 镜像均通过全关、单开和全开预算。参考启动和 M4 全开均通过 QEMU 回放。故障 40 请求未知资源，确认拒绝时模拟时钟门控值与 UART 发送计数为零，日志与诊断首错一致。另通过 17 项故障回归。[构建配置、资源增量与 ELF SHA-256](../../crates/moteframe-services/README.md)。当时未上板，实际栈水位和时序待测。

目标为《MH1902T 芯片简介 V1.4》§1.2 的 SC300 / ARMv7-M，使用 `thumbv7m-none-eabi`。裸机和 FreeRTOS 共享[芯片驱动](../../chips/megahunt/mh1902t/src/peripherals.rs)及[参考启动流程](src/reference.rs)。默认依赖 MH1902T 芯片包及[启动包](../../runtimes/mh1902t-rt/README.md)。可选驱动按需引入依赖，主控固件不集成 BLE 协议栈。实机记录使用 `sdk-reference` 导出的测试 HEX，具体配置见各节。两种模型仅供模拟，三种 ELF 均不可直接作为产品固件。

| 必选配置（三选一） | 产物 | 验证范围 |
|---|---|---|
| `offline-model` | `mh1902t-model` | [通用模型](model.x)，零地址启动，64 KiB 镜像、64 KiB RAM、16 个内核向量，QEMU 验证内核调度 |
| `sdk-reference` | `mh1902t-reference` | [参考布局](reference.x)，访问 MH1902T 真实寄存器地址。各配置均做离线链接检查，最小配置已验实机心跳。FreeRTOS 台架配置见 [UART1](#uart1-实机验收) 和 [UART2](#uart2-实机验收) 实机验收 |
| `sdk-replay` | `mh1902t-replay` | 保留参考向量和入口，启用 UART1 或 UART2 的回放另用模拟代码区。[模拟外设](src/replay.rs)配合 MPS2 Timer1 驱动 IRQ9，QEMU 验证中断和异常 |

## 启动代码与链接布局

[最终入口](src/reference.rs)绑定启动模板和异常处理器，裸机与 FreeRTOS 共用 49 项向量表。
[移交片段](src/reference.s)在 VTOR 切换前清除上次启动遗留的外设占用标志。[构建脚本](build.rs)
将选定的内存布局和[公共段模板](../../runtimes/mh1902t-rt/sections.x)组合到 `OUT_DIR`。
串口回放继续使用独立的[模拟代码区](uart1_replay.x)。`offline-model` 保留[模型专用入口](src/reset.s)
及 16 个内核向量，只共享 RAM 初始化和段布局。内核由[主机构建包](../../runtimes/freertos/README.md)编译，FreeRTOS 版复用
[设备运行时](../../runtimes/freertos-runtime/README.md)的 tick 和延时接口及 C 配置检查。
本参考固件仍用原 C 函数创建心跳任务并启动调度器，任务通知关闭，串口中断归属不变。

[阶段 0～4 对照](../../../examples/external-mh1902t/README.md)仅验证离线构建和模拟行为。
[Flash 阶段 3 的候选接收与断电续传](../../../examples/external-mh1902t/README.md#flash-阶段-3--可恢复的候选镜像接收)使用独立消费者和 RAM 模型，本参考固件仍使用 32 KiB 窗口。
[Flash 阶段 4 的固定地址安装和回滚](../../../examples/external-mh1902t/README.md#flash-阶段-4--固定地址安装和回滚)使用独立的 60 KiB 引导预算。
裸机和 FreeRTOS 各通过 17 项 MPS2 引导回放，目标链接仅检查布局和资源，禁止烧录模型 ELF。
[Flash 阶段 5A 的首次识别与 SRAM 诊断](../../../examples/external-mh1902t/README.md#flash-阶段-5a--首次识别与-sram-诊断)
只用独立模拟寄存器和合成档案。参考工程仍关闭 `qspi-discovery`。诊断 ELF 不得通过 ISP 或调试器加载到设备。
下文的历史镜像、输入摘要与台架记录均对应各自原始版本。

## M1～M3 实现与限制

- M1 启动与时钟。参考 SDK 的 `ModuleDemo/Flash` 链接示例、`startup_mhscpu.s`、`mhscpu.h` 和 `mhscpu_sysctrl.c`。假定引导程序以特权线程模式移交，镜像起点 `0x01001000`，映射区起始 4 KiB 留空，镜像预算 32 KiB，RAM 从 `0x20000000` 起取 64 KiB。[复位入口](../../runtimes/mh1902t-rt/src/lib.rs)设置 MSP、VTOR，清理遗留中断及睡眠状态，复制数据并清零 BSS。16 个内核向量后保留 33 个外部槽至 DAC，未使用槽进入异常处理。沿用移交时的 PLL，复读 HCLK、PCLK 毫秒计数，拒绝不稳定、越界和波特率误差超过 3% 的配置。只打开所需 APB 门控，复位 UART0 和整个 TIMM0，启动必须独占该定时器模块。
- M2 外设。对照 `mhscpu_gpio.c`、`mhscpu_uart.c`、`mhscpu_timer.c` 与 `ModuleDemo/SysTick`。GPIO 支持输入、上拉、推挽、原子置位和复位。IODR 高 16 位为实际输入，低 16 位为输出锁存。基础配置按 `ModuleDemo/UART/UART_Polling` 先将 PA0、PA1 复用为 UART0 RX、TX，再写入分频值，清除并复核 DLAB，配置 115200 8N1。不驱动未知板级负载。每次心跳尝试接收一个字节并计数，发送一个点号，发送前后分别限时检查 TEMT。写后超时禁止自动重发。当前接收仅供低频验证。TIMM0 通道 0 停用时清 EOI、选周期模式，再装入 PCLK 对应的 100 ms 计数并启动。随后清 NVIC 挂起位、启用 IRQ9，优先级 12。中断内读 EOI 并确认挂起位解除，不调用内核。
- M3 调度。裸机使用最低优先级的 1 kHz SysTick 和 WFI。FreeRTOS 使用同一 HCLK 计数计算节拍，采用 V11.2.0 GCC/ARM_CM3 和[静态任务桥](../../runtimes/freertos/moteframe_freertos.h)，接管 SVC、PendSV、SysTick，禁用动态分配。心跳周期 100 tick。默认一次延时 100 tick，启用 UART1 或 UART2 时每 tick 唤醒一次以消费数据。空闲任务执行 WFI。若任务连续 6 次定时器中断未推进则终止。两个计时源同时停摆仍需独立看门狗兜底。

参考入口在失败时写入 `DIAGNOSTIC` 并停止，回放以半主机输出相同编号。真实寄存器入口不使用半主机。

### 串口心跳离线核对

`6618a79` 的最小参考镜像在首个 100 tick 等待及一次接收检查之后才发送。模拟首次出现一次接收溢出或线路中断时，旧镜像报 18，发送 0 字节。停掉 SysTick 也能复现无输出。单独屏蔽 IRQ9 时仍发出三个点号，随后报 20。单凭串口无数据无法确定实机停在哪一步。

未启用 M4 五项外设、UART1 和 UART2 的最小参考入口发送启动标志，裸机与 FreeRTOS 共用。UART0 就绪后、启动 TIMM0 和调度前只发一次 `55`（ASCII `U`），随后每 100 tick 发 `2E`（`.`）。启动标志不计入心跳。接收检查在标志前及首次心跳时合计只容许一次残留线错，`BOOT_RX_ERROR` 保存首次错误位，仅在错误与数据就绪同时出现时读走一个可疑字节。正常字节留给接收计数，不回显。持续、重复或后续检测到的线错仍报 18。常规 UART1、UART2 或任一 M4 外设配置省略标志，保留严格接收与初始化失败静默策略。单独选择[只收观察模式](#uart1-只收观察模式)时，启动标志延后至接收端准备完成。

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

## UART1 中断收发

芯片包和参考固件的 `uart1` 默认关闭。启用固件特性会同时选择[芯片驱动](../../chips/megahunt/mh1902t/src/peripherals/uart1.rs)和[公共中断层](../../runtimes/mh1902t-uart-irq/README.md)的 `uart1` 特性。`sdk-reference` 与 `sdk-replay` 均可配合 `freertos` 使用，`offline-model` 拒绝此特性。UART0 保留心跳。常规 `uart1` 按可选外设的启动规则省略 UART0 的 `55` 标志，UART1 不自动发包或回显。

### 下游使用

1. 核对封装、引脚占用和 IO 电平。用 `PinPlan` 预留 `Route::Uart1`，PD4 为 RX，PD5 为 TX，ALT0。应用独占 UART1、IRQ6 和所选引脚，协调共享的 APB 门控与复用寄存器。参考启动占用 UART0 与 TIMM0，UART1 只复位自身。波特率按稳定的 PCLK 计算，8N1，无流控，分频须可表示且误差不超过 3%。
2. 将 `Port<hw::uart1::Channel, RX, TX>` 放在唯一静态所有者中，`hw` 指 `mh1902t_chip::peripherals`。两个容量均按字节指定，不使用堆。`start` 内部屏蔽 IRQ6，配置成功再清 NVIC 待决、使能并回读。[参考策略](src/serial.rs)保留诊断和恢复时机。参考配置为 115200、收发各 64 B、优先级 12。临界区保存并恢复 PRIMASK，不改 FreeRTOS 的 BASEPRI，中断中不阻塞、不调用内核。
3. IRQ6 调用 `on_interrupt`。每次处理一个中断原因，至多转移 16 B。`enqueue` 整批复制，空间不足返回 `Error::Driver(Full)`，不接收前缀。发送队列空时只关闭发送中断。`tx_idle` 同时检查队列和硬件 TEMT，入队成功不代表线上发送完成。前台用 `read` 取走已收字节。帧格式、超时策略和业务事件由产品定义。
4. 线路错误、溢出、无进展中断或调用者通过 `expire_tx` 确认超时后，立即屏蔽 IRQ6。用 `fault` 读取首因、丢弃的缓存量、未提交的 TX 数、已提交字节的不确定性及清理状态。丢弃残帧，绝不自动重发。
5. 调用 `begin_recovery` 复位 FIFO、重编分频，IRQ6 保持屏蔽。等待对端静默，再用 `finish_recovery` 检查门控、复用、残留字节、线路错误和收发忙状态。成功后清 NVIC 待决并重新使能。等待期间拒绝收发和重复恢复。产品负责重新同步帧边界。
6. 静态端口保留资源至复位。需要提前释放引脚的应用须单独设计停机流程。底层芯片驱动的 `stop` 要求先停对端、排空收发并确认物理空闲，不能与同一硬件上的静态端口并用。
7. 异常停机时若无法确认对端停止，屏蔽 IRQ6 并用 `isolate` 隔离运行中的端口。尝试屏蔽本地中断源一次，保留门控和引脚至复位，记录可能已发出的字节。终止异常抢占持有者时，`isolate` 仍屏蔽本路 NVIC 并返回 `Busy`，记录清理不完整，不再恢复执行。

常规 `uart1` 参考入口仅统计接收量。裸机每次中断唤醒后消费，FreeRTOS 在原心跳任务每 tick 消费，心跳期限仍为 100 tick。115200 8N1 下，64 B 约可容纳 5.56 ms 的连续输入。产品应按最长调度延迟和突发长度选择容量。参考入口每次启动最多主动恢复一次。两步之间等待计数器前进 2 个 tick，留出至少 1 个完整的毫秒节拍。`UART1_FIRST` 记录全双工启动首错或首次运行故障，`UART1_RX_BYTES` 与 `UART1_RECOVERIES` 记录已消费字节数和成功恢复次数。`DIAGNOSTIC` 的 44、45、46、47 分别表示启动失败、IRQ6 异常、恢复失败、再次故障，48 表示模拟断言失败。参考固件没有对端停机握手，异常终止时不释放 UART1。`CLEANUP` 的 `0x4000` 表示保留 UART1 至复位，另置 `0x0040` 表示未能确认中断源已安全隔离。

### UART1 只收观察模式

`uart1-rx-hex` 默认关闭，自动启用 `uart1`。它给台架提供字节观察功能，不解释协议、不查询对端、不发送应答。两种运行方式都先把 PD5 设为无内部上拉的 GPIO 输入，调用 `Uart1<256, 0>::start_rx_only` 只把 PD4 切换到 UART1 RX。PD5 隔离检查失败时拒绝启动或恢复。IRQ6 只开接收和线路状态中断。串口均为 115200、8N1、无流控。

UART0 用文本模式观察。接收端就绪后先发一次 `U`，之后每 100 tick 输出一个点。收到字节时在前台打印大写十六进制，每行以 `RX` 开头，最多 16 字节。队列空或到达心跳期限时也会换行。以下是模拟输入的输出示例。

```text
U
RX 00 2E 55 80 A5 FF 0D 0A 01
...
```

换行不表示报文边界。只看到点号说明心跳仍在运行，需确认对端会主动上报。IRQ6 写入 256 B 环形缓冲区，每次前台服务最多取 2 B，退出临界区后再打印。文本展开会限制吞吐，不保证连续满速转发。线路错误或溢出造成数据缺口时输出 `!GAP`，每次启动最多尝试恢复一次。`!STOP` 表示恢复失败或再次故障，接收停止，心跳继续，`UART1_MONITOR_STOP` 保留错误码。UART0 写入无法确认时仍按终止路径处理，不重试。

从仓库根执行，先按[离线复现](#离线复现)准备工具和内核。只对观察镜像使用 `z`，其余构建沿用原配置。实物候选只取 `sdk-reference`。针对此模式的故障组同时验证裸机和 FreeRTOS。

```sh
fw=devices/firmware/mh1902t-bringup
export FREERTOS_KERNEL_DIR="${FREERTOS_KERNEL_DIR:-$PWD/devices/target/fr8029d-freertos/kernel}"
python3 -B "$fw/check_faults.py" ModelFaults.test_uart1_rx_hex -v
CARGO_PROFILE_RELEASE_OPT_LEVEL=z cargo build --manifest-path "$fw/Cargo.toml" \
  --frozen --release --target thumbv7m-none-eabi \
  --features sdk-reference,freertos,uart1-rx-hex --bin mh1902t-reference
```

本机 FreeRTOS 观察镜像使用 8,048 B Flash、2,736 B 静态 RAM，另预留 2,048 B MSP。应用从 `0x01001000` 起，占两个 4 KiB 应用扇区。默认 `s` 构建为 8,508 B，跨入第三个扇区。每次导出前都须核对具体镜像范围，应用地址不能证明下载工具对固件头的操作。两版各回放 10 个观察场景，覆盖静默、二进制、跨心跳、突发、线路异常、缓冲溢出、恢复后再次故障、恢复期来数、PD5 隔离失败和 UART0 写入结果不明。逐字节核对 UART0 输出，要求 UART1 无发送中断使能、无发送数据写入。此配置只做离线回放。实板接收使用下文的诊断配置。

### UART1 只收启动诊断

旧版 7,828 B 的 FreeRTOS 观察镜像在台架上未收到 UART0 启动标志和心跳，断开 UART1 对端后现象仍在。旧入口要等 UART1 初始化成功才输出首字节，单凭静默无法确定失败位置。

2026-12-30，MH1902T 台架，PCB 版本未核实。旧版 FreeRTOS 诊断镜像（`a41fc57` 加当轮本地改动，`sdk-reference,freertos,uart1-rx-diag`，`z`，8,016 B，HEX SHA-256 `3bc07b9593082b34faa8a1c3b1fa7afc021b2d590c315dbedc047393a44f347c`）断开 UART1 对端后冷启动。SSCOM 预先打开 UART0，115200 8N1。窗口显示 `U0 T0 RT U1 !DLAB`，随后每 30 个点重报一次首错。前 30 个点跨 2.896 秒，约 99.9 ms 一次。收 409 B、发 0 B。依据为主机界面观测，未回读 Flash。

旧驱动在复位写入后立即选择分频寄存器组，只回读一次。实测确认该次 DLAB 校验失败，尚不能区分复位未完成、接收器忙和回读延迟。修复版启动和显式恢复均先复位 UART1 一次，然后连续两次确认 DLAB 清零且 USR.BUSY 清零。每步最多采样 32 次，不读取只写的复位寄存器。每次设置 LCR 只写一次，等低 8 位读回符合预期才继续。未确认 DLAB 置位前不写 DLL/DLH，防止误发数据。轮询次数不代表实测复位时间。

`uart1-rx-diag` 默认关闭，自动带入 `uart1-rx-hex`。它沿用 PD4 只收、PD5 无上拉输入、256 B 接收队列和 UART0 十六进制输出。两路均为 115200、8N1。只允许独立观察，不与 M4 五项外设组合。普通观察版和双向驱动入口保留初始化失败即终止的行为。

从仓库根执行，内核准备同上。此配置用 Rust `z` 和 Clang `-Oz`，不缩减任务栈或接收缓冲区。

```sh
fw=devices/firmware/mh1902t-bringup
export FREERTOS_KERNEL_DIR="${FREERTOS_KERNEL_DIR:-$PWD/devices/target/fr8029d-freertos/kernel}"
python3 -B "$fw/check_faults.py" ModelFaults.test_uart1_feature ModelFaults.test_uart1_rx_hex -v
CARGO_PROFILE_RELEASE_OPT_LEVEL=z cargo build --manifest-path "$fw/Cargo.toml" \
  --frozen --release --target thumbv7m-none-eabi \
  --features sdk-reference,freertos,uart1-rx-diag --bin mh1902t-reference
```

在 UART0 以文本模式被动接收。正常启动输出 `U0 T0 RT U1 OK`。下例模拟线路错误，仍会每 100 tick 输出一个点，每 30 个点重报一次首次失败原因。

```text
U0 T0 RT U1 !LS18
..............................
U1 !LS18
```

| 标记 | 能确认的进度或首个未通过的检查 |
|---|---|
| `U0` | UART0 已输出，尚未初始化 TIMM0 |
| `T0` | TIMM0 与 IRQ9 已配置，持续计时还要看后续心跳 |
| `RT` / `BM` | 已进入 FreeRTOS 心跳任务或裸机前台 |
| `U1` / `OK` | 开始检查 UART1 / 接收中断使能已回读。实际输入另看 `RX` |
| `!PINS` / `!CLKS` / `!BAUD` | 引脚预留冲突、二次读取时钟失败、无法选出合规分频 |
| `!GPIO` / `!PAD5` / `!MUX4` | PD5 输入设置失败、PD5 隔离复核失败、PD4 复用回读失败 |
| `!BUSY` / `!GATE` | UART1 时钟已被打开、时钟门控未生效 |
| `!RDY1` | 复位后未能连续两次确认普通寄存器组且串口空闲 |
| `!DLAB` / `!DIVR` / `!BANK` / `!LCR3` | 进入分频寄存器组失败、分频回读失败、退出失败、8N1 格式错误 |
| `!MASK` / `!FIFO` / `!TEMT` | 中断屏蔽失败、FIFO 未启用、复位后未观察到发送器空闲 |
| `!LSxx` | 单次读取 LSR 的接收错误位，十六进制。例 `18` 表示帧错误和 BREAK |
| `!ARM1` / `!IRQ6` | 接收及线路中断使能失败、NVIC 优先级或 IRQ6 使能失败 |
| `!LOCK` / `!OPEN` / `!ISOL` / `!SIZE` | 驱动已被借用、重复启动、需要恢复或复位、无接收容量 |

初始化失败时停收、禁用 IRQ6、保留首因，不重新启动 UART1。后缀 `*` 表示回滚或隔离未能确认，保留相关资源至复位。运行中失步沿用 `!GAP` 和 `!STOP`。基础时钟、UART0、调度器或心跳时基自身故障仍会终止，UART0 写入结果不明时不会重发。

修复版 FreeRTOS 诊断 ELF 使用 8,140 B Flash（增加 124 B），应用区为 `0x01001000` 至 `0x01002FCB`，距第三个应用扇区 52 B。静态 RAM 仍为 2,736 B，已含两个 1,024 B 任务栈。MSP 另预留 2,048 B。ELF SHA-256 为 `5b59a883e3625b3b896f184856a134c82becda62f23dfa7c71b86ce28f6040a9`，Intel HEX SHA-256 为 `199504c7f6821952abf13b442cc4a49d448f0c6c69637881613e5700a58c9252`。默认 Rust `s` 下为 8,856 B，跨入第三个应用扇区。

两种运行方式各执行 33 个诊断回放，覆盖阶段顺序、未确认写入、收发隔离、启动拒绝、回滚不完整、恢复失败、延迟观察和内存诊断。其中 83～87 覆盖忙状态变化、LCR 延迟可见、持续忙、分频寄存器组残留及异常恢复后再次接收。长回放要求 3,000 个 SysTick 对应 30 个点和 30 次 IRQ9 应答。仅 QEMU 的 CMSDK 计时器按包含零的计数周期换算装载值。另以交付 ELF 的指令模拟核对 8 种 UART1 启动失败和 27 组分片输入，并对照新旧 ELF 注入复位窗口、短暂忙和延迟读回。旧版报 `!DLAB` 的四组短暂故障在新版均能进入 `U1 OK`。持续忙报 `!RDY1`，持续无法选中分频寄存器组仍报 `!DLAB`，心跳继续。

### UART1 实机验收

2026-12-30，在一块 MH1902T 成品主板上验证，PCB 修订号未核实。两次构建均基于 `a41fc57` 加本次驱动改动，目标为 `thumbv7m-none-eabi`，FreeRTOS V11.2.0，release，Rust 优化级别 `z`。UART1 使用 PD4 接收、PD5 发送，两路串口均配置为 115200 8N1。UART0 由 SSCOM 被动监听，时间取自主机界面。

| 测试 | 观测与结论 |
|---|---|
| 只收诊断，断开对端冷启动 | 使用上文 8,140 B 的 `sdk-reference,freertos,uart1-rx-diag` 镜像。14:29:29.957 收到 `U0 T0 RT U1 OK`，至 14:30:11.463 共收 432 B。抽查心跳间隔约 100 ms，未再看到 `!DLAB`。 |
| 只收诊断，连接独立供电的串口屏 | 主控收到通信确认和两次定时值上报。两次上报校验均通过，数值从 90 变为 60，与操作者确认的界面变化一致。 |
| 双向收发，使用仓库外的测试程序 | 15:11:37.330 观察到启动成功，约 6 秒后主控报告发送完成，随后收到校验通过的成功应答。操作者确认屏幕显示指定的 32 ℃，UART0 心跳继续。该数值为固定显示测试值，未测传感器。 |

双向测试使用同一芯片驱动和独立的 FreeRTOS 测试入口，收发缓冲分别为 256 B 和 16 B，每次启动只尝试写入一次。该镜像装载 8,128 B，静态 RAM 2,736 B，MSP 另留 2,048 B。ELF SHA-256 为 `4258ff2afaad28eb7f2c97464860c64f3af25a973fa2844d89060bbc258ff2a4`，HEX SHA-256 为 `bb2ba4900798840332d3b230275106a77ea8a682856a661d9a87ca0d179df212`。**公开参考入口不会自动写屏**，只收诊断也不启用发送。应用协议和测试程序由产品侧维护。

只收与双向记录编号分别为 `mh1902t-freertos-uart1-dlab-a41fc57-20261230-9Mo2nW9x` 和 `mh1902t-freertos-uart1-temp32-a41fc57-20261230-yFedz5q5`。两端交付文件摘要已核对，未回读 Flash。原始资料、观测记录和实测镜像保留在仓库外。以上结果只覆盖本板的短报文收发，未验证裸机 UART1 实物、连续满速传输、故障恢复或整机控制。

### UART1 离线验收

以下为引入 UART2 之前的结果。当前配置数见 [UART2 离线验收](#uart2-离线验收)。

从仓库根运行 `python3 -B scripts/assurance.py device mh1902t`，准备步骤见[离线复现](#离线复现)。裸机和 FreeRTOS 各通过通用模型启动、12 个参考回放，其中 3 个包含 UART1 收发。整组 22 项故障验证通过，其中 5 组针对 UART1。

基线 `a41fc57` 加本次改动，macOS arm64、Rust 1.100.1、Apple Clang 21.0.0、`thumbv7m-none-eabi`、release，内核版本见[离线复现](#离线复现)。下表仅计 `sdk-reference`。增量与同配置关闭 UART1 比较，静态 RAM 已包括 FreeRTOS 的两个静态任务栈。MSP 另预留 2,048 B，未测动态水位。

| 配置 | Flash B | 静态 RAM B | ELF SHA-256 |
|---|---:|---:|---|
| 裸机单开 | 4,932（+3,228） | 240（+208） | `8ff5ea320b9ec2e570bf2efb4d552e61ada3c4c24696768ee9f7bc9489072cfd` |
| FreeRTOS 单开 | 7,832（+3,180） | 2,600（+216） | `85e91c33407a129999d7233b427de36f21c678028e84c20e87727a81715f6608` |
| 裸机加 M4 五项和三项服务 | 8,464（+2,932） | 312（+200） | `c7342c1d8a1ca5088543fa842e77c7bc410e5cad67d5f10dbbaf666b5c4e22c7` |
| FreeRTOS 加 M4 五项和三项服务 | 11,396（+2,912） | 2,664（+200） | `7ec369f6784f6f07290e00aee9e587aba217be0cf1230b622741a92920f8ba54` |

关闭 UART1 时，两种运行方式的最小、M4 五项、M4 五项加三项服务共 6 份 ELF 与基线逐字节一致。沿用 M4 既有预算口径，另查 UART1 的符号、向量和镜像。三项服务为 `resources,logging,diagnostics`。

- 26 项[主机测试](../../chips/megahunt/mh1902t/tests/uart1.rs)覆盖复位等待、回读超时边界、恢复不重发、分频、开关、环形队列回绕、背压、物理空闲、线路错误、超时、故障隔离和只收模式下的 PD5 隔离。使用本地 SDK 头文件离线核对基址、IRQ、FIFO、状态位、寄存器偏移和宽度。
- [QEMU 回放](src/uart1_replay.rs)在两种运行方式各增加单开、带三项服务、带 M4 五项及三项服务三个配置。通过 NVIC 置待决进入 IRQ6，在两次发送中断之间注入接收超时中断，核对 IPSR、收发顺序、发送完成状态、UART0 心跳和 IRQ9。对照[主机断言](check.py)核对每版 18 个 UART1 单开场景（编号 5、44～60）和 3 个组合故障（编号 11、12、14）。覆盖使能瞬间挂起中断、超时后无重复写、恢复期间再来字节、清理时嵌套异常、隔离瞬间收到字节和其他外设启动失败时的资源保留。连续 10 次模拟输入各 12 B，逐字节核对全部 120 B 的顺序和内容。
- `sdk-replay` 启用 UART1 或 UART2 时采用[模拟链接补充脚本](uart1_replay.x)。MPS2 的块 RAM 只有 16 KiB，保留前 4 KiB、向量表、复位入口和数据装载区，模拟程序正文在 SSRAM1 的 `0x00100000` 起运行，检查拒绝块 RAM 越界和可写的模拟代码区。实机链接仍用 `reference.x`。QEMU 使用软件寄存器模型，不证明实物引脚、波特率、连续吞吐或中断延迟。

## UART2 中断收发

芯片包和参考固件都用 `uart2` 开关，默认关闭。启用后引入公共中断层的 `uart2` 特性。`sdk-reference` 和 `sdk-replay` 均可选裸机或 FreeRTOS，可与 `uart1` 或 `uart1-rx-hex` 同开。`offline-model` 不接外设，`uart1-rx-diag` 只诊断独立接收端，两者均拒绝搭配 `uart2`。

1. 用 `PinPlan::reserve_uart2_pc10` 一次预留 [PC10 RX、PC15 TX](../../chips/megahunt/mh1902t/src/lib.rs)，分别为 ALT0 和 ALT3。冲突时两脚均不新增占用。PC15 与 SPI1 共用。原 `Route::Uart2` 表示 PC13、PC15 同为 ALT3 的候选路线，不能替代这次预留。驱动不改 PC13，板级代码负责排除其他输入复用冲突。启用 `uart2` 或 `gpio` 时提供 `Pad::Pc10`，混合路线申请仍要求 `uart2`，下游穷举匹配 `Pad` 时需补相应分支。
2. [UART2](../../chips/megahunt/mh1902t/src/peripherals/uart2.rs) 使用 `0x40015000`、APB 门控和复位位 2、外部 IRQ29。与 UART1 共用[驱动](../../chips/megahunt/mh1902t/src/peripherals/uart.rs)和[中断层](../../runtimes/mh1902t-uart-irq/README.md)，各自保有队列、占用标志和恢复状态。按[下游使用](#下游使用)的顺序操作 `Port<hw::uart2::Channel, RX, TX>` 和 IRQ29。只收时用 `Port<hw::uart2::Channel, RX, 0>`，先启用 GPIO 并把 PC15 设为无上拉输入。多路共享 GPIO 时建议预先打开门控，若由首个端口打开，须最后停止该端口。
3. [参考入口](src/uart2.rs)选用 115200 8N1、收发各 64 B、优先级 12。每次中断最多搬运 16 B。前台按字节消费，UART0 保留心跳，UART2 只统计接收量。发送由调用者 `enqueue` 触发，参考镜像不会主动发包或回显。发送队列满时整批拒绝。按 `tx_idle` 确认物理空闲，写入结果不明时不自动重发。应用负责分帧、背压、超时和会话恢复。
4. `UART2_FIRST`、`UART2_RX_BYTES`、`UART2_RECOVERIES` 分别记录全双工启动首错或首次运行故障、消费量和恢复次数。每路每次启动最多恢复一次，先屏蔽该路中断，作废残帧并复位，等待计数器前进两个 tick 后复核空闲和复用再使能。未恢复或再出错时参考入口终止，产品自行决定降级策略。`DIAGNOSTIC` 的 49～52 依次表示启动、IRQ29、恢复和再次故障，53 只用于模拟断言。
5. `resources` 的位 10 对应 UART2。先启动 UART1 再启动 UART2，发生终止故障时先清理后启动的其他外设，再隔离 UART2、UART1。`CLEANUP` 的 `0x8000` 表示 UART2 保留至复位，`0x0080` 表示未能确认隔离。终止路径不会为释放资源而重发数据。

静态端口通过 `Error::Start` 返回首因及保留状态。底层芯片驱动两路的 `start` 保持原有错误分类，`start_detailed` 可取得首个 `StartError`。初始化读到的线路错误位只采样一次，`fault().cause` 保留 `Line(bits)`，另查 `cleanup_failed` 和 `isolated()`。全双工参考入口把启动首错按小端四字节标记写入对应的 `UARTn_FIRST`，沿用[诊断表](#uart1-只收启动诊断)，两脚复用失败记 `PMUX`。恢复时若屏蔽中断的写入未获确认，保留原始故障，标记清理失败，不重复写入。

### UART2 离线验收

在仓库根目录快速检查两路主机测试，另可执行完整设备回归。

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --features uart1,uart2 --test uart2
python3 -B scripts/assurance.py device mh1902t
```

基线 `ca90f05` 加本次改动。环境准备见[离线复现](#离线复现)。[主机测试](../../chips/megahunt/mh1902t/tests/uart2.rs)含 12 项 UART2 用例和 2 项双路用例，检查分频寄存器组、环形队列回绕、原子入队、物理空闲、溢出、回滚和共享门控。两种运行方式各 17 个参考回放中，3 个只启用 UART2 作为附加串口，2 个同时启用 UART1 和 UART2。

[UART2 模型](src/uart2_replay.rs)通过 NVIC 置待决进入 IRQ29，检查异常号 45，分别核对两路复位、中断、收发字节、首错和隔离结果。每种运行方式另验 24 个 UART2 单开场景、7 个双路场景和 5 个与 M4 及服务组合的故障场景。覆盖 DLAB 延迟及卡死、清理失败、换脚、线路错误、超时、队列溢出和重启中断失败。恢复前还验证仅接收器忙时拒绝重启，屏蔽中断读回异常时只写一次。

[故障注入脚本](check_faults.py)在临时副本上运行。UART2 引入时的 26 组全部通过，其中 4 组专门检验 UART2 特性开关、IRQ29 向量、单路故障和双路隔离。组数与上述模拟场景数分开统计。回放按运行方式和镜像分别核对实际完成的故障编号及次数。选错镜像、故障号不适用、重复替代其他场景、缩短 DLAB 延迟、交换或重复双路关停均须被拒绝。模拟器以第二次复位为起点独立计时，将两拍等待缩短为一拍时，空闲、残留字节和接收器忙三种反例均应失败。244 B 合成输入按 20 次 12 B 加 1 次 4 B 分批注入并逐字节核对。此结果仅覆盖模拟调度，无法证明实际连续吞吐或对端行为。

下表为 macOS arm64、Rust 1.100.1、Apple Clang 21.0.0、`thumbv7m-none-eabi`、`sdk-reference`、release 默认 `s` 的 ELF。增量与本次同配置关闭 `uart2` 比较。静态 RAM 包括 FreeRTOS 两个 1,024 B 任务栈，MSP 另留 2,048 B。实机波形、并发压力和栈水位未测。

| 配置 | Flash B | 静态 RAM B | ELF SHA-256 |
|---|---:|---:|---|
| 裸机单开 UART2 | 5,240（+3,536） | 240（+208） | `38197a8c1fe5584a86569bbc04bdcc03a61f59847367a51dbdd784545195c7ef` |
| 裸机单开 UART2 加 M4 五项和三项服务 | 8,980（+3,448） | 312（+200） | `10cd3916bd8a2453af02e3359678989f1484c2e66a7383e19201db093c721584` |
| 裸机双路 | 8,100（+2,956） | 448（+208） | `2e59edd62528e187a64223f5980173d12dcbc1a1ee3506d86028fdf4a77cafe6` |
| 裸机双路 加 M4 五项和三项服务 | 11,892（+3,052） | 520（+208） | `3923bd8491e9a8533cd9081f6a9dfa91a18221c156af5434b8d41ccacc072ee9` |
| FreeRTOS 单开 UART2 | 8,140（+3,488） | 2,600（+216） | `ccc7496ed858aa057de1dfef3fd3c6e63b66d12894ab84cfff00c65fe823c415` |
| FreeRTOS 单开 UART2 加 M4 五项和三项服务 | 11,924（+3,440） | 2,664（+200） | `c9209e1b39228d1b4fd8cd27d9b0863bdeab5e87ae8f1c9f89bcef1ed3488e68` |
| FreeRTOS 双路 | 10,996（+2,948） | 2,800（+200） | `369475e3efa3bbb7478993f99fa8660b7753994de70625cdf64b954805da4c10` |
| FreeRTOS 双路 加 M4 五项和三项服务 | 14,816（+3,036） | 2,872（+208） | `ae61101a3a462b9a3fbdf1a835489c428490efbeae7a7301f264e07d00d68b06` |

与 `ca90f05` 在相同目录重建比较，两路均关时，最小、M4 五项、M4 五项加三项服务共 6 份 ELF 逐字节一致。共享驱动改变了 UART1 的代码布局。保留 UART1 且关闭 UART2 的 8 份对照镜像静态 RAM 不变，Flash 变化为 −260 至 +384 B。沿用台架 `z` 优化另测 FreeRTOS 的 `uart1-rx-diag`，从 8,140 B 变为 8,100 B，静态 RAM 仍为 2,736 B。当前 FreeRTOS 单开 UART2 距第三个 4 KiB 应用扇区只剩 52 B，双路会跨入第三个扇区。表中为公开参考配置的离线构建结果，归档编号为 `mh1902t-uart2-offline-ca90f05-20261230-qrpguc45`。

### UART2 实机验收

2026-12-30，在一块 MH1902T 成品主板上验证 JP4，PCB 修订号未核实。两次测试均基于 `ca90f05` 加本次 UART2 驱动，使用仓库外的 FreeRTOS V11.2.0 诊断入口。共同配置为 `thumbv7m-none-eabi`、`sdk-reference,freertos,uart1,uart2`、release、Rust 优化级别 `z`。串口均为 115200 8N1。串口屏独立供电，三线连接 JP4。UART1 保持只收，SSCOM 只监听 UART0。

| 测试 | 台架观测 | 交付 HEX 的 SHA-256 |
|---|---|---|
| 只收，PC10 | 启动时 UART1 和 UART2 均初始化成功。UART2 收到通信确认和分段到达的定时上报，重组后校验通过，定时值 60 与操作者确认的屏幕读数一致。 | `7a5af5ef0c66dc3433c81a0dee6c18b89c42c205ea20db92762467b58cf0a36e` |
| 双向，PC15 发送、PC10 接收 | 启动约 6 秒后主控只尝试写入一次。UART0 报告发送完成，随后 UART2 收到成功应答和后续上报，校验均通过。操作者确认屏幕温度变为 32 ℃，UART0 心跳继续，间隔约 100 ms。 | `3d68ecd344cbc5140655e45bbd95e3e3437fa113b152a6247a608c19f06539c0` |

32 ℃ 是固定的显示测试值，未测传感器，未发送启动或排水指令。**公开参考入口不会自动写屏**。实测记录编号为 `mh1902t-uart2-accept-ca90f05-20261230-8aJ9aA4o`。两端交付文件摘要已核对，未回读 Flash。诊断程序、应用协议、原始观测和实测镜像保留在仓库外。

本次仅验证这块板在 FreeRTOS 下通过 JP4 收发短报文。两路初始化成功不能证明双路同时满载或故障恢复互不影响。裸机 UART2 收发、连续吞吐和故障恢复仍待实测。

### UART2 蓝牙双向透传实测

2026-12-30，Mac 经 JP4 上的外挂蓝牙模块与 MH1902T 的 UART2 完成一次 **5 字节往返，回包与写入逐字节一致**。台架使用一块成品主板（PCB 修订号未核实），串口屏接 JP10，三路串口均为 115200 8N1。仓库外的 FreeRTOS 诊断入口每次启动最多尝试回显一次，公开参考入口不自动回显。

| 观测点 | 同一次启动的实测结果 |
|---|---|
| Mac 写入 | 订阅通知后观察 3 秒，未收到数据。随后写入一次 5 字节，收到 ATT 写应答时回包计数仍为 0。 |
| UART2 收发 | UART0 日志分两行记录 PC10 收到的 2 字节和 3 字节。主控收齐后通过 PC15 原样发回一次。两行日志只反映串口读取分段。 |
| Mac 回包 | 收到一条完整的 5 字节通知，逐字节比对通过。再观察 3 秒未见重复回包，随后取消订阅并断开。 |
| UART0 和 UART1 | 往返前后心跳持续，SSCOM 仅监听，发送计数为 0。蓝牙断开后，UART1 收到两帧屏幕上报，校验均通过，定时值与操作者确认的屏幕读数一致。 |

实测固件基于 `d0ac808`，在 `sdk-reference,freertos,uart1,uart2` 上加入仓库外的单次回显入口。构建配置为 FreeRTOS V11.2.0、`thumbv7m-none-eabi`、release、Rust 优化级别 `z`。两次构建的 ELF 逐字节一致，均通过 72 项离线验证。另用模拟入口通过 21 项 QEMU 回放。Mac 与 Windows 交付 HEX 的 SHA-256 均为 `668ea891cabfefc7c121f733c27b72231ffad2c06f24e24d25318ca2f8c62528`，未回读芯片 Flash。

记录编号为 `mh1902t-freertos-uart2-ble-echo-d0ac808-20261230-9yD18vJx`。依据为 Mac 回调记录和 SSCOM 界面抄录。仅验证本次短报文往返，未测时延、连续吞吐、双路同时满载或 OTA。诊断程序、模块资料、应用协议、原始记录和实测镜像均保留在仓库外。

## M4 可选外设

芯片包的五个 M4 特性默认关闭，可分别启用。固件的同名特性会启用芯片驱动，并在[参考心跳入口](src/optional.rs)执行下表操作。仅支持 `sdk-reference` 和 `sdk-replay`，与 `offline-model` 混用会拒绝构建。两种运行方式使用相同的驱动和引脚计划，FreeRTOS 下由唯一的应用任务独占，未新增任务、堆或中断。产品可只依赖芯片包，自行选择启动顺序与外部设备地址。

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
- `CLEANUP` 的位 0～7 记录清理失败，位 8～15 记录残留或不确定状态。两组掩码中 `01` 为 I²C，`02` 为 SPI，`04` 为 ADC，`08` 为 PWM，`10` 为看门狗，`20` 为 PA4，`40` 为 UART1，`80` 为 UART2。首次清理失败但稍后读回正常时保留低位。清理中再遇异常时置位 31，位 16～23 标出被打断的阶段 1～5（I²C、SPI、ADC、PWM、看门狗），其余位不能证明清理完成。诊断保存在 RAM 中，复位时清空。

## 接线前检查

以下是表 2-6、2-7 中两种封装共有的一组候选路线。UART 顺序为 RX、TX，SPI 顺序为时钟、片选、MOSI、MISO。ALT 表示手册列号。板型、供电、焊接和实际接线待定。

| 路线 | 引脚 | ALT | QFN68 脚号 | QFN88 脚号 |
|---|---|---|---|---|
| UART0 | PA0、PA1 | 0 | 14、15 | 18、19 |
| UART1 | PD4、PD5 | 0 | 20、21 | 24、25 |
| UART2 驱动 | PC10、PC15 | 0、3 | 34、35 | 43、48 |
| UART2 备选 | PC13、PC15 | 3 | 37、35 | 50、48 |
| I²C0 SCL、SDA | PB0、PB1 | 0 | 18、19 | 22、23 |
| SPI0 / SPI3 | PB2–PB5 | 0 / 3 | 22–25 | 26–29 |
| SPI1 | PC13、PC12、PC14、PC15 | 0 | 37、38、36、35 | 50、51、49、48 |
| SPI2 | PB12–PB15 | 0 | 27–30 | 31–34 |
| PWM0–5 | PB0–PB5 | 2 | 18、19、22–25 | 22、23、26–29 |
| PWM2 备选 | PA2 | 2 | 16 | 20 |
| PWM4、PWM5 备选 | PA4、PA5 | 2 | 1、2 | 1、2 |
| JTAG 时钟、模式、输出、输入、复位 | PC4–PC0 | 0 | 49–53 | 63–67 |

板级代码应创建一个 `PinPlan`，先用 `reserve` 保留下载和调试路线，再申请外设，UART2 驱动用 `reserve_uart2_pc10`，独立 GPIO 用 `reserve_pad`。每次申请失败都保持原计划。示例见[资源回归](../../chips/megahunt/mh1902t/tests/resources.rs)。同一计划内 SPI0 与 SPI3 互斥，SPI1 与 UART2 互斥，PWM2、PWM4、PWM5 各只能选一路。预检只处理表中资源，不操作寄存器或检查电气连接。

保留 PA0、PA1 供核对串口下载，QFN88 的 30 脚 IO_VCC 供 PB2–PB5 使用。区分 JTAG 的 TRST 和芯片 RST_N（QFN68 第 32 脚、QFN88 第 41 脚）。调试接口为受控 JTAG-DP，接板前核对调试开放条件。

### GPIO 与 PA2 PWM2

[芯片库](../../chips/megahunt/mh1902t/Cargo.toml)提供独立的 `gpio` 和 `pwm` 特性，默认均关闭。裸机和 FreeRTOS 共用相同的 `no_std` 接口。参考工程原有 `pwm` 配置仍只驱动 PA4，新增接口不会在启动时自动配置 PA2 或 PB2。

**依据与限制**　《MH1902T 芯片简介 V1.4》表 2-6、2-7 列出 PA2 的 UART0_CTS、GPIO、PWM2 以及 PB2 的 SPI0_SCK、GPIO、PWM2、SPI3_CLK。两路 GPIO 取 ALT1，两路 PWM2 取 ALT2。SDK 的 `mhscpu_gpio.c` 将 `GPIO_Remap_2` 转换到 ALT 编码 2。低有效的输出使能位置位后关闭驱动，`PUE` 只控制上拉，`IODR` 低 16 位是锁存值，高 16 位采样引脚。TIMM0 的通道 2 低计数、控制和高计数寄存器分别在 `0x40013028`、`0x40013030`、`0x400130B8`。分相装载参照 SDK 的 `Timer_PWM` 示例。示例和头文件不能证明板上的波形、负载安全或调试器能重新连接。

**受限引脚与交接**　表中的 ALT1 默认值不能代替 ROM 交接时的读回。SDK 的 `system_mhscpu.c` 在整组外设复位时排除了 GPIO，复位脉冲寄存器为只写。不可依赖复位后的方向、上拉、锁存或引脚电平。下面的脚都可选 ALT1，产品须核对板上占用和电源域。

| 脚 | QFN68 / QFN88 | 其他功能与使用限制 |
|---|---|---|
| PA6 | 11 / 11 | ALT0 为 SCI0_DET。 |
| PA9 | 4 / 4 | ALT0 为 SCI0_RSTN。PA8–PA10 使用 GPIO 前必须先开 IC 卡电源，高电平随卡电源。通用层无法证明供电就绪，只允许规划 PA9，`Pin::claim` 返回 `Conflict::Pad`，低层 GPIO 拒绝访问 PA8–PA10。 |
| PA13 | 12 / 15 | ALT2 为 CLK_27P12，ALT3 为 UART0_RTS。 |
| PA15 | 13 / 17 | ALT2 为 UART2_TX，ALT3 为 UART0_TX。 |
| PD6 | 42 / 56 | ALT0 为 UART1_CTS，ALT2 为 MSR_IN1，ALT3 为 I²C0_SCL。仅当板级确认模拟前端空闲、无接线冲突且读回已为 ALT1 时由 `Pin` 接管。不改 MSR 电源或整组复用。裸 GPIO 配置和写入拒绝 PD6–PD11。 |
| PC5 | 48 / 62 | ALT2 为 ADC_IN5。与 [PC5 外部 ADC](#pc4-与-pc5-外部-adc) 互斥。 |

**规划和关停**　同一组硬件只建一个计划，所有持有者按同一策略申请，任务与中断间串行化门控和寄存器读改写。先完成所有规划，再由外层开启 GPIO 与 TIMM0 时钟并完成定时器复位和初始化，然后启动各通道。时钟未开时 PWM2 拒绝启动，避免恢复旧波形。禁止在通道运行时重置整个定时器。

- `PinPlan::default()` 保护 PC0–PC4，仍可显式申请一次 `Route::Jtag`。旧的 `gpio_input`、`gpio_output`、`gpio_write` 现在拒绝这五个脚。只有板级确认可恢复调试后，才可用 `PinPlan::with_debug_pad_reuse()` 新建允许复用的计划。借用任一脚都排斥完整 JTAG，顺序相反也一样。首次配置检查 ALT0 并保存该脚的方向、上拉和锁存。关停时先关闭驱动，恢复 ALT0 与原位值并核对。驱动不改调试策略。恢复失败时保留占用并进入板级故障处理。
- [GPIO](../../chips/megahunt/mh1902t/src/peripherals/gpio.rs) 用 `Pin::claim` 直接申请 `Pad`，无需重复调用 `reserve_pad`。`input` 接受 `Pull::Floating`、`Pull::Up`，`Pull::Down` 返回 `InvalidConfig` 且不写寄存器。需要下拉时由板级提供外部电阻。`output` 在高阻期间预装并核对调用者指定的非激活电平。`write` 核对锁存，`read` 和 `latch` 分别返回采样与锁存。普通脚 `stop` 切回无上拉输入。读回失败后只允许显式关停，关停失败禁止重试。丢弃句柄不会关停硬件或撤销计划，确认全部关停后再换计划。
- [PWM2](../../chips/megahunt/mh1902t/src/peripherals/pwm.rs) 用 `Pwm2::claim` 同时取得 PA2 和通道 2。PB2 可独立申请 GPIO，若已选 PB2 ALT2 则拒绝启动。频率单位 Hz，须整除 PCLK。高电平占空比为 1–999 千分比，向下取整，两相各至少 1 个时钟，两段装载值各减 1。PCLK 为 60 MHz 时，`start(io, clocks, 1000, 250)` 的低、高装载为 44,999 和 14,999。`set_duty(io, 750)` 先停通道并隔离 PA2，再交换为 14,999 和 44,999。更新会打断周期、重启相位，不保证无毛刺。0 和 1,000 千分比都返回 `InvalidConfig`，不会自动截断。
- 取得通道所有权后可直接 `stop(io)` 做冷启动隔离，无需先起波。停机写通道 2 控制值 `0x04`，PA2 配置为低电平输出。分相装载失败时保留已停计数并屏蔽中断的 `0x0e`。重复停机只读回，读回失败锁定到复位。`state()` 保留故障时的停机和隔离结果，`readback(io)` 可再次独立读取控制位、PA2 低锁存及 PB2 复用，缺少相应时钟时返回 `None`。若定时器失控或无法确认隔离，产品应保持独立切断，不能将寄存器结果当成已停止的物理反馈。
- 产品需为 PA2 停低、PB2 初值、切换期间高阻和错误残留选择适合的电路与处置。共享 GPIO 和 TIMM0 时钟由外层管理，关停不切断其他通道的时钟。

下列检查覆盖[GPIO 生命周期与故障](../../chips/megahunt/mh1902t/tests/gpio.rs)、[PWM2 停机与通道冲突](../../chips/megahunt/mh1902t/tests/pwm2.rs)及双 UART 规划。组合测试在寄存器模型中保持通道 0 已启动，检查 PB2 在 PA2 启动、调占空比和关停过程中不变。ARM 命令只编译芯片库。

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --all-features
for features in gpio pwm gpio,pwm,uart1,uart2; do
  cargo build --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip \
    --no-default-features --features "$features" --target thumbv7m-none-eabi --release
done
```

**接入变更**　`Pad` 新增 PA2、PA3、PA6、PA13、PA15、PC5、PC9，启用 `gpio` 时还提供 PA9、PD6、PC10。`Route` 新增 `Pwm2Pa2`。下游穷举匹配需补分支。开启 `gpio` 后可规划 35 个两种封装共有的引脚，其中 PA9 只做资源预留。旧 `gpio_write` 增加一次锁存读回，调用者须处理 `Readback`。未接管的 `Pin` 调用 `stop` 返回 `InvalidConfig`。

**离线记录**　`48d2d359b3f7ef0455e1047107fbe41164e11674` 加本次改动，运行编号 `mh1902t-pins-offline-48d2d35-isoJXXKu`。主机默认 17 项、全特性 91 项。仓库外的合成消费者在启动前统一预留 JTAG、UART0、UART1、UART2（PC10、PC15）、PB2 和 PA2。使用 Rust 1.100.1、`thumbv7m-none-eabi`、Release、`opt-level=s`、LTO、FreeRTOS-Kernel V11.2.0 和 QEMU 11.1.4 MPS2-AN385。模拟 PCLK 为 18.432 MHz。先验证冷启动停低，再在双 UART 收发期间验证 1 kHz、25% 到 75% 更新、停机隔离和 PB2 保持输出。

| 运行时及特性 | 加载区 B | 静态 RAM B | ELF SHA-256 |
|---|---:|---:|---|
| 裸机双 UART | 10,008 | 232 | `bfaccc5db73412c1f14fc3beddec36b41c34e1484037e0f1435837b41d17e6fa` |
| 裸机双 UART 加 gpio、pwm | 15,820 | 232 | `20c6282eadd3a5eb071b6393da21ba497e896b32c2f8bfd6a92466191cc1117b` |
| FreeRTOS 双 UART | 13,080 | 2,616 | `69c9fba578dbc95a60a0d389c9fcf20eff86c1b7ec73470f02405c218ab6ca8f` |
| FreeRTOS 双 UART 加 gpio、pwm | 18,892 | 2,616 | `62ddcaf516554099ab36af1d20f2e1335f6b378d4ab63b25c2b8ca599f4b039b` |

各预留 MSP 2,048 B。FreeRTOS 静态 RAM 含两份 1,024 B 任务栈。加载增量 5,812 B 包含模拟器寄存器模型与断言。通道 0 与 PWM2 的共存由主机寄存器测试覆盖，IRQ9 心跳模拟回放另由参考工程执行。本组不测栈水位、真实电平、波形或 JTAG 重连能力。

### PC0 与 PC1 边沿计数

[芯片库](../../chips/megahunt/mh1902t/src/peripherals/edges.rs)可选特性 `edges` 仅引入 `gpio`，裸机和 FreeRTOS 共用，参考工程保持原有启动配置。两路各自统计成功确认的挂起位，无时间戳。原厂《MH1902T 芯片简介 V1.4》表 2-6、2-7 和 3.1.7 节、SDK 的 `mhscpu.h`、`mhscpu_gpio.c` 与 `mhscpu_exti.c` 是本次依据。引脚表未列出这两脚的定时器输入捕获功能。

| 通道 | QFN68 / QFN88 | ALT0 → ALT1 | GPIOC 触发字段 | 挂起位 |
|---|---|---|---|---|
| `Channel::Pc0` | 53 / 67 | TRST → PC0 | 1:0 | 0 |
| `Channel::Pc1` | 52 / 66 | TDI → PC1 | 3:2 | 1 |

1. 默认计划和已保留 `Route::Jtag` 的计划都会拒绝申请。只有确认调试恢复途径后才使用一个 `PinPlan::with_debug_pad_reuse()`，按需调用 `Counter::claim(&mut plan, channel)`。占用任一路都会破坏完整 JTAG。关停不释放计划中的预留，也不保证调试器重连。
2. 外层保持 GPIO 时钟开启，串行化整个端口的配置，在 IRQ15 屏蔽且无并发访问时调用 `start(io, edge, pull)`。须读回 ALT0 且本路触发关闭。可分别选 `Edge::Rising`、`Falling` 或 `Both`，只接受浮空或上拉。启动清除本路旧挂起位后再开触发。启动失败时返回首个错误，通过 `state()` 区分未接管、回滚成功与恢复失败。
3. 最终固件用 [`startup!("", exti2)`](../../runtimes/mh1902t-rt/README.md) 绑定 EXTI2 共用入口 `Exti2Irq`，自行设置优先级、协调同组其他来源，检查待处理状态后再开 IRQ15。中断内对每个已启用通道各调用一次 `on_irq(io)`，即使第一路未命中或报错也要检查另一路。IRQ15 是唯一写入者，任务只读取快照。出现错误立即屏蔽共享中断、将整组本段统计标记为不完整，退出后显式停机。不要在 ISR 中循环等待、调用内核或清整组。
4. 单路 `snapshot()` 和双路 `snapshot_pair(&a, &b)` 返回一致快照，遇到并发写入可返回 `None`，留待下个周期读取。一次读取期间每路中断发布次数须少于 2³¹。计数 `events` 按 32 位回绕，`wraps` 饱和，后续溢出、丢弃挂起位、运行中读回异常或恢复失败使 `gap` 保持为真。
5. 排除 IRQ15 后用 `stop(io)` 关闭本路触发、检查残留并恢复借用的调试引脚。核对其他来源和故障状态后才能重新开共享中断。`RestoreFailed` 表示无法确认恢复，保留所有权并隔离故障，不重试不确定写入。

**计数边界**　使用 `INTP_TYPE_STA[2]` 的触发和状态寄存器（`0x4001_d810`、`0x4001_d814`）。SDK 的整组清除和键盘示例提示写 1 清除。本实现只写命中位，按位清除行为仍需实机确认。单路多次跳变可能在确认前合并，即使 `gap` 为假也不能推定无漏计。清除后若原已挂起的邻位消失，会报告错误。确认后同位仍置位时无法区分新边沿与清除失败，本次不加计数并锁定故障。实际最高频率、抗抖、调试恢复及栈水位均未实测。

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --no-default-features --features edges
cargo build --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --features edges,uart1,uart2,pwm --release --target thumbv7m-none-eabi
```

**离线记录**　基于 `852187f45e6066fc03d222aaa9abf2f1ba9465ad` 加本批改动，运行编号 `mh1902t-edges-offline-852187f-L0fVlf9d`。[主机寄存器回放](../../chips/megahunt/mh1902t/tests/edges.rs)覆盖两路同时挂起、单路停止、邻位保护、错误写入及复用丢失。独立合成消费者使用 Rust 1.100.1、`thumbv7m-none-eabi`、Release、优化 s、LTO、单代码生成单元，FreeRTOS V11.2.0 使用 ARM_CM3。QEMU 的 NVIC 实际分派 6 次 IRQ15，GPIOC 使用模拟寄存器，PC0 与 PC1 分别计到 2 和 4。两种配置均核对 196 B 向量表，拒绝错槽和缺失入口。

| 运行时及特性 | 加载区 B | 静态 RAM B | ELF SHA-256 |
|---|---:|---:|---|
| 裸机双 UART | 10,008 | 232 | `15b9333e04b1343ebd050930ab85f5b4b890fd9efc6997faa22cf74f94fe551d` |
| 裸机双 UART 加 edges | 15,028 | 344 | `53c9144c47772d68ac11790a855499fab74a7f2478495333380d3564a0939f57` |
| FreeRTOS 双 UART | 13,080 | 2,616 | `2a423e6f9a9f973e1f0b70563f486c7ccc5b16800548f5272f38bf2de3c035d0` |
| FreeRTOS 双 UART 加 edges | 18,100 | 2,728 | `c40b914cfee4eb61345893ff9113de6263c0808aa3643b84fc53d475849a6175` |

两种运行时均增加 5,020 B 加载区和 112 B 静态 RAM，增量包含寄存器模型与测试断言。四种配置均预留 2,048 B MSP，FreeRTOS 静态 RAM 含 2,048 B 任务栈。

### PC4 与 PC5 外部 ADC

[芯片库](../../chips/megahunt/mh1902t/src/peripherals/adc/external.rs)可选特性 `external-adc` 只引入 `adc`，裸机与 FreeRTOS 共用 `mh1902t_chip::peripherals::adc::external`。参考固件的 `adc` 仍只测内部通道，默认启动不切换外部引脚。

依据原厂《MH1902T 芯片简介 V1.4》第 1.2 节、表 2-6、2-7 及 SDK 的 `mhscpu.h`、`mhscpu_adc.c`、`mhscpu_gpio.c` 和配套头文件。两路外部输入均为 0～1.2 V、10 位。SDK 的 ADC 示例同时切换多个脚后采样 CHARGE_VBAT。这里仅切换选定的单脚，按寄存器 ALT2 字段编码写入，完成等待有上限。

| 通道 | QFN68 / QFN88 | 接管前提 | 采样路由 |
|---|---|---|---|
| `Channel::Pc5` | 48 / 62 | 已为 ALT1 输入，保留完整 JTAG | ALT2 ADC_IN5 |
| `Channel::Pc4` | 49 / 63 | 已为 ALT0 TCK，默认拒绝 | ALT2 ADC_IN4 |

1. 由裸机主循环或单一 FreeRTOS 任务持有 `PinPlan`，串行管理 GPIOC 配置、ADC0、门控及所有采样入口（含 VBAT）。ISR 不调用采样接口，不改写这些资源。隔离期间禁止其他后端通过 VBAT 等入口使用 ADC0。GPIO 时钟保持开启，本脚 EXTI 关闭。ADC0 须已关钟或已停止且中断和 FIFO 均关闭。每次采样独占并复位 ADC0，不保留其他采样者的寄存器配置。
2. PC5 可用默认计划。不得抢占未知功能或输出。已确认空闲且归本方所有时，可先用 `peripherals::gpio_input(&mut io, Port::C, 5, false)` 准备输入。PC4 会占用 TCK，只有确认调试恢复途径后才能使用 `PinPlan::with_debug_pad_reuse()`，与 `Route::Jtag` 互斥。恢复 ALT0 不保证调试器重连。
3. `External::acquire(&mut plan, &mut io, channel)` 保存原方向和上拉，切到无上拉输入并核对路由。失败时 `AcquireError::Setup` 表示未接管或已回滚，`Isolated` 表示无法确认恢复。轮换通道须先成功释放前一路。
4. `sample(budget)` 按 125K 档轮询单次转换。`budget` 限制完成状态轮询次数，零次返回 `InvalidConfig` 且不访问总线。它不保证墙钟时限。按字节两次核对出厂值，取参考微调低 6 位，原始码减去小端有符号 16 位偏移，饱和至 0～1023。稳定但错误的 OTP 值无法靠重复读取检出。上层负责电压换算和采样周期。
5. 过期完成或溢出返回 `Transfer`，耗尽预算返回 `Timeout`，读回不符返回 `Readback`。保留首个错误，同时检查 `state()`。确认停机后才恢复本次打开的时钟门控。成功时可再次采样，`Fault` 须先 `release()` 再申请。释放核对路由、恢复复用、上拉及方向，成功才归还两项预留。`Isolated` 时禁止继续写入，交由系统隔离恢复。直接丢弃句柄会保留占用。

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --no-default-features --features external-adc --test external_adc
cargo build --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --features external-adc,edges,uart1,uart2,pwm --release --target thumbv7m-none-eabi
```

**离线记录**　基于 `26c6ccfa6225f43e80a47e4d1a4847b358dc9281` 加本批改动，运行编号 `mh1902t-adc-offline-26c6ccf-JN1udgOA`。[18 项主机测试](../../chips/megahunt/mh1902t/tests/external_adc.rs)覆盖调试互斥、邻脚保护、校准、超时、溢出、门控、停机、FIFO 与中断异常、回滚和再申请。独立合成消费者使用 Rust 1.100.1、`thumbv7m-none-eabi`、Release、优化 s、LTO、单代码生成单元，FreeRTOS V11.2.0 使用 ARM_CM3。QEMU 回放双 UART、PC0 与 PC1 边沿计数，在同一配置下轮换两路 ADC，验证偏移修正、超时和释放。ADC 与 GPIO 使用寄存器模型。

| 运行时及特性 | 加载区 B | 静态 RAM B | ELF SHA-256 |
|---|---:|---:|---|
| 裸机 双 UART 加 edges | 15,028 | 344 | `c7f23b5fd293f6fc2d677dd5b5f74655601e635d0106f46401ba0fb35c6ed6dd` |
| 裸机 双 UART 加 edges 和 external-adc | 19,376 | 344 | `f24a92db00c64cd67f7049cdd791859dfeabb5d641731d6eae10e10d3aa5ce7e` |
| FreeRTOS 双 UART 加 edges | 18,100 | 2,728 | `6be17bea8cf9a6aa59a4bec4df0c801b1bbd4bf0c4a18140b25a64d3d3c45c47` |
| FreeRTOS 双 UART 加 edges 和 external-adc | 22,444 | 2,728 | `1ca400ea250276bc9d20bbbc0373928a3c4668e7ab9baf50a5f638823fa2b978` |

两种配置均预留 2,048 B MSP，FreeRTOS 静态 RAM 含 2,048 B 任务栈。加入 ADC 的加载区增量分别为 4,348 B 和 4,344 B，包含模拟寄存器和测试断言，静态 RAM 不变。板上参考精度、源阻抗与稳定时间、转换耗时、停机效果、栈水位和调试恢复尚未实测。

### PB0 与 PB1 分步 I²C0

芯片包的可选特性 `i2c-step` 引入 `i2c`，默认关闭。裸机与 FreeRTOS 共用 [合作式接口](../../chips/megahunt/mh1902t/src/peripherals/i2c/step.rs)。旧的同步 `I2c` 和参考固件的一次性探测仍可用。需要分步执行的任务应直接使用新接口。

- 按 MH1902T V1.4 表 2-6、2-7 核对 PB0/SCL、PB1/SDA，均为 ALT0。板级负责外部上拉、电压域、复用交接与物理恢复。只支持单主机和普通 7 位地址，按 PCLK 配置标准模式，目标 100 kHz。SDK 的 `mhscpu_i2c.h` 与 `mhscpu.h` 对仲裁丢失位定义不一致。两种驱动都按芯片寄存器定义将 `0x1000` 判为仲裁丢失，单独的 `0x0800` 归入总线故障。
- 一个主循环或任务独占控制器及寄存器后端，串行管理所有目标。用 `Clocks::read` 取得稳定时钟，`Bus::claim(&mut plan, &mut io, clocks)` 原子预留 `Route::I2c0`，冲突时无寄存器访问。先用 `recover(now, ticks)` 分步初始化，启用 GPIO 和 I²C0 门控，核对 ALT0，在控制器禁用且无活动后只复位 I²C0。两脚、控制器及必要时钟静态保留至复位，不抢回丢失的复用。
- `start(address, tx, rx, now, ticks)` 支持写、读、写后重复起始再读。空切片表示省略该方向，至少一个方向非空，每段最多 255 字节。两个入口都返回借用总线的 `Transfer`。每次调度调用一次 `step(now)`，见到 `Pending` 就让出，禁止在 1 ms 任务中循环等结果。每步至多访问一次数据寄存器，无等待循环。读写分属不同调用时，先让 A 完成触发写并释放总线，再服务 B，到 A 的转换期限再发起独立读。不要跨设备等待或拆开需要重复起始的组合事务。
- 只有末条命令带 STOP。先观察 STOP，再确认无活动、TX 空及 RX 空，请求禁用，核对命令、禁用应答、空闲状态以及两路输入高电平后才允许下一笔。只有 `Done(Ok(()))` 才可消费读缓冲。终态仅报告一次，之后返回 `Retired`。没有 DMA 或回调。丢弃未结束的操作不会停机，会阻止下一笔。
- 时钟为单调回绕的 `u32`，相邻观测间隔小于半周期。`ticks` 从 1 到 2³¹−1，覆盖整个操作，恰好到期算超时。调用 `cancel()` 后继续推进，已有首错优先，其次是取消、超时、本次硬件结果。清理另给同样长的窗口，每个窗口最多推进 4,096 次，防止时钟停走时一直等待。每次失败都检查 `Failure.cause` 和 `cleanup`，丢弃部分数据，禁止自动重发。即使清理成功也要显式恢复，清理无法确认时继续隔离并保留供电与休眠限制。取消不能撤销已经提交的字节，禁用应答也无法证明故障时实际产生了 STOP。

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --no-default-features --features i2c-step --test i2c_step
cargo build --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --features i2c-step,uart1,uart2,edges,external-adc --release --target thumbv7m-none-eabi
```

**离线记录**　基于 `1c8697f8610a3f603b81c0a7050930bce7099c2b` 加本批改动，运行编号 `mh1902t-i2c-offline-1c8697f-FWR0eW6f`。[22 项主机测试](../../chips/megahunt/mh1902t/tests/i2c_step.rs)覆盖两地址错峰、最大长度、STOP 和末字节竞态、禁用延迟、丢失前缀、取消、时钟回绕与停走、门控和复用丢失、配置读回、卡线及恢复。独立合成消费者使用 Rust 1.100.1、`thumbv7m-none-eabi`、Release、优化 s、LTO、单代码生成单元，FreeRTOS V11.2.0 使用 ARM_CM3。QEMU MPS2-AN385 用 64 KiB 模型布局回放双 UART、IRQ15、外部 ADC 和 I²C0。模拟延迟 SDA 释放、取消及缺失 STOP，等待期间验证 UART1 收发，恢复后换目标读取。模型检查每步寄存器访问不超过 32 次。

| 运行时及特性 | 加载区 B | 静态 RAM B | ELF SHA-256 |
|---|---:|---:|---|
| 裸机 双 UART 加 edges 和 external-adc | 19,376 | 344 | `eb24c1e92b9caaab36e380886896f209ef6710d9797662b8cc90440ce436055c` |
| 裸机 再加 i2c-step | 24,740 | 344 | `7ce2ac0ec2a2dc3e1df75960e7268467a68304cd28331393d90ac68258af90ef` |
| FreeRTOS 双 UART 加 edges 和 external-adc | 22,444 | 2,728 | `937bec59f76afccbbf8f526f50dc6e246873e9db9f54f69f390e9d4ac548aa8e` |
| FreeRTOS 再加 i2c-step | 27,808 | 2,728 | `e986997712ad9b84ef2f7020acb3eb5d83f942ad74d622bf81450b3c01ea91d1` |

两种组合均预留 2,048 B MSP，FreeRTOS 静态 RAM 含 2,048 B 任务栈。增加的加载区分别为 5,364 B 和 5,364 B，包含寄存器模型和断言。静态 RAM 不变。寄存器访问次数无法推算实际执行时间。100 kHz 下传输一个字节含应答约需 90 μs。每毫秒只推进一次可能拉长事务，需按设备时限安排更频繁的服务。FIFO 耗尽后的 SCL 行为、取消波形、线路释放、电气时序、任务耗时及栈水位均待实机验证。

## 离线复现

[独立接入与迁移前对照](../../../examples/external-mh1902t/README.md)记录了 UART 全关、单开和双开时的依赖树、Release 加载区、静态 RAM、任务栈和模拟故障出口。该对照沿用本工程的构建与回放入口，工作区外的正例只使用公开芯片库。

从 MoteFrame 根目录运行。先备好仓库 Rust 工具链、`thumbv7m-none-eabi` 标准库、支持 ARM 的 Clang、Python 3、QEMU 的 `qemu-system-arm` 和干净的 FreeRTOS-Kernel V11.2.0 Git 检出（`0adc196d4bd52a2d91102b525b0aafc1e14a2386`）。可复用已有的内核检出。脚本不下载 SDK、不连接硬件。

```sh
set -eu
fw=devices/firmware/mh1902t-bringup
export FREERTOS_KERNEL_DIR="${FREERTOS_KERNEL_DIR:-$PWD/devices/target/fr8029d-freertos/kernel}"
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --all-features
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --features uart1 --test uart1
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --features uart2 --test uart2
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --features uart1,uart2 --test uart2
python3 -B "$fw/check.py"
python3 -B "$fw/check_faults.py" -v
```

单独链接裸机参考镜像时可省略内核，只需运行以下命令。单开 UART1 用 `--features sdk-reference,uart1`，单开 UART2 用 `--features sdk-reference,uart2`，双路用 `--features sdk-reference,uart1,uart2`，单开 I²C 用 `--features sdk-reference,i2c`。五项全开并使用 FreeRTOS 时用 `--features sdk-reference,i2c,spi,pwm,watchdog,adc,freertos`。其他配置切换到 FreeRTOS 加 `,freertos`，保留两份 ELF 时分别指定不同的 `CARGO_TARGET_DIR`。

```sh
cargo build --frozen --manifest-path devices/firmware/mh1902t-bringup/Cargo.toml \
  --release --target thumbv7m-none-eabi --features sdk-reference
```

[芯片回归](../../chips/megahunt/mh1902t/tests/resources.rs)共 12 项。另有 5 项[外设回归](../../chips/megahunt/mh1902t/tests/peripherals.rs)，覆盖时钟、引脚保留、输入与锁存电平相反、UART 失败阶段和定时器清中断。引脚用例核对 18 条统一 ALT 路线的信号顺序、ALT 和两种封装脚号，遍历 324 种有序申请组合。冲突时核对第一个冲突资源、原有占用和未申请成功的引脚。PWM2、PWM4、PWM5 分别从 PA 和 PB 两侧先占用通道，连续两次申请另一条路线都应报同一通道冲突。随后应能将备选引脚单独申请为 GPIO。

[回归入口](check.py)在裸机、FreeRTOS 各验证 1 个通用模型、17 个参考链接和对应的 17 个模拟回放。检查两版均拒绝未选配置的构建，并拒绝配置冲突，逐配置核对运行依赖，执行 Clippy 并核对 ELF 向量、静态 RAM 和栈。MSP 必须在 RAM 顶部、按 8 B 对齐且至少预留 2,048 B。FreeRTOS 的两个静态任务栈各至少 1,024 B，地址按 8 B 对齐且互不重叠。

通用模型的两版均从复位向量执行，复制初始数据，清除预写非零值的 BSS。模拟时钟 25 MHz，SysTick 使用内核时钟，重装值 24,999。连续 3 次心跳每次相隔 100–101 tick，另由 MPS2 的 APB Timer 0 核对每次间隔为 98–102 ms 模拟时间。QEMU 开启 `-icount`，不使用主机墙钟判断。临时 ELF 的 `INITIALIZED` 改错 1 bit 后，仅退出码 1 且只输出 `FAIL INIT_DATA_ERROR` 才算正确拒绝。

[主机构建包](../../runtimes/freertos/README.md)仅随 `freertos` 启用并按选中的最终二进制目标链接。`OUT_DIR/moteframe-freertos/inputs.txt` 保存实际编译输入记录。
FreeRTOS 各配置每次构建都检查固定提交、暂存区、工作区、额外文件和参与编译的内核源文件及头文件原始字节。即使复用已有目标目录且源码时间戳不变，也会重新检查并编译 4 个 C 文件。裸机模型仍沿用 Cargo 缓存。请使用独立干净的内核检出，避免在其中保存构建产物。

Clang 优先搜索固定内核的 `include` 和 `portable/GCC/ARM_CM3`。为防止带引号的包含语句先选中本地文件，构建前还会检查固件 `freertos/`、共享桥 `devices/runtimes/freertos/` 和 `freertos/freestanding/`。这些目录只要出现与内核或端口同名的头文件，即使内容相同也会被拒绝。

[故障注入](check_faults.py)只改临时副本，共 40 组。GPIOC 入口单列 1 组，检查缺失处理器和两种运行时的全部 33 个外部中断槽。串口中断层 2 组，检查唯一所有者的构造约束、重复启动和恢复状态、向量错接、终止异常抢占及优先级写入未生效。静态任务契约新增 1 组，拒绝 16 位 tick、删除任务、越界优先级及过小的任务栈。内核构建新增 7 组，覆盖裸机绕过、环境隔离、重复构建、错误端口、路径重定向、错误版本和桥接头遮蔽。启动包新增 3 组，覆盖内核向量与重复调度异常入口、向量长度与 MSP 对齐、切换 VTOR 前的串口归属清理。仅改公共段脚本也必须触发最终链接，恢复后完整 ELF 需逐字节一致。其余用例中 UART2 单开和双路共存占 4 组，UART1 占 5 组，覆盖开关、向量、模拟布局、中断故障及只收观察模式。两版均拦截 16 B MSP、参考计时器停摆、HardFault 和跳过 BSS 清零。裸机拦截 SysTick 周期翻倍。FreeRTOS 拦截错误时钟配置、任务延时翻倍、心跳任务栈减半和内核检出异常。内核组包括源码修改、额外头文件、暂存区异常及被索引标志隐藏的头文件修改。另有两组分别验证保留文件大小和时间戳的修改，以及在上述 3 个目录分别放入 `task.h` 和 `portmacro.h` 的 6 种冲突。恢复干净输入后均能重新构建。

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
2. 补验裸机 UART2 的 PC10 接收和 PC15 发送，以及两种运行方式下 UART1 与 UART2 的并发负载和恢复隔离。补验裸机 UART1 收发、只收模式下 PD5 的电气隔离、双向回环、满负载、错误注入与恢复后首包。在授权的板卡上补测时钟计数、UART 电平与波形、启动标志、接收和错误处理、GPIO 输入与输出、TIMM0 中断周期、FreeRTOS 上下文切换和运行栈水位。MPS2-AN385 的 Cortex-M3 近似模型无法验证 SC300 实板行为、物理时序或功耗。
3. 验证 I²C 应答与总线释放、SPI 片选和时序、PWM 频率与占空比、看门狗停喂后的复位原因、ADC 读数与参考仪表。SPI1～3、其他 PWM 输出、外部 ADC 和存储仍按产品需要另接。厂商 SDK、产品原理图、私钥和设备转储保留在公开仓库之外。
