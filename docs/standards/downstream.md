# 下游继承与验收

## 版本与边界

**DS-01 必须**　产品显式固定 MoteFrame 提交、产品锁文件及实际发布 bin。产品在自己的索引中记录所用规范路径、条款编号、适用对象与验收依据。可用固定版本的本地副本，分发时保留许可和来源。仅复制 Skill 目录会丢失跨目录引用。通用规范由框架维护，具体接线、凭据、启用组合、分区、安装、预算和发布权限由产品管理。

| 关系 | 产品记录 |
| --- | --- |
| 继承 | 固定版本、条款及适用范围 |
| 加强 | 原条款与附加约束，如更小的 RAM 上限 |
| 产品专用 | 产品责任人、独有策略与验收条件 |
| 兼容例外 | 原条款、范围、原因、替代保护、决定、证据及退出条件 |

**DS-02 必须**　升级前比较新旧规范、接口、默认 feature、平台适配和工具版本，重审例外。在独立产品工作区验证依赖、启动失败、回滚和交付配置，同步升级依赖与索引。回退时一并恢复匹配版本。放宽安全要求须有明确决定。产品记录不能改变框架契约或扩大授权。

**DS-03 建议**　用[独立消费者](../../examples/ui-low-memory/README.md)检查最小组合，公开回归只使用合成样例。下游引用依赖不会自动执行框架的集成测试。单列框架回归、产品链接和实板结论。

### 条款变更清单

用两个完整提交号执行 `python3 -B scripts/delivery.py --policy-diff "$OLD" "$NEW"`。提供 --previous 的索引检查也会输出条款清单。added 和 removed 为增删，moved 为文件迁移，level 为必须、建议或可选的变化，text 为正文变化，links 为行内链接目的地变化。常规单行链接只调整目的地时仅列 links，仍须复核新引用。链接标题、行内代码和正文改动计入 text。复杂链接按正文保守处理。一个编号可以同时出现在多项中。支持标题、表格及加粗编号。正文延续到下一条款或标题，忽略空行、注释及围栏示例，保留行内代码。额外的 review 清单覆盖规范文件全量差异（含非编号章节与示例）、潜在接口源文件、Cargo 清单和锁文件、各包显式 default 功能、平台输入、设备工具及工具链配置。其他改动列入 other 供补充审阅。重命名按删旧加新列出，null 表示该提交中无此清单。按 DS-02 人工复核源码可见性、契约语义、依赖默认转发及对产品的影响。清单供评审使用，不替代升级批准。

