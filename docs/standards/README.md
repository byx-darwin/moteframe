# MoteFrame 开发规范

通用规则与框架源码同版本。仓库操作、验收与权限从 [AGENTS.md](../../AGENTS.md) 进入。根据改动选择下表相关条款。

| 任务 | 规范 | 核对依据 |
| --- | --- | --- |
| Rust 接口、依赖、FFI 和错误 | [Rust 编码](rust-coding.md) | 接口文档、调用者、目标依赖和符号 |
| 中断、DMA、并发、超时、电源 | [运行时安全](runtime-safety.md) | 一次请求的正常、取消与晚到路径 |
| 功能裁剪、模块启停、预算 | [模块设计](module-design.md) | 依赖树、失败回滚和最终 ELF |
| 引脚、总线、资源争用和恢复 | [HAL 契约](hal-contract.md) | 授权、事务回放和物理恢复条件 |
| 产品接入、升级、归档和恢复 | [下游与验收](downstream.md) | 产品锁文件、例外、实际镜像和观测 |

**必须** 为适用范围内的约束。**建议** 表示默认方案，采用其他方案时说明理由。**可选** 按设备能力、预算和任务启用。用文件名及稳定编号引用，保留已有编号语义。接口以固定版本的公共契约为准。代码与契约不一致时记录差异及调用者影响，修复或明确例外后再作符合性结论。规则本身不授予任何操作权限。

## 维护指南

