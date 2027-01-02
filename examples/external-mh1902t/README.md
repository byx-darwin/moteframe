# MH1902T 独立消费者与迁移基线

这个合成样例有自己的 Cargo 工作区和锁文件。关闭默认功能后，只依赖公开的 `mh1902t-chip`，
按需选择 UART1、UART2。在主机上检查引脚占用和未启动时的读取错误，在 Cortex-M3 上生成
`no_std` 库。开启 `startup` 时，引入[启动包](../../devices/runtimes/mh1902t-rt/README.md)，
由[最终固件](src/standalone.rs)提供处理器，按[独立内存策略](build.rs)链接裸机 ELF。
该镜像仅用于离线验证，应用不驱动硬件，没有产品协议或内核编译脚本。

## 快速验证

在仓库根目录执行。先准备 Rust 1.100.1、Clippy、rustfmt、两个 ARM 目标和锁定的 Cargo 缓存。

```sh
cargo test --manifest-path examples/external-mh1902t/Cargo.toml --frozen --lib --no-default-features --features uart1,uart2
cargo build --manifest-path examples/external-mh1902t/Cargo.toml --frozen --lib --target thumbv7m-none-eabi --release --no-default-features --features uart1,uart2
cargo build --manifest-path examples/external-mh1902t/Cargo.toml --frozen --target thumbv7m-none-eabi --release --features startup,uart1,uart2 --bin external-mh1902t-startup
python3 -B -m unittest scripts.tests.test_migration
```

完整检查还需 Python 3.11 以上、pyelftools 0.32、Clang、QEMU 的 `mps2-an385`
和干净的本地 FreeRTOS-Kernel V11.2.0。用 `FREERTOS_KERNEL_DIR` 指定已准备的内核。
本仓库常用的本地目录是 `devices/target/fr8029d-freertos/kernel`。
构建不下载依赖，不操作设备。

```sh
make external-product PYTHON=python3
make migration-baseline PYTHON=python3
python3 -B scripts/assurance.py device mh1902t
```

- `external-product` 在仓库外重新建立独立工作区，只为芯片和启动包重定位受控路径。使用自己的
  `Cargo.lock`，清除消费者的内核环境变量。逐一检查全关、UART1、UART2、双 UART 的实际
  依赖图、主机 Debug 和 Release 测试、ARM Release 库及可选裸机 ELF。另验错误目标拒绝。
  原有服务和 FR8029DP 外部链接检查继续执行。
- `migration-baseline` 复验独立样例、10 项预期拒绝、18 组 MH1902T 和 9 组 FR 固件。
  对照[阶段 0 清单](../../scripts/probes/migration-baseline.json)、[阶段 1 差异](../../scripts/probes/migration-runtime.json)、
  [阶段 2 差异](../../scripts/probes/migration-build.json)、[阶段 3 差异](../../scripts/probes/migration-tasks.json)、
  [阶段 4 差异](../../scripts/probes/migration-uart.json)、[GPIO 对照](../../scripts/probes/migration-pins.json)及[可选 EXTI2 启动模板差异](../../scripts/probes/migration-exti.json)，逐项匹配才通过。
- MH1902T 专项保留原有的可选外设、诊断模式、双串口故障隔离、逆序关停和篡改镜像拒绝检查。
  迁移基线只保存代表性回放。完整验证还应保留 `make check`、`make supply-chain`、
  `make peripheral-summary` 与 `make firmware-budget`。

## 已验证的独立接入边界

开启 `startup` 后，目标和构建依赖必须指向同一个无依赖运行时包。样例的镜像从
`0x01002000` 起，使用 16 KiB 镜像窗口和 32 KiB RAM，预留 2048 B MSP。
检查 ELF 的目标架构、入口、初始栈、初始化数据和 49 个向量，未启用 IRQ 进入兜底处理器。
使用 `--nmagic` 让镜像从向量表开始。按实际 `PT_LOAD` 验证装载和运行范围、节覆盖、
`__data_load` 与复制、清零边界。每份 ELF 分别注入向量载荷截短、运行地址错位、
初始化数据源越界、窗口内错址和 BSS 侵入 MSP，要求按各自原因拒绝。
此裸机样例的串口入口只区分路由。收发逻辑由参考回放和[独立串口探针](../../scripts/uart_probe.py)验证。
[源码边界检查](../../scripts/check_boundary.py)仅允许已核对的裸机样例、独立任务探针、串口探针和布局探针在仓库的非设备目录中实例化启动汇编。
修改入口后须单独复核文件、目标 ABI、汇编和向量路由，再更新边界摘要和资源清单。
当前用受控路径重定位。独立样例的普通依赖声明须包括 `mh1902t-rt`，仅构建依赖不计。
另有独立探针验证内核构建包和调度器链接。[独立任务探针](../../scripts/runtime_probe.py)验证完整的 FreeRTOS 模型启动和中断通知。
阶段 3 和阶段 4 使用本地路径，固定 Git 版本和产品验收须另行复验。
负例只在临时目录构造，任何意外成功、丢失编译器或诊断不匹配都会导致检查失败。

| 探针 | 当前可观察结果 |
| --- | --- |
| 缺少模式、互斥模式并开、模拟模型启用 UART、错误目标、未指定内核 | 现有构建脚本分别拒绝并给出对应原因 |
| 独立应用把参考工程作为普通依赖 | 最终链接分别找不到 `Reset`、`Uart1Irq`、`Uart2Irq`、`start_scheduler`。每次只要求一个真实定义，链接器警告视为错误，不运行该程序 |
| C 桥接头 | 在隔离工作区完成调度器最终链接，再加入同名本地桥接头，必须因遮蔽被拒绝 |

启动与中断入口由当前固件的二进制目标提供。FreeRTOS 的 Rust 外部声明可见，但该目标的链接参数
不会自动为外部应用提供内核对象。上述负例约束直接引用参考工程的行为。以下正例改用公开包组合独立固件。

## 阶段 1 复核

阶段 0 清单按原始字节固定。阶段 1 只登记本次启动相关的 18 个新增或变更输入、
采集信息、18 份 MH1902T ELF 的新摘要及以下三份变化的加载区摘要。
脚本从原依赖树推导唯一新增的普通依赖与构建依赖。同一目录下，18 组的入口、向量、
各段地址与长度、静态占用、MSP、任务栈、TCB 和回放结果均与下表一致。
9 组 FR 的依赖树、完整 ELF、加载区和其他记录全部保持原值。

| 模式 | 运行方式 | UART | 加载字节变化位置 |
| --- | --- | --- | --- |
| 参考 | 裸机 | UART2 | `.text` |
| 回放 | 裸机 | UART1 | `.sim` |
| 回放 | FreeRTOS | UART1 和 UART2 | `.sim` |

同一临时路径的隔离对照中，先用旧启动源码加上新的 Cargo 依赖，再替换为启动模板，
两轮 18 组加载区摘要逐一相同。改变检出路径会改变受影响的配置集合，不能把某个目录的
摘要直接用于另一个目录。资源大小一致也不代表所有二进制字节相同。

## 阶段 2 复核

保留阶段 0 和阶段 1 清单的原始摘要。新增差异仅登记构建输入、采集信息及 9 份 MH1902T
FreeRTOS ELF 的整文件摘要。相对阶段 1，这 9 份文件只有字符串表 `.strtab` 内容变化，
普通依赖未变，构建依赖增加 [moteframe-firmware-build](../../devices/runtimes/freertos/README.md)。
全部 27 份加载区逐字节不变，9 份 MH1902T 裸机与 9 份 FR 的完整 ELF 均未变。
上一阶段相对阶段 0 的三处加载区变化仍按原差异核对。

独立链接探针只复制构建包所需文件和公开 C 配置、任务夹具，自己提供构建入口与链接桩，
不依赖参考工程目录或工作区外的桥接头。以 `start_scheduler` 为入口，校验静态任务创建、
调度器及端口符号，随后验证同名桥接头遮蔽拒绝。该 ELF 只做链接检查，不启动、不烧录。

## 阶段 3 复核