`review.evidence_routes` 按条款编号列出[验收表](verification.md#条款验收方式)新增、移除以及方式（methods）、核对入口（entry）、验收依据（criterion）的变化。方式顺序不影响结果。历史版本可缺表或引用已退役的入口，检查器不执行历史命令。核对当前版本时仍需逐项校验完整性。清单变化提示人工复核，不自动改变条款等级。

`review.release_profiles` 按 Cargo 清单列出 `[profile.release]` 直接声明的 `opt-level`、`lto`、`codegen-units` 和 `panic` 的前后值。缺失项记为 null，未知值隐藏。

`review.build_profiles` 按清单和 profile 列出继承链、合并后的声明、`package`（含 `*`）及 `build-override` 的差异。除上述四项外，还比较调试信息、调试断言、溢出检查、符号剥离、增量编译、分离调试信息与 rpath。以 FR8029DP 的 `gatt` 为例，release 的 panic 变更会影响它，已由 gatt 覆盖的 opt-level 则单列在变化的配置中。包来源选择器隐藏，缺失父项或循环继承拒绝比较。这里仅比较清单声明，实际镜像还受命令、工作区、环境及 Cargo 配置影响。

`review.locked_packages` 按 Cargo.lock 和包名列出变化的版本与来源类别。先剔除未变化的实例，存在并行版本时保留其余所有实例。来源、校验值和依赖选择的变化另列标记。先核对版本与来源都相同的实例，再按保留版本分组，升级时对其余实例按保留来源比较。仅互换来源且各版本内容不变时只标记来源变化。此清单仅处理活动包记录，未使用的 patch 仍需核对锁文件差异。无来源字段标为 local。仅列变化状态，不输出原始地址、校验值或依赖字符串。锁文件变化时仍按受影响的锁定依赖图运行供应链检查。

`review.build_inputs` 标出包和工作区的 edition、rust-version、resolver、构建脚本、库入口、自动发现开关、成员选择以及 patch 和 replace 差异。路径、来源选择器和复杂配置仅标明发生变化。即使前后都显示 redacted 也需在本地复核。检查范围是 Git 中的声明，不运行旧版脚本。实际解析的依赖图和编译结果由消费项目验证。

清单没有差异仍需核对工作区根配置、包级覆盖、环境与实际构建参数，按产品发布组合重新验证受影响的镜像和预算。

forwarding 列出各变更清单中 feature 边、普通依赖及构建依赖选项的前后值，覆盖 dep:、弱转发、目标条件和工作区声明。default_reachable 仅列从旧版或新版 default 可达且发生变化的本包 feature 名。default_dependencies 单列发生变化且默认可能启用的普通或构建依赖，含必选依赖、隐式可选名、dep: 和强转发，弱转发本身不启用依赖。目标条件按可能成立处理，工作区声明另看 dependencies。两项为空也不能排除默认构建受影响。即使默认列表不变，也要沿这些边复查下游影响。依赖名称按声明的别名显示，工作区继承的默认开关未显式指定时显示 null。此项只比较静态声明，跨包合并、条件是否生效及最终版本须另查目标依赖树。

同名依赖按 dependencies 与 build-dependencies 分列，包括 target 条件表。构建依赖在主机执行，单独复核生成代码、链接输入及其目标影响。工作区继承还要核对 workspace.dependencies。

entries 按清单及目标种类和名称列出显式 bin、example、test、bench 的 required-features 前后值。缺少目标为 null，存在且无门槛为空列表。改名按删除与新增，顺序变化不计。自动发现目标、实际启用条件和脚本行为仍需对照源码、Cargo metadata 和对应目标构建。

dependency_inputs 比较普通、构建和开发依赖声明，含工作区与目标条件。核对版本要求、来源类别和 source_changed。Git 修订、地址、注册表或本地路径改变时只提示来源变化，报告不写这些值。entry_paths 列出显式 bin、example、test、bench 的路径变化，仅显示类型与名称。无版本要求时值为 null。package_changed 表示别名对应的包是否变化。版本仅展示受支持的版本表达式，其他值隐藏但仍比较变化。仅更换来源或版本时不依赖 forwarding 的默认依赖列表判断影响。声明差异不包含最终解析版本，仍须核对锁文件、目标依赖树和实际入口。

## 本地产品索引

用 Python 3.11 及以上在框架根运行 `python3 -B scripts/delivery.py --index "$INDEX" --bin demo`。索引与产品 Cargo.toml、Cargo.lock 同目录，支持显式声明的 bin。框架升级时追加 `--previous "$OLD_INDEX"` 比较上一版，禁止丢失覆盖或静默撤销加强项。框架或锁文件变动时更新 DS-02 证据，并为沿用的例外更新审批及证据。即使版本不变，例外的期限、原因、保护、范围、来源或退出条件改变也须同时更换审批和证据标识。仅在提供旧索引时可检查差异。索引仅存产品侧。工具从检查器所在的框架仓库读取两版条款。传入 --previous 后，框架提交须相同，或在本地能证明旧提交是新提交的祖先。分叉、历史截断导致无法证明时，先补齐历史并复核。实际回退按 DS-04 另交已验目标与本次复验。旧索引也必须完整，历史例外可以已经到期，新版必须在有效期内。变更既有范围或撤换加强约束须转为有新证据的已复审例外。

提供历史索引时，首次将条款设为加强（含新增条款）须为额外限制提供新证据。已采用条款有正文或等级变更时，逐项复核适用范围并更新对应证据标识。同一加强要求和条款未变时可保留原标识。仅变更链接不会强制更换该条款证据，版本升级仍须按 DS-02 复验。缺少旧索引时无法证明证据已更新。

新证据与新审批需核对历史索引中所有条款的证据和审批编号，禁止跨条款复用或互换两类旧标识。适用于 DS-02 复验、首次加强、条款修订和例外关闭。即使版本不变，单独改换 DS-02 或兼容例外的编号也要核对历史。新增或重新审查的例外须同时提供新审批与新证据。仅补充新证据且原决定未变时可保留审批，更换审批则须更新证据。回滚时所有保留或重新启用的例外都须重审，同时对照回退前与历史目标两份索引。一次新验收可以覆盖多条要求，产品方须核实每条的实际覆盖范围。

JSON 顶层填写 revision（框架 HEAD 完整提交号）、bin、lock_sha256（产品锁文件摘要）和 rules。rules 至少包括 DS-01、DS-02，以及产品实际采用的条款。以下为单项格式。

```json
{"DS-02":{"source":"downstream.md","mode":"inherit","scope":"demo","evidence":"migration-01"}}
```

strengthen 模式增加 constraint。exception 需 reason、protection、approval、reviewed（本次框架提交）、expires（到期日，YYYY-MM-DD）与 exit。仅用短标识引用决定和证据，禁止放凭据。到期当天起或复审版本不符时检查失败。工具验证声明、编号与文件归属，不能证实实际依赖指向、批准真实性或二进制兼容性。仍须核实产品依赖树、功能开关、独立产品构建和迁移回归。

## Framework evidence

The following operational rules retain the framework's acceptance and archival requirements. Downstream projects supply their own hardware baseline and evidence location.

## Debug logs and firmware evidence

- For routine sessions, log errors, state changes and counters. Configure the
  host recorder to rotate at 10 MiB and keep three files per session, including
  the active file. Keep routine logs from successful sessions for seven days.
  Capture HCI or J-Link traces for a specific failure. Pin the failing run and
  a successful comparison until the issue is closed. Keep formal acceptance
  evidence outside the rotation.
- Keep temporary builds in Cargo's target directory. Archive individual files
  used for acceptance in a private store outside the checkout. For each flashed
  image, record its SHA-256, source commit, board and build profile. Keep the
  matching symbol ELF when crash analysis requires it. Store each distinct
  artifact once under its SHA-256 and make the stored object read-only. Use an
  owner-only archive (0700 directories, 0400 objects) for device credentials
  and full-chip readbacks that can contain them.
- Before flashing, record the board, Flash capacity and backup SHA-256 under
  the run ID. With the Flash idle, read and record the raw protection registers,
  the protection-bit masks for this Flash and the expected SDK baseline separately.
  If the initial state differs from the required trial baseline, resolve the
  discrepancy before the first write. After restore and reset, take
  a fresh full-chip readback into a new file. Verify both files have that size
  and the backup still has its recorded SHA-256. Compare the readback byte for
  byte with that backup (e.g. `cmp`). With the Flash idle again, read and record
  the same registers. For each mask, compare the masked final value with both
  the masked pre-flash reading and the masked SDK baseline. Report a successful
  restore only after the full-chip comparison and both protection checks pass.
  Record the readback digest alongside the three register values and masks.
  Keep the backup and the fresh readback on any mismatch or incomplete check.
  The FR8029D SDK v0.3.6 trials check a 1 MiB Flash and compare both idle
  register bytes in full (masks 0xFF, baseline SR1=0x7C and SR2=0x02).
  After the trial script passes its sector and boot checks, complete the
  full-chip comparison independently.
- Deduplicate captures after all acceptance tools that need the originals
  have passed. FR8026D `fr26-confirm-boot` requires private NOR and VTOR
  regular files captured after the activation receipt. Preserve their original
  modification times and keep them available for retry on failure.
  Verify the size and SHA-256 of both the new file and the stored object.
  Record the run ID, relative path, capture time and digest
  before replacing the duplicate with a relative link. Reopen the run path and
  check its digest. Preserve differing readbacks for diagnosis.

## Acceptance records on main

- For a firmware change, record acceptance in its README. For a host-only
  framework or tool change, use the relevant module README or existing
  verification document. For documentation-only changes, record the checks
  in the change description. Record the tested revision, checks, results and
  remaining work. Distinguish host tests, CI and board measurements.
  Add the image digest and build profile when testing an image, board details
  when using hardware, and a run ID when referencing private evidence.
- Include the acceptance entry in the same merge as the code it covers. Before
  retiring the worktree, verify that the tested changes and any required entry
  reached `main` and that each referenced run and artifact opens from the external
  archive with its recorded digest. Leave the build cache out of the archive.

## 产品资源预算

产品在自己的工作区维护限额、评审基准与实测量表。框架根运行 `python3 -B scripts/acceptance.py product "$POLICY" "$MEASUREMENTS"`，输入为两份不超过 1 MiB 的普通 JSON 文件。按明确的 bin、板型、运行时及功能配置组合成唯一的短标识。两份键集合必须相同且非空。示例采用合成数据。

限额文件

```json
{"demo-bare":{"limit":{"flash":8192,"static_ram":512,"msp":2048,"tasks":0},
"baseline":{"flash":4096,"static_ram":256,"msp":2048,"tasks":0},
"growth":{"flash":256,"static_ram":32,"msp":0,"tasks":0},
"minimum":{"msp":2048,"tasks":0}}}
```

量表文件

```json
{"demo-bare":{"flash":4352,"static_ram":288,"msp":2048,"tasks":0,
"elf_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}
```

产品从同一最终 ELF 提取 Flash 装载、静态 RAM、主栈和任务栈预留字节。分别比较上限与基准加允许增长，任一超限均失败，栈还必须满足最小预留。不把已含在静态 RAM 内的任务栈再次相加。产品自行核对链接布局、ELF 摘要和运行水位。检查器仅验证两份声明，不读取产品 ELF 或上传数据。

## 发布组合

**DS-04 必须**　退出例外须有与原例外不同的验收证据。发布、升级及回滚都检查实际依赖。回滚使用目标版本的干净框架检出、产品清单、锁文件、索引与规范，传入变更前索引比较，更新本次复验依据。历史记录不能替代本轮决定。

独立产品在索引顶层加入 profile。从固定提交的框架根运行 `python3 -B scripts/delivery.py --index "$INDEX" --bin demo --resolved --previous "$OLD_INDEX"`。首次验收省略 previous。示例字段如下，产品按实际 bin 和目标填写。

```json
{"profile":{"target":"thumbv8m.main-none-eabi","features":["full"],"framework":{"moteframe-services":["diagnostics","logging","resources"]}}}
```

使用内置目标、独立单包及显式 bin。关闭隐式默认项，列出实际启用的全部本包 feature（需要默认项时显式列入 default 及其展开项），同时列出普通目标依赖中根工作区及设备工作区的全部框架包和特性。数组升序去重。仅接受本次干净检出路径或指向官方仓库完整提交的 HTTPS rev 依赖。使用离线冻结的 Cargo metadata 和普通依赖树，开发依赖不能充当交付依赖，特性视图不一致时停止核对。检查不构建产品或执行产品代码。提供 profile 自动启用核对，升级不能移除。仅旧索引格式仍可检查声明，不能作为发布凭据。

回退时在保留两版历史的新版检查器中追加 `--framework "$TARGET_CHECKOUT" --rollback "$TARGET_INDEX"`。previous 指向退回前的版本，rollback 指向曾验收的目标版本，index 是本轮复验记录。提交、bin 和锁摘要须匹配历史目标。旧索引缺 profile 时补录实际选择。DS-02 证据不能复用两份历史记录的标识。若目标版本缺少当前条款或无法保留加强约束，停止自动验收，先评审迁移方案。工具只比较标识，不认证验收行为。

使用同一受控 Cargo 环境，拒绝产品或框架目录及其祖先另设的 Cargo 配置，统一使用已审查的 Cargo 主目录。只核对普通依赖，排除宿主过程宏。检查器无法核实发布命令的额外参数、环境覆盖或硬件表现。

## 产品镜像证据

**DS-05 可选**　需要将资源与实际镜像关联时，在原有 profile 索引顶层加入 artifact。产品提交先固定源码、显式 bin、Cargo.toml 及 Cargo.lock。索引放在产品根目录的本地忽略文件中，避免提交自引用。保留完整构建记录，预算文件使用上文单个产品预算结构，键为本次 bin。使用带 pyelftools 0.32 的 Python，从干净的固定框架检出执行。

```sh
python3 -B scripts/delivery.py --index "$INDEX" --bin "$BIN" --resolved --elf "$ELF" --budget "$BUDGET"
```

| artifact 字段 | 来源 |
| --- | --- |
| product_revision、source | 干净产品 Git 的完整提交号及相对 Cargo.toml 的实际 bin 源文件路径 |
| runtime、task_symbols | bare 不填符号，freertos 列出全部静态任务栈符号，排序去重 |
| chip、board | 使用下列芯片标识，板型由产品定义，硬件修订影响资源时按修订分别命名 |
| budget_sha256 | 已审预算文件全文件 SHA-256 小写十六进制，包含 inventory |
| elf_sha256 | 最终 ELF 全文件 SHA-256 小写十六进制 |
| flash、static_ram、msp、tasks | 同一文件的连续 Flash 载荷、静态跨度、主栈和任务栈预留字节 |

提供 artifact 时，由框架根的 rustc 按 profile.target 查询目标配置，要求 ARM、32 位、小端、目标系统 none。FreeRTOS 也使用无操作系统的 Rust 交叉编译目标。查询失败或信息不全时拒绝验收。ELF 另查机器类型、字长、字节序和可执行类型。再读取 .ARM.attributes 的 CPU 架构和 M 配置，核对 EABI5 软浮点调用约定。mh1902t 对应 thumbv7m-none-eabi，fr8026d、fr8029d、fr8029dp 对应 thumbv8m.main-none-eabi。按 [MOD-10](module-design.md) 使用相同的标签 8 和 9 规则。缺项、重复、矛盾或工具链编码不在已审范围内时停止自动验收，另行人工复核。同架构芯片之间的区别、具体板型和构建来源需另核。缺少架构属性、未知目标或其他 ABI 转人工复核。不提供 artifact 的产品声明不受此布局限制。

仅适用于带符号的 32 位小端 ARM 连续 Flash 镜像，使用 .data、.bss、__stack_bottom、__stack_top 和可选的 .freertos_stacks。产品须核实任务清单完整、加载区间、映射与板级保留区。其他布局继续用产品自己的提取工具及声明预算。匹配结果不能单独证明构建来源、实际运行时或栈水位。

升级时追加 --previous，回滚另按 DS-04 提供 --rollback。只要前后都有镜像证据，即使框架提交没变，也要在产品仓核对 product_revision。普通升级允许同一提交或可证明的快进。退回旧提交须提供历史目标索引，预算文件摘要和产物必须匹配该目标。分叉或缺少历史时不能自动判为升级，先补全本地历史或按实际回滚验收。无镜像证据的声明检查不证明产品提交方向。

引入或更改镜像证据须刷新 DS-02 及保留例外的审批和依据，禁止移除已有镜像证据。回滚须恢复历史产品、镜像与配置并重新验收。规范编号仅识别正文，代码围栏、行内代码和 HTML 注释不能引入条款。

镜像检查复用框架的装载段与节覆盖校验，要求连续 Flash 位于 0 与 0x20000000 之间，运行 RAM 位于 [0x20000000, 0x40000000)。实际芯片可用范围另按板型检查。规范正文中的行内代码应在同一行闭合。

回滚时，仍在使用或重新启用的例外须分别对比回退前和历史目标的同一条款。审批与证据两项均须更新。即使中间版本已关闭该例外，也不能恢复目标索引的旧审批。整体 DS-02 复验不能替代逐项复验。

使用 DS-05 的产品需在独立评审的预算文件中，为每个本次受验 bin 的预算对象增加 inventory，与 limit、baseline、growth、minimum 同级。示例为该字段片段。

```json
{"inventory":{"chip":"mh1902t","board":"evb-r1","target":"thumbv7m-none-eabi",
"features":["full"],"framework":{"moteframe-services":["diagnostics","logging","resources"]},
"source":"src/main.rs","runtime":"freertos","task_symbols":["heartbeat_stack","idle_stack"]}}
```

裸机用 bare 与空数组，索引的裸机 artifact 仍省略 task_symbols。FreeRTOS 从产品任务定义与链接映射独立枚举完整静态栈，按名称排序去重。工具按 bin 查找唯一预算。target、features 和 framework 必须逐项匹配 profile，芯片、板型、入口、运行时与栈清单必须匹配 artifact。单独比较资源声明的预算格式不变。工具从 ELF 的已定义对象独立枚举所有以 _stack 结尾的静态任务栈，核对两份输入同时漏列的情况。FreeRTOS 要求恰有一个 idle_stack 或 idle_task_stack（可带下划线分隔的前缀），且保留 xTaskCreateStatic 和 vTaskStartScheduler 函数符号。内核标记须位于可执行节，任务栈须位于相应可写节。发现带点后缀的歧义栈符号时停止核验。裸机须没有上述标记和任务栈。采用其他命名、内核裁剪或动态任务须人工复核，实测栈水位另验。

### 预算变更与历史记录迁移

从产品工作区对独立评审的预算执行 `shasum -a 256 "$BUDGET"`。把结果固定在索引的 artifact.budget_sha256，保留预算原件。工具对同一次读取的字节验摘要再解析，哪怕只改换行也需要重新核对。更新镜像、放宽或收紧预算、更换板型或功能组合，都必须按 DS-02 提供新验收编号，同时更新保留例外的审批和依据。验收时传入上一份受控索引，禁止把升级当首次验收。摘要能核对输入，审批真实性、板型与实际产品的对应关系由产品方核实。

旧 DS-05 索引缺少芯片、板型或预算摘要时，保留历史索引和预算原件。旧预算缺字段时另存迁移副本，只补齐 inventory，逐项核对 limit、baseline、growth、minimum 未变。在私有记录中保留新旧摘要。根据当时的板型、功能和镜像重新验收，另存绑定迁移预算的完整索引。缺少原始依据时先补审，不得自动沿用现行限额。

--previous 与 --rollback 都要求完整索引。回滚时使用历史目标完整索引绑定的预算文件，已迁移的目标使用迁移副本及配套索引。另给本次复验分配新编号。即使两版 ELF 相同，也不得用新限额替代历史预算。不使用 artifact 的产品无需迁移。
