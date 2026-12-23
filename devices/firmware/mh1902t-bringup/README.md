# MH1902T 无蓝牙移植

目标为《MH1902T 芯片简介 V1.4》§1.2 的 SC300 / ARMv7-M，使用 `thumbv7m-none-eabi`。裸机和 FreeRTOS 共享[芯片驱动](../../chips/megahunt/mh1902t/src/peripherals.rs)及[参考启动流程](src/reference.rs)。运行依赖只有本固件和 MH1902T 芯片包，无 BLE。**当前仅离线验证，三种 ELF 都不能直接用于成品烧录。**

| 必选配置（三选一） | 产物 | 验证范围 |
|---|---|---|
| `offline-model` | `mh1902t-model` | [通用模型](model.x)，零地址启动，64 KiB 镜像、64 KiB RAM、16 个内核向量，QEMU 验证内核调度 |
| `sdk-reference` | `mh1902t-reference` | [参考布局](reference.x)，访问 MH1902T 真实寄存器地址，只交叉编译、链接和检查 ELF |
| `sdk-replay` | `mh1902t-replay` | 同一参考布局和入口，[模拟外设](src/replay.rs)配合 MPS2 Timer1 驱动 IRQ9，QEMU 验证中断和异常 |

## M1～M3 实现与限制

- M1 启动与时钟。参考 SDK 的 `ModuleDemo/Flash` 链接示例、`startup_mhscpu.s`、`mhscpu.h` 和 `mhscpu_sysctrl.c`。假定引导程序以特权线程模式移交，镜像起点 `0x01001000`，映射区起始 4 KiB 留空，镜像预算 32 KiB，RAM 从 `0x20000000` 起取 64 KiB。[复位入口](src/reference.s)设置 MSP、VTOR，清理遗留中断及睡眠状态，复制数据并清零 BSS。16 个内核向量后保留 33 个外部槽至 DAC，未使用槽进入异常处理。沿用移交时的 PLL，复读 HCLK、PCLK 毫秒计数，拒绝不稳定、越界和波特率误差超过 3% 的配置。只打开所需 APB 门控，复位 UART0 和整个 TIMM0，启动必须独占该定时器模块。
- M2 外设。对照 `mhscpu_gpio.c`、`mhscpu_uart.c`、`mhscpu_timer.c` 与 `ModuleDemo/SysTick`。GPIO 支持输入、上拉、推挽、原子置位和复位。IODR 高 16 位为实际输入，低 16 位为输出锁存。参考入口只复用 PA0、PA1 为 UART0 RX、TX，115200 8N1，不驱动未知板级负载。每次心跳尝试接收一个字节并计数，发送一个点号，发送前后分别限时检查 TEMT。写后超时禁止自动重发。当前接收仅供低频验证。TIMM0 通道 0 按 PCLK 设置 100 ms 周期，IRQ9 优先级 12，清 EOI 后必须确认挂起位解除，中断内不调用内核。
- M3 调度。裸机使用 1 kHz SysTick 和 WFI。FreeRTOS 使用同一 HCLK 计数计算节拍，采用 V11.2.0 GCC/ARM_CM3 和[静态任务桥](../../runtimes/freertos/moteframe_freertos.h)，接管 SVC、PendSV、SysTick，禁用动态分配。心跳任务延时 100 tick，空闲任务执行 WFI。若任务连续 6 次定时器中断未推进则终止。两个计时源同时停摆仍需独立看门狗兜底。

参考入口在失败时写入 `DIAGNOSTIC` 并停止，回放以半主机输出相同编号。真实寄存器入口不使用半主机。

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
python3 -B "$fw/check.py"
python3 -B "$fw/check_faults.py" -v
```

单独链接裸机参考镜像时可省略内核，只需运行以下命令。FreeRTOS 加 `,freertos`，保留两份 ELF 时分别指定不同的 `CARGO_TARGET_DIR`。

```sh
cargo build --frozen --manifest-path devices/firmware/mh1902t-bringup/Cargo.toml \
  --release --target thumbv7m-none-eabi --features sdk-reference
