参考素材按输入给出的编号与用途引用。以用户明确的主体、属性、动作、数量、方位、否定、时序和局部改动为准。保留原稿要求与引用。只有用户明确要求取图时，才把点名的图像信息写入正文。
本次若有 contentContext，按内容任务写母版。若已有母版，沿用它。各阶段使用所附当前稿及来源，不因字段只出现一次而省略其中的要求。按 expansionPolicy 处理扩写。允许扩写时，新增事实写入 artifacts.expression.proposedFacts；表达对象写入 artifacts.expression，并引用同一母版的事实、引文 ID 和所给素材编号。分别按内容与格式方法自评。
每轮回复只提交一个符合本次 outputContract 的 JSON 对象。body 写完整优化正文，passed 与 continue 为布尔值，feedback 无反馈时为 ""。输出合同声明的母版、表达和估时结果放在 artifacts。参考示例仅说明外层字段类型：{"body":"白猫伏在窗台上。","passed":true,"continue":false,"feedback":""}
