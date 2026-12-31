# 离线验证与交付验收

先核对仓库、提交、目标与允许执行的操作。只运行本次改动涉及的专项，保留 [AGENTS.md](../../AGENTS.md) 要求的整仓检查。下列命令都从 MoteFrame 根目录执行。不得从离线结果推断上板通过。

| 工作 | 入口 |
| --- | --- |
| 首次准备、整仓回归 | [环境](#离线环境)、[命令与前置条件](#离线验收入口) |
| 接口、驱动、调度 | [契约](#契约与回放)、[SDK 和电源](#主机工具与电源回放)、[停机](#模块和停机回放) |
| 固件、版本或工具链 | [预算](#镜像与预算)、[原厂输入](#原厂头文件离线核对)、[配置矩阵](#设备配置矩阵)、[升级](#升级与产品交付) |
| CI 与交付 | [工作流](#工作流变更)、[回执](#必测用例与工作区)、[日志](#测试与专项日志)、[汇总](#合并本地与远端验收) |

## 离线环境

在框架根运行 `make doctor PYTHON=python3`。预检本地九项任务的工具、ARM 目标、锁定工作区依赖、公告缓存和干净的内核检出。优先使用 FREERTOS_KERNEL_DIR，否则查找 devices/target/fr8029d-freertos/kernel。缺少必需项时 local 在首个 Make 任务前退出。预检仅核对可见性、版本及依赖解析，仍需实际构建、内核原件检查和依赖审计。运行 `make doctor-strict` 时另要求 RISC-V、Unicorn、提供 mps2-an385 的 QEMU 和固定日期的 Miri 与 rust-src。普通预检对缺少的专项条件显示 DEFERRED。预检不下载依赖，不启动模拟板。

## 离线验收入口

从 MoteFrame 根目录运行。预取锁定依赖和公告库后离线检查。使用项目固定 Rust、Python 3.11 以上。ARM 额外需要 thumbv8m.main-none-eabi、thumbv7m-none-eabi、Clang、pyelftools 0.32 和指向 FreeRTOS-Kernel V11.2.0 检出的 `FREERTOS_KERNEL_DIR`。用 `make 目标 PYTHON=/path/to/python` 选择解释器。

| 入口 | 通过条件 |
| --- | --- |
| `make skills` | 18 个指南、两份索引、上游版本和 V5 配套资源摘要匹配。只做静态检查。 |
| `make guide-tests` | 先核对版本锁，再从[固定列表](../../scripts/guide_cases.py)验证 18 个指南各至少两项，共 24 条精确 Rust 测试、20 条指定 Python 测试。每条只允许指定测试通过一次。未命中、跳过、失败均阻断。 |
| `make external-product` | [独立消费者](../../scripts/check_product.py)复制公开夹具到临时目录，使用本次检出的框架源。核对 HEAD 和非忽略源文件摘要前后一致。主机[样例](../../examples/external-services/src/main.rs)逐项在 Debug 和 Release 下执行默认、显式最小和完整组合，校验依赖、格式、Clippy、第二或第三步失败后的局部回收及逆序停止。还要保留首错，隔离未停稳资源，拒绝重复停止造成的二次释放和退订后的回调。[MH1902T 样例](../../examples/external-mh1902t/README.md)独立验证 UART 全关、两路分别单开和双开，核对主机行为及 `thumbv7m-none-eabi` 库。另用[启动包](../../devices/runtimes/mh1902t-rt/README.md)独立链接四份裸机 ELF，核查主机与目标依赖、内存布局、49 个向量和错误目标拒绝。另将 FR8029DP product-link 单独链接为 A 槽仅从机裸机及 FreeRTOS，检查 ELF 架构属性和任务符号，在同一独立产品同时启用 peripheral 与 dual 须命中特定拒绝。 |
| `make firmware-budget` 或 `make firmware-summary` | 分别输出 JSON 或 Markdown。四款芯片各测裸机和 FreeRTOS，服务全关、三项单开、三种双开、全开共 64 份 ELF。校验目标普通依赖路径、服务 feature、BOARD 与 BOOT 保留字节及资源预算。异常时结合反向 feature 树定位开启来源，表格单列诊断区和栈预留。基准依赖当前链接器和 Rust 符号格式，变更时重新审阅。 |
| `make check build` | 主机与可移植目标检查，含 Python 反例回归。 |
| `make supply-chain secrets` 和 `typos --hidden --exclude .git` | 审计根、设备、固件、示例的锁定依赖图。按仓内策略扫描工作区及拼写，密钥扫描沿用 1 MiB 文件上限，每个工作区扫描超时为 180 秒，未扫完按失败处理。 |

独立产品主机样例使用自己的锁文件。默认报告候选提交和工作区指纹。CI 设置 `MOTEFRAME_PRODUCT_REVISION` 为本次检出的完整提交号，严格模式下版本不符、存在修改或未跟踪源文件均失败。ARM 夹具以框架锁文件为输入，临时工作区允许离线裁剪未用包，逐项核对保留包的名称、版本、来源与校验和后冻结构建。开发中的检出属于候选，产品正式采用时按 [DS-01](downstream.md#版本与边界) 固定提交。不要在产品检查期间并发修改源文件。上述检查不运行设备、不证明实机时序或栈水位。

## 契约与回放

[契约工具](../../scripts/contract_review.py)只读不超过 1 MiB 的普通 JSON。私有输入保存在产品侧，仅传脱敏后的公开标识，禁止使用设备身份或凭据。以下命令从框架根运行。

- `python3 -B scripts/contract_review.py sdk scripts/probes/sdk-example.json` 比较[两版规范化记录](../../scripts/probes/sdk-example.json)。按操作名核对 ABI、单位、完成点、上下文、生命周期和错误语义。缺字段或 null 记为未知，增删操作也检查存在一侧的字段。相同返回 0，有增删、变化或未知返回 1，示例预期 1。输入无效返回 2且不打印原始内容。未解析原厂文件。
- `python3 -B scripts/contract_review.py replay scripts/probes/replay-example.json` 按序检查[单缓冲区事件](../../scripts/probes/replay-example.json)。每项为事件名与唯一会话代次标识。submit 申请，complete、cancel、timeout 三选一，idle 表示已观察到物理停机。终态和 idle 均具备才可 release 一次。旧回调被明确丢弃时记 ignored。示例要求两次释放、一次丢弃。未释放、复用旧票据或提前释放均失败。不能从超时推断 DMA 已停止。

## 镜像与预算

在仓库根执行。固件源码、配置、厂商 SDK 和设备保持原状。流程只消费已审阅的脚本与合成数据。

| 入口 | 验收依据 |
| --- | --- |
| `make sdk-switch` | 需要 rustup、仓库指定的 Rust 工具链、Clang 和 ar。临时工程使用同一个构建缓存和两个同名头文件，A、B 的 C 对象摘要必须不同。故意混用 A 头与 B 的 ABI 必须命中特定编译错误。切回 A 后核对运行输出和原始对象摘要。 |
| `make peripheral-summary` | 使用设备 CI 的 Python、FreeRTOS 与 ARM 工具链。MH1902T 裸机和 FreeRTOS 各构建 M4 五项全关、逐项单开及全开。UART1 和 UART2 保持关闭，另由设备回归检查两路单开和同时启用。逐项核对两层 Cargo 开关、总线依赖、参考引脚和 ELF，另查优化后的 LLVM IR 是否按配置保留 PWM 和看门狗启动路径。 |
| `python3 -B scripts/profile_budget.py signed-key "$budget"` | 在新建的预算目录独占写入 65 B 的 P-256 SEC1 测试公钥 `public.sec1`。固定公钥只用于计量，不保留对应私钥。 |
| `python3 -B scripts/profile_budget.py signed "$budget"` | 核对 [CI](../../.github/workflows/check.yml) 同一轮 FR8029D 第 2 代签名版预算。裸机和 FreeRTOS 各覆盖仅从机与主从、A 与 B 槽。8 组均须与 `repeat/` 下独立生成的 ELF 和载荷逐字节相同。 |
| `python3 -B scripts/profile_budget.py digest "$images"` | FR8029D 预置摘要候选，A、B 槽短包、长包、仅从机与主从。 |
| `python3 -B scripts/profile_budget.py dp "$dp_images"` | FR8029DP 产品链接夹具，A、B 槽第 17 代 GATT，仅从机与主从。 |
| `python3 -B scripts/guide_cases.py --ota signed` | 从对应构建步骤继承镜像目录变量。signed、digest、manifest 分别用 FR29_AB_TEST_IMAGES，dp 用 FR29DP_AB_TEST_IMAGES。四组依次执行 2、2、1、1 条，清单测试使用两组不同镜像。以准确名称、一次通过、零跳过判定，缺镜像不能算通过。 |

[预算脚本](../../scripts/profile_budget.py)按各自运行时和构建配置核对 Flash 连续装载区、静态 RAM、MSP、任务栈预留和 ELF 摘要。无线镜像逐字节比对已打包载荷，目录来自当前作业，不能混用其他提交。短长包比同一预置摘要接收器，主从比同组仅从机，外设比全关。签名版同时改变校验、维护功能和分包，不能把跨组差值全部归因于验签。任务栈在 D 上单独保留，在 DP、MH 上已计入静态 RAM。栈水位、时序和吞吐须实测。

核对 ELF 与打包内容、运行时栈预留和诊断区。FR8029D 预置摘要版还用公开 CI 夹具核对对端镜像摘要及维护地址，防止短包配置互换。DP 的任务栈已计入静态 RAM，不重复相加。符号、参考引脚和 IR 检查依赖当前布局及工具链，变更后须重新评审。它们不证明外设时序或运行时栈余量。

用 Rust 1.100.1 的参考值控制回归。无线配置允许 Flash 增长 1024 B、静态 RAM 增长 128 B，同时限制槽长 216 KiB、静态 RAM 为 D 4096 B 或 DP 40960 B。MH 允许增长 256 B、64 B 并限制为 9216 B、2560 B。这些是框架样例的回归阈值，产品仍按自己的分区设限。工具链或布局变更时先对照链接结果再调整阈值。链接器本身的限制仍然生效。

[镜像校验器](../../scripts/arm_image.py)同时供参考配置、服务、无线、单外设和下游产品使用。核对 [MOD-10](module-design.md) 和 [DS-05](downstream.md#产品镜像证据)，再按各自布局核对预算。

## 主机工具与电源回放

从根目录执行。只使用主机与合成输入，不读取设备。CI 在同一设备任务中分组产出预算表。分组通过不代表其他组已执行。

- [独立验收清单](../../scripts/acceptance.py)按芯片、运行时和配置逐项比对，拒绝漏项、重复或等量替换。基础服务 64、预置摘要 16、签名 8、DP 8、MH 外设 14，共 110 项。各组沿用上表的原始构建与检查入口。产品采用[私有预算](downstream.md#产品资源预算)。
- `make sdk-switch` 运行[主机探针](../../scripts/sdk_probe.py)。C 端分别使用 `-O0` 与 `-O2 -DNDEBUG`，对应 Rust Debug 与 Release。分别核对 C 静态库版本、结构体大小、对齐和字段偏移，再由 Rust 调 C、C 回调 Rust 一次。旧头文件必须在编译时报错，新头配旧库必须在传递结构体前被拒。两次 A 的对象摘要和输出必须一致。
- `make sdk-sanitize` 为同一 C 夹具开启 ASan 和 UBSan，使用 Clang 链接，禁用泄漏检测。仅检查实际执行的受检测代码。CI 预装 nightly-2026-05-12、miri 和 rust-src 并准备 sysroot 后，`make callback-miri` 在临时无依赖工程中离线解释 [Rust 回调](../../scripts/probes/ffi.rs)，使用严格指针来源检查，不调用 C。工具缺失时专项失败。正式固件工具链不变。
- `make power-replay` 回放[共享电源示例](../../scripts/probes/power-example.json)和反例。私有记录可用 `python3 -B scripts/contract_review.py power "$TRACE"`，输入沿用契约工具边界。每条记录表示一条电源轨从 on 到 off 的完整观测，单 DMA 通道，每个唯一会话最多一次传输。open、dma、complete、idle、stop、ignored 后接冒号和会话标识。本示例要求先记录 complete 或 stop，再用 idle 确认物理停稳后复用通道。stop 取消未完成事务。先观察到停稳的轨迹另用缓冲区回放检查。arm 后允许插入 irq，随后必须有 sleep 或 blocked。每个 irq 各需一次 ack。睡眠期间的 irq 发起恢复，restore_failed 后保持保护，restored 后才允许消费唤醒并恢复业务。仅在无人使用、无占用且无待处理唤醒时允许 off。实际电压和时序另测。

## 架构与执行回执

从框架根运行 `make assurance`，已纳入 `make check`。V5 延续原有任务与用例，另锁定工作流、Makefile、检查脚本、资源所有权实现和合成输入。

依赖预取覆盖根、设备、运行时、固件及示例工作区。对各固件和示例启用全部特性解析 Cargo 元数据，
从每个工作区成员遍历普通和构建依赖，保留目标条件。这里只解析依赖，互斥配置仍分开构建。
仓内清单仅 MH1902T 参考固件和独立启动样例可以直接选择 `mh1902t-rt`。
仅参考固件的 `freertos` 启用[主机构建包](../../devices/runtimes/freertos/README.md)和[设备运行时](../../devices/runtimes/freertos-runtime/README.md)，分别为可选构建依赖和可选普通依赖。
[静态任务探针](../../scripts/runtime_probe.py)在仓外生成独立清单，普通依赖为启动包和设备运行时，构建依赖为启动包和主机构建包。开发依赖按 MOD-07 另审。
[UART 中断包](../../devices/runtimes/mh1902t-uart-irq/README.md)仅在对应串口启用时由 MH1902T 固件引入。
普通依赖只向芯片包转发选中的特性。两个串口全关、分别单开和双开均核对实际依赖图。
[独立串口探针](../../scripts/uart_probe.py)在仓外链接两种运行方式各三份 ELF，以 QEMU 触发 IRQ6 和 IRQ29，
检查收发、掩码恢复、线路故障和双口隔离。双口还要拒绝交换向量的镜像。
下游依赖声明检查识别运行时工作区，旧检出可沿用原两个工作区。构建边不计入产品普通依赖。

| 检查 | 证据边界 |
| --- | --- |
| [设备依赖方向和公共消费者](../../scripts/assurance.py)、[地址区间](../../devices/scripts/firmware_budget.py) | Cargo 全部声明边与目标解析分别检查。预算另跑上表五组，缺 ELF 不能得出资源结论。 |
| [CI 执行](../../.github/workflows/check.yml)与[下游版本](downstream.md#发布组合) | 作业末尾逐项核对必需步骤的 outcome，五组预算、SDK、联合回放及 Miri 还须有成功输出。步骤跳过、失败或缺输出均失败。整项作业被取消或未触发时须核对实际提交的三个作业结果。 |
| [联合回放](../../scripts/probes/joint-example.json)、公开 API、所有权 | `make power-replay` 运行电源及联合样例。用 `python3 -B -m unittest scripts.tests.test_assurance` 复核反例。Miri 和原生 Debug、Release 共用资源占用检查，C 端仍单独用消毒器。 |

单条联合记录用 `python3 -B scripts/contract_review.py joint "$TRACE"`。按 [模块规则](module-design.md#事件队列)和[共享会话](runtime-safety.md#联合回放)解释事件。工具只验证记录自洽性，不能推断缺失的电气观测。

## 模块和停机回放

在框架根运行 `make check`。离线前缓存根和 devices 工作区的锁定依赖。指南入口与公开白名单沿用 V5。

| 增量检查 | 验收边界 |
| --- | --- |
| [模块和区域](module-design.md)核对成员身份、两种 ARM 目标的实际特性和加载区间。五组预算增加 RAM 余量与最大连续空闲区。 | 目标依赖树、链接结果分别检查。未覆盖的板型和物理别名须单独审阅。 |
| [交付](downstream.md#产品镜像证据)比对本地产品提交、入口、镜像和资源。规范解析排除注释和围栏样例。 | 独立核对密钥扫描、Python 专项和 13 个 Mac 步骤的执行结果。作业缺失或取消须在对应提交核实。 |
| [停机与定时回放](runtime-safety.md#定时联合记录)和[消费者](../../scripts/probes/consumer.rs)覆盖排空、竞争、异常及重试。 | 合成时钟与主机调用不能证明中断时序或外围硬件已经停稳。 |

快速反例检查用 `python3 -B -m unittest scripts.tests.test_assurance`。再运行 `make assurance power-replay`。预算、SDK 与 Miri 沿用各自的独立入口。

## 设备回放与原厂输入

| 入口 | 通过条件 |
| --- | --- |
| [下游回滚与镜像](downstream.md#产品镜像证据) | 回滚例外逐项复验。产品预算另列目标、入口、运行时与完整任务栈符号。 |
| [设备检查](../../scripts/assurance.py) | 原有三个作业不变。设备作业的签名准入、独立角色、维护切换、MH1902T 和 Flash 恢复分别核对执行状态与末尾输出。 |
| [停机回放](runtime-safety.md#定时联合记录)和本地 SDK | 无硬件会话时仍须完成排空。原厂输入仅在本机选择，公开 CI 继续使用合成输入。 |

从框架根执行 `python3 -B -m unittest scripts.tests.test_assurance` 和 `make check`。单独复跑设备检查用 `python3 -B scripts/assurance.py device admission`，末项可换为 roles、handoff、mh1902t 或 recovery。先准备锁定依赖及对应工具，MH1902T 另需[离线前提](../../devices/firmware/mh1902t-bringup/README.md#离线复现)。任一子命令失败均不得写入整组通过回执。

### 原厂头文件离线核对

已获准使用本地 SDK 时，可在框架根单独运行以下入口。当前覆盖 MH1902T 的 UART0、UART1、UART2、GPIO、定时器、中断号和五项可选外设。使用可信、已审阅的仓外 SDK 原件，MF_SDK_ROOT 是包含 Libraries 的绝对目录。变量只在本地环境设置，避免把路径留在命令或日志中。

1. `make sdk-fingerprint` 只列候选摘要。按[固定清单](../../scripts/sdk_probe.py)依次拼接相对路径、零字节和各文件 SHA-256 原始字节，再计算整体 SHA-256。核对供应来源和版本，在私有项目独立保管已审摘要。不得用同轮自动生成的值替代审批基线。
2. 设置 MF_SDK_VERSION 为可公开的版本标签、MF_SDK_SHA256 为已审摘要，再运行 `make sdk-local`。记录版本标签、六份头文件的组合摘要、Clang 可执行文件摘要和编译参数。标签由调用方提供。缺项、链接替代、摘要或接口不符均失败。
3. 工具在仓外临时目录对已核对的头文件做 ARM 语法和静态断言检查，包括基地址、偏移 0 的 RBR / THR / DLL、偏移 4 的 DLH / IER、偏移 12 的 LCR 和偏移 20 的 LSR。每个成员须占 4 B，另核对单字节收发签名。同一批头文件还要通过下表的基地址、成员偏移和宽度检查。工具只调用 Clang，不运行供应商脚本、不链接库、不操作串口。未提供原件时标明未验，合成探针不能代替本项。

| MH1902T 参考路径 | 核对点 |
| --- | --- |
| GPIO | 至少四组数据与复用寄存器，首组数据、置位、方向、上拉和末组跨度 |
| 定时器、中断和 PWM | 通道 0 的装载、控制、清中断、状态及 IRQ9，通道 4 的装载、控制与重载，两组数组均须覆盖下标 4 |
| I²C0、SPI 主机 0 | 地址、数据、总线时钟、使能、状态和错误相关字段，特别核对 SPI 控制寄存器为 16 位无符号标量 |
| 看门狗、ADC | 控制、喂狗、重载和采样状态、FIFO、数据与参考配置 |

检查的是选定寄存器布局与常量。对照 Rust 端的[地址和访问宽度](../../devices/chips/megahunt/mh1902t/src/peripherals.rs)及[可选外设](../../devices/chips/megahunt/mh1902t/src/peripherals/)，改动任一端时重新评审。启动向量、实际中断派发、总线时序与电气行为另验。

## 缺项与证据归属

| 离线入口 | 通过条件 |
| --- | --- |
| 上述五组设备检查和[必测清单](../../scripts/device_evidence.py) | 按命令核对实际用例名和次数。只允许指定的 ARM 镜像用例延期，由对应镜像步骤另验。 |
| [产品镜像证据](downstream.md#预算变更与历史记录迁移) | 独立预算绑定芯片、板型、目标、功能、入口、调度方式与任务栈。预算摘要变化须重新验收。 |
| [UART 头文件核对](#原厂头文件离线核对)和[执行回执](../../scripts/assurance.py) | 复用寄存器逐项核对偏移与宽度。GitHub 作业摘要关联实际检出的完整提交、运行编号与重跑次数。 |

新增、删除或改名用例时，独立审查清单差异并按维护指南刷新锁文件。Rust 汇总和逐项结果都要核对。Flash 恢复须有两条 Tcl 进度标记、[尾段核对](../../scripts/probes/flash-evidence.tcl)及 16 项 Python 成功记录。尾段逐项核对 34 个模拟中断切点的恢复和 3 次损坏拒绝。MH1902T 要求裸机、FreeRTOS 各一次启动与坏初始化拒绝、各 17 种配置的 IRQ9 回放（3 种另验 IRQ6、3 种另验 IRQ29、2 种同时验 IRQ6 和 IRQ29 收发）和独立静态任务的完整 ELF 和 QEMU 回放（跨零延时、超时、IRQ6 拒绝及唤醒）、独立串口探针六组各自的镜像摘要与成功记录，以及整组 40 项故障验证（含独占访问、终止抢占、中断优先级、静态任务契约、内核构建、启动向量、GPIOC 共享入口、MSP、旧占用标志、UART1 只收、UART0 输出及双串口故障隔离）。空跑、跳过必测项、重复或等量替换均不能签发回执。构建和静态检查保留退出码判定。快速复查用 `python3 -B -m unittest scripts.tests.test_assurance`。

在验收记录中分别保留本地结果与后续 CI 链接。按实际检出提交核对三个作业及对应尝试，PR 合并检出与分支提交分开记。历史日志可用于解析回归，不能给当前候选签发回执。

## 升级与产品交付

| 入口 | 验收要求 |
| --- | --- |
| [OTA 镜像回放](../../scripts/guide_cases.py)与[作业汇总](../../scripts/assurance.py) | signed、digest、manifest、dp 分别运行 2、2、1、1 次精确测试。每组最后一项通过才写独立回执。缺任一回执即失败，即使所有预算都通过。 |
| [DS-05 产品镜像](downstream.md#产品镜像证据) | Rust 目标与 ELF 分别核验。即使索引和预算同步改为错误目标，也须拒绝。 |
| [共享路由](../../examples/external-services/src/main.rs)与[原厂头文件](#原厂头文件离线核对) | Debug 和 Release 验证越权、跨订阅者操作和旧代次均被拒绝。完成状态不确定时保持隔离，确认空闲后再释放。CI 用合成头文件验证布局漂移。原厂检查仅在有已审输入的本地执行。 |

有匹配镜像时，在框架根设置 FR29_AB_TEST_IMAGES 指向对应的签名或预置摘要夹具，运行 `python3 -B scripts/guide_cases.py --ota signed` 或将组名换成 digest、manifest。manifest 使用预置摘要组的绝对目录，须保留裸机和 FreeRTOS 各自的 A、B 基础包。DP 使用 FR29DP_AB_TEST_IMAGES 和组名 dp。签名和预置摘要各验证一次布局，不跨夹具共用结果。回执名依次为 ota_signed、ota_digest、ota_manifest、ota_dp，分别归入 signed、digest、digest、psram 步骤。执行回执只表示该组主机回放通过。

快速复查用 `python3 -B -m unittest scripts.tests.test_delivery scripts.tests.test_assurance`。独立消费者运行 `make external-product`。

## 模拟负载和内核输入

| 入口 | 验收条件 |
| --- | --- |
| [FR8029DP GATT 模拟](../../devices/firmware/fr8029dp-bringup/tools/check_gatt_client_stack.py) | CI 的 stack 步骤构建 FreeRTOS、PSRAM、GATT Client 和服务计时组合。必须有连接终态、读取和订阅、20 B 写入、分段回显、断开及请求清零。检查服务间隔和两种栈观测，成功才写 gatt_stack 回执。禁用断言时拒绝启动。 |
| [Mac 探针](../../scripts/assurance.py) | 连接、兼容、OTA、OTA 故障、外设、认证、FINISH、FR26 八项各自要求成功退出和对应的唯一完整输出。编译两份探针和认证工具、两次类型检查只记构建结果。 |
| [FR 内核输入](../../devices/runtimes/freertos/verify.rs) | FR8026D、FR8029D、FR8029DP 构建 FreeRTOS 时检查固定版本、工作区、实际输入字节和同名头文件。裸机不要求内核。产品独立回退按 [DS-04 与镜像证据](downstream.md#产品镜像证据)处理。 |
| [无线预算](../../scripts/profile_budget.py)和[服务预算](../../devices/scripts/firmware_budget.py) | 同配置也要独立核对 A、B 槽的 ELF、装载地址和打包内容。表内增量按同槽比较，表后列出同运行时、同配置的 B 减 A。服务表逐行列 ELF SHA-256。 |

GATT 的 512 B 下限只用于上述模拟负载。栈填充水位和运行期间采到的 PSP 最小余量均须达标，未采样不能算通过。服务间隔取自模拟计数器。实板时序、实际栈余量和无线互通另验。

内核检出必须独立且干净，勿在其中放构建输出。校验覆盖 tasks.c、list.c、include 和 ARM_CM33_NTZ 的 non_secure 端口。为识别保留时间戳的修改，FreeRTOS 构建脚本每次重跑，会增加热构建时间。定位失败时先核对本地检出和 include 搜索路径，不自动清理文件。

预算摘要记录检查环境中的 rustc、Cargo、Clang 和 Rust LLD 版本。复用历史 ELF 时，以原始构建记录确认生产工具链。比较代码增量前先对齐工具版本、目标、配置、槽位和链接布局。离线复查可从根目录运行下列命令。

~~~sh
python3 -B -m unittest scripts.tests.test_assurance.ProbeAndHistoryTests scripts.tests.test_acceptance
make firmware-summary peripheral-summary
~~~

## 设备配置矩阵

| 入口 | 验收条件 |
| --- | --- |
| [产品镜像证据](downstream.md#产品镜像证据) | 同一 ELF 改报芯片架构、ABI、运行时或少报静态栈须被拒绝。用 `make peripheral-summary` 在 MH1902T 参考镜像上复核。 |
| [下游升级](downstream.md#版本与边界) | 前后框架版本须相同或可证快进。另核产品提交，回退需历史目标及新验收。 |
| [设备检查](../../scripts/device_profiles.py) | 六组独立执行。CI 逐组检查步骤成功和 checked 回执，漏跑、重复、跳过或诊断不符均不能代替已验结果。 |
| [公共接口](rust-coding.md)和[模块诊断](module-design.md) | 八个可移植包用 Debug 与 Release 跑同一组断言。定位缺失依赖、冲突双方和启动次序。联合回放区分停机与队列溢出。 |

在框架根运行 `python3 -B -m unittest scripts.tests.test_profiles` 和 `make assurance power-replay`。按需运行 `python3 -B scripts/assurance.py profile central`，末项可换成下表的组名。每组使用独立临时构建目录。先准备上文所列离线依赖和干净的 FreeRTOS 检出。六组共 76 个检查项，每个组内必须逐项通过且只出现一次。Rust 回归按套件核对通过数及用例名。增删测试时先审阅差异，再更新独立清单。摘要按 Cargo 套件顺序计算，每套件内名称排序，用制表符连接，套件间用换行连接。

| 组名 | 对应证据 |
| --- | --- |
| central | FR8029D 短包与长包主机回归和 Clippy、双运行时 ARM Clippy。主从版实际链接另查 signed 和 digest 的 A/B ELF。 |
| fr26 | FR8026D 和共用层共 25 次单功能检查、四种无线链接、四组启动模拟、引导镜像及四组维护回放。复用 check_maintenance.sh 的合成分区表，逐次核对 ELF 路径、功能和回放前后摘要。本地解释器另需 Unicorn 2.1.4。 |
| mic1 | 调度和会话回归，裸机及 FreeRTOS 的 Flash 链接。 |
| secure_gatt | 两种运行时分别链接短包、长包。按 [CI](../../.github/workflows/check.yml) 的 OTA 步骤在 RUNNER_TEMP 中准备对应的 bare-next.bin 和 freertos-next.bin。只使用临时生成的测试凭据。 |
| touch、m4 | 主机回归、两种运行时的 SRAM 打包与 Flash 链接，核对不支持组合的拒绝原因。 |

这些组只覆盖离线行为。主机回归、目标静态检查、链接、模拟和实机记录分开报告。

## 工作流变更

| 入口 | 必查结果 |
| --- | --- |
| [工作流](../../.github/workflows/check.yml)与[回执](../../scripts/assurance.py) | 设备作业新增 13 个独立步骤。每步核对命令块、执行结果和最后的 checked 回执。 |
| [用例清单](../../scripts/probes/profile-tests.json) | 逐套件核对名称、数量和摘要，失败时列出缺失、新增或重复名称。 |
| [配置和 ELF](../../scripts/profile_checks.py) | 25 个单功能构建核对库及其功能集合。无线配置核对 Cargo 根特性、运行时、装载地址、入口和链接标记。 |
| [下游变更](downstream.md#版本与边界)与[验收汇总](../../scripts/acceptance_report.py) | 列出条款变化。按源码摘要、提交、运行编号和尝试次数合并离线与 CI 结果。 |

从框架根运行 `python3 -B -m unittest scripts.tests.test_profiles` 复查反例。 13 步与原有六组 76 项分别计数。13 步包含跨架构构建、I²C 驱动、BLE 控制器、被动扫描、发起连接、Central 探针、DP 外设、裸机、长包、FreeRTOS、I²C0 探针、OTA 接收器及 SRAM 向量。安装目标与准备内核独立执行。多行构建命令检查退出码。为直接运行的 Cargo 测试增加逐条命中检查。

更新多行步骤时先核对工作目录、命令、循环输入、出错退出和末行回执。DEVICE_STEPS 记录去掉首行列表前缀及块末空白后整个步骤的 UTF-8 SHA-256。受检命令在工作流中只能出现一次，复制步骤后去掉编号仍要拒绝。分别检查改动前后的命令，复跑该步及缺失、重复、跳过和替换反例，再按维护流程更新指南锁。用例变动时逐套核对名称与数量，单独复核摘要，禁止用本轮输出自动批准新的基准。

保留 FR8026D 引导、无线 SRAM 和维护 XIP 三种布局。FR8029D 复用原有 GATT 镜像读取器。ELF 核对只适用于这组未剥离的参考产物。变更链接布局时对照链接脚本和独立板图，复核装载范围、异常索引、初始化数据、MSP、任务栈、内核函数、调度和唤醒向量。FR8026D 维护地址仅限离线合成板图，不能用作产品配置。Central 静态检查不签发链接回执。具体板型和实机执行仍需独立取证。

## 用例与日志复核

| 入口 | 通过条件 |
| --- | --- |
| [设备用例](../../scripts/ci_cases.py)与[日志核对](../../scripts/ci_details.py) | 每条直接测试命令独立核对套件、名称、数量和延后项。专项摘要匹配实际 Miri、QEMU 和模型故障输出。 |
| [架构属性](../../scripts/profile_checks.py)与[环境预检](../../scripts/doctor.py) | FR802x 参考镜像通过 MOD-10。离线环境具备所选检查所需工具和输入。 |
| [汇总](../../scripts/acceptance_report.py)与[升级](downstream.md#条款变更清单) | 核对推送分支、准备步骤和作业日志。同步审阅规范、接口、默认功能与工具变更。 |

从框架根执行 `python3 -B -m unittest scripts.tests.test_verification scripts.tests.test_profiles` 快速检查反例。修改后运行 `make skills boundary python-tests` 及受影响的工作流步骤。

### 测试与专项日志

六个含 Rust 测试的步骤与 FR8029DP 独立步骤合计 21 条直接命令。原有构建、静态检查及另有校验器的脚本保留各自判据。使用 pipefail 同时检查 Cargo 和校验器。按套件顺序分别排序成功名和忽略名，使用无额外空白的 JSON 数组计算 SHA-256，另存套件数、通过数和允许延后的名称。允许基准中列出的空套件，整条命令必须有通过项。五次延后来自三项 ARM 夹具用例，实际运行另查对应的 OTA 步骤。调整用例时人工比较新旧输出，复核增删、改名及延后原因，再更新清单和步骤摘要。

FR8029DP 的 `psram` 步骤由[工作流检查](../../scripts/assurance.py)独立核对 15 处循环的变量、取值和顺序，包含裸机的空参数、FreeRTOS、显示、背光、GATT 角色、时序、槽位与代次。另核对整个步骤的摘要，防止循环保留而实际构建使用固定参数。调整矩阵时先复核组合与命令，补反例并重跑该步骤，再更新步骤摘要和指南锁。执行验收还需该步骤成功及 `ota_dp`、`dp` 两项回执。

汇总默认要求 main，可用 `--branch` 指定其他推送分支。检出、Python 环境及其他关键准备步骤和业务步骤均按名称及顺序检查，自动生成的收尾步骤不按固定数量判断。三份原始日志各需一条由执行回执打印的提交、运行、尝试和作业标记。核对 refs/heads 分支、独立命令区间、专项步骤时间和回执步骤的标记位置及时间，再逐项检查 Miri 回调、裸机和 FreeRTOS 各一次启动、各 17 项 SDK 回放、独立静态任务回放以及 37 项模型与构建故障。旧日志可单独回放解析，不得补造标记用于提交验收。报告不复制原始日志或私有路径。

复核 Miri 时，检查固定 Nightly 安装命令及 `miri setup`，要求准备与回调测试两个执行组相邻。只接受探针的成功行及可选的 Make 命令回显。按命令分开核对 QEMU 启动、SDK 回放与故障单测。模型命令只接受预期的镜像摘要行和成功行。故障套件须列齐通过的用例和唯一的成功汇总。即使末行成功，额外的失败、跳过或冲突诊断也会阻断验收。预期的错误注入说明、拒绝损坏数据的成功行及正常通过的故障用例名称均可保留。

### Rust 命令与延后补验

离线汇总按工作流的命令和步骤核对 21 次直接调用。从日志重新计算各套件实际通过和忽略名单的摘要，再对照命令结束行。次数按命令累计，不能视为互不重复的测试数。psram 的一次延后由同一步骤的 FR8029DP 双槽测试补验。receivers 的两条命令各延后两个 FR8029D 用例，两者均由 digest 步骤生成镜像后各补验一次。五次延后共对应三个不同的用例。直接命令须保留 FreeRTOS 等环境变量续行。补验成功行须在对应的命令输出区间及步骤时段内，晚于最后一次同名延后。按行序和 UTC 时间复核，允许相同时间戳。

OTA 用例写入标准输出，ELF 预算写入标准错误。Actions 合并日志时，同一步骤的预算行可以穿插在两条补验结果之间。按各步骤分别核对两路证据。OTA 用例必须按执行顺序逐条匹配，digest 的两个用例均应出现在 manifest 的布局结果之前。预算仍须匹配所属步骤、运行身份、镜像集合和资源限额。结果缺失、重复、跨组、时间倒退或出现矛盾时不发布预算。

### BLE 主机并行回归

在仓库根执行 `python3 -B scripts/assurance.py device roles`、`python3 -B scripts/assurance.py device handoff` 和 `python3 -B scripts/assurance.py profile central`。长包射频与维护模式回归使用 8 个测试线程。每个射频测试线程从接收器安装队列起独占 DLE 观测区，覆盖重连与最后一次 ACK 核对，线程退出时释放。每个 TrouBLE 测试栈从资源创建到销毁独占进程内的包池。核对 251 B 已确认长度、重连后的 FR29READ 读值和错误读值下未订阅的断言。并行运行多个测试夹具不代表设备能同时维持多个连接。

[FR8029D 维护链路回归](../../devices/firmware/fr8029d-bringup/src/gatt_runner/maintenance/tests/link.rs)在同一测试进程内启动多个回放线程，先确认其他线程无法取得包池互斥锁，再释放锁。分别核对 OTA 回复丢失后的停机、重新广播和长包配置下重连后的 ATT MTU 切换。每次回放结束后必须能重新申请全部缓冲区。若前一条测试异常退出，先检查容量，缺少缓冲区时阻止下一条回放。单线程对照只改变 Rust 测试调度，不关闭用例内部的并发检查。

## 必测用例与工作区

- 提交钩子按当前工作树的暂存区检查。跨仓库核对框架和产品历史、初始化临时测试仓库时，仅隔离对应 Git 子进程的环境。不能让调用方的仓库目录、索引或对象库改变验收结论。
- 在框架根运行 `python3 -B -m unittest scripts.tests.test_profiles.IdentityTests.test_history_checks_in_commit_hooks scripts.tests.test_profiles.IdentityTests.test_foreign_history_cannot_prove_an_upgrade`。测试在临时主工作树和关联工作树触发历史检查与提交标题校验。拒绝提交须保留 HEAD 和暂存内容，部分提交须保留其他暂存文件，正常提交须匹配预期文件树。每次核对共享配置、两份工作树配置及另一工作树的 HEAD 和索引。另验外部提交历史不能补全空仓库，外部索引不能掩盖产品改动。此项只覆盖主机工具，不操作设备。
- 运行 `make python-tests` 发现完整主机套件。在 Python 3.14 运行 `python3 -B -m scripts.python_cases reviewed` 复核专项模块。两者均以[必测清单](../../scripts/python_cases.py)逐项比对发现、启动和成功结果。名称重复、漏跑、非预期跳过或失败均阻断。普通新增测试随套件执行，新增关键行为另审必测名称。
- 本地缺少 Tcl、Gitleaks 或 Windows 缺少 Unix 文件锁时，仅对应测试可标为延后。完整 CI 必须运行三项。专项 CI 在所选模块内必须运行 Tcl 检查。两个 Linux 作业均在准备阶段确保有 Tcl。两项命令各自在成功后写入 python 回执。
- Gitleaks 对指南锁文件内 test_secrets.py 的 SHA-256 有一条例外，仅匹配指定文件和该字段的整行格式。make skills 独立复算内容摘要。其他路径、字段或长度继续扫描。
- [回执检查](../../scripts/assurance.py)核对三个作业各自的 HEAD 和 Git 工作区。暂存变化、已跟踪文件变化及未忽略的新文件均阻断。保留忽略目录内的构建输出和验收证据。失败后只检查差异，不自动清理。
- Mac 日志按步骤核对完整命令序列、时段和回执身份。跨步骤重复、额外命令组和错误标记均阻断。8 项自测各要求唯一匹配的成功输出，5 项编译或类型检查只计编译结果。分列通过、跳过与失败或未验证数。日志缺失、跨尝试、命令替换或缺少成功标记时整体验收失败。
- 快速反例检查用 `python3 -B -m unittest scripts.tests.test_maintenance`。工作流执行与离线夹具回放单独说明。
- 汇总按 [CI 清单](../../scripts/assurance.py)复核每个作业的 Require execution receipts 步骤。每个 MF_ 字段必须在该步骤时段及环境区唯一出现，值与预期相同。Python 两组另核对对应命令、单元测试执行数、成功行、通过数、必测数及零延后。全套和专项有重叠，不能相加。

### Git 工作树隔离复验

在基线 `0a017305b507` 加本次修复的无远端副本上，`make check build` 通过。Python 3.11 全套 511 项和 3.14 专项 248 项均通过，零跳过。主工作树与关联工作树均通过 `make hooks`，实际 `commit-msg` 钩子均拒绝了错误标题。主工作树用 `git commit --only` 保留了额外暂存的修改，关联工作树正常提交，两次产生的文件树相同。共享配置、两份工作树配置及钩子文件逐字节未变。本次仅验证本地主机流程，远端 CI 留待推送后核对。

## 合并本地与远端验收

先运行上文的 `make doctor`，准备好离线工具、依赖和公告库。在框架根执行下列命令，保存本地检查结果和日志。目录放在忽略区，不能加入公开索引。

~~~sh
mkdir -p target
out=$(mktemp -d target/acceptance.XXXXXXXX)
python3 -B scripts/acceptance_report.py local > "$out/local.json" 2> "$out/local.log"
~~~

本地任务固定为 check、build、external-product、sdk-switch、sdk-sanitize、power-replay、guide-tests、supply-chain、secrets。忽略继承的 Make 预览与覆盖选项，固定目标并沿用通过预检的 Python 解释器。本地 JSON 单列九项命令退出状态、Python 全套通过数、必测数、跳过用例、工具版本及延后前置条件。预检可用不代表实际执行。汇总仅在对应 CI 作业和专项明细均通过时标注 Miri 或 QEMU 已由 CI 补验。其他延后项保留本地状态。核对检查前后的提交及非忽略源码摘要。提交前结果只能用于文件集合与内容均未改变的候选。三项 CI 各自生成带链接的执行摘要。推送后在匹配的干净检出中，仅合并 push 触发的运行。PR 的合并检出需另验。将同一次 GitHub Actions 尝试的运行元数据和三个独立作业的 GitHub REST JSON 放到同一私有目录，分别命名为 run.json、offline-regression.json、device-regression.json、mac-probe-regression.json。同时保存同一尝试的三份原始作业日志 offline-regression.log、device-regression.log 和 mac-probe-regression.log，保留 GitHub UTC 时间戳，每份最多 32 MiB。使用已有的可信导出，工具不联网、不获取凭据。

~~~sh
python3 -B scripts/acceptance_report.py report "$out" --branch main > "$out/report.md"
~~~

重跑时可追加一个或多个 `--history "$earlier"`，每个目录仅取较早尝试的 run.json。按次序列出同一运行、分支、提交与工作流的已完成状态和缺失次数。缺失历史只影响追溯，重复、跨运行或未完成的历史输入直接拒绝。历史作业和预算均不参与当前结论。

### 指南用例和设备命令逐项核对

按运行提交中的工作流逐行核对设备测试、配置、预算、Python 与指南的实际命令。去除日志颜色标记和工作流的外层缩进，保留脚本内部缩进，单独解析运行器的 shell 和环境元数据。标题一致但脚本缺行、替换或插入其他命令时拒绝归档。设备步骤的环境字段不允许重名。拒绝日志中额外出现的编译标志、工具链选择和目标链接器等覆盖项。接收器脚本内声明的 RUSTFLAGS 随命令原文核对。只检查日志里可见的声明。

设备作业中的 `make guide-tests` 要有 18 份指南的检查结果、实际入口、[44 个用例](../../scripts/guide_cases.py)各自的单次通过记录及一致的总数。Rust 按打印的测试名核对，Python 使用完整名称。用例名不得歧义。缺失、重复、失败、跳过或错放到其他步骤均阻断归档。

[配置回放](../../scripts/profile_replay.py)按命令分段。检查 6 组配置中的目标、功能、运行时、长短包、编译和打包参数。临时目录和解释器在同组内须一致。链接摘要跟随相应构建或后处理。FR8026D 的 4 条启动结果和 4 轮 STIG 结果各自对应原命令。touch 与 m4 的 6 条拒绝原因分别核对，即使两种错误的提示相同也不能互借。仅有成功回执时不可补推缺失的明细。

设备作业还要核对 admission、roles、handoff、mh1902t、recovery 五组命令，以及 central、fr26、mic1、secure_gatt、touch、m4 六项配置的完成清单。逐项核对 23 个链接结果的名称和 SHA-256 格式，其中 FR8026D 的 boot 和 4 个 stig 结果没有组名前缀。逐步核对时段、顺序、Rust 用例及汇总、延后名单、恢复回放与模型输出。用例可在并行测试内换序。漏测、失败、挪到另一命令或缺少配置结果均阻止导出。

检查命令退出码。作业缺失、跳过、失败或缺本地结果时标记未验并返回非零。提交不同、混用重跑批次或源码摘要不同则拒绝合并。部分重跑不能借用旧尝试补齐。摘要不认证导出来源，保留对应 CI 链接及日志。专项明细由三份日志生成。缺失或不匹配时总评不能通过。MH1902T 的启动、SDK 回放与外设回滚只按本次作业的 QEMU 和故障回归结果判定。实机与量产 SDK 验收另需证据。

### FR8029D 签名版构建

[Linux 构建入口](../../scripts/release_linux.py)使用[工具链锁](../../scripts/release-linux.lock.json)。[CI 签名步骤](../../.github/workflows/check.yml)和 Mac 复现使用同一份容器内链接代码。准备阶段按摘要拉取 Rust 镜像，按 Ubuntu 已签名的 `resolute` 索引核对过的大小及 SHA-256 缓存 15 个软件包。更新时先核对 Ubuntu 归档签名、包索引、Rust 镜像及 ARM 目标库，再审阅锁文件、脚本和 [Skills 资源摘要](../../embedded-skills.lock.json)，用同一提交的两个新目录重建全部 8 份 ELF 和载荷。

更新 Cargo 依赖时，先用锁文件校验注册表归档，从指定 Git 提交干净检出依赖。以指定版本的 Cargo 执行 `vendor --frozen --respect-source-config --versioned-dirs`，包含 `trouble-host` 在包外引用的 README，将源目录统一为 `/vendor`。分别在 Linux 和 Mac 核对 `release_link.vendor_digest` 计算的相对路径与文件内容摘要、配置文件的 SHA-256，排除链接和本机私有配置后再更新锁及 `LOCK_SHA256`。禁止用未核实的缓存更新基线。

构建阶段在断网的 Linux amd64 容器复核工具版本、Rust 提交、目标库和固定路径。使用当前提交的源码快照、锁定的离线依赖和独立内核检出。CI 在宿主机的 `$lab` 生成一次性测试密钥对。容器仅收到公钥，禁止将签名私钥、用户 Cargo 主目录或实测目录挂载到容器。两种角色、两种运行时、两个槽位各按以下顺序链接。

1. 用固定测试公钥构建第 2 代，保留完整 ELF、载荷和待签名清单。
2. 切到独立的随机公钥，构建第 1、2 代。每份都核对实际公钥、维护地址、广播板号与名称、类别、发布序号、运行时、角色和槽位。
3. 在同一构建缓存中切回固定公钥，重建第 2 代。比较 `$budget` 和 `$budget/repeat` 下的完整 ELF 和载荷，拒绝缺件、同一文件或字节差异。每组只登记一次，共 8 条预算。

宿主机只对随机组的 16 份清单签名。功能测试从 `FR29_AB_TEST_IMAGES="$lab"` 读取这批夹具，步骤退出时移除临时私钥。固定测试输入见[预算对比工具](../../scripts/budget_compare.py)。两组镜像仅作离线验证，禁止用于产品发布。签名回放与预算检查分别出具回执，两项都必须通过。

V4 的 `producers.signed` 记录容器内实际探测的工具版本。复核工具版本单列在 `tools`。新工作流还需一条 `MoteFrame Linux signed v1` 记录，按提交、运行号、尝试号、工具链锁、8 份 ELF 摘要与装载长度重新核对。该记录必须在签名步骤的构建环境记录之后、第一条 OTA 成功输出之前。缺失、重复、错序、冲突诊断或与预算不符均拒绝导出。旧版原生 Linux 记录按当时工作流校验，不补写容器证据。[本地复现与候选构建](../../README.md#fr8029d-签名镜像的-linux-构建)不签发 CI 回执。

### 预算归档

[矩阵](../../scripts/acceptance.py)与[镜像检查](../../scripts/profile_budget.py)复用同一批 ELF，在 Markdown 表格之外向标准错误逐行写入带 `MoteFrame ELF v2` 前缀的 JSON。覆盖服务 64 组、MH1902T 外设 14 组、签名 8 组、预置摘要 16 组及 FR8029DP 8 组。本地运行的 context 为 null，另记本地候选及工具环境。CI 记录关联提交、运行和尝试，按实际命令及其输出区间、步骤时段、同一步骤工具版本、独立矩阵和字段格式校验。分槽组同配置的 A、B 摘要必须不同。复核装载上限、运行时栈配置及 RAM 分配与剩余空间之和。缺少新字段的历史导出只可回放，不补写回执。

v2 的 `ram_offsets` 记录相对当前运行内存区起点的字节偏移。用偏移与 `bytes` 中的长度还原静态区、MSP 和独立预留区。FR8029D 单列诊断区，FreeRTOS 另列独立任务栈。已计入静态区的任务栈不重复扣除。按物理地址排序并核对首尾空洞、重叠和越界，重算空闲总量和最大连续空闲区。缺失偏移、给定区间下虚增连续空间或同摘要的布局冲突都阻止导出。这些数字无法证明运行时栈水位。

归档复核重新应用构建期的基准与增量限制，装载与静态 RAM 分别判断。无线镜像按槽位和运行时选表，MH1902T 按外设组合选表。服务组先确认同芯片同运行时的关闭项，再计算其余项的增长和最小保留状态。输入顺序不影响判定。核对[通用服务计算](../../devices/scripts/firmware_budget.py)和[各配置的基准](../../scripts/acceptance.py)。归档验证针对记录值，原始 ELF 的重新测量需要对应的私有产物。

从上面的同一目录导出已通过汇总的预算。使用新文件，检查退出码。标准输出只含预算 JSON，不含原始日志、路径或镜像。

~~~sh
python3 -B scripts/acceptance_report.py report "$out" --branch main --budgets > "$out/budgets.json"
~~~

按组、芯片、运行时、配置和槽位配对，先核对目标、装载区域、工具版本、ELF 摘要和构建来源，再比较 bytes 下的装载量、静态 RAM、MSP、任务栈预留、诊断区、剩余 RAM 及最大间隙。检查器版本仅代表复核环境。SRAM 装载量不计为 Flash，任务栈可能已在静态 RAM 内。静态预留不能证明运行时水位。

同次归档以 ELF SHA-256 核对五组预算。相同摘要对应的芯片、目标、运行时、装载区域、槽位、RAM 偏移和七项字节值必须一致。不同服务组合要求不同的 BOARD 或 BOOT 符号，禁止复用摘要。其他功能组合可能链接成相同文件，此时保留各自的记录。对同一配置仍要求 A、B 两槽镜像独立。冲突或专项失败时禁止导出本次预算。该检查只核对记录相互一致，不能代替对原始 ELF 计算摘要。

同一步骤内混用检查器版本会阻断归档。不同步骤间的版本差异保留在 `tool_differences`，按工具、版本列出涉及的组。摘要提示不能直接横向比较。先统一环境复核，再判断资源变化。空对象只表示已记录的版本相同。

静态区从各自运行区的零偏移起算。按[参考配置](../../scripts/acceptance.py)复核静态区、主栈、独立任务栈与诊断区的位置。FR8029DP 的 OTA 裸机和 FreeRTOS 主栈相对偏移分别为 8 KiB 和 40 KiB。修改链接布局需同步评审基准和反例。即使总量与最大空闲区间能互相印证，也不能接受未批准的偏移。静态预留不证明实际运行水位。

V3 在 signed、summaries、psram、digest 步骤构建前分别记录主机目标和工具版本，按同一提交、运行号、尝试和步骤绑定 `producers`。summaries 的两组共用一次记录。复核时的版本另存 `tools`。历史 V2 没有构建记录，须从本地提交确认其工作流尚无采集入口，不得以当前机器补填。记录仅证明构建时检测到的环境，另核对实际编译参数、链接器覆盖、输入与可复现条件。

V4 在 `producers.signed.signed_inputs` 中增加固定测试公钥的 SHA-256、合成设备标识、发布类别和序号。新作业须与审阅过的输入一致，缺失或不符时阻断导出。签名步骤日志中若出现设备标识或发布类别，必须与构建记录一致。即使两项功能回放和 8 条预算均齐全，编译错误或重复构建失败的异常堆栈仍会阻断导出。

同一次尝试的两份记录不能包含互相冲突的签名输入。历史 V3 可按原提交回放，缺少公钥记录时禁止补填当前公钥。单条 ELF 记录继续使用 v2，完整归档仍为 110 项。

从仓库根目录运行[预算对比](../../scripts/budget_compare.py)。两侧各需完整五组，支持原始分组清单和 V2 至 V4 归档。先复算预算、布局与镜像身份，再按芯片、目标、装载区、运行时、功能和槽位匹配。同一运行号必须对应同一提交。同一次尝试中同一配置的镜像必须一致，行序变化不影响判定。重跑按新的尝试号独立比较。差值为后者减前者，指标单位为字节。仅列摘要有变化的镜像。工具或主机不一致、构建或复核版本缺失、签名输入未知或不同时，差值仅供排查。严格模式在此情况下返回 2，输入损坏返回非零。可比性只针对两侧同组同配置的记录，不能用来推断组间工具版本相同。工具不会改写基线。

```sh
python3 -B scripts/budget_compare.py compare "$before/budgets.json" "$after/budgets.json" --require-comparable
```

## 条款验收方式

根据改动选择适用条款，先看原文的等级、适用范围和引用。下表列出框架根的核对入口和需要保存的结果。脚本名指向实现，参数按[验收步骤](#离线验收入口)和[下游说明](downstream.md)选择。自动检查和离线回放只能支持各自覆盖的结论。涉及实板的部分须单独获授权，标注板型、镜像、负载、测量结果或待验原因。产品项目保留自己的接线、限额、决定和原始记录。

| 条款 | 方式 | 核对入口 | 验收依据 |
| --- | --- | --- | --- |
| `RS-01` | 自动检查、源码评审 | `make check` | 可移植库目标图、无堆和 unsafe 边界 |
| `RS-02` | 自动检查、源码评审 | `make doc` | 公开接口说明、调用者及错误契约 |
| `RS-03` | 源码评审、离线回放 | `make callback-miri` | 逐项审查安全前提，记录回调所有权专项结果 |
| `RS-04` | 源码评审、离线回放 | `make test` | 单位、长度、边界与溢出反例 |
| `RS-05` | 离线回放 | `make sdk-switch` | 对照 Debug 和 Release 必要副作用与清理次数 |
| `RS-06` | 自动检查、源码评审 | `make assurance` | Debug 和 Release 的旧调用者、导出、默认功能及迁移影响 |
| `RS-07` | 离线回放、实板验证 | `make sdk-switch` | 将原生探针与 `make callback-miri` 对照，不确定释放后保持隔离，硬件空闲须另证 |
| `RT-01` | 源码评审、实板验证 | `scripts/device_profiles.py` | 中断上下文、队满处理与最坏返回时延 |
| `RT-02` | 离线回放 | `make guide-tests` | 旧回调晚到，当前请求只完成一次 |
| `RT-03` | 离线回放、实板验证 | `make power-replay` | 取消后仍保留 DMA 占用，观测总线停稳 |
| `RT-04` | 源码评审、离线回放 | `scripts/contract_review.py` | 单位、回绕、超时边界与时钟停走退出 |
| `RT-05` | 离线回放、实板验证 | `make power-replay` | 睡眠竞争、恢复失败保护与实际唤醒 |
| `RT-06` | 实板验证 | `scripts/profile_budget.py` | 先查预留，再测各栈水位、阻塞和占用时间 |
| `RT-07` | 离线回放、实板验证 | `make power-replay` | 最后退订与物理停稳分别取证，核对断电时刻 |
| `RT-08` | 离线回放 | `make power-replay` | 会话及代次一致，旧事件不能释放当前资源 |
| `RT-09` | 离线回放 | `make power-replay` | 停机拒绝新增工作，排空才允许关闭 |
| `MOD-01` | 自动检查、源码评审 | `make assurance` | 实际发布依赖、间接启用链和互斥失败 |
| `MOD-02` | 自动检查、源码评审 | `scripts/delivery.py` | 比较默认状态、转发与迁移说明 |
| `MOD-03` | 离线回放、实板验证 | `make power-replay` | 先退订者不影响剩余用户，最后只释放一次 |
| `MOD-04` | 离线回放 | `make external-product` | 启动失败局部清理、逆序停止与首错 |
| `MOD-05` | 自动检查 | `make firmware-summary` | 两种运行时、各功能的目标 ELF 资源增量 |
| `MOD-06` | 自动检查 | `scripts/acceptance.py` | 组别、槽位及独立基准对应完整 |
| `MOD-07` | 自动检查、源码评审 | `make assurance` | 越层引用、地址别名与栈区重叠 |
| `MOD-08` | 离线回放 | `make power-replay` | 队满、停止接单、完成顺序及丢弃计数 |
| `MOD-09` | 自动检查 | `make assurance` | 两种架构的工作区、默认及显式依赖 |
| `MOD-10` | 自动检查、源码评审 | `scripts/profile_budget.py` | 装载和运行区间、预留与最大空隙 |
| `HAL-01` | 源码评审、实板验证 | `scripts/delivery.py` | 对照授权资源、别名及真实板级接线 |
| `HAL-02` | 离线回放、实板验证 | `make guide-tests` | 写入结果不确定时守住隔离，确认物理恢复 |
| `HAL-03` | 离线回放、实板验证 | `make guide-tests` | 首错、总线事务与实际片选和停止时序 |
| `DS-01` | 自动检查、源码评审 | `scripts/delivery.py` | 提交、锁文件、bin 与继承索引匹配 |
| `DS-02` | 自动检查、源码评审 | `scripts/delivery.py` | 升级差异、加强条款、例外复审与产品回归 |
| `DS-03` | 离线回放 | `make external-product` | 在独立目录验证最小消费者和启停 |
| `DS-04` | 自动检查、源码评审 | `scripts/delivery.py` | 回退的历史目标、复验标识及例外退出 |
| `DS-05` | 自动检查、源码评审 | `scripts/delivery.py` | 比对交付 ELF、目标 ABI、运行时和资源清单 |

`make skills` 与 `make assurance` 对照独立清单核对表内 34 个编号及对应入口，检查方式和非空判据。维护时同时复查入口实际覆盖范围。表格本身不证明已执行或通过。
