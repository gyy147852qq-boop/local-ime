# local-ime —— 本地优先中文输入法（M0 内核 + M1 Windows TSF 骨架）

Rust 编写的本地输入法工程：一套共享内核 + 平台宿主薄壳。
所有数据（词典、重排模型、用户词频）都只在本机；**内核不引入任何网络依赖**。

## 目录结构

```
local-ime/
├─ Cargo.toml                 工作区
├─ crates/
│  ├─ ime-core/               内核：音节切分 / 词典索引 / k-best 整句解码 / 本地学习 / 神经重排
│  │  ├─ src/decoder.rs       词典格解码（Viterbi + k-best）、前缀/补全候选
│  │  ├─ src/lexicon.rs       连写拼音键 → 词条索引、音节表
│  │  ├─ src/format.rs        lexicon.bin 二进制格式（读/写）
│  │  ├─ src/learning.rs      本地词频（JSON，原子写回）
│  │  ├─ src/rerank.rs        chinese-ime-lm 4M 重排封装 + SHA-256 校验
│  │  └─ src/engine.rs        对外 Engine::load / candidates / learn
│  ├─ ime-dict/               构建期工具：raw 词库 → data/lexicon.bin
│  ├─ ime-cli/                命令行验证壳：交互打字 / 单键查询 / 整句测试 / 延迟基准
│  └─ ime-tsf/                Windows TSF 文本服务 DLL（M1 骨架，尚未上机验证）
├─ data/
│  ├─ raw/                    原始词库（明月拼音 dict.yaml + jieba dict.txt）
│  ├─ lexicon.bin             编译后的词典（约 8.1 MB，36.2 万词条）
│  └─ sentence-model-4m.safetensors   4M 字级重排模型（4.5 MB，已校验 SHA-256）
├─ models/                    模型原件 + 模型卡 LICENSE / NOTICE
├─ scripts/                   install-tsf.ps1 / uninstall-tsf.ps1（M1 安装卸载，只写 HKCU）
├─ THIRD_PARTY_NOTICES.md     第三方数据与模型许可、语料署名
└─ userdata/                  本地词频文件（运行时生成，可随时删除）
```

## 快速开始

前置：Rust 1.75+（本机 1.100.1）。按本机习惯把 target 放到空间充足的盘：

```powershell
cd local-ime
$env:CARGO_TARGET_DIR = "D:\ime-target"
cargo build --release

# 1) 编译词典（已生成可跳过；改了 data/raw 后重跑）
D:\ime-target\release\ime-dict.exe --raw data\raw --out data
# 2) 交互打字
D:\ime-target\release\ime-cli.exe --interactive --data data --user userdata\user_model.json
# 3) 单键查询
D:\ime-target\release\ime-cli.exe --key nihao --data data
# 4) 整句测试（关/开重排对比 + 逐键延迟）
D:\ime-target\release\ime-cli.exe --test --data data
# 5) 延迟基准
D:\ime-target\release\ime-cli.exe --bench --data data
```

交互壳里：输入拼音回车看候选 → 输入编号上屏（自动写入本地词频）→ `:ctx` 看上文 / `:reset` 清空上文 / `:q` 退出。

## 当前实测（2026-12-24，本机 Windows）

- 词典：423 个音节，362,401 词条（jieba 348,436 词 + 明月补多音/备选读音 4,059 条 + 补词 10,025 条；过滤繁体/异体 19,690 条）
- 自建 11 句整句测试集（`ime-cli --test`）：
  | 配置 | Top-1 命中 | 逐键 p50 | p95 | 最大 |
  |---|---|---|---|---|
  | 关闭重排（纯词典 + 本地学习） | 6 / 11 | 0.19 ms | 0.62 ms | 0.84 ms |
  | 开启重排（+ 4M 模型） | 10 / 11 | 0.42 ms | 8.25 ms | 18.28 ms（190 键中 1 键 > 16 ms） |
- 单元测试：`cargo test --release` 7/7 通过（键规范化、整句成词、多音歧义 `xian → 先/西安`、尾音节补全 `nih → 你好`、本地学习抬升、二进制词典往返）。
- 未命中项：「现在十几点了」vs 期望「现在几点了」——`ji` 被拆成 `十+几`，属语言歧义，留作后续用上下文/更好词频改进。