相对 `6742870c8632add72f09e7321ff5c6490d4c1793`，9 个 MH1902T FreeRTOS 配置各新增一条
[设备运行时](../../devices/runtimes/freertos-runtime/README.md)普通依赖。参考固件共享 tick、
延时及 C 配置约束，保留原心跳创建、调度入口和 UART 中断。9 份裸机及 9 份 FR 的完整 ELF 不变。
所有 27 组的资源、入口、段布局和回放记录均未变化。FreeRTOS 的 9 份完整 ELF 摘要变化，
其中参考版 UART1、回放版双串口的加载区摘要也变化。阶段 3 单独登记这两组，禁止扩大到别的配置。

在同一临时检出位置依次构建旧源码、只加入新依赖和接入运行时的版本，后两轮的 9 个完整 ELF
逐字节一致。检出路径会影响哪些配置的加载区发生变化，不能用这组隔离对照替换固定目录的严格摘要。

另运行 `python3 -B -m scripts.runtime_probe`。独立任务探针在工作区外组合启动模板、
内核构建包和设备运行时，使用自有 C 策略、配置和链接布局。检查 Release ELF 的 49 个向量、
调度器符号、静态存储和 4 个加载段。模型加载量 4928 B，静态 RAM 2400 B，包含两块各 1024 B 的栈
和两块各 76 B 的 TCB，另预留 2048 B MSP。QEMU 验证任务参数地址、启动数据损坏拒绝、重复创建拒绝、
32 位 tick 跨零延时、IRQ6 编码优先级 `0x40` 被拒绝后等待超时及 `0x80` 成功唤醒并一次取走两次通知。
仅验证模型，未测设备栈水位或物理 UART。

## 阶段 4 复核

[UART 中断层](../../devices/runtimes/mh1902t-uart-irq/README.md)把静态队列所有权、临界区、
中断控制和收发错误处理放在同一接口。应用仍负责两个向量入口、寄存器后端、引脚预留、
启动顺序、静默间隔、重试次数和终止策略。[参考工程](../../devices/firmware/mh1902t-bringup/src/serial.rs)
与[仓外消费者](../../scripts/probes/uart-irq/main.rs)分别使用这组接口。只打开某一路时，仅启用该路驱动和 IRQ。

执行 `python3 -B -m scripts.uart_probe`。消费者拥有独立清单和锁文件，直接链接公开包。
裸机不需要内核。FreeRTOS 使用静态任务探针的合成 C 策略和受控 ARM_CM3 内核。
测试在 QEMU MPS2-AN385 上用模拟寄存器触发 NVIC，检查入口、优先级、PRIMASK 和 BASEPRI、
前台入队、发送完成、接收字节、队满拒绝计数和线路故障。双口时，UART1 的线路错误不丢弃 UART2 已排队的发送，
UART2 仍能接收。对两种运行方式分别交换两路向量，ELF 检查和实际模型执行均须拒绝。
另对两个双口 ELF 篡改 ARM 属性节名称、标志或构造重名节，按预期原因拒绝。

以下为本阶段 **加载区合计 / 静态 RAM**，单位为字节。仓外消费者每路使用 8 B 接收和 8 B 发送队列，
独立模型的资源不能直接用于产品预算。

| 目标 | UART1 | UART2 | 双 UART |
| --- | ---: | ---: | ---: |
| 仓外裸机模型 | 5388 / 120 | 5396 / 120 | 10008 / 232 |
| 仓外 FreeRTOS 模型 | 8460 / 2504 | 8468 / 2504 | 13080 / 2616 |
| 裸机参考 | 5488 / 240 | 5584 / 240 | 8804 / 448 |
| FreeRTOS 参考 | 8388 / 2600 | 8488 / 2600 | 11688 / 2800 |
| 裸机回放 | 11436 / 360 | 11492 / 384 | 19148 / 664 |
| FreeRTOS 回放 | 14336 / 2712 | 14360 / 2736 | 22040 / 3016 |

相对阶段 3，12 组已启用 UART 的参考和回放镜像引入中断包及其芯片依赖，静态 RAM 和栈预留不变。
参考镜像的 `.text` 增加 340～704 B，回放的 `.sim` 增加 340～776 B。增量锁定每组实际段布局、
整文件和加载区摘要。6 组未启用 UART 的 MH1902T 与 9 组 FR 完整记录沿用上一阶段。
阶段 0～3 的清单均保留原始字节。

边沿计数开发前，在原检出位置复测第一批 GPIO 与 PWM2 版本 `852187f45e6066fc03d222aaa9abf2f1ba9465ad`。
与阶段 4 比较，12 组启用 UART 的 MH1902T 固件加载区已增加 72～168 B。GPIO 对照单列这些镜像的实际布局和摘要，
保留原资源上限、依赖图、静态 RAM 和故障出口。其他 15 组镜像与阶段 4 一致。

