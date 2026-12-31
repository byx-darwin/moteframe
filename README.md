# MoteFrame（微构）

**面向小型嵌入式设备的模块化 Rust 基础框架。**

Modular Rust foundations for small embedded devices: portable interfaces,
allocation-free graphics, display transport, bounded buses, storage views and BLE value handling.

源码仓库：[byx-darwin/moteframe](https://github.com/byx-darwin/moteframe)。
采用 Apache-2.0 开源许可证。

当前 `main` 包含 **0.2.0 源码候选**：类型化颜色接口、UI 配置、资源版本、
可裁剪功能及刷新恢复，以及只读存储视图、BLE 通知校验和接收写缓冲。
MoteFrame 通用 crate 的 Cargo 版本为 `0.2.0`，保持 `publish = false`；
接入时使用仓库源码，尚未发布到 crates.io。本版本包含源 API 变更，
从 0.1 迁移请参阅[颜色类型迁移指南](docs/color-types.md)。

**MoteFrame 已进入稳定维护阶段。** 优先修复已确认的缺陷，按实际产品或芯片接入需求扩展功能。
[Agent 开发规范](docs/standards/README.md#稳定维护)冻结在 V1.0。下游仍需固定源码提交，按实际硬件和选用功能验收。
下游可[独立接入通用 Agent 技能](docs/skill-distribution.md)，按产品锁文件选择技能，离线核对完整提交和项目入口。

阶段 A 本地验收使用基于 `5872af702024c0fa41c13609106e91352797f48a` 的候选工具，
从该提交独立检出公开源码。在 macOS 禁网环境下，Codex 发现 18 个框架技能和 1 个合成产品技能，
105 处相对引用均可解析，其中 83 处指向技能目录外。错版、内容漂移、同名冲突和旧链接均在离线回归中拒绝。

阶段 B 用同一公开提交和本地候选工具生成独立 ZIP。重复导出全量包字节一致，许可与来源文件按原文保留。
在 macOS 禁网环境下，独立安装器以空 PATH 安装普通文件并在合成产品搬迁后复核。
Codex 分别发现全部 18 个和指定的 2 个框架技能，两次都保留 1 个产品技能。
全量包 105 处入口引用和 1,312 处参考文档引用均可解析。错版、摘要不符、缺少归属文件和同名冲突均被拒绝。
另用合成产品复验嵌套重名和写入失败后的重试。以上为主机验证。尚未实测原生 Windows 或其他宿主。

[离线验收报告](docs/plans/2026-12-16-moteframe-test-matrix.md#17-离线验收报告) · [已知缺陷与待验证场景](docs/plans/2026-12-16-moteframe-test-matrix.md#已知缺陷与待验证场景) · [框架场景统计](docs/plans/2026-12-16-moteframe-test-matrix.md#框架场景统计)

## 组件

| Crate | 职责 |
| --- | --- |
| [moteframe-core](crates/moteframe-core/README.md) | `Display::Color`、几何、GPIO／延时／`ReadAt`、HAL 桥接与共享 SPI 资源取回 |
| [moteframe-display](crates/moteframe-display/README.md) | 通用 DCS 地址窗口、RGB565 分块写入，独立和共享 SPI 传输 |
| [moteframe-ui](crates/moteframe-ui/README.md) | 类型化绘图与配置、可选布局／刷新／差分／节流、资源版本和恢复 |
| [moteframe-i2c](crates/moteframe-i2c/README.md) | 软件 I²C 指针读取、STOP 检查与资源取回，可选硬件控制器接口 |
| [moteframe-storage](crates/moteframe-storage/README.md) | 基于 `ReadAt` 的切片数据源、借用适配与有界只读范围视图 |
| [moteframe-ble](crates/moteframe-ble/README.md) | 通知容量／目标校验、后端入队边界和完整接收写的单槽缓冲 |
| [moteframe-assets](crates/moteframe-assets/README.md) | 使用调用方 reader／scratch 的多颜色 raster 和字形解码 |
| [moteframe-input](crates/moteframe-input/README.md) | 可配置按键／单触点手势状态机、有界事件队列 |

```text
application + board adapters (separate from the portable crates)
  ├── moteframe-ui ────────── embedded-graphics
  │       └── moteframe-core ── embedded-hal
  ├── moteframe-display ─────── moteframe-core + embedded-hal + embedded-graphics-core
  ├── moteframe-i2c ─────────── open-drain pins + delay or a board controller
  ├── moteframe-storage ─────── moteframe-core::ReadAt
  ├── moteframe-ble ─────────── caller-supplied GATT notification backend
  ├── moteframe-assets ──────── moteframe-core::ReadAt + embedded-graphics-core
  └── moteframe-input ───────── normalized samples + monotonic microseconds
```

所有库均为 `no_std`、无堆、禁止 unsafe。主机示例和测试使用 `std`。
产品业务、具体板级引脚、芯片寄存器、BLE 栈／射频实现、具体 Flash 驱动、产品持久化与算法、
原机素材及厂商资源不在通用库范围内。通用存储／BLE 模块由固件按依赖选择，不要求 UI 使用它们。
显示初始化序列和电气时序由调用方提供。

本仓库的独立设备工程提供 FR8029D 的裸机和 FreeRTOS 构建入口，直接引用这里的通用 crates。[设备工程](devices/README.md) · [FR8029D 的 BLE 架构](devices/firmware/fr8029d-bringup/README.md#fr8029d-的-ble-架构)

FR8029D 裸机和 FreeRTOS 均可在构建时选择标准短包或最高 251 字节的 BLE 长包。两档都提供 20 字节回显和 SDK v0.3.6 的 FFF0 服务。[固件开关、打包命令与内存对比](devices/firmware/fr8029d-bringup/README.md#可选的-251-字节长包)

## 架构范围与平台适配

MoteFrame 通过通用接口与芯片和板级实现衔接。通用库的固定 ARM 验证目标为 Cortex-M33，各设备工程另行验证对应的芯片和运行时。

| 平台范围 | 当前状态 |
| --- | --- |
| 主机环境 | 用于单元测试、离线绘图及工具检查 |
| Cortex-M33（`thumbv8m.main-none-eabi`） | 通用库交叉编译、Clippy、功能组合消费者和内存／链接探针，另有 FR8029D 裸机与 FreeRTOS 构建 |
| MH1902T（`thumbv7m-none-eabi`） | [GPIO 与 PA2 PWM2](devices/firmware/mh1902t-bringup/README.md#gpio-与-pa2-pwm2)、[PC0、PC1 边沿计数](devices/firmware/mh1902t-bringup/README.md#pc0-与-pc1-边沿计数)、[PC4、PC5 外部 ADC](devices/firmware/mh1902t-bringup/README.md#pc4-与-pc5-外部-adc) 和 [PB0、PB1 分步 I²C0](devices/firmware/mh1902t-bringup/README.md#pb0-与-pb1-分步-i²c0) 支持离线验证，默认保留 JTAG。裸机与 FreeRTOS 共用 [UART1](devices/firmware/mh1902t-bringup/README.md#uart1-中断收发) 和 [UART2](devices/firmware/mh1902t-bringup/README.md#uart2-中断收发) 中断驱动，两路默认关闭，可单开或同时启用。两版均通过 UART2 [离线回归与故障注入](devices/firmware/mh1902t-bringup/README.md#uart2-离线验收)及 UART0 实机心跳验证。FreeRTOS 实机已验证 [UART1 双向通信](devices/firmware/mh1902t-bringup/README.md#uart1-实机验收)、[UART2 在 JP4 上与串口屏双向通信](devices/firmware/mh1902t-bringup/README.md#uart2-实机验收)和 [UART2 经外挂蓝牙模块的 5 字节双向透传](devices/firmware/mh1902t-bringup/README.md#uart2-蓝牙双向透传实测) |
| 其他目标 | 交叉编译和实机验证范围以各设备工程的记录为准 |

[MH1902T 启动包](devices/runtimes/mh1902t-rt/README.md)提供复位入口、向量表和链接段模板。
[独立消费者](examples/external-mh1902t/README.md)在四种 UART 组合下分别构建芯片库和裸机 ELF。
`make migration-baseline` 保留阶段 0 清单，逐项复核 18 组 MH1902T 和 9 组 FR 参考构建及 10 项预期拒绝。
[主机构建包](devices/runtimes/freertos/README.md)为 MH1902T 统一校验并编译 ARM_CM3 内核。
[设备运行时](devices/runtimes/freertos-runtime/README.md)提供静态任务、延时、调度和中断通知。
裸机不引入这两个包。FR 系列保留原构建入口和 CM33 端口。
[UART 中断层](devices/runtimes/mh1902t-uart-irq/README.md)按路启用，统一静态队列访问、NVIC 和故障隔离。
最终固件提供中断入口并决定恢复策略。运行 `python3 -B -m scripts.uart_probe`，可离线核对
裸机和 FreeRTOS 各三组独立消费者的收发及故障隔离。

框架维护通用接口和可复用实现，不预先为每种芯片补齐板级代码。具体适配放在使用
MoteFrame 的设备工程中；有明确平台需求时，再补充该平台的编译与验证覆盖。
适配过程中发现的通用接口缺口，可在框架中完善。

| 设备工程负责 | 接入方式 |
| --- | --- |
| 启动、时钟、内存与中断 | 配置芯片 HAL、启动代码和链接脚本，不放入通用运行库 |
| SPI、GPIO 与延时 | 包装为 `SpiWrite`、`OutputPin`、`DelayMs`；共享 SPI 路径使用 `embedded-hal` 总线接口 |
| 显示屏 | 兼容 RGB565 DCS 的屏幕可复用 `SpiPanelBus`／`SharedPanelBus` 与 `DcsDisplay`，由设备工程提供初始化序列；其他屏幕实现 `Display` |
| 外部资源（按需） | 实现 `ReadAt`，并提供资源内容、元数据及版本 |
| 帧间隔时钟（按需） | 启用 `frame-pacing` 后，为 `draw_timed` 提供有界、单调的微秒时钟 |

标准 `embedded-hal` 1.0 对象可通过 `moteframe_core::hal` 中的 `HalSpiBus`、
`HalOutputPin`、`HalDelay` 桥接，支持持有或借用。`HalSpiBus` 对每次写入尝试一次
flush，保留首错；它包装 SPI 总线，不包装已自行管理 CS 的 `SpiDevice`。
共享总线新增 `try_device`，失败时返还原 CS；显式资源取回与重建流程见
[core 扩展与资源核算](docs/core-extensibility.md)。

软件 I²C 接入可使用 `NormalAddress7`（`0x08..=0x77`）和 `read_checked`，在指针阶段和
最终阶段 STOP 后额外检查实际 SCL／SDA。原 `read` 保持 STOP 分隔和输出释放语义；
`read_normal` 只增加普通地址约束。`try_new` 失败保留引脚／延时，`into_parts` 无 I/O
取回资源。通过调用的方法选择能力，无需新增 feature 开关。使用示例、错误处理、
有限等待义务及实测 Flash／局部栈帧见 [I²C 扩展与资源成本](docs/i2c-extensibility.md)。

硬件 I²C 打开 `moteframe-i2c/controller`，由板级后端提供 `write`、`read`、重复起始的
`write_read` 和显式 `recover`。FR8029D 的接线与验证状态见 [I²C0 构建与验收](devices/firmware/fr8029d-bringup/README.md#m4-i2c0-硬件后端)。

SPI 适配必须在返回前完成实际传输、提供有限等待并如实返回错误；底层使用 DMA
时也须满足同步完成约定。芯片、屏幕和接线的具体电气行为由设备工程验证。

安装相应 Rust target 后，可覆盖默认构建目标。例如以下命令用于检查
`thumbv7em-none-eabi` 的库构建与 lint，目标须按实际芯片及浮点配置选择：

```sh
rustup target add thumbv7em-none-eabi
make build TARGET=thumbv7em-none-eabi
make lint TARGET=thumbv7em-none-eabi
```

`TARGET` 覆盖 Makefile 的目标库构建和 Clippy。功能组合消费者与资源探针固定使用
`thumbv8m.main-none-eabi`。新平台需另行验证库和板级驱动，并重新核算内存、栈和硬件时序。

## 支持的颜色类型

通用接口通过 `Display::Color` 关联逻辑颜色；UI 使用原生颜色的 `Tile<C>` 和工作区，
具体显示驱动负责编码。当前已有离线测试覆盖的颜色类型如下：

| 颜色类型 | 表达能力 | UI 层支持 |
| --- | --- | --- |
| `Rgb565` | 16 位彩色，红／绿／蓝分别为 5／6／5 位 | 配置、绘图、刷新与差分 |
| `Rgb888` | 24 位真彩色，RGB 各 8 位 | 配置、绘图、刷新与差分 |
| `Gray8` | 8 位灰度，256 级 | 配置、绘图、刷新与差分 |
| `BinaryColor` | 黑白／开关两种颜色 | 配置、绘图、刷新与差分 |
| 自定义颜色 | 由调用方定义颜色语义；已有非 Default 类型测试 | 满足相应接口约束后使用 |

配置状态 `UiState<C>` 要求颜色满足 `Copy + PartialEq`；实际绘图还要求实现
`embedded-graphics` 的 `PixelColor`。无需实现 `Default` 或 `IntoStorage`。
颜色类型由泛型参数确定，无需开启对应颜色的 Cargo 功能。

**显示驱动支持范围**：仓库自带的 DCS 驱动目前只输出 RGB565，完成 MSB-first 字节编码。
RGB888、灰度或单色屏需要对应的 `Display` 驱动适配；上表的 UI 离线覆盖不代表
这些物理屏幕已经完成驱动或实机验证。

## 绘图缓冲

`StreamTarget::new` 默认使用 32 像素缓冲；自定义容量使用
`StreamTarget::<_, 8>::with_run`，有效范围为 1..=65535，由编译期检查。
流式绘图缓冲与刷新工作区分别由调用方核算；减小刷新块不会缩小已声明的数组。

## UI 配置与刷新

`UiSettings<C>` 描述候选设置，`UiState<C>` 持有通过校验的设置和逻辑尺寸，
`UiContext` 为整帧提供稳定的设置与资源视图。调色板显式提供五种角色颜色；
布局默认 gap／padding 为 0，显式绘图参数优先于配置默认值。

| Cargo 功能 | 默认启用 | 提供能力 |
| --- | --- | --- |
| `layout` | 是 | 布局设置、padding、栈式布局 |
| `refresh` | 是 | 小块刷新、dirty 区域、`RefreshSession` 和显示绑定恢复 |
| `damage` | 是 | 差分刷新辅助；同时启用 `refresh` |
| `frame-pacing` | 否 | 微秒时钟驱动的帧间隔控制；同时启用 `refresh` |

使用 `default-features = false` 可仅保留基础绘图、配置与资源接口。
关闭功能会同时移除相应字段和 API，不保留隐藏的 dirty 或调度状态。
Cargo 功能会在整个依赖图中合并。

- **配置更新**：候选整体校验后才提交；返回 `Unchanged`、`PolicyOnly` 或
  `FullRedraw`。校验失败保留原状态；样式或资源变化请求整屏重绘。
- **资源版本**：`ResourceView` 校验目录元数据，`ResourceKey` 使用集合与修订号
  标识内容。内容、度量或索引改变须换键；内容身份和格式由提供者保证。
  仓库未提供生产 Flash、codec 或缓存实现。
- **刷新与恢复**：`RefreshSession` 独占借用 state 和实际工作区。
  `DisplayBinding` 使用调用方维护的非复用 generation；尺寸或代次变化会锁定
  `NeedsRebind`，须经有效的 `try_rebind` 恢复并请求整屏重绘。
- **失败与后续请求**：scene、显示写入或 service 失败保留完整本轮请求。
  service 通过 `DeferredInvalidation` 登记后续请求，帧后合并，单次调用最多处理一帧。
- **可选节流**：`draw` 签名不随功能合并改变；开启帧间隔后使用 `draw_timed`。
  普通 `draw` 遇到需节流的 dirty 工作返回 `ClockRequired`；失败的帧开始也计入间隔。

完整契约与接入示例见 [UI 配置设计](docs/ui-configuration.md)和
[实现及内存核算](docs/ui-configuration-implementation.md)。低层显式绘图、布局和
刷新接口仍可单独使用，无需统一迁移到 session。

### 省 RAM 编译开关

受维护的 [独立应用示例](examples/ui-low-memory/README.md) 已提供完整、可运行的装配：
它自带 `[workspace]` 和锁文件，以相对路径依赖框架，禁止发布，不需要板级驱动即可做
主机验证和 ARM 库构建。应用拥有 `ui-low-memory = []`，默认功能为空；库的 feature、
默认接口以及 `StreamTarget::new` 的 RUN=32 保持不变。

唯一的容量常量同时控制**实际数组**与流式 RUN：

```rust
const UI_PIXELS: usize = if cfg!(feature = "ui-low-memory") { 8 } else { 32 };
let mut scratch = [palette.background(); UI_PIXELS];
let mut session = RefreshSession::new(&mut state, &mut scratch, RefreshSettings::new())?;
// 流式路径：StreamTarget::<_, UI_PIXELS>::with_run(&mut display)
```

该片段由固件提供 `state` 和 `palette`；完整类型、配置及错误处理见示例。
Auto 采用实际容量；`Fixed(UI_PIXELS)` 可用，更大的 Fixed 返回 `WorkspaceTooSmall`。
只调小刷新块上限不会缩小已声明的数组。

从**本仓库根目录**运行两档主机验证与 Cortex-M33 库构建：

```sh
cargo test --manifest-path examples/ui-low-memory/Cargo.toml --offline --locked
cargo test --manifest-path examples/ui-low-memory/Cargo.toml --offline --locked --features ui-low-memory
cargo build --manifest-path examples/ui-low-memory/Cargo.toml --release --target thumbv8m.main-none-eabi --offline --locked
cargo build --manifest-path examples/ui-low-memory/Cargo.toml --release --target thumbv8m.main-none-eabi --offline --locked --features ui-low-memory
```

新环境先显式运行 `cargo fetch --manifest-path examples/ui-low-memory/Cargo.toml --locked`。
也可用 `python3 scripts/check_ui_low_memory.py` 自动执行并比较两档最终图像。
在**固件工程**加入同名应用 feature、真实数组与 RUN 选择后，则在固件根目录运行：

```sh
cargo build --release --target thumbv8m.main-none-eabi --offline --locked
cargo build --release --target thumbv8m.main-none-eabi --offline --locked --features ui-low-memory
```

Cargo feature 在同一依赖图中会合并；其他依赖开启的 UI 功能不会被本应用的
`default-features = false` 关闭。应用级开关只控制本应用的容量，两档必须分别构建；
`--all-features` 不能替代默认档测试。

真实 RGB565 scratch 从 64 B 缩到 16 B。历史固定离线消费者的 UI 对象预算为
144／96 B，局部帧为 288／240 B；这些不是当前示例或任意固件的固定占用。工作区和
局部帧是不同口径，不能相加作为整机最坏栈。相同 64×8 图像的 write／service 各为
16／64 次，不表示耗时恰为四倍。历史测量条件、功能合并影响和硬件限制见
[UI 内存档位验证](docs/ui-memory-profiles.md)。

## 存储与 BLE 配置和接入

两个模块由**设备／固件工程**按依赖选择，目前没有芯片专用 feature，也尚未发布到
crates.io。下面固定到已验证的源码提交；已有依赖和 `[features]` 时合并条目，保留原默认项：

```toml
[dependencies]
moteframe-core = { git = "https://github.com/byx-darwin/moteframe", rev = "23b049d8c9dfa62c5d74855e430e0ec1979c05ca", optional = true }
moteframe-storage = { git = "https://github.com/byx-darwin/moteframe", rev = "23b049d8c9dfa62c5d74855e430e0ec1979c05ca", optional = true }
moteframe-ble = { git = "https://github.com/byx-darwin/moteframe", rev = "23b049d8c9dfa62c5d74855e430e0ec1979c05ca", optional = true }

[features]
storage = ["dep:moteframe-core", "dep:moteframe-storage"]
ble = ["dep:moteframe-ble"]
```

这里的 `storage`／`ble` 是固件自己定义的开关。以下代码模块已使用对应 `cfg`，默认不启用；
在**固件根目录**分别选择模块，以 Cortex-M33 为例：

```sh
cargo build --release --target thumbv8m.main-none-eabi --features storage
cargo build --release --target thumbv8m.main-none-eabi --features ble
cargo build --release --target thumbv8m.main-none-eabi --features storage,ble
```

首次准备 Git 依赖与固件锁文件需要网络；准备后可附加 `--offline --locked`。
只使用 BLE 时无需启用 storage／core；storage 的 core 依赖用于复用 `ReadAt`，也便于固件导入该 trait。

### moteframe-storage：存储数据源与资源分区

实际 Flash／存储适配器在设备工程实现 `moteframe_core::ReadAt`：

| 方法 | 适配器负责 |
| --- | --- |
| `capacity() -> u32` | 返回可访问字节数 |
| `read_exact(offset, out)` | I/O 前验证完整范围，在有限时间内精确读取，保留原始错误 |

实现后可借用数据源建立分区视图。示例窗口起点 `0x1000`、长度 `0x4000`，要求数据源初始容量
至少为 `0x5000`；窗口偏移 0 映射到后端偏移 `0x1000`。按设备资源布局替换这两个参数：

```rust
#[cfg(feature = "storage")]
pub mod storage_example {
    use moteframe_core::ReadAt;
    use moteframe_storage::{RangeError, ReadError, ReadRef, ReadWindow, SliceSource};

    pub fn read_asset<R: ReadAt>(
        flash: &mut R,
        out: &mut [u8],
    ) -> Result<(), ReadError<R::Error>> {
        let mut assets = ReadWindow::new(ReadRef::new(flash), 0x1000, 0x4000)
            .map_err(|error| ReadError::Range(*error.error()))?;
        assets.read_exact(0, out)
    }

    // 已有字节切片时，无需 Flash 适配器。
    pub fn read_slice(bytes: &[u8], out: &mut [u8]) -> Result<(), RangeError> {
        let mut source = SliceSource::new(bytes)?;
        source.read_exact(0, out)
    }
}
```

`ReadRef` 只借用原对象，成功或失败返回后调用方仍持有 Flash。直接拥有 source 时，构造失败可用
`WindowCreateError::into_parts()` 取回原因和原对象；窗口 `into_inner()` 也不执行读传输或恢复。
后端读错可能已部分修改输出，必须丢弃整个错误输出。当前模块只读，写入、擦除、文件系统和
产品持久化由设备工程提供。详见 [storage 契约](crates/moteframe-storage/README.md)。

### moteframe-ble：通知发送与完整接收写

设备工程为已有 BLE 栈实现 `NotificationBackend`，关联 `Target` 与原始 `Error` 类型：

| 方法 | 适配器负责 |
| --- | --- |
| `notification_capacity(target)` | 验证当前目标／订阅，返回结合 bearer、特征及栈限制的本次通知容量 |
| `try_queue_notification(target, value)` | 再次核对身份、订阅与容量，完整复制或接受数据，返回原始 SDK 错误 |

`Target` 应区分连接代次、特征／数据库身份和适用 bearer；重连时不能只复用旧裸句柄。
容量在查询与提交之间可能改变，后端必须在提交时复核。适配器的两个方法都必须有限完成。
下面的函数接收设备已经实现好的后端，不假设任何厂商 SDK：

```rust
#[cfg(feature = "ble")]
pub mod ble_example {
    use moteframe_ble::{
        CheckedNotifier, NotificationBackend, NotificationRef, NotifyError,
        QueueAccepted, WriteBufferError, WriteMeta, WriteSlot,
    };

    // 仅控制接收 payload 数组，另有目标／长度等元数据。
    pub const RX_BYTES: usize = 32;

    pub fn notify<B: NotificationBackend>(
        backend: &mut B,
        target: B::Target,
        value: &[u8],
    ) -> Result<QueueAccepted, NotifyError<B::Error>> {
        let mut tx = CheckedNotifier::new(NotificationRef::new(backend));
        tx.try_notify(target, value)
    }

    pub fn new_receive_slot<T: Copy>() -> WriteSlot<T, RX_BYTES> {
        WriteSlot::new()
    }

    // 从 SDK 的完整、已提交写事件回调调用；不接收待提交片段。
    pub fn on_committed_write<T: Copy>(
        slot: &mut WriteSlot<T, RX_BYTES>,
        target: T,
        value: &[u8],
    ) -> Result<(), WriteBufferError> {
        slot.push(target, value)
    }

    // 由业务循环消费；有事件时仅 output[..meta.length] 是本次有效数据。
    pub fn take_received<T: Copy>(
        slot: &mut WriteSlot<T, RX_BYTES>,
        output: &mut [u8],
    ) -> Result<Option<WriteMeta<T>>, WriteBufferError> {
        slot.take_into(output)
    }
}
```

固件持有 `new_receive_slot::<Target>()` 返回的槽，在 SDK 完整写事件中调用
`on_committed_write`，再在业务循环调用 `take_received`。跨中断／任务访问时，固件提供同步。
`RX_BYTES` 可按业务改为 8、64 等；槽满、值超长、输出不足会报错，不会截断或覆盖旧事件。
输出不足时槽和输出都保留，成功取出后清槽；它是单槽而不是多消息队列。

通知返回 `QueueAccepted` 只表示后端已接受输入、切片可复用，不表示空口完成或对端确认。
通知长度由当前目标容量决定，`RX_BYTES` 不控制通知容量或整个 BLE 栈的 RAM；包装器不自动
分包或重试。需要拥有后端时可使用 `CheckedNotifier::new(backend)`，之后用 `into_inner()`
取回原对象，无隐式发送或恢复。详见 [BLE 契约](crates/moteframe-ble/README.md)和
[设计、兼容与资源证据](docs/portable-modules.md)。

## 素材和输入（源码候选）

新增模块独立选择，现有 core/UI 不反向依赖它们。`moteframe-assets::Raster<F>`
只保存几何和编码描述；读取复用 `ReadAt`／storage 窗口，字节 scratch 和原生颜色输出
由调用方提供。支持 RGB565 BE/LE、RGB888、Gray8、0/1 单字节单色及自定义颜色。
`Glyph` 只补字形定位参数；没有内置字库、原厂素材、压缩或第二套资源版本。
UI 继续使用现有 ResourceKey/Metadata/View；不可变目录与可变 reader 分开持有。

`moteframe-input` 不依赖屏幕、总线或 BLE。调用方提供尺寸、去抖／长按／滑动阈值，
输入标准化按键或 Down/Move/Up/Cancel。时间统一为同一启动代次内的单调微秒。
队满、时钟回退、非法坐标或顺序不提交状态，调用方保留并先重试失败样本；
实际 N 槽队列不覆盖已有事件。硬件寄存器、坐标映射和页面动作继续由设备工程提供。

字节／事件容器的 Debug 只输出元信息，不展开载荷或 provider；逻辑删除不承诺安全擦除。
完整完成语义、背压／不确定错误和恢复边界见[公共契约](docs/public-contracts.md)，
组合测试与内存口径见[assets/input 验收](docs/assets-input.md)。本轮修改尚未作为发布版本提供。

## 本地开发

仓库固定 Rust 1.100.1，编译需要 rustfmt、Clippy、`thumbv8m.main-none-eabi` target、Python 3.9+ 和 Make。公共库、设备组件、固件和独立示例的最低 Rust 版本均为 1.100.1。[固件大小与栈预留对照](docs/rust-1.100.1-evaluation.md)
首次准备整仓检查时，为各工作区显式预取锁定依赖。固件和示例的传递依赖也在 `make assurance` 中核对。
依赖已备齐时，跳过本段联网准备，直接运行后面的离线命令。

```sh
for manifest in Cargo.toml devices/Cargo.toml devices/runtimes/Cargo.toml devices/firmware/*/Cargo.toml examples/*/Cargo.toml
do
    cargo fetch --locked --manifest-path "$manifest"
done
```

```sh
make cache-report    # 统计 7 个 target 的磁盘占用，合计超过 3 GiB 时提示复查
make cache-prune-dry # 预览 7 天以上的增量缓存，按目录列出数量和预计释放空间
make check-lean      # 独立目录运行 check build，自动回收本轮产物
make check           # 格式、主机/ARM lint、测试、文档与边界检查
make build           # 默认 Cortex-M33 release 库，可通过 TARGET 覆盖
make example         # 生成 target/moteframe-demo.ppm，并检查实际像素
make memory          # 宿主/ARM 颜色布局、对象代码及单函数栈帧
make ui-config       # 功能组合、编译拒绝及配置内存／链接探针
make core-compat     # core 消费者、所有权拒绝与固定 ARM 体积对比
make i2c-compat      # I²C 旧接口零增量门禁及严格读取／资源取回实测
make portable        # 存储／BLE 固定消费者、布局和链接／局部帧证据
make device-foundation # 输入／UI／素材／BLE 完整离线组合、恢复／公平性与组合内存
make assets-input    # 素材／输入固定消费者、容量对照及不使用新库的链接检查
make ui-low-memory   # 持续验证应用示例的真实 32／8 像素两档
make packages        # 检查 Cargo 计划打包的文件，不发布
make supply-chain    # 依赖许可证、advisory 和依赖来源检查
make secrets         # 本地工作树密钥扫描
make hooks-install   # 安装 pre-commit / commit-msg hooks
make hooks           # 对实际源文件执行 hooks，不暂存或提交
```

日常开发用 `make check` 复用缓存；批量验收用 `make check-lean`。两者的 `build` 都构建框架 ARM 库，产品固件另行链接。
低占用模式为本轮创建独立的 `target/lean.*`，覆盖共享的 `CARGO_TARGET_DIR` 和 `CARGO_BUILD_BUILD_DIR`。
并发构建的输出互相隔离，Cargo 仍可能短暂等候用户级依赖缓存锁。
常规开发、测试及 UI、设备组合示例的子进程关闭增量编译并使用 1 级调试信息。固定资源探针和 Release 优化设置保持原样。
正常退出或检查失败后自动回收本轮目录。需要留存报告时使用常规入口。

**清理历史缓存（macOS / Linux）**

1. 运行 `make cache-prune-dry`。它只在当前工作树的 Git 管理目录写入 `moteframe-cache-preview.json`，打印各目录候选数、预计释放空间和执行命令。
2. 核对范围后复制输出的 `make cache-prune PLAN=…`。要在整仓检查成功后自动清理同一份清单，用 `make check-lean PLAN=…`。不带清单的 `check-lean` 只回收本轮产物。
3. 清单按工作树和 SHA-256 校验。清单缺失、摘要不符或工作树不符会拒绝执行。新增、指纹变化、预览或执行时忙碌的单元均跳过。再次预览会替换本工作树的清单。

仅检查 7 个构建目录内主机及 Cortex-M33 的 `debug/incremental`，单元内所有目录和文件的修改时间都须早于 7 天前。
逐个构建目录尝试获取 Cargo 锁，缺少构建锁、符号链接、未知文件与不完整会话均跳过。
按目录估算释放空间，扣除仍有硬链接引用的文件。3 GiB 只触发提示。清理后首次编译可能较慢。
实测日志、验收镜像和全片回读按 [归档规则](AGENTS.md) 保存在临时构建目录之外。
强制终止或文件替换时可能留下 `lean.*`、`.retire-*` 或 `.prune-*`，请先人工核对，后续清理不会递归删除这些残留目录。

<details>
<summary>低占用构建离线验收 · 2026-12-16</summary>

首轮以 `a3ddb93` 加本地构建工具改动、Rust 1.100.1 验证（记录 `cache-trial.8upqMvdG`）。
从空构建目录分别运行 `make check build` 和 `make check-lean`，均通过。
常规检查结束保留 1,386,232 KiB，低占用检查结束前为 1,214,660 KiB，退出后本轮目录已移除。
另验失败退出、占用锁和硬链接计量。以下为 FR8029D 的独立交叉链接，未上板。

`thumbv8m.main-none-eabi` Release，`ble-gatt-xip,ble-gatt-event-driven`，
长包加 `ble-gatt-dle`，FreeRTOS 加 `ble-gatt-freertos`。两组用相同路径和顺序，
每组首项冷构建，后续复用组内依赖。单轮耗时仅供参考。各组对应 ELF 与载荷摘要均一致。

| 配置 | 载荷 B | 常规 s | 低占用 s | XIP 加载段依次拼接的 SHA-256 |
| --- | ---: | ---: | ---: | --- |
| 裸机短包 | 68,024 | 6.71 | 6.02 | `0db893ac0f44a07043b7a10fc7d8d6f0b19934d001702451381e403d65d5e9b4` |
| FreeRTOS 短包 | 71,296 | 2.50 | 2.23 | `2b84fae14ae54e514e23bbc03b20704826b2d4c1b19cb3325bda104618eb257e` |
| 裸机长包 | 74,136 | 2.37 | 2.16 | `d643f2fb3126ddb5b4550961e5d5036c9e496a76639136691c82e1ed50ae4fa1` |
| FreeRTOS 长包 | 77,384 | 2.40 | 2.28 | `f45a8e6a93334e45e5be1da1c42019685ee16efa8bf1a75a33b7f15731a6fd77` |

**清理修复复测**（`a3ddb93` 加本地修复，记录 `cache-fix.pJib0EDQ`）。
常规 `make check build` 与 `make check-lean` 都通过。常规目录保留 1,392,320 KiB，
低占用目录回收前为 642,532 KiB，退出后为 0 KiB。这是结束时的目录占用，不代表峰值。
最终 205 项 Python 测试通过，其中 18 项为缓存回归，包括替换目录和同名文件、清单漂移、部分锁占用、共享路径覆盖与失败退出。
两个临时工程同时编译时，命令行和环境指定的共享目录均未写入。常规及低占用组分别链接以上四个固件，
每组构建目录占用 106,680 KiB。固定源码路径后，四个 ELF 和四个加载段摘要与首轮逐一相同。

跨目录复验时即使固定 Cargo 输出路径，换一个源码检出路径也得到另一组摘要，裸机长包为 74,144 B。
在该路径下常规和低占用两组的 ELF 和载荷摘要仍分别一致。复现上表摘要需同时固定源码路径、工具链和构建参数。

**复现 FR8029D 对照**　在仓库根目录运行，先将 `FREERTOS_KERNEL_DIR` 指向本地 V11.2.0 内核（`0adc196`）。
两组使用相同路径，每组从空目录开始。输出组别、运行时、包型、秒数、载荷字节数、ELF 和载荷 SHA-256。
用 `du -sk` 记录每组结束时的 KiB。退出后移除本次临时目录。独立 Release 固件占用与整仓检查分开统计。

```sh
python3 -B - <<'PY'
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from time import monotonic
import os, subprocess, sys

fw = Path("devices/firmware/fr8029d-bringup")
sys.path.insert(0, str(fw / "tools"))
from gatt_notify_memory import inspect_image

assert "FREERTOS_KERNEL_DIR" in os.environ
reference = {}
Path("target").mkdir(exist_ok=True)
with TemporaryDirectory(dir="target") as tmp:
    out = Path(tmp).resolve() / "build"
    for group in ("base", "lean"):
        env = dict(os.environ, CARGO_NET_OFFLINE="true", CARGO_TARGET_DIR=str(out))
        for key in ("CARGO_INCREMENTAL", "CARGO_PROFILE_DEV_DEBUG",
                    "CARGO_PROFILE_TEST_DEBUG", "CARGO_BUILD_BUILD_DIR"):
            env.pop(key, None)
        if group == "lean":
            env.update(CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="1",
                       CARGO_PROFILE_TEST_DEBUG="1")
        for packet in ("short", "long"):
            for runtime in ("bare", "rtos"):
                features = "ble-gatt-xip,ble-gatt-event-driven"
                if packet == "long":
                    features += ",ble-gatt-dle"
                if runtime == "rtos":
                    features += ",ble-gatt-freertos"
                start = monotonic()
                subprocess.run(["sh", str(fw / "build-radio.sh"), "--offline",
                                "--features", features], env=env, check=True)
                elapsed = monotonic() - start
                elf = (out / "thumbv8m.main-none-eabi/release/fr8029d-ble-adv").read_bytes()
                payload = b"".join(data for _, data in inspect_image(elf, xip=True).loads)
                hashes = sha256(elf).hexdigest(), sha256(payload).hexdigest()
                print(group, runtime, packet, round(elapsed, 2), len(payload), *hashes)
                assert reference.setdefault(features, hashes) == hashes
        subprocess.run(["du", "-sk", str(out)], check=True)
        out.rename(out.with_name(group))
PY
```

</details>

`cargo fetch` 需要网络；Rust 回归使用 `--offline --locked`。
`make supply-chain` 使用已有 advisory 缓存；更新 advisory 数据库属于另一次显式网络操作。
pre-commit 首次准备远端 hook 环境也可能需要网络。

离线图形示例只绘制程序生成的文字、矩形、圆和线段，不读取外部素材，不访问设备。
软件 I²C 当前支持 7 位地址、8 位寄存器指针读取，指针写与读取之间使用 STOP；
它不是通用多主机／任意 I²C transaction 实现。

## FR8029D 签名镜像的 Linux 构建

[发布构建入口](scripts/release_linux.py)供 Linux、Mac 和 CI 共用。裸机和 FreeRTOS 各覆盖仅从机、主从两种角色和 A、B 两个槽位。正式候选和 CI 测量使用相同的[工具链锁](scripts/release-linux.lock.json)与[链接步骤](scripts/release_link.py)。固定测试公钥只用于预算，产品签名由下游在独立环境完成。日常开发仍可原生编译，跨平台核对完整 ELF 时使用下列入口。

| 固定项 | 构建值 |
| --- | --- |
| 系统与源码路径 | Linux `amd64`，`/home/runner/work/moteframe/moteframe` |
| 编译器 | Rust 和 Cargo 1.100.1，rust-lld 23.1.5，Ubuntu Clang 21.1.8（`1:21.1.8-6ubuntu1`） |
| 目标与内核 | `thumbv8m.main-none-eabi`，FreeRTOS V11.2.0（`0adc196`） |
| 构建参数 | 固件原有 `build-radio.sh`、锁定依赖、Release 配置和角色专用队列，在容器内从空的 `/target` 开始 |

**首次准备**　在仓库根目录使用 Python 3.11+、Git、curl、tar、本机 Docker 和仓库指定的 Rust 工具链。下文的 `python3` 需指向 3.11 或更高版本。Apple Silicon 需要 Docker Desktop 能运行 `linux/amd64`。以下命令会联网下载公共依赖，可复用已有的干净内核检出。Clang 只在容器临时目录解包。

```sh
export FREERTOS_KERNEL_DIR="$PWD/devices/target/fr8029d-freertos/kernel"
if [ ! -d "$FREERTOS_KERNEL_DIR" ]; then
  git clone --depth 1 --branch V11.2.0 https://github.com/FreeRTOS/FreeRTOS-Kernel.git "$FREERTOS_KERNEL_DIR"
fi
rustup show
cargo fetch --locked --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml
python3 -B scripts/release_linux.py prepare --cache target/fr29-linux
```

**断网复现**　检出与 CI 相同的提交。先用下方的单元测试核对规则，这一步无需 Docker。工具从 Git 取已提交的源码，固件和依赖源码有改动时拒绝构建。每次使用新输出目录。已有[正式汇总导出的 V4 归档](docs/standards/verification.md#预算归档)时，将 `BUDGET_V4` 指向对应的 `budgets.json`。只需构建时可省略 `--against` 和文件名。

```sh
python3 -B -m unittest scripts.tests.test_linux_release
python3 -B scripts/release_linux.py budget --cache target/fr29-linux \
  --out target/fr29-repro --against "${BUDGET_V4:?}"
```

指定 `--against` 时，工具先核对归档中五组 110 条记录、提交和签名构建输入，再按运行时、角色和槽位比对 8 份 ELF 的 SHA-256 和实际 Flash 字节数。成功后 `report.json` 记录环境、构建脚本、依赖树、完整 ELF、装载载荷和清单摘要。未提供归档时只能确认本地构建结果。容器断网且禁用自动拉取，缺少镜像、目标库、内核或包时先核对准备步骤。损坏的缓存请保留并使用新路径重新准备。

宿主机只负责准备源码和验收产物。宿主与容器都会核对 Cargo 依赖目录和源配置，缓存里同一版本的代码有改动也会停止。升级依赖或工具链时按[签名版构建规范](docs/standards/verification.md#fr8029d-签名版构建)更新锁并复验。

**生成下游候选**　只在受控的干净检出中运行。候选还要求构建与验收脚本已提交，检查通过后才会整体导出。用仓库外的 `FR29_IDENTITY` 目录提供 `public.sec1`（65 B 未压缩 P-256 公钥）和 `identity.json`。文件只含 `device_id`（16 位十六进制）、`release_class`（32 位十六进制）及 `sequence`（1 至 4294967295 的整数）。设备标识和类别拒绝全零、全 FF 与预算测试值。使用独立公钥和仓库外的新输出目录，不传私钥。

```sh
python3 -B scripts/release_linux.py candidate --cache target/fr29-linux \
  --profile freertos-b-dual --identity "${FR29_IDENTITY:?}" --out "${FR29_OUT:?}"
```

配置名依次选择 `bare` 或 `freertos`、`a` 或 `b`、`peripheral` 或 `dual`。每次输出一个候选的 ELF、OTA 载荷与待签名清单。发布前仍需下游核对硬件类别、序号、签名、资源限额及实机验收。工具不签发产品固件，也不连接设备。

## 使用边界

- `moteframe-storage` 只读视图复用 `ReadAt`，校验本地／映射范围及后端当前容量，支持显式
  borrowed/dyn 包装与原资源取回；没有写擦、文件系统、codec 或缓存。
- `moteframe-ble` 的通知成功表示后端接受入队，不表示已发到空口或对端确认。目标身份、
  连接代次、订阅和 bearer 的当前容量由设备适配器验证；写事件缓冲仅接收完整已提交值。
  没有内置 BLE 栈、广播发现、配对、后台收包或产品协议。

- SharedBus 只用于同一前台所有者，各设备必须采用同一已配置 SPI 模式／频率。
  错误会锁存总线故障；不会自动重试不确定写入，也没有未经验证的复位恢复。
- 同步 SPI 实现必须在返回前完成传输，并在底层提供有限等待。
  UI 协作式预算限制逻辑工作量，不保证实际无线、电气或实时延迟。
- DCS 显示需要明确支持相关命令、RGB565 字节顺序及跨分块连续写。
  代码没有内置适用于所有屏幕的初始化表。
- 硬件无关表示接口可适配，不表示任意芯片、屏幕无需适配即可运行。

## 验证与文档

当前 0.2 离线验收覆盖类型化颜色、配置更新与资源、功能裁剪、真实 ARM 消费者的
编译成功／预期拒绝，以及刷新失败、恢复和节流边界。详情见
[UI 配置 r0.2 多角色复验](docs/ui-configuration-review-r02.md)。

ARM 布局、对象代码、链接消费者和单函数栈帧均为离线证据；不代表完整产品固件大小、
最坏调用链／中断栈、设备栈水位、刷新率、功耗或电气时序。尚未完成本组合的硬件资格验证。

| 文档 | 内容 |
| --- | --- |
| [颜色类型迁移](docs/color-types.md) | 0.1 → 0.2 API 变化、颜色覆盖与内存证据 |
| [UI 配置设计](docs/ui-configuration.md) | 配置、资源、裁剪、刷新与恢复契约 |
| [UI 配置实现验收](docs/ui-configuration-implementation.md) | 接入示例、实现覆盖与 ARM 内存预算 |
| [UI 配置 r0.2 多角色复验](docs/ui-configuration-review-r02.md) | 最新离线验收、编译拒绝门禁修复与证据边界 |
| [UI 内存档位验证](docs/ui-memory-profiles.md) | 默认／省 RAM 两档的同画面对照与应用级编译开关建议 |
| [core 扩展与资源核算](docs/core-extensibility.md) | HAL 桥接、资源取回、兼容消费者及 Flash／RAM／局部栈帧实测 |
| [I²C 扩展与资源成本](docs/i2c-extensibility.md) | 普通地址、严格 STOP 检查、资源取回和兼容性／固件成本 |
| [存储／BLE 设计与验证](docs/portable-modules.md) | 扩展边界、兼容方式、资源成本及冻结基线迁移 |
| [完整离线接入](docs/device-foundation.md) | 输入、UI、素材与蓝牙事件组合、错误恢复、公平性和内存统计 |
| [初始抽取验证](docs/verification.md) | 0.1 抽取、开源准备及历史验证记录 |
| [项目进度](docs/progress.md) | 分阶段开发与源码交付记录 |
| [通用组件抽取边界](specs/foundation-extraction.md) | 仓库范围与适配责任 |
| [贡献指南](CONTRIBUTING.md) | 开发、检查与贡献规范 |

## 许可证

第一方代码采用 **Apache-2.0**，完整条款见 [LICENSE](LICENSE)，来源声明见 [NOTICE](NOTICE)。
允许商用、修改和闭源集成。对外分发源码、固件或其他衍生产品时，应遵守
Apache-2.0 第 4 条，包括提供许可证、保留适用的版权和 NOTICE 来源声明，
并在修改过的文件中标明修改。

商用产品也需要保留 **MoteFrame（微构）** 的适用来源声明和项目地址。
NOTICE 可随产品文档／第三方开源声明提供，也可放在通常展示第三方声明的界面；
不要求增加启动画面。复制 NOTICE 时保留其适用内容，不能只写一句项目名称代替。

MoteFrame 通用 crate 各自携带 LICENSE 和 NOTICE。设备工程的第一方源码使用根目录许可和来源声明。上游依赖和字体保留各自的许可证。 [NOTICE.md](NOTICE.md)
