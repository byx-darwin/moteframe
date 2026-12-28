# MoteFrame 开发规范

通用规则与框架源码同版本。仓库操作、验收与权限从 [AGENTS.md](../../AGENTS.md) 进入。根据改动选择下表相关条款。

| 任务 | 规范 | 核对依据 |
| --- | --- | --- |
| Rust 接口、依赖、FFI 和错误 | [Rust 编码](rust-coding.md) | 接口文档、调用者、目标依赖和符号 |
| 中断、DMA、并发、超时、电源 | [运行时安全](runtime-safety.md) | 一次请求的正常、取消与晚到路径 |
| 功能裁剪、模块启停、预算 | [模块设计](module-design.md) | 依赖树、失败回滚和最终 ELF |
| 引脚、总线、资源争用和恢复 | [HAL 契约](hal-contract.md) | 授权、事务回放和物理恢复条件 |
| 产品接入、升级、归档和恢复 | [下游与验收](downstream.md) | 产品锁文件、例外、实际镜像和观测 |
| 交付与复核 | [验收步骤](verification.md)、[历史记录](history.md) | 必测项、回执、日志和限制 |

**必须** 为适用范围内的约束。**建议** 表示默认方案，采用其他方案时说明理由。**可选** 按设备能力、预算和任务启用。用文件名及稳定编号引用，保留已有编号语义。接口以固定版本的公共契约为准。代码与契约不一致时记录差异及调用者影响，修复或明确例外后再作符合性结论。规则本身不授予任何操作权限。

## 维护指南

MoteFrame 自行维护 18 个入口。四项新增指南和增强版 `embedded-no-std` 参考 [Embedded Skills 的固定版本](https://github.com/MCAI-Labs/embedded-skills/tree/6e0a961dd246687a889caa9a1dc42374cf5630bf)（Apache-2.0），对应原文见[锁文件](../../embedded-skills.lock.json)。这些是针对本仓库编写的指南。保留本地同名指南和项目专用工具。构建固件无需安装 Skills。

1. 改规则时同步检查项目入口、[设计与验收矩阵](../plans/2026-12-08-embedded-rust-skills.md)、调用者和受影响的示例。外部升级先对比固定提交的原文、许可和变更，只更新明确采用的部分及校验器里的来源版本。
2. 在根目录执行 `make skills`。本地 `make check` 和 CI 的离线回归也会执行此检查。校验器只读取指南，调用固定清单的 `cargo metadata --no-deps --frozen`。检查目录、元数据、索引、本地链接、简单命令的脚本入口、Cargo 包、测试和 feature。两份索引均使用连续表格和行内链接，任务、链接标题与触发示例用纯文本，链接中不插入代码或注释。校验器忽略代码围栏、行内代码及 HTML 注释中的入口，遇到未闭合的围栏或注释时停止。只将首个独立 `--` 之前的参数作为 Cargo 选项，检查目标的 required-features 与测试文件顶部简单的 feature 条件。动态变量、复杂条件编译、实际执行用例数、设备权限与资源门槛另做核对。不会执行文档里的命令。
3. 已审阅的指南内容变更后，在根目录用 `python3 -B scripts/check_skills.py --print-lock` 预览。核对受影响的名称、来源、摘要和任务对应关系，再将输出保存为 `embedded-skills.lock.json`。禁止手改散列跳过审阅。锁文件格式 V5 沿用 V4，在 `resources` 中按仓库相对路径记录配套脚本、合成输入、主机样例与 ARM 产品夹具的 SHA-256，保留 V2 在 `routes` 中按指南名记录 AGENTS 的任务、链接标题和设计稿的触发示例的规则。V5 保留原有配对，按职责追加回归标识，并锁定必查项、主机 FFI 和电源回放夹具、验收与分析工具。行顺序可变，调换链接或变更任务时须核对对应关系。发现错配先改索引，避免直接重建锁文件掩盖问题。摘要及参考版本不能证明来源真实性。规范原文版本由 MoteFrame 提交标识。
4. 重跑 `make skills boundary python-tests` 及受影响示例。新增文件逐项加入公开白名单并补拒绝测试。报告通过项、未覆盖项和下游迁移影响。

### 修改编号条款

`make skills` 与 `make assurance` 对照[条款清单](../../scripts/delivery.py)的 POLICIES 检查现行规范。每条必须有唯一编号、来源文件、明确等级和正文。历史提交仍按各自版本解析，不能用今天的清单否决旧版本。

修改时在同一变更中记录旧编号、旧等级、新编号、新等级、原因、调用者影响、迁移与验收结果。删除、改名和降低强制等级须明确说明原保护如何保留或替代。先验证单改文档会失败，再核对并更新清单及回归。用[条款变更清单](downstream.md#条款变更清单)检查两个提交的差异。日常指南直接引用[验收步骤](verification.md)，下方旧锚点仅用于兼容历史链接。

各条的核对入口与证据要求见[条款验收方式](verification.md#条款验收方式)。

## 离线验收入口

从框架根选择[环境预检](verification.md#离线环境)、[主机与目标检查](verification.md#离线验收入口)、[镜像与预算](verification.md#镜像与预算)或[三项 CI 汇总](verification.md#合并本地与远端验收)。升级产品时另查[版本和功能转发差异](downstream.md#条款变更清单)。

## 契约与回放

[事务和 SDK 对照](verification.md#契约与回放) · [主机工具与电源回放](verification.md#主机工具与电源回放) · [设备配置矩阵](verification.md#设备配置矩阵) · [Python 与 Swift 结果](verification.md#必测用例与工作区)。

<details>
<summary>旧版章节链接</summary>

### 第七至第九阶段

[镜像与预算](verification.md#镜像与预算) · [历史](history.md#第七至第九阶段)

### 第十至第十二阶段

[主机工具与电源回放](verification.md#主机工具与电源回放) · [历史](history.md#第十至第十二阶段)

### 第十三至第十五阶段

[架构与执行回执](verification.md#架构与执行回执) · [历史](history.md#第十三至第十五阶段)

### 第十六至第十八阶段

[模块和停机回放](verification.md#模块和停机回放) · [历史](history.md#第十六至第十八阶段)

### 第十九至第二十一阶段

[设备回放与原厂输入](verification.md#设备回放与原厂输入) · [历史](history.md#第十九至第二十一阶段)

### 第二十二至第二十四阶段

[缺项与证据归属](verification.md#缺项与证据归属) · [历史](history.md#第二十二至第二十四阶段)

### 第二十五至第二十七阶段

[升级与产品交付](verification.md#升级与产品交付) · [历史](history.md#第二十五至第二十七阶段)

### 第二十八至第三十阶段

[模拟负载和内核输入](verification.md#模拟负载和内核输入) · [历史](history.md#第二十八至第三十阶段)

### 第三十一至第三十三阶段

[设备配置矩阵](verification.md#设备配置矩阵) · [历史](history.md#第三十一至第三十三阶段)

### 第三十四至第三十六阶段

[工作流变更](verification.md#工作流变更) · [历史](history.md#第三十四至第三十六阶段)

### 第三十七至第三十九阶段

[用例与日志复核](verification.md#用例与日志复核) · [历史](history.md#第三十七至第三十九阶段)

### 原厂头文件离线核对

[查看验收说明](verification.md#原厂头文件离线核对)

### 离线环境

[查看验收说明](verification.md#离线环境)

### 合并本地与远端验收

[查看验收说明](verification.md#合并本地与远端验收)

### 测试与专项日志

[查看验收说明](verification.md#测试与专项日志)

</details>