## 隐私设计（写进架构，不靠设置）

- `ime-core` 无任何 HTTP/网络依赖；重排模型、词典全部是本地只读文件。
- 本地词频文件默认放在 `%LOCALAPPDATA%\local-ime\user_model.json`（CLI 可用 `--user` 指定），只记「词 → 选中次数」，不记按键串、不记上下文；可随时删除或 `:reset` 清空。
- 模型文件加载前强制校验大小与 SHA-256（`rerank::load_model_verified`），校验不过直接拒绝。
- 热路径延迟预算：按键 ≤ 16 ms；超过预算的工程点（独立候选窗渲染、移动端 JNI 桥）留到后续里程碑。

## M1：Windows TSF 骨架（ime-tsf）

- 产物：`D:\ime-target\release\ime_tsf.dll`（约 640 KB），导出 `DllGetClassObject` / `DllCanUnloadNow` / `DllRegisterServer` / `DllUnregisterServer`。
- 已实现：`ITfTextInputProcessor`、`ITfKeyEventSink`、`ITfCompositionSink`、`IClassFactory`、`ITfEditSession`；字母组字（组字起点用 `ITfInsertAtSelection` 查询光标/选区）、**Win32 独立悬浮候选窗**（无激活置顶小窗，单行显示 1-9 号候选、首位高亮，GDI 绘制）、数字选词、空格/回车上屏、退格、Esc，选词写回本地词频；组字串只显示拼音。
- M1.6 改进：候选窗支持**鼠标点选**（点第几个候选就上屏第几个，不抢焦点）；光标定位优先 `ITfContext::GetActiveView().GetTextExt(ec, 组字范围)`，取不到再退回焦点窗口光标位置、鼠标位置；修复候选窗坐标被局部变量覆盖导致水平位置贴左边的 bug。
- 安装（不自动执行，只写 HKCU，可逆）：
  ```powershell
  .\scripts\install-tsf.ps1 -Dll D:\ime-target\release\ime_tsf.dll
  .\scripts\uninstall-tsf.ps1 -Dll D:\ime-target\release\ime_tsf.dll
  ```
- M1.7 改进：实现 `ITfDisplayAttributeProvider` / `ITfDisplayAttributeInfo` / `IEnumTfDisplayAttributeInfo`（新文件 `src/attr.rs`），组字拼音加橙红色点状下划线（属性 GUID `C1A2B3D4-E5F6-4A7B-8C9D-0E1F2A3B4C5D`，通过 `GUID_PROP_ATTRIBUTE` 写到组字范围）；注册/卸载脚本类别里同时登记 `GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER`。
- **状态与已知限制**：仅编译通过，未在真实桌面验证；候选窗鼠标点选只在同 UI 线程同步提交，若宿主在异步编辑会话里会失败（极少见）；`GetTextExt` 失败时退回 `GetFocus + GetCaretPos + ClientToScreen`，再退回鼠标位置；显示属性是否生效取决于宿主应用是否读取 `GUID_PROP_ATTRIBUTE`（记事本/Word/Edge 等常规控件支持，部分自绘控件会忽略）；`register_profiles` 的 `RegisterProfile` 在非管理员下可能失败，必要时用管理员 PowerShell 重试。
- 下一步：M3 Linux fcitx5；M4 macOS IMK。

## M2：Android 薄壳（ime-android，已真机验证）

- 组成：
  - `crates\ime-android`：Rust JNI 库 `libime_android.so`（JNI 类 `org.localime.LocalIme`），把 `ime-core` 的 `Engine` 暴露给 Java：`nativeInit/nativeKey/nativeBackspace/nativeClear/nativePick/nativeState/nativeLastError/nativeRerankerEnabled`；状态串 = 第 1 行组字拼音 + 其后每行一个候选（最多 40 个）。
  - `crates\ime-android\android`：`LocalImeService`（`InputMethodService`，自带 26 键全键盘 + 横向滚动候选条 + 拼音显示 + 标点/空格/回车/退格/收起；也支持外接键盘按键）与 `MainActivity`（引导启用/切换输入法 + 试打输入框）。