MoteFrame 自行维护 18 个入口。四项新增指南和增强版 `embedded-no-std` 参考 [Embedded Skills 的固定版本](https://github.com/MCAI-Labs/embedded-skills/tree/6e0a961dd246687a889caa9a1dc42374cf5630bf)（Apache-2.0），对应原文见[锁文件](../../embedded-skills.lock.json)。这些是针对本仓库编写的指南。保留本地同名指南和项目专用工具。构建固件无需安装 Skills。

1. 改规则时同步检查项目入口、[设计与验收矩阵](../plans/2026-12-08-embedded-rust-skills.md)、调用者和受影响的示例。外部升级先对比固定提交的原文、许可和变更，只更新明确采用的部分及校验器里的来源版本。
2. 在根目录执行 `make skills`。本地 `make check` 和 CI 的离线回归也会执行此检查。校验器只读取指南，调用固定清单的 `cargo metadata --no-deps --frozen`。检查目录、元数据、索引、本地链接、简单命令的脚本入口、Cargo 包、测试和 feature。两份索引均使用连续表格和行内链接，任务、链接标题与触发示例用纯文本，链接中不插入代码或注释。校验器忽略代码围栏、行内代码及 HTML 注释中的入口，遇到未闭合的围栏或注释时停止。只将首个独立 `--` 之前的参数作为 Cargo 选项，检查目标的 required-features 与测试文件顶部简单的 feature 条件。动态变量、复杂条件编译、实际执行用例数、设备权限与资源门槛另做核对。不会执行文档里的命令。
3. 已审阅的指南内容变更后，在根目录用 `python3 -B scripts/check_skills.py --print-lock` 预览。核对受影响的名称、来源、摘要和任务对应关系，再将输出保存为 `embedded-skills.lock.json`。禁止手改散列跳过审阅。锁文件格式 V5 沿用 V4，在 `resources` 中按仓库相对路径记录配套脚本、合成输入、主机样例与 ARM 产品夹具的 SHA-256，保留 V2 在 `routes` 中按指南名记录 AGENTS 的任务、链接标题和设计稿的触发示例的规则。V5 保留原有配对，按职责追加回归标识，并锁定必查项、主机 FFI 和电源回放夹具、验收与分析工具。行顺序可变，调换链接或变更任务时须核对对应关系。发现错配先改索引，避免直接重建锁文件掩盖问题。摘要及参考版本不能证明来源真实性。规范原文版本由 MoteFrame 提交标识。
4. 重跑 `make skills boundary python-tests` 及受影响示例。新增文件逐项加入公开白名单并补拒绝测试。报告通过项、未覆盖项和下游迁移影响。

## 离线验收入口

从 MoteFrame 根目录运行。预取锁定依赖和公告库后离线检查。使用项目固定 Rust、Python 3.11 以上。ARM 额外需要 thumbv8m.main-none-eabi、thumbv7m-none-eabi、Clang、pyelftools 0.32 和指向 FreeRTOS-Kernel V11.2.0 检出的 `FREERTOS_KERNEL_DIR`。用 `make 目标 PYTHON=/path/to/python` 选择解释器。

| 入口 | 通过条件 |
| --- | --- |
| `make skills` | 18 个指南、两份索引、上游版本和 V5 配套资源摘要匹配。只做静态检查。 |
| `make guide-tests` | 先核对版本锁，再从[固定列表](../../scripts/guide_cases.py)验证 18 个指南各至少两项，共 24 条精确 Rust 测试、20 条指定 Python 测试。每条只允许指定测试通过一次。未命中、跳过、失败均阻断。 |
| `make external-product` | [独立消费者](../../scripts/check_product.py)复制公开夹具到临时目录，使用本次检出的框架源。核对 HEAD 和非忽略源文件摘要前后一致。主机[样例](../../examples/external-services/src/main.rs)逐项在 Debug 和 Release 下执行默认、显式最小和完整组合，校验依赖、格式、Clippy、第二或第三步失败后的局部回收及逆序停止。还要保留首错，隔离未停稳资源，拒绝重复停止造成的二次释放和退订后的回调。另将 FR8029DP product-link 单独链接为 A 槽仅从机裸机及 FreeRTOS，检查任务符号，在同一独立产品同时启用 peripheral 与 dual 须命中特定拒绝。 |
| `make firmware-budget` 或 `make firmware-summary` | 分别输出 JSON 或 Markdown。四款芯片各测裸机和 FreeRTOS，服务全关、三项单开、全开共 40 份 ELF。校验目标普通依赖路径、服务 feature、BOARD 与 BOOT 保留字节及资源预算。异常时结合反向 feature 树定位开启来源，表格单列诊断区和栈预留。基准依赖当前链接器和 Rust 符号格式，变更时重新审阅。 |
| `make check build` | 主机与可移植目标检查，含 Python 反例回归。 |
| `make supply-chain secrets` 和 `typos --hidden --exclude .git` | 审计根、设备、固件、示例的锁定依赖图。按仓内策略扫描工作区及拼写，密钥扫描沿用 1 MiB 文件上限，每个工作区扫描超时为 180 秒，未扫完按失败处理。 |

独立产品主机样例使用自己的锁文件。默认报告候选提交和工作区指纹。CI 设置 `MOTEFRAME_PRODUCT_REVISION` 为本次检出的完整提交号，严格模式下版本不符、存在修改或未跟踪源文件均失败。ARM 夹具以框架锁文件为输入，临时工作区允许离线裁剪未用包，逐项核对保留包的名称、版本、来源与校验和后冻结构建。开发中的检出属于候选，产品正式采用时按 [DS-01](downstream.md#版本与边界) 固定提交。不要在产品检查期间并发修改源文件。上述检查不运行设备、不证明实机时序或栈水位。

## 契约与回放

[契约工具](../../scripts/contract_review.py)只读不超过 1 MiB 的普通 JSON。私有输入保存在产品侧，仅传脱敏后的公开标识，禁止使用设备身份或凭据。以下命令从框架根运行。

- `python3 -B scripts/contract_review.py sdk scripts/probes/sdk-example.json` 比较[两版规范化记录](../../scripts/probes/sdk-example.json)。按操作名核对 ABI、单位、完成点、上下文、生命周期和错误语义。缺字段或 null 记为未知，增删操作也检查存在一侧的字段。相同返回 0，有增删、变化或未知返回 1，示例预期 1。输入无效返回 2且不打印原始内容。未解析原厂文件。
- `python3 -B scripts/contract_review.py replay scripts/probes/replay-example.json` 按序检查[单缓冲区事件](../../scripts/probes/replay-example.json)。每项为事件名与唯一会话代次标识。submit 申请，complete、cancel、timeout 三选一，idle 表示已观察到物理停机。终态和 idle 均具备才可 release 一次。旧回调被明确丢弃时记 ignored。示例要求两次释放、一次丢弃。未释放、复用旧票据或提前释放均失败。不能从超时推断 DMA 已停止。

## 第七至第九阶段

在仓库根执行。固件源码、配置、厂商 SDK 和设备保持原状。流程只消费已审阅的脚本与合成数据。

| 入口 | 验收依据 |
| --- | --- |
| `make sdk-switch` | 需要 rustup、仓库指定的 Rust 工具链、Clang 和 ar。临时工程使用同一个构建缓存和两个同名头文件，A、B 的 C 对象摘要必须不同。故意混用 A 头与 B 的 ABI 必须命中特定编译错误。切回 A 后核对运行输出和原始对象摘要。 |
| `make peripheral-summary` | 使用设备 CI 的 Python、FreeRTOS 与 ARM 工具链。MH1902T 裸机和 FreeRTOS 各构建全关、五项单开及全开。逐项核对两层 Cargo 开关、总线依赖、参考引脚和 ELF，另查优化后的 LLVM IR 是否按配置保留 PWM 和看门狗启动路径。 |
| `python3 -B scripts/profile_budget.py signed "$lab"` | 读取 [CI](../../.github/workflows/check.yml) 同一轮 FR8029D 签名候选目录，A、B 槽第 2 代、两种角色和运行时。 |
| `python3 -B scripts/profile_budget.py digest "$images"` | FR8029D 预置摘要候选，A、B 槽短包、长包、仅从机与主从。 |
| `python3 -B scripts/profile_budget.py dp "$dp_images"` | FR8029DP 产品链接夹具，A、B 槽第 17 代 GATT，仅从机与主从。 |
| `python3 -B scripts/guide_cases.py --ota signed` | 从对应构建步骤继承镜像目录变量。signed、digest、manifest 分别用 FR29_AB_TEST_IMAGES，dp 用 FR29DP_AB_TEST_IMAGES。四组依次执行 2、2、1、1 条，清单测试使用两组不同镜像。以准确名称、一次通过、零跳过判定，缺镜像不能算通过。 |

[预算脚本](../../scripts/profile_budget.py)按各自运行时和构建配置核对 Flash 连续装载区、静态 RAM、MSP、任务栈预留和 ELF 摘要。无线镜像逐字节比对已打包载荷，目录来自当前作业，不能混用其他提交。短长包比同一预置摘要接收器，主从比同组仅从机，外设比全关。签名版同时改变校验、维护功能和分包，不能把跨组差值全部归因于验签。任务栈在 D 上单独保留，在 DP、MH 上已计入静态 RAM。栈水位、时序和吞吐须实测。

核对 ELF 与打包内容、运行时栈预留和诊断区。FR8029D 预置摘要版还用公开 CI 夹具核对对端镜像摘要及维护地址，防止短包配置互换。DP 的任务栈已计入静态 RAM，不重复相加。符号、参考引脚和 IR 检查依赖当前布局及工具链，变更后须重新评审。它们不证明外设时序或运行时栈余量。

用 Rust 1.100.1 的参考值控制回归。无线配置允许 Flash 增长 1024 B、静态 RAM 增长 128 B，同时限制槽长 216 KiB、静态 RAM 为 D 4096 B 或 DP 40960 B。MH 允许增长 256 B、64 B 并限制为 9216 B、2560 B。这些是框架样例的回归阈值，产品仍按自己的分区设限。工具链或布局变更时先对照链接结果再调整阈值。链接器本身的限制仍然生效。

## 第十至第十二阶段

从根目录执行。只使用主机与合成输入，不读取设备。CI 在同一设备任务中分组产出预算表。分组通过不代表其他组已执行。

- [独立验收清单](../../scripts/acceptance.py)按芯片、运行时和配置逐项比对，拒绝漏项、重复或等量替换。基础服务 40、预置摘要 16、签名 8、DP 8、MH 外设 14，共 86 项。各组沿用上表的原始构建与检查入口。产品采用[私有预算](downstream.md#产品资源预算)。
- `make sdk-switch` 运行[主机探针](../../scripts/sdk_probe.py)。C 端分别使用 `-O0` 与 `-O2 -DNDEBUG`，对应 Rust Debug 与 Release。分别核对 C 静态库版本、结构体大小、对齐和字段偏移，再由 Rust 调 C、C 回调 Rust 一次。旧头文件必须在编译时报错，新头配旧库必须在传递结构体前被拒。两次 A 的对象摘要和输出必须一致。
- `make sdk-sanitize` 为同一 C 夹具开启 ASan 和 UBSan，使用 Clang 链接，禁用泄漏检测。仅检查实际执行的受检测代码。CI 预装 nightly-2026-05-12、miri 和 rust-src 并准备 sysroot 后，`make callback-miri` 在临时无依赖工程中离线解释 [Rust 回调](../../scripts/probes/ffi.rs)，使用严格指针来源检查，不调用 C。工具缺失时专项失败。正式固件工具链不变。
- `make power-replay` 回放[共享电源示例](../../scripts/probes/power-example.json)和反例。私有记录可用 `python3 -B scripts/contract_review.py power "$TRACE"`，输入沿用契约工具边界。每条记录表示一条电源轨从 on 到 off 的完整观测，单 DMA 通道，每个唯一会话最多一次传输。open、dma、complete、idle、stop、ignored 后接冒号和会话标识。本示例要求先记录 complete 或 stop，再用 idle 确认物理停稳后复用通道。stop 取消未完成事务。先观察到停稳的轨迹另用缓冲区回放检查。arm 后允许插入 irq，随后必须有 sleep 或 blocked。每个 irq 各需一次 ack。睡眠期间的 irq 发起恢复，restore_failed 后保持保护，restored 后才允许消费唤醒并恢复业务。仅在无人使用、无占用且无待处理唤醒时允许 off。实际电压和时序另测。

## 第十三至第十五阶段

从框架根运行 `make assurance`，已纳入 `make check`。V5 延续原有任务与用例，另锁定工作流、Makefile、检查脚本、资源所有权实现和合成输入。

| 阶段 | 检查 | 证据边界 |
| --- | --- | --- |
| 13 | [设备依赖方向和公共消费者](../../scripts/assurance.py)、[地址区间](../../devices/scripts/firmware_budget.py) | Cargo 全部声明边与目标解析分别检查。预算另跑上表五组，缺 ELF 不能得出资源结论。 |
| 14 | [CI 执行](../../.github/workflows/check.yml)与[下游版本](downstream.md#发布组合) | 作业末尾逐项核对必需步骤的 outcome，五组预算、SDK、联合回放及 Miri 还须有成功输出。步骤跳过、失败或缺输出均失败。整项作业被取消或未触发时须核对实际提交的三个作业结果。 |
| 15 | [联合回放](../../scripts/probes/joint-example.json)、公开 API、所有权 | `make power-replay` 运行电源及联合样例。用 `python3 -B -m unittest scripts.tests.test_assurance` 复核反例。Miri 和原生 Debug、Release 共用资源占用检查，C 端仍单独用消毒器。 |

单条联合记录用 `python3 -B scripts/contract_review.py joint "$TRACE"`。按 [模块规则](module-design.md#事件队列)和[共享会话](runtime-safety.md#联合回放)解释事件。工具只验证记录自洽性，不能推断缺失的电气观测。

## 第十六至第十八阶段

在框架根运行 `make check`。离线前缓存根和 devices 工作区的锁定依赖。指南入口与公开白名单沿用 V5。

| 阶段 | 增量检查 | 验收边界 |
| --- | --- | --- |
| 16 | [模块和区域](module-design.md)核对成员身份、两种 ARM 目标的实际特性和加载区间。五组预算增加 RAM 余量与最大连续空闲区。 | 目标依赖树、链接结果分别检查。未覆盖的板型和物理别名须单独审阅。 |
| 17 | [交付](downstream.md#产品镜像证据)比对本地产品提交、入口、镜像和资源。规范解析排除注释和围栏样例。 | 独立核对密钥扫描、Python 专项和 13 个 Mac 步骤的执行结果。作业缺失或取消须在对应提交核实。 |
| 18 | [停机与定时回放](runtime-safety.md#定时联合记录)和[消费者](../../scripts/probes/consumer.rs)覆盖排空、竞争、异常及重试。 | 合成时钟与主机调用不能证明中断时序或外围硬件已经停稳。 |

快速反例检查用 `python3 -B -m unittest scripts.tests.test_assurance`。再运行 `make assurance power-replay`。预算、SDK 与 Miri 沿用各自的独立入口。

## 第十九至第二十一阶段

| 阶段 | 入口 | 通过条件 |
| --- | --- | --- |
| 19 | [下游回滚与镜像](downstream.md#产品镜像证据) | 回滚例外逐项复验。产品预算另列目标、入口、运行时与完整任务栈符号。 |
| 20 | [设备检查](../../scripts/assurance.py) | 原有三个作业不变。设备作业的签名准入、独立角色、维护切换、MH1902T 和 Flash 恢复分别核对执行状态与末尾输出。 |
| 21 | [停机回放](runtime-safety.md#定时联合记录)和本地 SDK | 无硬件会话时仍须完成排空。原厂输入仅在本机选择，公开 CI 继续使用合成输入。 |

从框架根执行 `python3 -B -m unittest scripts.tests.test_assurance` 和 `make check`。单独复跑设备检查用 `python3 -B scripts/assurance.py device admission`，末项可换为 roles、handoff、mh1902t 或 recovery。先准备锁定依赖及对应工具，MH1902T 另需[离线前提](../../devices/firmware/mh1902t-bringup/README.md#离线复现)。任一子命令失败均不得写入整组通过回执。

### 原厂头文件离线核对

已获准使用本地 SDK 时，可在框架根单独运行以下入口。当前覆盖 MH1902T 的 UART0、GPIO、定时器、中断号和五项可选外设。使用可信、已审阅的仓外 SDK 原件，MF_SDK_ROOT 是包含 Libraries 的绝对目录。变量只在本地环境设置，避免把路径留在命令或日志中。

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

## 第二十二至第二十四阶段

| 阶段 | 离线入口 | 通过条件 |
| --- | --- | --- |
| 22 | 上述五组设备检查和[必测清单](../../scripts/device_evidence.py) | 按命令核对实际用例名和次数。只允许指定的 ARM 镜像用例延期，由对应镜像步骤另验。 |
| 23 | [产品镜像证据](downstream.md#预算变更与历史记录迁移) | 独立预算绑定芯片、板型、目标、功能、入口、调度方式与任务栈。预算摘要变化须重新验收。 |
| 24 | [UART 头文件核对](#原厂头文件离线核对)和[执行回执](../../scripts/assurance.py) | 复用寄存器逐项核对偏移与宽度。GitHub 作业摘要关联实际检出的完整提交、运行编号与重跑次数。 |

新增、删除或改名用例时，独立审查清单差异并按维护指南刷新锁文件。Rust 汇总和逐项结果都要核对。Flash 恢复须有两条 Tcl 进度标记、[尾段核对](../../scripts/probes/flash-evidence.tcl)及 16 项 Python 成功记录。尾段逐项核对 34 个模拟中断切点的恢复和 3 次损坏拒绝。MH1902T 要求裸机、FreeRTOS 各一次启动与坏初始化拒绝、各 9 种配置的 IRQ9 回放和整组 17 项故障验证。空跑、跳过必测项、重复或等量替换均不能签发回执。构建和静态检查保留退出码判定。快速复查用 `python3 -B -m unittest scripts.tests.test_assurance`。

在验收记录中分别保留本地结果与后续 CI 链接。按实际检出提交核对三个作业及对应尝试，PR 合并检出与分支提交分开记。历史日志可用于解析回归，不能给当前候选签发回执。

## 第二十五至第二十七阶段

| 阶段 | 入口 | 验收要求 |
| --- | --- | --- |
| 25 | [OTA 镜像回放](../../scripts/guide_cases.py)与[作业汇总](../../scripts/assurance.py) | signed、digest、manifest、dp 分别运行 2、2、1、1 次精确测试。每组最后一项通过才写独立回执。缺任一回执即失败，即使所有预算都通过。 |
| 26 | [DS-05 产品镜像](downstream.md#产品镜像证据) | Rust 目标与 ELF 分别核验。即使索引和预算同步改为错误目标，也须拒绝。 |
| 27 | [共享路由](../../examples/external-services/src/main.rs)与[原厂头文件](#原厂头文件离线核对) | Debug 和 Release 验证越权、跨订阅者操作和旧代次均被拒绝。完成状态不确定时保持隔离，确认空闲后再释放。CI 用合成头文件验证布局漂移。原厂检查仅在有已审输入的本地执行。 |

有匹配镜像时，在框架根设置 FR29_AB_TEST_IMAGES 指向对应的签名或预置摘要夹具，运行 `python3 -B scripts/guide_cases.py --ota signed` 或将组名换成 digest、manifest。manifest 使用预置摘要组的绝对目录，须保留裸机和 FreeRTOS 各自的 A、B 基础包。DP 使用 FR29DP_AB_TEST_IMAGES 和组名 dp。签名和预置摘要各验证一次布局，不跨夹具共用结果。回执名依次为 ota_signed、ota_digest、ota_manifest、ota_dp，分别归入 signed、digest、digest、psram 步骤。执行回执只表示该组主机回放通过。

快速复查用 `python3 -B -m unittest scripts.tests.test_delivery scripts.tests.test_assurance`。独立消费者运行 `make external-product`。

## 第二十八至第三十阶段

| 阶段 | 入口 | 验收条件 |
| --- | --- | --- |
| 28 | [FR8029DP GATT 模拟](../../devices/firmware/fr8029dp-bringup/tools/check_gatt_client_stack.py) | CI 的 stack 步骤构建 FreeRTOS、PSRAM、GATT Client 和服务计时组合。必须有连接终态、读取和订阅、20 B 写入、分段回显、断开及请求清零。检查服务间隔和两种栈观测，成功才写 gatt_stack 回执。禁用断言时拒绝启动。 |
| 28 | [Mac 探针](../../scripts/assurance.py) | 连接、兼容、OTA、OTA 故障、外设、认证、FINISH、FR26 八项各自要求成功退出和对应的唯一完整输出。编译两份探针和认证工具、两次类型检查只记构建结果。 |
| 29 | [FR 内核输入](../../devices/runtimes/freertos/verify.rs) | FR8026D、FR8029D、FR8029DP 构建 FreeRTOS 时检查固定版本、工作区、实际输入字节和同名头文件。裸机不要求内核。产品独立回退按 [DS-04 与镜像证据](downstream.md#产品镜像证据)处理。 |
| 30 | [无线预算](../../scripts/profile_budget.py)和[服务预算](../../devices/scripts/firmware_budget.py) | 同配置也要独立核对 A、B 槽的 ELF、装载地址和打包内容。表内增量按同槽比较，表后列出同运行时、同配置的 B 减 A。服务表逐行列 ELF SHA-256。 |

GATT 的 512 B 下限只用于上述模拟负载。栈填充水位和运行期间采到的 PSP 最小余量均须达标，未采样不能算通过。服务间隔取自模拟计数器。实板时序、实际栈余量和无线互通另验。

内核检出必须独立且干净，勿在其中放构建输出。校验覆盖 tasks.c、list.c、include 和 ARM_CM33_NTZ 的 non_secure 端口。为识别保留时间戳的修改，FreeRTOS 构建脚本每次重跑，会增加热构建时间。定位失败时先核对本地检出和 include 搜索路径，不自动清理文件。

预算摘要记录检查环境中的 rustc、Cargo、Clang 和 Rust LLD 版本。复用历史 ELF 时，以原始构建记录确认生产工具链。比较代码增量前先对齐工具版本、目标、配置、槽位和链接布局。离线复查可从根目录运行下列命令。

~~~sh
python3 -B -m unittest scripts.tests.test_assurance.ProbeAndHistoryTests scripts.tests.test_acceptance
make firmware-summary peripheral-summary
~~~

## 第三十一至第三十三阶段

| 阶段 | 入口 | 验收条件 |
| --- | --- | --- |
| 31 | [产品镜像证据](downstream.md#产品镜像证据) | 同一 ELF 改报芯片架构、ABI、运行时或少报静态栈须被拒绝。用 `make peripheral-summary` 在 MH1902T 参考镜像上复核。 |
| 32 | [下游升级](downstream.md#版本与边界) | 前后框架版本须相同或可证快进。另核产品提交，回退需历史目标及新验收。 |
| 32 | [设备检查](../../scripts/device_profiles.py) | 六组独立执行。CI 逐组检查步骤成功和 checked 回执，漏跑、重复、跳过或诊断不符均不能代替已验结果。 |
| 33 | [公共接口](rust-coding.md)和[模块诊断](module-design.md) | 八个可移植包用 Debug 与 Release 跑同一组断言。定位缺失依赖、冲突双方和启动次序。联合回放区分停机与队列溢出。 |

在框架根运行 `python3 -B -m unittest scripts.tests.test_profiles` 和 `make assurance power-replay`。按需运行 `python3 -B scripts/assurance.py profile central`，末项可换成下表的组名。每组使用独立临时构建目录。先准备上文所列离线依赖和干净的 FreeRTOS 检出。六组共 76 个检查项，每个组内必须逐项通过且只出现一次。Rust 回归按套件核对通过数及用例名。增删测试时先审阅差异，再更新独立清单。摘要按 Cargo 套件顺序计算，每套件内名称排序，用制表符连接，套件间用换行连接。

| 组名 | 对应证据 |
| --- | --- |
| central | FR8029D 短包与长包主机回归和 Clippy、双运行时 ARM Clippy。主从版实际链接另查 signed 和 digest 的 A/B ELF。 |
| fr26 | FR8026D 和共用层共 25 次单功能检查、四种无线链接、四组启动模拟、引导镜像及四组维护回放。复用 check_maintenance.sh 的合成分区表，逐次核对 ELF 路径、功能和回放前后摘要。本地解释器另需 Unicorn 2.1.4。 |
| mic1 | 调度和会话回归，裸机及 FreeRTOS 的 Flash 链接。 |
| secure_gatt | 两种运行时分别链接短包、长包。按 [CI](../../.github/workflows/check.yml) 的 OTA 步骤在 RUNNER_TEMP 中准备对应的 bare-next.bin 和 freertos-next.bin。只使用临时生成的测试凭据。 |
| touch、m4 | 主机回归、两种运行时的 SRAM 打包与 Flash 链接，核对不支持组合的拒绝原因。 |

这些组只覆盖离线行为。主机回归、目标静态检查、链接、模拟和实机记录分开报告。

## 第三十四至第三十六阶段

| 阶段 | 入口 | 必查结果 |
| --- | --- | --- |
| 34 | [工作流](../../.github/workflows/check.yml)与[回执](../../scripts/assurance.py) | 设备作业新增 13 个独立步骤。每步核对命令块、执行结果和最后的 checked 回执。 |
| 34 | [用例清单](../../scripts/probes/profile-tests.json) | 逐套件核对名称、数量和摘要，失败时列出缺失、新增或重复名称。 |
| 35 | [配置和 ELF](../../scripts/profile_checks.py) | 25 个单功能构建核对库及其功能集合。无线配置核对 Cargo 根特性、运行时、装载地址、入口和链接标记。 |
| 36 | [下游变更](downstream.md#版本与边界)与[验收汇总](../../scripts/acceptance_report.py) | 列出条款变化。按源码摘要、提交、运行编号和尝试次数合并离线与 CI 结果。 |

从框架根运行 `python3 -B -m unittest scripts.tests.test_profiles` 复查反例。第 34 阶段的 13 步与原有六组 76 项分别计数。13 步包含跨架构构建、I²C 驱动、BLE 控制器、被动扫描、发起连接、Central 探针、DP 外设、裸机、长包、FreeRTOS、I²C0 探针、OTA 接收器及 SRAM 向量。安装目标与准备内核独立执行。多行构建命令检查退出码。第 37 阶段为直接运行的 Cargo 测试增加逐条命中检查。

更新多行步骤时先核对工作目录、命令、循环输入、出错退出和末行回执。DEVICE_STEPS 记录去掉首行列表前缀及块末空白后整个步骤的 UTF-8 SHA-256。受检命令在工作流中只能出现一次，复制步骤后去掉编号仍要拒绝。分别检查改动前后的命令，复跑该步及缺失、重复、跳过和替换反例，再按维护流程更新指南锁。用例变动时逐套核对名称与数量，单独复核摘要，禁止用本轮输出自动批准新的基准。

第 35 阶段保留 FR8026D 引导、无线 SRAM 和维护 XIP 三种布局。FR8029D 复用原有 GATT 镜像读取器。ELF 核对只适用于这组未剥离的参考产物。变更链接布局时对照链接脚本和独立板图，复核装载范围、异常索引、初始化数据、MSP、任务栈、内核函数、调度和唤醒向量。FR8026D 维护地址仅限离线合成板图，不能用作产品配置。Central 静态检查不签发链接回执。具体板型和实机执行仍需独立取证。

### 合并本地与远端验收

先运行下文的 `make doctor`，准备好离线工具、依赖和公告库。在框架根执行下列命令，保存本地检查结果和日志。目录放在忽略区，不能加入公开索引。

~~~sh
mkdir -p target
out=$(mktemp -d target/acceptance.XXXXXXXX)
python3 -B scripts/acceptance_report.py local > "$out/local.json" 2> "$out/local.log"
~~~

本地任务固定为 check、build、external-product、sdk-switch、sdk-sanitize、power-replay、guide-tests、supply-chain、secrets。忽略继承的 Make 预览与覆盖选项，固定目标并沿用通过预检的 Python 解释器。九项本地任务只统计各命令退出码，内部用例是否跳过另查日志。核对检查前后的提交及非忽略源码摘要。提交前结果只能用于文件集合与内容均未改变的候选。三项 CI 各自生成带链接的执行摘要。推送后在匹配的干净检出中，仅合并 push 触发的运行。PR 的合并检出需另验。将同一次 GitHub Actions 尝试的运行元数据和三个独立作业的 GitHub REST JSON 放到同一私有目录，分别命名为 run.json、offline-regression.json、device-regression.json、mac-probe-regression.json。同时保存同一尝试的两份原始作业日志 offline-regression.log 和 device-regression.log，保留 GitHub UTC 时间戳，每份最多 32 MiB。使用已有的可信导出，工具不联网、不获取凭据。

~~~sh
python3 -B scripts/acceptance_report.py report "$out" --branch main > "$out/report.md"
~~~

检查命令退出码。作业缺失、跳过、失败或缺本地结果时标记未验并返回非零。提交不同、混用重跑批次或源码摘要不同则拒绝合并。部分重跑不能借用旧尝试补齐。摘要不认证导出来源，保留对应 CI 链接及日志。专项明细由两份日志生成。缺失或不匹配时总评不能通过。硬件验收和 MH1902T 独立 P1 不在报告通过范围内。

## 第三十七至第三十九阶段

| 阶段 | 入口 | 通过条件 |
| --- | --- | --- |
| 37 | [设备用例](../../scripts/ci_cases.py)与[日志核对](../../scripts/ci_details.py) | 每条直接测试命令独立核对套件、名称、数量和延后项。专项摘要匹配实际 Miri、QEMU 和模型故障输出。 |
| 38 | [架构属性](../../scripts/profile_checks.py)与[环境预检](../../scripts/doctor.py) | FR802x 参考镜像通过 MOD-10。离线环境具备所选检查所需工具和输入。 |
| 39 | [汇总](../../scripts/acceptance_report.py)与[升级](downstream.md#条款变更清单) | 核对推送分支、准备步骤和作业日志。同步审阅规范、接口、默认功能与工具变更。 |

从框架根执行 `python3 -B -m unittest scripts.tests.test_verification scripts.tests.test_profiles` 快速检查反例。修改后运行 `make skills boundary python-tests` 及受影响的工作流步骤。

### 测试与专项日志

第 34 阶段的六个含 Rust 测试的步骤与 FR8029DP 独立步骤合计 21 条直接命令。原有构建、静态检查及另有校验器的脚本保留各自判据。使用 pipefail 同时检查 Cargo 和校验器。按套件顺序分别排序成功名和忽略名，使用无额外空白的 JSON 数组计算 SHA-256，另存套件数、通过数和允许延后的名称。允许基准中列出的空套件，整条命令必须有通过项。五次延后来自三项 ARM 夹具用例，实际运行另查对应的 OTA 步骤。调整用例时人工比较新旧输出，复核增删、改名及延后原因，再更新清单和步骤摘要。

FR8029DP 的 `psram` 步骤由[工作流检查](../../scripts/assurance.py)独立核对 15 处循环的变量、取值和顺序，包含裸机的空参数、FreeRTOS、显示、背光、GATT 角色、时序、槽位与代次。另核对整个步骤的摘要，防止循环保留而实际构建使用固定参数。调整矩阵时先复核组合与命令，补反例并重跑该步骤，再更新步骤摘要和指南锁。执行验收还需该步骤成功及 `ota_dp`、`dp` 两项回执。

汇总默认要求 main，可用 `--branch` 指定其他推送分支。检出、Python 环境及其他关键准备步骤和业务步骤均按名称及顺序检查，自动生成的收尾步骤不按固定数量判断。两份原始日志各需一条由执行回执打印的提交、运行、尝试和作业标记。核对 refs/heads 分支、独立命令区间、专项步骤时间和回执步骤的标记位置及时间，再逐项检查 Miri 回调、裸机和 FreeRTOS 各一次启动、各九项 SDK 回放以及 17 项模型故障。旧日志可单独回放解析，不得补造标记用于提交验收。报告不复制原始日志或私有路径。

### 离线环境

在框架根运行 `make doctor PYTHON=python3`。预检本地九项任务的工具、ARM 目标、锁定工作区依赖、公告缓存和干净的内核检出。优先使用 FREERTOS_KERNEL_DIR，否则查找 devices/target/fr8029d-freertos/kernel。缺少必需项时 local 在首个 Make 任务前退出。预检仅核对可见性、版本及依赖解析，仍需实际构建、内核原件检查和依赖审计。运行 `make doctor-strict` 时另要求 RISC-V、Unicorn、提供 mps2-an385 的 QEMU 和固定日期的 Miri 与 rust-src。普通预检对缺少的专项条件显示 DEFERRED。预检不下载依赖，不启动模拟板。
