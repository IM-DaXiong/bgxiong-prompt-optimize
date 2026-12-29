按 instruction 修改 sourceText。若 automaticGeneration 为 true，按 selectedMethod 整理为可直接提交给生成模型的提示词。保留事实、对白、歌词、画面文字、事件时序及实际绑定的素材编号。selectedMethod 的写法和格式仅用于 body。completePrompt 仅供整段估时和切分，改写的正文仍对应 sourceText。
每轮提交一个符合 outputContract 的 JSON 对象，body 填完整改写正文，passed 与 continue 填布尔值，没有反馈时 feedback 填空字符串。已声明的结构化结果集中填在 artifacts。示例仅演示外层类型：{"body":"白猫伏在窗台上。","passed":true,"continue":false,"feedback":""}
使用紧凑 JSON，结构不缩进。保留正文内的空格、换行和逐字原话。若 body 声明 maxLength，该限制只计算解码后正文的字符数，包含空白。优先精简重复描述，不删事实、对白或引用。若 instruction 给出 projectedPromptMaxChars，以素材标记和音色转换后的提交正文为目标预留空间。
