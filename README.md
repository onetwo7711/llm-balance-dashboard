# 大模型余额看板

一款macOS桌面应用，用于同时查看智谱GLM、DeepSeek、Kimi与MiniMax四个平台的API账户剩余金额。应用自带后台查询服务，双击即用，不需要安装运行时，也不需要手动打开浏览器。

## 功能

- 四个平台余额卡片展示：金额、币种、最近更新时间、余额构成明细、数据来源与本次查询耗时；MiniMax 使用订阅Key时改为展示套餐额度百分比与窗口重置时间。
- 厂商筛选为勾选式多选：可只看一家、两家或三家，「全部」一键全选，至少保留一家；主窗口与悬浮窗同步。
- 卡片按数量与窗口宽度自适应排版：1张单列、2张两列、3张三列、4张四列，窗口变窄时逐级降级，不会出现孤行。
- 手动刷新与定时自动刷新（关闭／每1分钟／每5分钟／每15分钟／每30分钟），带倒计时。
- 12类错误分类提示：密钥未配置、密钥无效、余额不足、请求限流、接口变更、网络异常等，每类都给出错误码与处置建议。
- 主窗口与悬浮窗两种形态：悬浮窗无边框半透明，支持拖动、30%至100%透明度调节、置顶开关，尺寸、位置、透明度与置顶状态均会记忆。
- 快捷键：`CommandOrControl+Shift+B`显示或隐藏悬浮窗，`CommandOrControl+Shift+W`唤起主窗口。
- API密钥可直接粘贴，菜单栏提供完整的「编辑」菜单。

## 支持的平台

| 平台 | 密钥要求 | 余额接口 |
|---|---|---|
| 智谱GLM | 标准API Key；Coding Plan套餐密钥不能查询余额 | 控制台账户接口，多端点回退 |
| DeepSeek | 平台控制台API Keys页面创建 | 官方余额接口 |
| Kimi | 开放平台API Keys；国内站与国际站密钥互不通用 | 官方余额接口 |
| MiniMax | 订阅Key（M Plan／Token Plan）或Admin Key，程序自动识别；Admin API仍为Beta定向开放，需联系销售开通 | 套餐额度接口（百分比）／Admin余额接口（金额） |

未配置密钥的平台，卡片会一直显示「尚未配置」。

MiniMax 卡片按密钥类型自动切换：订阅Key 走`/backend/account/token_plan/remains_percent`，主数值显示剩余比例最紧的窗口（5小时或周），下方列出两个窗口的已用百分比、状态与重置时间；Admin Key 走`/v1/admin/balance`，展示按量付费余额金额。程序先试额度接口，失败再回退余额接口，两者都不可用时错误提示会同时给出两个接口的返回。

## 安装

当前交付为 Tauri 版，在`desktop/dist-tauri/`下取`大模型余额看板-1.0.0-arm64.dmg`（约2.5MB）或同名zip：dmg双击挂载后把应用拖入「应用程序」，zip解压后直接双击应用。应用为ad-hoc签名，首次启动若被Gatekeeper拦下，可在「系统设置→隐私与安全性」中放行。

旧版 Electron 实现仍在`desktop/dist/`（约128MB），功能相同但体积大得多，仅供对照。

## 目录结构

```
src-tauri/               当前实现：Tauri 2 + Rust
  src/main.rs            入口：菜单、快捷键、启动流程
  src/windows.rs         主窗口与悬浮窗（用完销毁）、状态记忆、跨窗口广播
  src/commands.rs        IPC 命令：配置读写、并发余额查询、窗口控制
  src/config.rs          厂商注册表、配置读写与校验（沿用旧配置目录）
  src/providers/         四厂商查询：glm / deepseek / moonshot / minimax
  src/error.rs           12 类错误模型与提示文案
  src/http.rs            HTTP 封装与数值解析
  tests/core.rs          核心逻辑单元测试
  icons/                 应用图标
public/                  页面：index.html、app.js、styles.css（前后端共用）
server.js                旧版 Electron 用的本地服务（零第三方依赖，Node 18+）
desktop/                 旧版 Electron 应用（Electron 45）
  main.js / preload.js   主进程与预加载桥
  build/                 应用图标源
  dist/                  Electron 构建产物，不纳入版本库
tools/md2html.py         说明文档渲染脚本
output/                  说明文档与历次修订记录
```

## 开发与构建

Tauri 版（当前）需要 Rust 1.89+ 与 Xcode 命令行工具：

```bash
cd src-tauri && cargo build --release   # 产出 target/release/llm-balance-dashboard
cd src-tauri && cargo test --release    # 运行核心逻辑单元测试
```

国内网络可在本仓库`.cargo/config.toml`配置 crates 镜像（该文件不纳入版本库）。

旧版 Electron 依赖安装在本仓库之外进行，构建产物不纳入版本库：

```bash
cd desktop && npm start      # 启动应用开发模式
cd desktop && npm run icon   # 重新生成应用图标
cd desktop && npm run pack   # 生成免安装目录
cd desktop && npm run dist   # 按当前平台打包
```

说明文档的重建流程：修改`output/`下某一轮修订的`stage1/final_draft.md`，运行`python3 tools/md2html.py`生成HTML，再用html-to-doc的`convert_doc.py`转换为docx，输出到`output/00-最终交付/`。

## 隐私与配置

- API密钥只保存在本机的用户配置目录，文件权限仅当前用户可读：macOS为`~/Library/Application Support/API账户余额看板/config.json`。
- 页面只接收脱敏后的密钥尾号，密钥明文不会回传到界面，也不会上传到任何服务器。
- 应用只在本机回环地址上提供服务，同一网络中的其他设备无法访问。
- 可用环境变量`BALANCE_DATA_DIR`把配置放到自定义目录。

## 使用边界

软件只做余额的读取与展示，不提供账号登录、充值、账单明细与历史趋势、余额告警与通知、数据导出、多账户切换，也不修改平台账户设置。查询过程不调用模型推理，不产生token消耗。

智谱官方未提供公开的余额查询接口，应用使用平台控制台所使用的账户接口并做多端点回退；该接口可能随平台改版失效，届时可在设置中填写自定义余额接口地址。

千问、百度、腾讯混元与豆包已确认不做：这些平台的余额在各自云账号体系内，需要AK/SK签名，模型API Key查不到余额。