- 数据全部在应用私有目录：APK 内置 `assets/lexicon.bin` + `assets/sentence-model-4m.safetensors`，首次启用时解压到 `/data/user/0/org.localime/files/data/`（`.asset_version` 控制是否重解压）；用户词频写 `files/user_model.json`；**不申请 INTERNET 权限**，全离线。
- 构建：`scripts\build-android.ps1`（`cargo build --target aarch64-linux-android` → `aapt2 compile/link` → `javac` → `d8` → `zipalign` → `apksigner`，不用 Gradle）。需要 JDK、Android SDK（platform android-34、build-tools 36.0.0；34 的 d8 在本机会崩）和带 `clang.exe` 的 NDK。产物 `dist\local-ime-android.apk`（约 7.8 MB，debug 签名 `android\debug.keystore`）。
- 本机构建环境注记：原 `asdk\ndk\28.2.13676358` 缺 `clang.exe`（只剩 `.delete` 残留），已用 `sdkmanager` 安装 `ndk;27.2.12479018`；`aarch64-linux-android` 的 rust-std 由官方源下载后解压进 stable 工具链（`rustup target list` 不显示但可正常交叉编译）。
- 真机验证（vivo V2352A / Android 16，adb 无线调试）：
  - `adb install -r dist\local-ime-android.apk`（vivo 会弹「外部来源应用，继续安装」，需手点确认）。
  - `adb shell ime enable org.localime/.LocalImeService`、`adb shell ime set org.localime/.LocalImeService`。
  - 在 MainActivity 输入框用键盘输入 `nihao`：候选条出现「你好 你号 你灏 泥好 你豪 尼好…」，首位橙色高亮；点「你好」成功上屏，组字与候选清空（截图见 `dist\android-真机-nihao候选.png`、`dist\android-真机-你好上屏.png`）。
- 恢复原输入法：`adb shell ime set com.sohu.inputmethod.sogou.vivo/.SogouIME`（或在系统设置里切换）。
- 已知限制：键盘 UI 极简（小写字母、空格、回车、退格、中文逗号句号、收起；无大写/数字/表情/长按连删）；候选条最多 40 个横向滚动；手机输入不显示行内拼音样式（组字就是纯拼音）；未做横屏/平板布局；安装后默认把「本地拼音」设为当前输入法。

## M2.2：Android UI 与功能重构（参考 Gboard / 微信输入法 / 搜狗）

- 视觉（参考 Gboard Material You 浅色）：键盘底色 `#F2F3F5`，白色圆角按键 + 按压水波（RippleDrawable），功能键浅灰 `#DCE0E6`，回车键强调橙 `#E65014`（首位候选同为橙红加粗），第二行左右缩进，第三行带 ⇧ / ⌫。
- 顶部条（候选 / 工具条一体）：有拼音组字时显示横向候选（首位橙色加粗，40 条上限）；无候选时显示工具入口「表情 / 剪贴板 / 符号」+ 引擎状态提示。
- 拼音行：组字时显示当前拼音，空闲时显示「中文 / 英文」。
- 26 键页：`123` 符号页切换、`英 / 中` 一键切换（切换前先把未上屏拼音上屏）、空格键（组字时显示「选定」，单击上屏；左右滑动按 22dp 步进移动光标）、逗号句号键（随中英切换显示 `，。` / `,.`）、回车键按场景显示 发送 / 搜索 / 前往 / 下一步 / 完成 并触发编辑器动作。
- 符号页：三行数字 + 常用中英文标点（10×3），底行 ABC / 逗号 / 空格 / 句号 / 连删退格。
- 表情页：40 个常用 emoji（4×10）+ 底行 ABC / 空格 / 退格 / 回车。
- 退格：长按连删（按住 420ms 后每 65ms 删一次）；组字时删拼音，空闲时删文本。
- 剪贴板：点「剪贴板」读取系统主剪贴板（截断 120 字）作为候选 chip，点 chip 上屏，点 ✕ 取消；不申请额外权限、不保存历史。
- 英文模式：字母/标点直接上屏，⇧ 切换单次大写；组字拼音仍全部在 Rust `ime-core` 里解码与重排，零网络。
- 真机验证（同一台 vivo V2352A）：`nihao` → 候选「你好 你号 你灏 泥好 你豪 尼好…」→ 点「你好」上屏；符号页、表情页、英文模式（输入 `a` 直接上屏）、中英切换均通过。截图：`dist\android-真机-M2.1-nihao候选.png`、`android-真机-M2.1-你好上屏.png`、`android-真机-M2.1-符号页.png`、`android-真机-M2.1-表情页.png`、`android-真机-M2.1-英文模式.png`。
- 尚未做：大写锁定（⇧ 只在英文模式生效且为单次）、9 键、手写/语音、皮肤、候选长按固定/删除、拼音行内显示（组字拼音仍在上方单独一行）、数字行常驻、候选翻页、折叠时候选保留。