新增可选 GPIOC 中断入口后，以该对照为起点，只更新 [启动模板](../../devices/runtimes/mh1902t-rt/src/lib.rs) 输入和采集标识。
既有 27 组镜像均未选择 `exti2`，预期镜像、资源、依赖和故障出口保持不变。
启用后的双路验证单列在[边沿计数](../../devices/firmware/mh1902t-bringup/README.md#pc0-与-pc1-边沿计数)。

## 可配置的 ELF 布局与非默认地址回放

[布局检查器](../../scripts/mh1902t_layout.py)读取调用者提供的 TOML 和未剥离的最终 ELF。
它支持 `mh1902t-rt` 的单个连续 XIP 应用窗口和一个 SRAM 区。所有地址范围为左闭右开，大小用字节。
`flash`、`ram` 和 `reserved` 是外部约束，不能根据链接结果倒推。检查器接受的地址包络是
`[0x01000000, 0x02000000)` 和 `[0x20000000, 0x20020000)`，不代表芯片实装容量。
首 4 KiB 一律保留。整个应用预算都必须位于声明的 Flash 中，且与每个保留区互斥。
下面是独立的合成配置，原参考工程仍从 `0x01001000` 链接，窗口保持 32 KiB。

```toml
flash = [0x01000000, 0x01080000]
reserved = [[0x01000000, 0x01001000], [0x01001000, 0x01008000], [0x01028000, 0x01080000]]
image_start = 0x01008000
image_bytes = 131072
ram = [0x20000000, 0x20010000]
msp_bytes = 2048
min_free_ram = 4096
runtime = "freertos"
irqs = ["uart1", "uart2", "exti2"]

[tasks]
worker = [1024, 76]
idle = [1024, 76]
```

`image_start` 也是 256 B 对齐的向量表地址。按实际处理器选择 `uart1`、`timer0`、`exti2`、`uart2`
（IRQ6、9、15、29），不用时传空数组。其余外部槽必须指向 `Unexpected`。裸机用 `runtime = "bare"`
并省略任务表。默认要求处理器地址互异。32 KiB 参考裸机的 SVC 和 PendSV 与 `Unexpected`
同为 `fail(2)`，链接器会合并这三者。仅该类裸机策略可声明 `bare_traps = true`，要求三者恰好同址。
FreeRTOS 逐项声明静态任务的栈和 TCB 字节数，以 `<任务名>_stack` 和
`<任务名>_tcb` 在 BSS 中核对，作为静态 RAM 的子区间只计一次。MSP 从 SRAM 顶部向下预留。
`min_free_ram` 是可选的剩余 RAM 下限，默认 0。检查器要求标准的 `.vectors`、`.text`、`.data` 和
`.bss` 布局，检查 ARM ABI、入口、49 个向量、加载地址、运行地址、复制和清零范围、栈及预算。
使用自定义节、其他任务命名或额外中断时，先扩展对应的初始化与验收契约。

```sh
# 单独检查已有的目标文件，不需要内核或 QEMU
python3 -B -m scripts.mh1902t_layout layout.toml app.elf

# 在仓库外生成独立消费者，构建两种运行时和两种映射
make mh1902t-layout PYTHON=python3
out=$(mktemp -d)
python3 -B -m scripts.layout_probe --image-start 0x01008000 --out "$out/evidence"
python3 -B -m scripts.mh1902t_layout "$out/evidence/freertos.toml" "$out/evidence/target-freertos.elf"
```

[仓外探针](../../scripts/layout_probe.py)复用双串口样例的临时副本，使用单独的
[依赖锁](../../scripts/probes/uart-irq/layout.lock)、[启动与 IRQ15](../../scripts/probes/uart-irq/layout.rs)
和[外设模型](../../scripts/probes/uart-irq/peripherals.rs)。旧迁移清单和探针输入保持原样。
只在临时工作区内改链接策略。裸机清除内核路径，FreeRTOS 使用 ARM_CM3 和合成 C 策略。
固定版本的 `make external-product` 会额外运行这组检查。本地未提交的候选直接运行 `make mh1902t-layout`。
`--out` 仅接受仓外的新目录，输出两份目标策略、四份 ELF 和记录实际地址、SHA-256、资源与回放结果的
`report.json`。目标 ELF 仅供离线检查，包含模拟寄存器和半主机退出，禁止烧录。

阶段 0 在 `db348c00d0d9aab98f95472eaa8c8c007018ab04` 加本轮改动上用 `thumbv7m-none-eabi`
Release 核对。下表的加载量包含 32,769 B 合成只读数据，用于在 32 KiB 边界之外实际读取并注入损坏。
余量已经扣除静态 RAM 和 2,048 B MSP，未测量任务栈水位。

| 运行时 | 目标链接 | QEMU 另链及执行 | 各自加载 B | 静态 RAM B | 剩余 RAM B |
| --- | --- | --- | ---: | ---: | ---: |
| 裸机 | `0x01008000` | `0x00100000` | 49340 | 408 | 63080 |
| FreeRTOS | `0x01008000` | `0x00100000` | 52412 | 2792 | 60696 |

MPS2 在 `0x01000000` 的窗口不足以容纳该样例。回放用单独链接的 ELF，在零地址只提供初始 MSP 和
Reset 两个字。启动后读回 VTOR，核对数据复制、BSS 清零、双 UART 收发与隔离、IRQ15 实际异常号、
I²C0 分步写入及模拟 STOP 确认、PC5 采样释放和 PC4 默认调试保护。IRQ15 由软件挂起，未注入真实引脚边沿。
错误移交、IRQ15 错路由、串口互换和
跨 32 KiB 边界的哨兵损坏均须进入预期失败出口。裸机每份 ELF 有 21 项静态反例，FreeRTOS 有 24 项，
覆盖入口、向量、LMA/VMA、文件区间复用、权限、任务存储和预算错误。
`make peripheral-summary` 还将 14 份原参考 ELF 与旧预算读取器交叉比对。该 FreeRTOS 策略的
`idle` 和 `heartbeat` 各预留 1024 B 栈、68 B TCB，与合成模型的内核配置不同。

下表为隔离工作树的合成 ELF，完整记录保存在仓外，运行编号为 `layout0-db348c00-D6gC7Qj8`。
同一位置复编时逐字节比对。更换源码检出目录后，裸机的符号字符串表和 FreeRTOS 的代码与符号内容
有变化，地址、段大小、资源和回放结果一致。表中摘要仅用于核对本次归档。

| 映射与运行时 | ELF SHA-256 |
| --- | --- |
| target-bare | `c9b1f43cc8b6c96166277f9ff39f7e19abdc01658db236d694182a0f7c78ac4b` |
| target-freertos | `36ba42c070c8dbfbf37d03047dd08547c34be50a474bc02acd712e6189ea30d9` |
| mps2-bare | `08b1a16dac012320f939293c633b972b7880c74ae04d69e145b379b42ec367e5` |
| mps2-freertos | `7545bdc98e502f752d4bcb67a272faeced35d187449cdfd6e88e3b14e3ac0623` |

这些检查没有验证 ROM 移交、实装容量、硬件时序、Flash 擦写或 OTA 安装。

## Flash 阶段 1 · 只读识别

[`mh1902t-chip` 的 `qspi-read`](../../devices/chips/megahunt/mh1902t/src/peripherals/qspi.rs)
默认关闭，独立于 `spi`，不引入其他包。裸机和 FreeRTOS 共用同一套无堆接口。
仓内只提供离线 `Model` 和有界的 `ReadPort` 契约。没有物理控制器后端，也没有原始指令、
写使能、改保护、擦写、刷新缓存或 ROM 调用入口。32 KiB 参考工程继续关闭此功能。

**器件前提**　按原厂《MH1902T MDK JLINK 配置 V1.1》2.2 节保留首 4 KiB。
SDK 的 `mhscpu.h`、`mhscpu_qspi.h/.c`、`mhscpu_cache.h/.c` 及 Flash 示例给出
映射基址、24 位偏移、读命令、256 B 页和 4 KiB 扇区的依据。原厂读 ID 和读状态函数会
等待缓存且未设置等待上限，错误返回值还可与数据重合。此处单独报告端口故障。
原厂下载工具说明中的 Flash 加密选项也意味着不能假定映射数据与原始数据相同。

- 调用方用独立证据指定 `Profile`，包括线上顺序的三字节 JEDEC ID、总字节数、页和扇区、
  空闲 SR1/SR2 精确值及升序不重叠的绝对地址保护区。只接受 SDK 列出的候选厂商子集、
  明确支持 1-1-1 的 `05/9F/35` 读命令、SR1 的 WIP/WEL 位和指数容量编码的器件。
  仅在档案指定的密度为 13 至 24 且 `1 << 密度` 等于声明字节数时接受。
  型号、容量编码和保护位定义须逐器件确认。完整 ID 匹配后才允许读 SR2。
  不按厂商字节猜测型号，不从 BP 位推导物理保护范围。
- `Probe::new` 在端口访问前检查档案和预算。单一任务用单调回绕时钟调用 `step(now)`，
  每次最多一次观察和一次发起。先读 SR1 等待 WIP 清零，再核对 ID、SR2、SR1 和最终空闲。
  `Ok(None)` 时让出任务。截止 tick 不可用，剩余步数也会独立耗尽。最后一步只能观察或收尾。
  端口必须独占，报告缓存和控制器忙、FIFO 故障及新鲜完成，不能在回调内自旋。
  首错锁定后不再访问端口。丢弃对象不能证明硬件已空闲，必须保持隔离至外部受控复位。
- `Identification::offset` 和 `address` 双向核对整段非空范围和所有排除区，
  使用左闭右开区间。先检查上限和加减溢出，不截断高位。
  `view` 只借用等容量、不可变的模型切片。识别快照不代表当前缓存一致或具有写权限。

从框架根目录执行。ARM 探针沿用上一节准备好的工具链、外部内核和模拟器。

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --no-default-features --features qspi-read --test qspi
out=$(mktemp -d)
python3 -B -m scripts.layout_probe --image-start 0x01010000 --out "$out/off"
python3 -B -m scripts.layout_probe --image-start 0x01010000 --qspi-read --out "$out/on"
```

**离线记录**　基于 `cc183d41076bb1896678c0cf0bb765640f66c484` 加本批改动，运行编号
`mh1902t-flash1-offline-cc183d4-pi1fLfUb`。[16 项主机测试](../../devices/chips/megahunt/mh1902t/tests/qspi.rs)
覆盖档案、保护边界、地址别名、回绕、时钟停走、迟到响应、拒绝发起和故障隔离。
[独立消费者](../../scripts/probes/uart-irq/qspi.rs)沿用阶段 0 的 128 KiB 合成窗口和负载。
Rust 1.100.1、`thumbv7m-none-eabi`、Release、优化 s、LTO、单代码生成单元，
FreeRTOS V11.2.0 使用 ARM_CM3。目标链接在 `0x01010000`，MPS2 另链在 `0x00100000`。

| 运行时 | 关闭时加载 B | 启用时加载 B | 静态 RAM B | MSP B | 剩余 RAM B |
| --- | ---: | ---: | ---: | ---: | ---: |
| 裸机 | 49340 | 50796 | 408 | 2048 | 63080 |
| FreeRTOS | 52412 | 53868 | 2792 | 2048 | 60696 |

两种映射的加载量相同。增量包含离线模型和故障断言。回放在调度器启动前先验证两次忙后成功、
ID 和状态错配、永久忙超时、映射和保护区，再执行原有双串口、IRQ15、ADC 和 I²C0 检查。
独立翻转合成负载的状态位必须命中 `FAIL QSPI status` 出口。保留阶段 0 的四类动态反例。

| 映射与运行时 | qspi-read | ELF SHA-256 |
| --- | --- | --- |
| target-bare | 关闭 | `f1736e226cce573834fa3843007b6c784711dacf27c4ffc0864564bd3386f69a` |
| target-freertos | 关闭 | `bfac15f82fb5d508f8ad2c693ecfc91bdb14e59c4b326ea50ff4f9d2f4909e74` |
| mps2-bare | 关闭 | `f16337d2a03c5216151701ac0ff27f57855a9420660d79d2e034f2f41c12b26f` |
| mps2-freertos | 关闭 | `77855b171bbfecf848242ebfa6c270b1b40c6adbae9f6ca295c1c1cf86db17f0` |
| target-bare | 启用 | `b5006f4045b1dd5ae1d9e1300ef82cb03d9f55871e4f6b9ae7dcf7f90a7709b2` |
| target-freertos | 启用 | `f081e43f257d32df852362952d67647d0dfcdbafa6eb4838aa8e8c63cd4edeca` |
| mps2-bare | 启用 | `725ffd60ef8c5df7ecb009b26a20db71754cd532e7d9b3d8ba71703c7f4c4324` |
| mps2-freertos | 启用 | `4487aa52bc3547e60d5cccccd4a62139fd87311c2368a160e09ef85917c4e7a8` |

以本轮起点在同一工作树采集的基线为对照，默认关闭时 18 份 MH1902T 和 9 份 FR 镜像的
ELF、加载区摘要及资源记录逐项一致，10 个拒绝用例结果一致。旧的 EXTI 记录基于不同源码，
本轮改动前后均与它存在相同的摘要差异及两份 FR 镜像的加载量差异，未改写历史记录。

实际板型的 NOR、寄存器打包顺序、硬件保护、缓存一致性、同片 XIP、时限和栈水位均未实测。
模型 ELF 禁止烧录。此阶段不验收 OTA 安装或掉电恢复。

## Flash 阶段 2 · 离线擦写与维护窗口

芯片包的 `qspi-model` 默认关闭，仅增加 `qspi-read`。裸机和 FreeRTOS 共用
[无堆模型](../../devices/chips/megahunt/mh1902t/src/peripherals/qspi/offline.rs)。
模型只改变私有 RAM 数组，没有物理擦写后端、ROM 调用、寄存器访问或系统临界区。
它不执行 OTA 切换、重映射或启动。板型、授权、运行区保护及恢复策略由上层确定。

### 接入与失败边界

1. 用阶段 1 的 `Probe` 取得 `Identification`，明确排除引导区、运行镜像和其他保留区。
   另用 `Image::<N>::new(base, grant)` 建立全零样本。N 为整扇区字节数，base 为扇区对齐
   的绝对地址。grant 是明确授权的左闭右开子区间，整段必须通过容量、首 4 KiB 和排除区检查。
   识别结果本身不授权写入。状态位的实际含义和芯片保护必须另行确认。
2. 在非实时上下文调用 `begin(id, Request::Erase(range))` 或
   `begin(id, Request::Program(address, data))`。前者要求整扇区，后者预检全部字节，
   拒绝任何 0→1 转换，不自动擦除。总预检时间与请求长度和排除区数量有关。
3. 用显式 `Budget` 创建 `Window`。每次 `step(&mut window, fault)` 最多模拟一个
   4 KiB 擦除或一个不跨 256 B 页的编程命令。返回的 `Span` 只计已逐字节读回核对的部分。
   `verified()` 为连续通过的前缀长度，只有 `complete()` 为真才算整笔成功。
   同一段无服务时间必须共用窗口。只有补做服务并重新取得所有余量后才可另开窗口。
4. 命令前忙、状态不符或窗口不足，拒绝本步且不消耗预算。放弃计划不会在后台继续。
   已发命令后遇掉电、超时、缓存失效失败或读回不符，保存首个可疑范围和原因，
   后续步进及新建擦除或编程请求都返回同一 `Uncertain`，包括全量已改变但未取得确认的情况。
   模拟掉电后保留同一个 `Image`，只允许检查样本，不得重建对象绕过隔离。
   断电注入只表示一种可能的字节前缀，物理 NOR 还可能出现乱序或部分位翻转。
   此处没有跨真实重启的持久日志、物理原子性保证或恢复授权。

### RAM 与调度评估

原厂 SDK 的 `mhscpu_qspi.h/.c` 和 `ModuleDemo/Flash` 示例采用 256 B 页和 4 KiB 扇区，
先处理页内剩余空间。示例将 ROM 包装放在 `RAM_CODE`，使用对齐缓冲和 DMA0，
屏蔽中断和故障，清缓存后比对。传输轮询计数不能换算为微秒上界，WIP 和缓存等待还可能无限持续。
当前[链接脚本](../../devices/runtimes/mh1902t-rt/sections.x)将向量、代码和常量放在 IMAGE。
即使缓冲在 SRAM，同片 XIP 的安全性仍未确定。未来必须核查 ROM ABI、间接调用、字面量池、
异常路径、向量、栈、DMA 数据、缓存维护、失败隔离和恢复原屏蔽状态的整个路径。
现阶段不允许从上述示例或模型推导出真实擦写窗口。

[窗口检查](../../devices/chips/megahunt/mh1902t/src/peripherals/qspi/offline/window.rs)
按微秒累计每条命令的最坏忙时和准备、缓存、读回、恢复、服务延迟及余量。
驻留未证实、无独立计时退出、上界为零或加法溢出都拒绝。以下以参考工程为例。

| 受影响资源 | 最低准入条件与失效方式 |
| --- | --- |
| UART1、UART2 | TX 排空并暂停生产。RX 分别停对端并清在途数据，或按 8N1 上界向上取整 `baud × us / 10,000,000`，逐路核对 16 B 硬件 FIFO 可用量。标称 115200 时，1 ms 最多 12 B，2 ms 可达 24 B。64 B 软件环无法吸收被屏蔽期间的硬件溢出。 |
| PC0、PC1 | IRQ15 每路只有一个待决位。须停源并排空，或确认无待决且无服务时间严格短于同一路最小边沿间隔。合并的边沿无法靠快照补回。 |
| TIMM0 与独立监护 | 参考 IRQ9 周期 100 ms，第六次未观察到中断才报错。屏蔽 IRQ 时这个计数也失去独立性。分别核对监护和看门狗剩余期限，不借用完整周期或额外喂狗。 |
| 1 ms 服务 | FreeRTOS 1 kHz，BASEPRI 门限 0x80 会阻挡优先级 0xc0 的双串口与 TIMM0。不能靠被暂停的 SysTick 退出等待。裸机同样按下一次服务要求核算。总时间必须严格小于当前剩余量，等于期限也拒绝。 |

没有上述证据时应在业务外保持停机隔离，不在 1 ms 任务或 ISR 里擦写。任何未来的长维护模式均需
另立停源、时基补偿、独立监护、恢复和实机时限验收。本模型没有延长节拍的特权。

### 离线复验

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --no-default-features --features qspi-model --test qspi_model --test qspi
out=$(mktemp -d)
python3 -B -m scripts.layout_probe --image-start 0x01010000 --qspi-model --out "$out/model"
```

基于 `787deee57e3263bd1144e81eaac6b46655e71d92` 加本批改动，运行编号
`mh1902t-flash2-offline-787deee-jaSoMLat`。[15 项新增测试](../../devices/chips/megahunt/mh1902t/tests/qspi_model.rs)
覆盖整段授权、页尾与跨扇区、首末字节损坏、257 个页切点和 4097 个扇区切点、重入拒绝及累计服务预算。
[独立探针](../../scripts/probes/uart-irq/nor.rs)在启动阶段用 4 KiB 静态样本，
将 258 B 分为 1、256、1 B，另注入写完未确认的断电。
模拟扇区 `[0x01040000, 0x01041000)` 与 128 KiB 应用窗口不得相交，仅本夹具采用此地址。
示例假设擦除 500 µs、编程 25 µs、每步额外 10 µs，擦除加三次编程累计 615 µs。
这些数值是测试输入。探针中的驻留和独立时钟标志也只是假设。

沿用阶段 1 工具链、目标地址和优化配置。下表是链接在 `0x01010000` 的目标与
另链在 `0x00100000` 的 MPS2 模型的共同字节数。加载量按文件实际加载字节合计，
擦写模型地址跨度另含 4 B 对齐间隙。相对只读版增加 8480 B 加载、4136 B 静态 RAM，
包括合成样本与断言。FreeRTOS 两个 1024 B 任务栈和两个 76 B TCB 已计入静态 RAM。

| 运行时 | 关闭加载 | 只读加载 | 模型加载 | 模型静态 RAM | MSP 预留 | 剩余 RAM |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 裸机 | 49340 | 50796 | 59276 | 4544 | 2048 | 58944 |
| FreeRTOS | 52412 | 53868 | 62348 | 6928 | 2048 | 56560 |

| 擦写模型 | ELF SHA-256 |
| --- | --- |
| target-bare | `dbb031fe51c89f482f8fb62c77858e68033a9d183a3d256e146e851dfcfad591` |
| target-freertos | `59463f69dc7162499dec921bc20c7490aaf451b738ef9e664226588a421e2169` |
| mps2-bare | `bb3d104799a84b74a6a6632970e1d17847f9d23b71db2d678d42972cfdc3363e` |
| mps2-freertos | `ac6fd208cbc4a6a4a5be39ee8946bb848bf4785a3226f575b5c796670f635dc6` |

两种回放均验证 `FAIL QSPI status` 和独立的 `FAIL QSPI readback` 故障出口，
继续执行双 UART、IRQ15、ADC 和 I²C0 的原有正常路径及反例。
擦写模拟在调度器启动之前完成。回放未启用 TIMM0，也未测并发中断延迟、栈水位或硬件擦写。

## Flash 阶段 3 · 可恢复的候选镜像接收

[接收器](../../devices/crates/moteframe-ota/src/durable/mod.rs)由 `moteframe-ota` 的
`durable` 特性启用，自动启用 `sha256`。保留同步接口和原有默认特性。接收层使用 `no_std`、
固定缓冲区和泛型介质端口，裸机与 FreeRTOS 共用。仅离线样例的
[介质适配器](../../scripts/probes/uart-irq/ota_port.rs)需要 `mh1902t-chip/qspi-model`。
它把阶段 2 的 `offline::Image` 当作 NOR，不触碰控制器，不修改启动选择、运行区或回滚计数。

### 3A 逐步接收

可运行的[共用示例](../../scripts/probes/uart-irq/ota.rs)包含首次接收、丢弃会话、核准续传和重复完成。
示例中的循环用于快进模拟时钟。实际调度时，在有未完成请求时每轮调用一次 `rx.poll(now, authorized)`。

1. 在传输会话外建立唯一 `Storage::new(backend)`。通过 [Layout](../../devices/crates/moteframe-ota/src/durable/layout.rs)
   声明 Flash、受保护前缀、固定运行区、候选区、两个独立日志扇区、SRAM 和向量表长度。
   介质以 4096 B 擦除、256 B 编程，所有区间左闭右开。每次接入重新核准发布身份、
   单调序号、运行地址和精确长度的清单，序号必须大于已确认值。
2. `Receiver::open(&mut storage, &layout, release, confirmed, limits, now)` 开始只读重建。
   驱动至 `Poll::Ready`。仅 `Event::Empty` 可发 `Command::Begin`。收到 `Event::ResumeAt(n)`
   只能回送 `Command::Resume(n)`。`Event::Verified` 表示本地已有通过复核的候选。
3. 用 `rx.start(command, now)` 排队。等 `Event::Receiving` 后再用
   `Command::Data(rx.progress().received, bytes)` 顺序提交 1～256 B，每次等 `Event::Accepted`。
   忙时拒绝第二条命令并保留第一条。重复、漏包、乱序或过早结束会终止本次接收。
   `received` 包括 RAM 内的数据，`verified` 已逐页读回，只有 `durable` 可作为重连依据。
4. 每步除纯权限检查外最多一次[介质调用](../../devices/crates/moteframe-ota/src/durable/storage.rs)。
   `read` 和 `submit` 返回 `Pending` 均保证尚未发出。受理后只查 `complete`，按票号确认并逐页读回。
   每个请求同时限制轮询次数和单调时钟跨度，时限在 `1..2^31` 个 tick 内。
   撤权立即传入 `false`。断连后停止收包。已发出的命令无法撤销，丢失确认、结果不明、
   读回不符或未完成时丢弃接收器都会隔离相应操作。检查 `Storage::suspect`，禁止自动重试。
   复位后由板级先确认控制器静止、缓存一致、介质可信并隔离旧通知，不能靠重建所有者清除疑点。

### 3B 双副本断点

[接收日志](../../devices/crates/moteframe-ota/src/durable/log.rs)专用两个扇区。
首个有效向量页通过检查后先记录零偏移。每个非末尾完整扇区读回后才推进断点。
保留旧副本，重查前驱，擦除另一扇区，写入并读回 84 B 的 `MFR3` 正文，再在偏移 256
写入 8 B 的校验与 `MFJC` 提交标记，重扫两份日志后才确认。
正文绑定发布、布局、代次、偏移、前缀 SHA-256 和完成状态。代次用环绕顺序比较。
代次半圈歧义、同代冲突、跨发布、进度倒退或脏介质没有有效副本均拒绝。
前缀式擦除断电模型中，首字节守卫被擦掉的副本即使残留旧标记也不能胜出。

重连时重新读取介质前缀，匹配日志后才报告断点，舍弃未提交的尾部。对端声明的进度没有决定权。
前缀一致只证明本地连续。错误数据也可能形成一致的中间断点，最终校验仍会拒绝。
需要重新下载时，由板级另行授权退役旧日志并回到空白状态。日志校验不能代替来源认证。

### 3C 候选复核与离线验收

`Release::pinned` 只接受调用方已认证的固定输入，不能直接填入对端字段。另启 `release-auth` 可用
`Release::signed` 校验 MFU1。板级负责把受信布局映射到固定运行地址，在轮询之外完成签名校验。
`Command::Finish` 从介质重新检查初始栈、Thumb 入口和非空向量的运行范围，
按原始长度核对 CRC32、SHA-256，逐字节检查最后一个擦除扇区的剩余部分均为 `0xff`。
通过后提交完成记录。重复完成与再次打开均只读复核。此阶段只产生候选状态，不执行安装或跳转。

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-ota --no-default-features --features durable --test durable
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-ota --all-features --release
out=$(mktemp -d)
python3 -B -m scripts.layout_probe --ota --image-start 0x01010000 --out "$out/ota"
```

基于 `83a57539f739c7e9f670b9846622fe0aafd00355` 加本批改动，运行编号
`mh1902t-flash3-offline-83a5753-nmrXGydG`。沿用阶段 2 的工具链和内核。
[独立探针](../../scripts/ota_probe.py)在仓库外使用[独立锁文件](../../scripts/probes/uart-irq/ota.lock)。
主机 Debug 和 Release 取两个目标 ELF 的 `PT_LOAD` 实际文件内容，按加载地址排列，
对齐间隙填 `0xff`，通过标准输入送入[主机消费者](../../scripts/probes/uart-irq/ota_host.rs)。
两者均从 4096 B 恢复，另用补到 128 KiB 的合成数据覆盖候选区最后一页。
表中命令数和轮询数对应原长度的完整正常流程，包含断点、重复完成和重开复核。

| 目标 | 加载 B | 候选跨度 B | 静态 RAM B | MSP B | 剩余 RAM B | 介质命令 / 轮询 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 裸机 | 80712 | 80720 | 4544 | 32768 | 28224 | 402 / 6225 |
| FreeRTOS | 83788 | 83792 | 38672 | 2048 | 24816 | 418 / 6469 |

| 候选加载字节 | SHA-256 |
| --- | --- |
| 裸机 | `db70c4d80148734bdb7e723f8bf661ba8fc76e04a7236825fa376d3ad6e447c4` |
| FreeRTOS | `cc3540eb7ac513a5d70a72e529b2c8ad3b5632a080bde77979366058d9cd7cda` |

目标链接在 `0x01010000`，MPS2 另链在 `0x00100000`。合成夹具假设 512 KiB Flash、
64 KiB RAM，候选始于 `0x01050000`，两个日志扇区紧接候选区。主机提供 128 KiB 候选区；
[ARM 回放](../../scripts/probes/uart-irq/ota_arm.rs)在前台或工作任务内使用栈上 16 KiB NOR
和 4611 B 短样本。按 15 B 分包，接收 4500 B 时已读回 4352 B，持久断点为 4096 B。
清除接收器状态后以 239 B 续传，首扇区只擦一次、写 16 页，全程 33 条模拟擦写命令。
两种运行时都检查 `FAIL OTA digest`、`FAIL OTA uncertain`、`FAIL OTA identity`，
保留双 UART、IRQ15、ADC、I²C0 及 QSPI 原有回放。

测试专用栈预留为裸机 MSP 或 FreeRTOS 工作栈 32768 B。工作栈、空闲栈 1024 B 和两个
76 B TCB 已计入 FreeRTOS 静态 RAM。上述差额包含夹具与断言，未测栈水位、中断时延、
真实介质断电行为或 1 ms 调度时限。参考工程仍使用原 32 KiB 窗口。

## Flash 阶段 4 · 固定地址安装和回滚

[二级引导模型](../../devices/crates/moteframe-ota/src/durable/boot/mod.rs)位于
`moteframe_ota::durable::boot`。显式启用 `moteframe-ota/boot`，它带入 `durable`、
`release-auth` 和各自依赖。裸机与 FreeRTOS 共用无堆代码，默认固件和 FR 系列不选择它。
[独立构建](../../scripts/boot_probe.py)只给主机消费者引入 `mh1902t-chip/qspi-model`。
引导 ELF 使用 `mh1902t-rt`、`moteframe-ota` 和 `p256`，不链接内核。
[锁文件](../../scripts/probes/boot/boot.lock)中的外部版本和校验值必须出现在设备工作区锁文件中。

### 4A 引导和授权

1. 按[合成样例](../../scripts/probes/boot/fixture.rs)构造 `Map`。声明保护前缀、引导、
   唯一运行区、两个等长副本、两份 MFU1 封套和两组各两扇区的独立日志。可另外声明保留区。
   Flash 区间均在同一物理窗口内，采用半开区间，4 KiB 对齐且互不重叠。逻辑槽号只索引副本和封套。
   `Map::receiver` 派生阶段 3 的接收布局。板级只授权接收方写非活动副本和接收日志。
2. 从受保护的本地状态取得 `Trust`，包括当前发布、获准候选、策略和验证公钥。
   `Identity::from_manifest` 计算标识，不能单独证明来源。板级将 MFU1 布局号绑定到固定地址。
   模型核对类别、布局、运行时、角色、槽、序号、长度、P-256 签名及签名正文摘要。
   已确认版本必须精确匹配当前值，候选序号必须更大。校验向量表长度、初始 MSP、
   必备处理器及所有非空 Thumb 入口，入口必须位于固定地址下的已签名载荷内。
3. 保持单一 `Storage`，每次用新授权执行 `Boot::open` 和 `poll(now, authorized)`。
   仅首次配置可请求 `Provision`，两份启动日志必须全空，已确认副本和运行区都须通过校验。
   日常复位调用 `PowerOn`。正常启动只读，`Ready` 返回执行入口和本代编号。
   每步最多一次介质读、提交或完成查询。签名验证在一次调用内执行，安排独立维护窗口，
   不放在 1 ms 任务里。时间使用相同单位的独立 32 位单调计数，相邻采样间隔小于半周期，
   有未决操作时禁止休眠。撤权优先于截止时刻，停钟仍受轮询预算限制。若命令未确定完成，
   保留介质隔离状态，禁止自动重发。

### 4B 安装和断电恢复

[主机流程](../../scripts/probes/boot/exercise.rs)以阶段 2 的[模拟 NOR](../../scripts/probes/boot/nor.rs)
接收并重建阶段 3 会话。`Verified` 仅表示候选完整。另行授权 `Install(稳定代号)`，先复核退路、
运行区、完整 MFR3 记录、候选原文及最后扇区填充。安装前持久化 `Installing`。
逐扇区比较，遇差异再擦除、逐页重建和读回。短镜像将整个运行区尾部清为 `0xff`。
再次扫描 CRC32、SHA-256、长度及向量。APP 的向量和执行入口始终指向固定运行区。

[启动日志](../../devices/crates/moteframe-ota/src/durable/boot/control.rs)使用 MFB4，
双扇区轮换，先写 128 B 正文，再于偏移 256 处提交校验值与 MFJC 标记，最后重新读取双份。
提交前复查前一代，即使只剩一份记录也检查该状态的代号是否可达。首次安装从稳定代预留五代，
运行区修复预留两代，已在恢复阶段则预留最后一代。代号不足时拒绝首条变更。日志校验依赖独立写保护。
板级重新证明介质已静止且结果可判定后，仍处于 `Installing` 才能按原稳定代号和同一授权续装。
重新检查两份镜像并从头比较，不相信上次进度。普通 `PowerOn` 放弃未完成安装。
首次配置中断后若只有脏记录，交给受控维护流程，禁止推定空白或自动格式化。

### 4C 试运行和回滚

校验成功后依次提交 `Sealed` 和 `Trial`，写入并核验试运行记录才交出一次入口和凭据。
丢失最新启动标记时，前一份封存记录也只允许恢复。未确认复位先提交 `Restoring`，
从已确认副本恢复、验证、提交 `Stable`。恢复期间反复断电仍按扇区重新比较。
无可信来源则停机，不从备用地址执行。

仅可信本地健康监护可以把本轮凭据传给 `Confirm`，复位时必须丢弃凭据。重新核验后写入
`Promoted` 并返回 `Advance`，该结果没有入口。板级原子更新受保护的已确认身份、版本下限和
槽角色，再以新状态调用 `PowerOn`。更新前若断电，旧状态与同一候选授权可只读重建
`Advance`。在此之前保留 MFR3 和封套。新状态生效后只从新确认副本修复，禁止退到旧版本。
不得用下载完成、超时或远端消息替代健康信号。

### 独立复验

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-ota --no-default-features --features boot --test boot
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-ota --all-features --release
out=$(mktemp -d)
python3 -B -m scripts.boot_probe --out "$out/boot"
```

基于 `77b34a30972e4312099bd23b04ffbcda957495bc` 加本批改动，运行编号
`mh1902t-flash4-offline-77b34a3-9PcGFhf5`。Rust 1.100.1，Cortex-M3，FreeRTOS V11.2.0。
合成夹具假设 512 KiB Flash、64 KiB RAM，保留首 4 KiB，给引导 60 KiB、
运行区和两个副本各 128 KiB。分区由消费者指定。两份封套和四个日志扇区不与运行区重叠。

| 引导 ELF | VTOR | 加载 B | 地址跨度 B | 静态 RAM B | MSP 预留 B | 剩余 RAM B |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 目标链接 | `0x01001000` | 47712 | 47716 | 8 | 32768 | 32760 |
| MPS2 | `0x00101000` | 48128 | 48132 | 8 | 32768 | 32760 |

这些 ELF 使用 `thumbv7m-none-eabi` 的 Release 配置，LTO 开启，单个代码生成单元。
引导使用 `opt-level="z"`，APP 使用 `opt-level="s"`。下表为完整 ELF 的 SHA-256，
与阶段 3 的加载字节摘要分别记录。

| ELF | SHA-256 |
| --- | --- |
| 目标引导 | `6cf3a4c9e4a814b3e913936e07f82ff9f540f03e7ff260bc3052e9cd56e26d68` |
| MPS2 引导 | `15f6eeb3c59d92173e755b8bf02b3b2036290b65e575316f40fad7272ee3b1bf` |
| 目标裸机 APP | `c0bcb73fe402fca59eacedcafb8688bfe2a071036e431f2783d5866d71ad5d27` |
| 目标 FreeRTOS APP | `eb787b7645121976253e39073b9407ebe3e7d6d761afec5d3f5b113a22ad7de4` |
| MPS2 裸机 APP | `5490f7fe489ee6d13a06b52555453db30c334385e6b2c5de4457c60d4b22d3db` |
| MPS2 FreeRTOS APP | `5554116eb6f719bcec9b216c439f8ae74618932ac71c44fff4101ac3575518e3` |

主机 Debug / Release 均以独立 ELF 的加载字节建立镜像，比较断点、介质命令数和四份快照。
目标 APP 链在 `0x01010000`，裸机和 FreeRTOS 的载荷分别为 80720 和 83792 B，
摘要与上表阶段 3 载荷一致。短包累计 4500 B 后丢弃接收器，从 4096 B 续传。
安装中断后核准原授权并跳过已一致扇区。另测已提交的模拟擦除中途掉电，原对象保持隔离。
[故障注入](../../devices/crates/moteframe-ota/tests/boot/reboot.rs)对安装、确认、回滚每条变更命令
注入零字节、首字节、中点、末字节前及全部完成但丢响应五种断点。仅用独立确认静止的快照模拟冷启。

[ARM 回放](../../scripts/probes/boot/loader.rs)单独把 APP 链在 `0x00110000`。
MPS2 按合成复位向量进入引导，使用模拟器独立内存保存模拟 NOR 和受信元数据。
两种运行时各验 17 个场景。新旧入口打印不同标记，检查续装、放弃安装、未确认回退、
丢试运行标记、确认前后重启和损坏修复。向量、目标、签名、摘要及日志错误必须命中各自拒绝原因。
健康事件由独立测试输入模拟，未接入实际应用监护。

目标 ELF 只保留链接预算和决策代码，复位后停机。仅 MPS2 执行跳转，所有模型制品禁止烧录。
容量、ROM 接口、保护措施、可信状态原子更新、同片擦写执行条件、栈水位及维护时限均未做实机验证。
原 32 KiB 参考工程和 FR 引导入口保持原样。

## Flash 阶段 5A · 首次识别与 SRAM 诊断

**仅离线。** 独立工程只回放合成的寄存器观察值。没有物理 QSPI 后端、下载器、调试器、
ROM 调用或硬件复位路径。禁止将模型 ELF 加载到设备。原 32 KiB 参考工程默认关闭此功能。

### 5A-0 器件档案和准入条件

| 依据 | 本阶段可用的约束 | 仍须独立核实 |
| --- | --- | --- |
| 《MH1902T 芯片简介 V1.4》1.2、1.4 节及图 1-1 | SC300、ARMv7-M，SRAM 有 64 和 128 KiB 档位 | 实装档位、可用连续区、ROM 和调试保留区 |
| 《MH1902T MDK JLINK 配置 V1.1》2.2 节及 SDK 设备头 | 映射基址 `0x01000000`，参考应用避开首 4 KiB | 当前引导、安全阶段、调试访问权限和返回路径 |
| SDK 的 `mhscpu_qspi.h/.c`、`mhscpu.h` 和 Flash 示例 | 模型限 24 位偏移、256 B 页、4 KiB 扇区。缓存忙、控制器忙、器件 WIP 分别报告 | 料号、完整 JEDEC ID、容量、读模式、保护位、加密、缓存一致性及完成标志清除语义 |
| 《MH1902T 下载工具使用说明 V1.0》2.1.6 节和 ISP `1.1.7.27080` | 仅作为历史工具版本依据。排除现有 ISP 的 RAM 下载流程 | 只读加载、停止和退出全程无擦除、编程或保护变更的原厂证据 |

SDK 缺统一的可核实发行号，按文件摘要固定。三份文档、五份 SDK 源文件与工程输入及一份 ISP 的摘要
随离线验收记录私存。更换任一输入都要复核。SDK 示例包含擦写步骤，调试配置也可能更新 Flash。
现有 ISP 的 RAM 下载分支会构造擦除请求，ROM 的实际行为未知。工具预置值不能证明实装型号或容量。
SDK 的读寄存器属性、无界缓存等待及错误值与数据混用仍待澄清。诊断模型不继承这些行为。

### 5A-1 首次识别

仅在独立消费者的 `mh1902t-chip` 依赖启用 `default-features = false`、
`features = ["qspi-discovery"]`。它只带入 `qspi-read`。原 `Probe::new` 继续用于已有
完整档案的场景。[首次识别](../../devices/chips/megahunt/mh1902t/src/peripherals/qspi/discovery.rs)
接受空表，允许保存第一次观察到的原始 ID，禁止由响应生成准入条件。

```rust
use mh1902t_chip::peripherals::qspi::{
    Model, discovery::{Baseline, Discovery, Failure},
};

fn main() -> Result<(), Failure> {
    let model = Model::new([0xef, 0x5a, 19], [4, 2], 0);
    let mut scan = Discovery::new(model, Baseline::Reviewed111, &[], 0, 16, 16)?;
    for tick in 0..3 {
        assert_eq!(scan.step(tick)?, None);
    }
    assert_eq!(scan.step(3), Err(Failure::UnknownId));
    assert_eq!(scan.observed_jedec(), Some([0xef, 0x5a, 19]));
    Ok(())
}
```

- 调用前单独核准 1-1-1 模式、`05` 的 WIP/WEL 语义和三字节 `9F`。`Unverified` 连端口观察也禁止。
  目录按线上 ID 严格升序，禁止重复。逐项核验 `Device::Reviewed35(Profile)` 的容量编码、几何、空闲状态和保护区。
  `Device::IdentityOnly` 只标记已知但缺少兼容命令的器件。部分器件的 `35` 会切换模式，`Discovery` 对 `C2` 厂商一律禁用该命令。
  旧 `Probe::new` 仍由调用方核准完整档案和命令兼容性，缺少确认时禁止用它做首次识别。
- 初次等待 WIP 清零，发现 WEL 立即拒绝。读取完整 ID 后，未知或不兼容器件停在此处。
  仅精确命中已核准档案且空闲状态正确，才再次读 SR1 和整个 ID。两次一致才读 SR2，
  再复读 SR1 并确认端口空闲。重新变忙、状态变化、响应不确定均隔离，禁止自动重试。
- 两段共用单调回绕的 `u32` 时钟、排他截止时间和步数上限。从创建到首次轮询及相邻轮询的间隔均须小于
  `2^31` 个时钟单位。休眠必须保持同源计时且满足间隔限制，时钟连续性或间隔不确定时停止轮询、隔离端口。
  每步至多一次观察和一次发起，
  遇 `Ok(None)` 让出控制权。终态重复调用不再访问端口。`Snapshot` 只报告核对过的 ID、
  状态和档案几何，不授予读写区间、安装或引导权限。所有示例档案均为合成输入。

### 5A-2 独立诊断与故障回放

[模拟寄存器](../../devices/chips/megahunt/mh1902t/src/peripherals/qspi/discovery/registers.rs)
只允许一次取得端口，用发起前复查、完成序号、回包宽度和命令码检查所有权及响应新鲜度。
这些字段由模型定义，未假设真实寄存器有序号。释放对象不代表总线空闲。
[独立工程](../../scripts/probes/sram/main.rs)用[同一诊断逻辑](../../scripts/probes/sram/diagnostic.rs)
跑主机与 ARM，在临时工作区生成独立清单，使用随附的锁文件。依赖图排除 `qspi-model`、
参考固件和两套应用运行时。应用侧裸机及 FreeRTOS 回归另行执行。

从框架根目录执行。准备项目固定 Rust 工具链、`thumbv7m-none-eabi`、pyelftools 0.32
和 Unicorn 2.1.4。省略 `--out` 即可只验证，指定时必须是仓外尚不存在的目录。

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --no-default-features --features qspi-discovery --test discovery
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --no-default-features --features qspi-discovery --test discovery --release
out=$(mktemp -d)
python3 -B -m scripts.sram_probe --out "$out/sram"
```

**离线记录**　基于 `eb5cd160572dcc5c62c77e62dd056a56a76d6018` 加本批改动，运行编号
`mh1902t-flash5a-offline-eb5cd16-Weyqs0FS`。Rust 1.100.1，Release，LTO，单个代码生成单元，
`opt-level="s"`。[链接布局](../../scripts/probes/sram/sram.x)使用合成窗口
`[0x20002000, 0x2000e000)`，49 项向量、代码、常量和初始数据全部原位装载，
异常入口停机，不写 VTOR。模拟器提供初始 PC 和 MSP。无真实启动移交或硬件中断验收。

| 装载 B | 含 BSS 驻留 B | 镜像预留 B | MSP 预留 B | 模拟栈最大使用 B | 剩余 B | 最大连续空闲 B |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 4588 | 4628 | 8192 | 4096 | 1400 | 36864 | 36864 |

按 48 KiB 合成窗口扣除完整的 8 KiB 镜像预留区和顶部 4 KiB 栈区。中间的连续空闲区保持未映射，
不得把镜像页内余量或剩余窗口当作硬件上可分配的 RAM。

[13 项驱动测试](../../devices/chips/megahunt/mh1902t/tests/discovery.rs)覆盖准入、状态变化、
预算、独占和终态。[48 组输入](../../scripts/sram_cases.py)逐项比对主机 Debug、Release
和 Cortex-M3 回执，包括命令数、停止位置、错误原因及未核准时的空几何。
[ELF 和访问检查](../../scripts/sram_image.py)分别拒绝 27 个结构反例和 13 个模拟越界操作，
覆盖缺失的启动重定位、XIP、外设、输入覆盖、执行数据及栈越界。额外移动合成回执至预留区末端，
验证恰好满 8 KiB 时的越界读、跨页读及越界写，区分页内限制和未映射访问。模拟栈用量只对应这些输入。

按 `PT_LOAD` 顺序拼接文件字节的 SHA-256 为
`c9c73e81cf7d884087bcc82f78a5b23c1950bf447d19fe2b6716b9da02ea1aa4`。
完整 ELF 含符号，随构建目录可能变化，逐份记录在 `report.json`。
本轮额外由 QEMU 交叉回放的完整 ELF SHA-256 为
`c1b8776bf0f7ea82f9be8b594dc75bc5453994741eb1cfb3cdcaea1d774737d1`。
后续须单独评审安全加载和恢复条件，实装容量、保护范围及 OTA 分区仍未确认。

## 迁移前的离线测量

参考源码基于 `1fb3d1a2cc40c9e9e0b77cf986e0606eee05fa0a`，内核提交为
`0adc196d4bd52a2d91102b525b0aafc1e14a2386`。清单附工具版本、构建输入摘要和各配置的
`cargo tree` 普通依赖与构建依赖，以及每份 Release ELF 的完整 SHA-256 和加载区 SHA-256。
同一检出目录先后用两个全新编译目录构建，27 组加载区和完整 ELF 摘要逐项一致。
MH1902T 专项另完成 70 组模型、参考及回放构建与 26 项故障测试。没有进行实机验证。
以下单位均为字节。每格为 **加载区合计 / 静态 RAM**。

| MH1902T | 全关 | UART1 | UART2 | 双 UART |
| --- | ---: | ---: | ---: | ---: |
| 裸机参考 | 1704 / 32 | 5144 / 240 | 5240 / 240 | 8100 / 448 |
| FreeRTOS 参考 | 4652 / 2384 | 8048 / 2600 | 8140 / 2600 | 10996 / 2800 |
| 裸机回放 | 2964 / 88 | 11076 / 360 | 11148 / 384 | 18372 / 664 |
| FreeRTOS 回放 | 5888 / 2440 | 13996 / 2712 | 14016 / 2736 | 21300 / 3016 |
| 裸机独立模型 | 880 / 16 | — | — | — |
| FreeRTOS 独立模型 | 3876 / 2368 | — | — | — |

参考固件从 `0x01001000` 起，镜像窗口 32 KiB，向量表 49 项，MSP 预留 2048 B。
两组独立模型和八组回放使用 QEMU 检查启动、心跳、初始化数据损坏后的失败出口以及适用的串口故障。
回放的 `.sim` 独立段计入合计，另列 `overlay`。评估固件 Flash 用量时只看参考行。

| FR 代表配置 | 裸机 | FreeRTOS | FreeRTOS 任务栈 | 每个 TCB |
| --- | ---: | ---: | ---: | ---: |
| FR8026D 默认功能，含 I²C 与 JEDEC | 1940 / 32 | 5088 / 2380 | 1024 + 1024 | 68 |
| FR8029D XIP | 63928 / 564 | 66488 / 868 | 1024 + 16384 | 68 |
| FR8029D XIP 事件驱动与 DLE | — | 77384 / 1892 | 1024 + 16384 | 76 |
| FR8029DP 心跳 | 788 / 16 | 4036 / 2372 | 1024 + 1024 | 68 |
| FR8029DP 扫描 | — | 13264 / 3612 | 1024 + 2048 | 68 |
| FR8029DP 心跳启用 `ab-ota` | — | 4036 / 2372 | 1024 + 1024 | 68 |

FR 沿用现有构建入口和 CM33_NTZ 非安全端口。FR8029DP 的 `ab-ota` 增加了依赖，
这组心跳 ELF 的加载区与普通心跳相同。它不验证实际 A/B 启动、传输、换槽或回退。

## 如何比对

- `framework` 固定迁移前的框架基点。`capture` 另列采集时的 HEAD、采集脚本摘要和公开源码指纹。
  指纹按仓库相对路径和实际字节覆盖已跟踪及未忽略的新文件，排除阶段 0 清单、阶段 1～4 差异及派生的
  `embedded-skills.lock.json`，避免循环引用。采集前后仍核对包含这六份文件的完整指纹。
  后续提交的 HEAD 可以不同，默认比较仍逐项检查工具、输入、依赖树、布局、回放与两种摘要。
- `segments` 按加载地址排列，记录加载地址、运行地址、文件长度与内存长度。`load` 合计
  有文件内容的 PT_LOAD 字节，不填补地址空洞。`sections` 列出分配了空间的段和节。
  `image_limit` 对应主镜像窗口，回放覆盖段另有 32 KiB 上限。
- `static` 从 `.data` 开始量到 `.bss` 末尾，含对齐。独立模型、参考工程和回放的两条
  FreeRTOS 栈各 1024 B，每个 TCB 为 68 B。除 FR8029D 的 `.freertos_stacks`，表中任务栈均已计入
  静态 RAM。MSP 和 FR8029D 的诊断区另计。`static_limit` 为该链接布局的静态窗口。
  `ram.free` 和 `ram.largest_gap` 分别为运行 RAM 窗口的总余量和最大连续空闲区。
  两者扣除了静态占用、MSP、独立任务栈和诊断区。SRAM 固件装载区与模拟器的独立代码窗口不计入。
  栈空间都是预留值，实际使用量和水位需要单独测量。
- 同一源码检出位置和工具链下可更换临时输出目录复建。改变源码目录会影响 Cargo 生成的
  依赖标识，部分镜像还会保留源文件位置。阶段 0 换目录实验中 8 组加载区摘要变化，FR8029DP 扫描版
  的加载区相差 8 B。严格比较会报告差异，不自动更新基线。

### 在不同目录复验

保留当前检出位置，用与可选 EXTI2 差异清单匹配的公开源码和工具链先采集本地对照，再在同一位置重新构建。
`--record` 只向仓库外的新文件写入记录，不能据此判定通过。

```sh
control=$(mktemp -d)
python3 -B -m scripts.migration_baseline --record "$control/before.json"
python3 -B -m scripts.migration_baseline --against "$control/before.json"
```

`--against` 先核对本地对照的公开源码指纹、采集脚本、框架基点、内核、输入、工具和配置。
与当前清单预期相比，只有两种镜像摘要及 FR8029DP 扫描版的加载量、段和节记录允许因路径不同而变化。
随后用全新构建逐项匹配本地对照，所有摘要和布局都要相同。通过只表明该位置可重复构建。
固定目录的严格比对仍用 `make migration-baseline`。不要提交本地对照、镜像、编译日志或个人路径。
