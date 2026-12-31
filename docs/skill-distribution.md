# 下游项目独立使用通用技能

阶段 A 适合已有本地 MoteFrame 源码、支持相对目录符号链接的项目。产品保存
`.agents/skills.lock`，开发机另备同版完整源码树。固件编译、C 内核校验和普通业务测试均不依赖技能安装。
[下游验收规则](standards/downstream.md)仍适用。产品保留自己的 AGENTS.md、技能和权限边界。

## 从本地提交准备

在可信的 MoteFrame 工具检出根目录运行，需 Python 3.11+ 和 Git。先从产品评审记录取得与框架依赖
一致的完整提交号，独立确认来源。下面用本地已确认的 HEAD 和空的合成项目演示。
真实接入时把 REV 设为产品批准的固定值，PRODUCT 设为已有项目根目录，CACHE 设为仓外尚不存在的目录。

```sh
set -eu
REV=$(git rev-parse HEAD)
LAB=$(mktemp -d)
PRODUCT="$LAB/sample"
CACHE="$LAB/framework"
git init --quiet "$PRODUCT"
tool() {
    python3 -B scripts/skill_distribution.py "$@" --checkout "$CACHE" --rev "$REV"
}
tool checkout --source "$PWD"
tool pin --product "$PRODUCT" --skill embedded-architecture --skill embedded-verification
tool prepare --product "$PRODUCT"
tool check --product "$PRODUCT"
```

- `checkout` 从指定本地 Git 仓库只取该提交。目标父目录须已存在。生成独立的浅检出，HEAD 分离，
  不复制源工作区未提交的改动，不引用 Cargo 缓存，不注册产品子模块。工具只允许本地文件传输。
  新建的源码文件及目录会移除写权限，保留 Git 元数据原权限。已有检出只核对，不改权限。
  一份缓存可以供多个产品只读使用。不要在缓存中构建或存放日志。
- `pin` 首次生成产品锁。省略全部 `--skill` 时选择本版本的 18 份通用技能。
  锁为 JSON V1，包含固定来源 `repository`、完整 `revision`、上游 V5 锁文件的
  `lock_sha256` 和按名称排列的 `skills` 正文 SHA-256。无本机路径。重复执行只接受相同的选择。
  对应的[上游锁](../embedded-skills.lock.json)中 `upstream.revision` 记录原始参考资料的版本，
  产品使用的 MoteFrame 提交单独记录。产品评审并提交自己的锁文件，核对选择集合及来源。
- 其他开发机从已评审的产品锁恢复时，准备对应提交后直接执行 `prepare` 与 `check`。
  `prepare` 预检所有选中项，只补缺失的相对目录链接。已有同名文件、错误链接、未选中的旧框架链接
  或不同锁都会阻止接入。保留本地入口，人工核对冲突后再运行。产品自行决定如何忽略本机生成的链接，
  不要忽略锁文件或产品自有技能。工具不改全局配置。换版和移除旧链接需另行评审。
- `check` 只读。核对输入的完整提交、检出的 Git 树与实际字节、上游清单、产品锁、已选入口及引用。
  缺文件、额外文件、错误版本或引用失效都会失败。检查不调用 Cargo，不执行指南中的命令。
  REV 是调用者提供的独立预期值，工具不自动解析产品 Cargo.lock。由产品在交付检查中比对二者。

## 发现与引用

示例中只暴露两个入口。架构指南仍能读取未安装的驱动指南、规范和示例。
从宿主返回的 **真实 SKILL.md 路径** 解析相对链接与锚点。若宿主只返回符号链接位置，
先解析真实路径，再处理 `..`。按产品路径先合并父目录会指向错误的文档。
要求整个检出保留原有层级、LICENSE、NOTICE 与 NOTICE.md。文档中的框架测试仍需另备完整工具链、
依赖及适用的检出环境。浅检出不替代交付工具的历史比较或升级回退验收。

