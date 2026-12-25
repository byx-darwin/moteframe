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