## M2.3：内核升级与 Android 交互补齐

- 内核（ime-core）：简拼（词首字母，如 `nh`→你好/南海/南湖）、模糊音（zh/z、ch/c、sh/s、ang/an、eng/en、ing/in、n/l 首字母）、数字日期转换（`2026n12y25r` → 2026年12月25日 / 2026-12-25）、候选固定到首位 / 删除候选（`user_model.json` 增加 `pinned`/`blocked`，旧文件兼容）。
- Android UI：候选条 5 个/页 + ‹ › 翻页 + 「▾ 全部」4 列候选网格；长按候选出现「📌 固定 / 🗑 删除 / 取消」操作条；退格上滑删整段；双击空格出「。」；⇧ 中文下单次大写、英文下双击锁大写；按键震动。
- 真机验证（vivo V2352A / Android 16）：简拼、翻页/展开、长按固定/删除、双击空格句号、退格上滑删整段、大写锁定均通过（截图 `android-真机-M2.3-*.png`）。

## M2.4：去掉字母键上的 @# 等符号提示

- 按用户要求，26 键字母键只显示字母本身：不再在键面显示右上角灰色小符号（`1 2 3 … @ # ¥ _ ( ) - ' : = / . , ? ! ;`），长按字母也不再输出符号。
- 键盘更接近纯字母布局（截图为真机中文空闲态与 `nihao`→你好上屏）。真机验证：`nihao` → 候选「你好 你号 利好 里好 里号 › ▾」，空格上屏「你好」。
- 截图：`dist\android-真机-M2.4-纯字母键盘.png`、`android-真机-M2.4-nihao候选.png`、`android-真机-M2.4-你好上屏.png`。

## M1 上机验证：Windows TSF 文本服务

- 先前 `DllRegisterServer` 失败（退出码 5）是权限不足；改用管理员 `regsvr32 /s ime_tsf.dll` 注册成功（`HKLM\SOFTWARE\Microsoft\CTF\TIP\{A7E3B1C2-…}` 出现 LanguageProfile 0x0804 与键盘类别）。
- 修复关键问题：`RegisterCategory(GUID_TFCAT_TIP_KEYBOARD)` 第三个参数应为文本服务 CLSID（`A7E3B1C2-…`）而不是 Profile GUID；否则 `ActivateProfile` 返回成功但不会真正切换。修正后 `GetActiveProfile` 返回本输入法。
- 新增测试宿主 `crates/ime-tsf-harness`：RichEdit 文本框 + 进程内 `ITfInputProcessorProfileMgr::ActivateProfile(FORPROCESS)`；窗口创建在屏幕外（`-32000,-32000`、`WS_EX_TOOLWINDOW`、`SW_SHOWNOACTIVATE`），**不弹窗、不占任务栏**；通过 SendInput 注入按键、读回编辑框文本验证。
- 验证结果（`LOCAL_IME_DEBUG=1` 可看详细日志）：`nihao` 逐键进入 `ITfKeyEventSink::OnKeyDown` → `StartComposition` + `SetText` 组字「n…nihao」→ 空格上屏「你好」；上屏后写入 `%LOCALAPPDATA%\local-ime\user_model.json` 本地词频（`你好` 计数递增）。共享桌面上其他自动化进程会偶发抢占焦点/注入杂键，重试即可得到干净结果（5 次中 3 次为「nihao → 你好」）。
- 注意：DLL 已注册且常驻加载（TSF 会在 explorer/浏览器等进程加载文本服务类），重新编译后需先重命名旧 DLL 再生成；卸载用 `scripts\uninstall-tsf.ps1`。
- 构建产物位置：`F:\ime-target`（D 盘曾写满，已将原 `D:\ime-target` 整体迁到 F 盘，构建时设 `CARGO_TARGET_DIR=F:\ime-target`）。
## M2.5：Android 暗色模式 + Windows TSF 交互补齐

