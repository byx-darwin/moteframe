# 开发规范演进记录

当前规则见[任务索引](README.md)与[离线验收](verification.md)。下列阶段保留引入时的范围和验收记录，不替代当前提交的检查。

## 第一至第六阶段

[指南设计](../plans/2026-12-08-embedded-rust-skills.md)和[版本及边界](../plans/2026-12-08-embedded-rust-skills.md#第四至第六阶段)建立 18 项任务入口、资源锁和独立消费者。

## 第七至第九阶段

[镜像与预算](verification.md#镜像与预算) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第七至第九阶段)

## 第十至第十二阶段

[主机工具与电源回放](verification.md#主机工具与电源回放) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第十至第十二阶段)

## 第十三至第十五阶段

[架构与执行回执](verification.md#架构与执行回执) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第十三至第十五阶段)

## 第十六至第十八阶段

[模块和停机回放](verification.md#模块和停机回放) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第十六至第十八阶段)

## 第十九至第二十一阶段

[设备回放与原厂输入](verification.md#设备回放与原厂输入) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第十九至第二十一阶段)

## 第二十二至第二十四阶段

[缺项与证据归属](verification.md#缺项与证据归属) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第二十二至第二十四阶段)

## 第二十五至第二十七阶段

[升级与产品交付](verification.md#升级与产品交付) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第二十五至第二十七阶段)

## 第二十八至第三十阶段

[模拟负载和内核输入](verification.md#模拟负载和内核输入) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第二十八至第三十阶段)

## 第三十一至第三十三阶段

[设备配置矩阵](verification.md#设备配置矩阵) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第三十一至第三十三阶段)

## 第三十四至第三十六阶段

[工作流变更](verification.md#工作流变更) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第三十四至第三十六阶段)

## 第三十七至第三十九阶段

[用例与日志复核](verification.md#用例与日志复核) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第三十七至第三十九阶段)

## 第四十至第四十二阶段

| 阶段 | 新增验收 |
| --- | --- |
| 40 | [统一镜像属性](verification.md#镜像与预算)，[功能转发变化](downstream.md#条款变更清单) |
| 41 | [三项 CI 工作区和 Python 必测用例](verification.md#必测用例与工作区) |
| 42 | [Mac 日志和汇总](verification.md#合并本地与远端验收)，分离日常指引与阶段记录 |

离线覆盖和限制见[验收记录](../plans/2026-12-08-embedded-rust-skills.md#第四十至第四十二阶段)。

## 第四十三至第四十五阶段

| 阶段 | 维护内容 |
| --- | --- |
| 43 | [三项 CI 回执、Python 用例和本地延后项](verification.md#合并本地与远端验收) |
| 44 | [构建依赖和入口变更](downstream.md#条款变更清单)、[五组预算归档](verification.md#预算归档) |
| 45 | [编号和等级清单](README.md#修改编号条款)、[日常验收直达链接](verification.md) |

[当期记录](../plans/2026-12-08-embedded-rust-skills.md#第四十三至第四十五阶段)

## 第四十六至第四十八阶段

[延后补验与预算限额](verification.md#预算归档)、[下游变更与证据](downstream.md#条款变更清单) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第四十六至第四十八阶段)

## 第四十九至第五十一阶段

[镜像一致性和专项日志](verification.md#测试与专项日志)、[条款证据及发布参数](downstream.md#条款变更清单) · [当期记录](../plans/2026-12-08-embedded-rust-skills.md#第四十九至第五十一阶段)

后续修复 `b55ec3a` 隔离 BLE 并行测试中的包池和链路观测，并核对并发日志中的延后补验。保留[该提交的 CI 记录](https://github.com/byx-darwin/moteframe/actions/runs/52291158180/attempts/1)供离线回放。

## 第五十二至第五十四阶段

| 阶段 | 维护内容 |
| --- | --- |
| 52 | [设备用例、配置结果和重跑记录](verification.md#合并本地与远端验收) |
| 53 | [服务双开和连续空闲区复算](verification.md#预算归档) |
| 54 | [自定义构建配置与依赖覆盖](downstream.md#条款变更清单)、阶段索引回归 |

[当期记录](../plans/2026-12-08-embedded-rust-skills.md#第五十二至第五十四阶段)

## 第五十五至第五十七阶段

| 阶段 | 维护内容 |
| --- | --- |
| 55 | [指南用例和设备命令逐项复核](verification.md#指南用例和设备命令逐项核对) |
| 56 | [链接布局和跨环境预算对比](verification.md#预算归档) |
| 57 | [锁文件与构建入口差异](downstream.md#条款变更清单) |

[当期记录](../plans/2026-12-08-embedded-rust-skills.md#第五十五至第五十七阶段)

V1.0 在第 57 阶段收尾后转入维护。取消原拟的第 58～60 阶段，只将已复现的设备作业环境冲突和同次运行镜像冲突纳入本版修复。维护范围见[规范首页](README.md)。
