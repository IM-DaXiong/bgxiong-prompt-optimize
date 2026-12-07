# PLAN: 独立提示词优化对齐比格熊选模与思考控制（2026-12-07）

## 目标
连上比格熊后，工具栏「目标模型」旁可选全部文本模型；可开关思考、可选思考强度；请求参数真正传到比格熊网关，行为与客户端生成内容对齐。

## 现状证据
1. prompt-optimize 工具栏仅展示「已连比格熊 · 模型名」，不可选；设置对话框已有文本模型下拉，但不含思考控件。
2. `/v1/catalog/models?capability=llm.chat` 已返回 11 个文本模型（含 provider/bindingId）。
3. `creator-llm-chat.schema.json` / `ChatInput` 无 enableThinking、thinkingEffort；`additionalProperties:false`，外部无法传思考。
4. `llm_chat::complete*` 调用 `complete_llm_chat_with_stream` 时 thinking/effort 均为空。
5. prompt-optimize `complete_via_bigbear_target` 不传 thinking；`text_thinking` 仅在非 bigbear 直连路径生效。

## 方案
### A. ai-story 协议（独立 worktree 编译）
1. schema + ChatInput 增加可选 `enableThinking:boolean`、`thinkingEffort:string`。
2. complete/stream 路径把二者映射为 ThinkingRequest + effort，传入文本完成链路（对齐 assistant_chat）。
3. catalog 每条模型附带 `thinking` 能力摘要（supported/defaultEnabled/effort.levels/defaultLevel），供外部探测一轮拿到 UI 所需。
4. 定向单测：合同接受/拒绝字段；catalog 含 thinking；有条件时对 complete 路径做单元级断言。

### B. prompt-optimize
1. 工具栏：比格熊在线时，在「目标模型」旁增加「文本模型」下拉（catalog 列表）；旁挂思考开关/强度控件（按能力显示）。
2. 配置持久化 enableThinking / thinkingEffort（按模型偏好，对齐客户端语义）。
3. probe DTO 解析 catalog.thinking；BigBearChatRequest 带上 enableThinking/thinkingEffort。
4. 设置页模型选择与工具栏同步；无完整 ContextMenu 依赖时用同等选项的紧凑控件。

## 验证预算
- ai-story worktree：`cargo test` 定向 llm_chat / contract（自带 CARGO_TARGET_DIR）。
- prompt-optimize：编译 runtime/app；可用时 curl 网关合同自检；不打完整发行包。
- 不抢主仓 cargo；不杀用户进程；不推远程。合入各自本地 main。

## 生效
协议改动需用户重启比格熊宿主 EXE 后网关才带新字段；prompt-optimize 需用新编独立 EXE / 旁路目录验收。

## 实施记录（本机）
- 已改 prompt-optimize：工具栏文本模型+思考控件；config/API/网关请求带 enableThinking/thinkingEffort；catalog thinking 解析。
- 已改 ai-story worktree gent/prompt-opt-thinking-align：llm.chat 合同与 complete 路径 + catalog thinking 摘要。
- 验证：prompt-optimize-runtime bigbear/config 单测通过；ai-story 定向 cargo test 在独立 target 进行中。
- 未推远程。