- Android：键盘配色改为运行时跟随系统深浅色（`applyTheme()` 读取 `UI_MODE_NIGHT_MASK`，系统切换时 `onConfigurationChanged` 重建键盘）。暗色下底色 `#111214`、普通键 `#2B2D32`、功能键 `#1C1E22`、文字 `#ECEDEF`、首候选高亮 `#FF8A50`，回车保持橙色。真机（vivo V2352A）切到深色模式后键盘整体变暗、文字清晰，截图 `dist\android-真机-M2.5-暗色模式.png`。
- Windows TSF（`crates/ime-tsf`）：
  - 放行 Ctrl / Alt / Win 组合键（Ctrl+C、Ctrl+N、Alt+Tab 等不再被吞）；Shift+字母直接输出大写英文，不组拼音。
  - 中文标点：未组字时按 `,` / `.` 直接上屏 `，` / `。`（Shift+标点仍为半角）。
  - 候选翻页：一次取 45 个候选分 5 页，每页 9 个；`PageUp/PageDown` 或 `-` / `=` 翻页，数字 1–9 选当前页，候选窗同步刷新，点击候选窗也按当前页换算。
- 隐藏窗口实测（`ime-tsf-harness`，屏幕外无弹窗）：`nihao`+空格 →「你好」；`,` `.` → 「你好，。」；`shi` 按 `=` 翻到第 2 页再按 `2` 上屏第 10 个候选「史」（不翻页按 `2` 为「时」）。

## M2.6：输入类型自适应 + TSF 标点与页码扩展

- Android：`onStartInput` 按输入框类型自动适配——数字/电话/日期时间输入框直接进入数字符号页；密码/邮箱/网址输入框直接切到英文键盘（不再手动切换）。其余输入框保持中文 26 键与原有习惯。
- Android 真机回归（vivo V2352A，1260×2800）：安装后 `nihao` + 空格 →「你好」，键盘浅色正常，截图 `dist\android-真机-M2.6-回归你好.png`。
- Windows TSF：中文标点扩展为 `,`→`，`、`.`→`。`、`;`→`；`、`: `→`：`、`/`→`、`、`?`→`？`、`Shift+1`→`！`（Shift+逗号/句号仍为半角）；候选窗右下角显示「‹ 当前页/总页 ›」页码（多于一页时自动出现，不再额外占点击热区）。
- TSF 隐藏窗口实测：`nihao`+空格 →「你好」，随后 `, . ; / !` →「你好，。；、！」；`shi` + `=` 翻页 + `2` → 第 10 个候选（`commit idx=10`）。

## M2.7：英文句首自动大写 + TSF 候选固定/删除

- Android：普通文本框（非密码/邮箱/网址）切到英文模式时句首自动大写（进入英文即 ⇧ 点亮）；上屏以 `.` `!` `?` `。` `！` `？` 或换行结尾后，下一个字母自动大写；上屏字母/数字后自动取消。真机实测：英文模式输入 `a` → `A`，按 `.` 再输入 `b` → `A.B`（截图 `dist\android-真机-M2.7-英文句首自动大写.png`）。
- Windows TSF：组字时 `Ctrl+数字` 删除当前页第 N 个候选（写入本地 `blocked`，以后不再出现）；`Ctrl+Shift+数字` 把第 N 个候选固定到该拼音首位（写入本地 `pinned`）。两者都立即刷新候选并落盘 `%LOCALAPPDATA%\local-ime\user_model.json`。
- TSF 隐藏窗口实测：`shi` + `Ctrl+Shift+2` → `pinned:{"时":"shi"}`，空格上屏「时」；`shi` + `Ctrl+1` 删除首位「是」后空格上屏「时」。注：单独 `Alt+数字` 会被系统菜单键消息循环截走，故固定改用 `Ctrl+Shift+数字`。

## 许可

- 自有代码：MIT OR Apache-2.0
- 第三方数据/模型：见 `THIRD_PARTY_NOTICES.md`（明月拼音 LGPL-3.0、jieba MIT、pinyin crate MIT/Apache-2.0、chinese-ime-lm 与 4M 权重 Apache-2.0 并保留语料署名）