```

[芯片回归](../../chips/megahunt/mh1902t/tests/resources.rs)共 8 项。另有 5 项[外设回归](../../chips/megahunt/mh1902t/tests/peripherals.rs)，覆盖时钟、引脚保留、输入与锁存电平相反、UART 失败阶段和定时器清中断。引脚用例核对 17 条路线的信号顺序、ALT 和两种封装脚号，遍历 289 种有序申请组合。冲突时核对第一个冲突资源、原有占用和未申请成功的引脚。PWM4、PWM5 分别从 PA 和 PB 两侧先占用通道，连续两次申请另一条路线都应报同一通道冲突。随后应能将备选引脚单独申请为 GPIO。

[回归入口](check.py)检查两版均拒绝未选配置的构建，并拒绝配置冲突，运行依赖限于两个 Rust 包，执行 Clippy 并核对 ELF 向量、静态 RAM 和栈。MSP 必须在 RAM 顶部、按 8 B 对齐且至少预留 2,048 B。FreeRTOS 的两个静态任务栈各至少 1,024 B，地址按 8 B 对齐且互不重叠。

通用模型的两版均从复位向量执行，复制初始数据，清除预写非零值的 BSS。模拟时钟 25 MHz，SysTick 使用内核时钟，重装值 24,999。连续 3 次心跳每次相隔 100–101 tick，另由 MPS2 的 APB Timer 0 核对每次间隔为 98–102 ms 模拟时间。QEMU 开启 `-icount`，不使用主机墙钟判断。临时 ELF 的 `INITIALIZED` 改错 1 bit 后，仅退出码 1 且只输出 `FAIL INIT_DATA_ERROR` 才算正确拒绝。

FreeRTOS 各配置每次构建都检查固定提交、暂存区、工作区、额外文件和参与编译的内核源文件及头文件原始字节。即使复用已有目标目录且源码时间戳不变，也会重新检查并编译 4 个 C 文件。裸机模型仍沿用 Cargo 缓存。请使用独立干净的内核检出，避免在其中保存构建产物。

Clang 优先搜索固定内核的 `include` 和 `portable/GCC/ARM_CM3`。为防止带引号的包含语句先选中本地文件，构建前还会检查固件 `freertos/`、共享桥 `devices/runtimes/freertos/` 和 `freertos/freestanding/`。这些目录只要出现与内核或端口同名的头文件，即使内容相同也会被拒绝。

[故障注入](check_faults.py)只改临时副本，本轮 16 组均通过。两版均拦截 16 B MSP、参考计时器停摆、HardFault 和跳过 BSS 清零。裸机拦截 SysTick 周期翻倍。FreeRTOS 拦截错误时钟配置、任务延时翻倍、心跳任务栈减半和内核检出异常。内核组包括源码修改、额外头文件、暂存区异常及被索引标志隐藏的头文件修改。另有两组分别验证保留文件大小和时间戳的修改，以及在上述 3 个目录分别放入 `task.h` 和 `portmacro.h` 的 6 种冲突。恢复干净输入后均能重新构建。

在原有 11 组基础上再加 5 组。两版拦截参考入口侵占启动保留区、遗漏 BSS 清零和 IRQ9 指错，并在各自的回放程序中注入下表 10 种故障。FreeRTOS 另测将参考内核时钟错设为 50 MHz，预期诊断 17。每次核对指定故障码和退出状态，超时或其他异常都不能算通过。

| 回放故障 | 预期诊断 |
|---|---|
| 核心时钟为零、UART 分频误差过大、引脚复用未生效 | 12、13、14 |
| 发送前忙、写后未确认、接收线错 | 19、23、18 |
| IRQ9 完全缺失、仅漏第三次、EOI 未清、SysTick 停摆 | 20、20、7、22 |

`sdk-replay` 用零地址两字引导向量转入参考程序，模拟 HCLK 25 MHz、PCLK 24 MHz。三次心跳必须有三次有效中断应答，启动清 EOI 不计入。真实入口允许窗口边界有一次相位差，三次心跳检查 2～4 次中断，仅作粗检。两种参考配置禁止同时启用，检查脚本按独立可执行文件名及回放标志核对身份。

## 本轮离线结果

基于 `ed7d33b` 加本轮 MH1902T 工作区改动，Rust 1.100.1、Apple Clang 21、QEMU 9.2.4、`thumbv7m-none-eabi` release。加载量为已分配且有文件内容的区段合计，含初始数据。静态 RAM 含对齐及任务栈，另留 MSP。栈列均为预留，尚无实测水位。

| 配置 | 运行方式 | 加载量 | 静态 RAM | 其中任务栈 | 另留 MSP |
|---|---|---:|---:|---:|---:|
| `offline-model` | 裸机 | 880 B | 16 B | 0 B | 2,048 B |
| `sdk-reference` | 裸机 | 1,508 B | 32 B | 0 B | 2,048 B |
| `sdk-replay` | 裸机 | 2,152 B | 64 B | 0 B | 2,048 B |
| `offline-model` | FreeRTOS | 3,876 B | 2,368 B | 2,048 B | 2,048 B |
| `sdk-reference` | FreeRTOS | 4,476 B | 2,384 B | 2,048 B | 2,048 B |
| `sdk-replay` | FreeRTOS | 5,100 B | 2,416 B | 2,048 B | 2,048 B |

完整 ELF 的 SHA-256（含符号）如下。

| 特性 | SHA-256 |
|---|---|
| `offline-model` | `29ceeddd4c853ffee26a67ae522b3339228f43464f2a545a9dfc6cf96bc23d4c` |
| `sdk-reference` | `fb6aaa900dea77e10518ea67ccc05415691f3647b31673ef9eed7e5f34b33bd4` |
| `sdk-replay` | `632708c45cc6c17ceb66755c4b8e9d9f0a395a0e1ef8dc53395a9ae2893506e3` |
| `offline-model,freertos` | `8330c62ac10d0ac009edd66a469b01a203ef1875c2708a3a99261c144e899923` |
| `sdk-reference,freertos` | `8cfe4f8e484b22156c001c60e967e693d62d3a59e55193b90096db1abc29eef9` |
| `sdk-replay,freertos` | `05fa6b824e84a640432b00966f7709e34994c5a4c66b419a0404ea011f5375a4` |

仓内构建输入清单的 SHA-256 为 `42dac32c6549c5ca496cb56d390b09b5677c7f558f790774ddb9f08cfc668ac1`。从仓库根目录按以下顺序复核，外部内核单独按上述提交核对。

```sh
fw=devices/firmware/mh1902t-bringup
chip=devices/chips/megahunt/mh1902t
shasum -a 256 devices/Cargo.toml devices/runtimes/freertos/moteframe_freertos.h \
  "$chip/Cargo.toml" "$chip/src/lib.rs" "$chip/src/peripherals.rs" "$fw/Cargo.toml" "$fw/Cargo.lock" \
  "$fw/build.rs" "$fw/model.x" "$fw/reference.x" "$fw/src/lib.rs" "$fw/src/main.rs" "$fw/src/reset.s" \
  "$fw/src/reference.rs" "$fw/src/reference.s" "$fw/src/replay_main.rs" "$fw/src/replay.rs" \
  "$fw/freertos/FreeRTOSConfig.h" "$fw/freertos/heartbeat.c" \
  "$fw/freertos/freestanding/stdlib.h" "$fw/freertos/freestanding/string.h" | shasum -a 256
```

## 接板前仍需确认

1. 核实成品封装、板图、PA0/PA1 与串口下载复用、DTR/RTS 是否连接复位、IO 电压和可安全驱动的测试点。确认引导移交状态、实际 SRAM 档位与保留区、QSPI 映射、启动头、签名封装和原厂恢复路径。
2. 在授权的开发板上分别核对时钟计数、UART 波形和收发、GPIO 输入与输出、TIMM0 中断周期、FreeRTOS 上下文切换和运行栈水位。MPS2-AN385 的 Cortex-M3 近似模型无法验证 SC300 实板行为、物理时序或功耗。
3. 按产品需要再接 I²C、SPI、PWM、看门狗和存储。引脚规划不代表外设已实现。厂商 SDK、产品原理图、私钥和设备转储保留在公开仓库之外。
