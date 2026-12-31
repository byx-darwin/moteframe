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
  对照[阶段 0 清单](../../scripts/probes/migration-baseline.json)、[阶段 1 差异](../../scripts/probes/migration-runtime.json)和
  [阶段 2 差异](../../scripts/probes/migration-build.json)，逐项匹配才通过。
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
串口入口只区分路由，收发逻辑仍在参考固件回放中验证。
[源码边界检查](../../scripts/check_boundary.py)只允许此二进制文件的已核对内容实例化启动汇编。
修改入口后须单独复核文件、目标 ABI、汇编和向量路由，再更新边界摘要和资源清单。
当前用受控路径重定位。独立样例的普通依赖声明须包括 `mh1902t-rt`，仅构建依赖不计。
另有独立探针验证内核构建包和调度器链接。完整的 FreeRTOS 运行时接入、固定 Git 版本接入和产品验收留待后续阶段。
负例只在临时目录构造，任何意外成功、丢失编译器或诊断不匹配都会导致检查失败。

| 探针 | 当前可观察结果 |
| --- | --- |
| 缺少模式、互斥模式并开、模拟模型启用 UART、错误目标、未指定内核 | 现有构建脚本分别拒绝并给出对应原因 |
| 独立应用把参考工程作为普通依赖 | 最终链接分别找不到 `Reset`、`Uart1Irq`、`Uart2Irq`、`start_scheduler`。每次只要求一个真实定义，链接器警告视为错误，不运行该程序 |
| C 桥接头 | 在隔离工作区完成调度器最终链接，再加入同名本地桥接头，必须因遮蔽被拒绝 |

启动与中断入口由当前固件的二进制目标提供。FreeRTOS 的 Rust 外部声明可见，但该目标的链接参数
不会自动为外部应用提供内核对象。后续公开适配层落地时，逐项用对应正例替换缺口探针，保留非法输入检查。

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
  指纹按仓库相对路径和实际字节覆盖已跟踪及未忽略的新文件，排除阶段 0 清单、阶段 1 差异及派生的
  `embedded-skills.lock.json`，避免循环引用。采集前后仍核对包含这三份文件的完整指纹。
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

保留当前检出位置，用与阶段 1 差异清单匹配的公开源码和工具链先采集本地对照，再在同一位置重新构建。
`--record` 只向仓库外的新文件写入记录，不能据此判定通过。

```sh
control=$(mktemp -d)
python3 -B -m scripts.migration_baseline --record "$control/before.json"
python3 -B -m scripts.migration_baseline --against "$control/before.json"
```

`--against` 先核对本地对照的公开源码指纹、采集脚本、框架基点、内核、输入、工具和配置。
与阶段 1 预期相比，只有两种镜像摘要及 FR8029DP 扫描版的加载量、段和节记录允许因路径不同而变化。
随后用全新构建逐项匹配本地对照，所有摘要和布局都要相同。通过只表明该位置可重复构建。
固定目录的严格比对仍用 `make migration-baseline`。不要提交本地对照、镜像、编译日志或个人路径。