从 MoteFrame 根目录运行合成下游回归。第一条无需安装 Codex。第二条是可选的 macOS 实际宿主检查，
沿用上面的 CACHE 和 REV，需本机提供 Codex CLI、app-server 的 skills/list 接口和 sandbox-exec。
它在禁网沙箱内用空 HOME、空 CODEX_HOME 和单独的合成 Git 项目读取技能列表，核对所有通用技能
和一个产品技能的名称、数量、启用状态、作用域、真实路径、正文和引用。它不启动模型对话。

```sh
python3 -B -m unittest scripts.tests.test_skill_distribution
python3 -B scripts/skill_host_probe.py --checkout "$CACHE" --rev "$REV"
```

仅第一条通过时只能确认文件与入口契约。其他宿主需要各自的发现验证。完整的上游指南检查继续使用 `make skills`。

## 阶段 B 无符号链接的独立技能包

### 打包端

沿用前面的 `tool` 函数和固定提交检出。执行 `tool checkout` 后即可打包，无需先在产品里安装阶段 A 的链接。
以下示例只选两个入口，省略全部 `--skill` 可打包全部通用技能。

```sh
tool pack --package "$LAB/guides.zip" \
    --skill embedded-architecture --skill embedded-verification
```

记录命令输出的整包 SHA-256。通过独立可信渠道向接收者提供完整的 40 位 `REV` 和 64 位摘要 `SHA`。
接收者另从可信来源取得配套单文件 `scripts/skill_package.py`。不要从待验 ZIP 中运行脚本，
也不要用收到的 ZIP 自行算出的摘要充当预期值。

### 接收端

将 `guides.zip` 和可信的 `skill_package.py` 放在当前目录。下面假定已设置 `REV` 和 `SHA`，
用 Python 3.11+ 在新建的合成产品目录安装并离线复核。接收端无需 Git、Cargo 或框架检出。

```sh
set -eu
PRODUCT=$(mktemp -d)
python3 -I -B skill_package.py install --package guides.zip \
    --sha256 "$SHA" --rev "$REV" --product "$PRODUCT"
python3 -I -B skill_package.py check --package guides.zip \
    --sha256 "$SHA" --rev "$REV" --product "$PRODUCT"
```

产品使用阶段 A 或阶段 B 中的一种。请保留产品原有的 `AGENTS.md` 和专用技能，遇到同名冲突先核对归属。
安装期间请勿并发修改产品技能目录。安装器只新建文件，写入报错时撤回本次新建项。
异常断电或进程被强制终止后先运行只读检查，遇到残留需人工核对，工具不会强制覆盖。
复验时保留原包及可信版本和摘要，移动整个产品目录后可用新的 `PRODUCT` 路径再次执行 `check`。

- `.agents/skills.lock` 沿用阶段 A 的格式，固定来源、版本、上游锁和所选技能原文摘要。
- `.agents/skills/<name>/SKILL.md` 只放选中的框架入口。相对引用改写为包内路径。
  被引用但未选中的指南以普通文档保留，不增加发现入口。
- `.agents/moteframe/manifest.json` 的 `sources` 记录来源，`modified` 标记改写，
  `files` 记录分发文件的摘要。包内保留原样的 LICENSE、NOTICE、NOTICE.md 和 embedded-skills.lock.json。

引用材料用于离线阅读。运行文档中的框架命令仍需另备相应版本的完整源码、工具链和依赖。
本阶段不自动升级或回退。

### 合成下游验证

在 MoteFrame 根目录运行独立包回归。可选的第二条命令沿用阶段 A 的 macOS 宿主条件，
以打包端的文件和可信预期值在合成项目安装，移动项目后核对实际发现的入口和引用。

```sh
python3 -B -m unittest scripts.tests.test_skill_package
python3 -B scripts/skill_host_probe.py --package "$LAB/guides.zip" --sha256 "$SHA" --rev "$REV"
```
