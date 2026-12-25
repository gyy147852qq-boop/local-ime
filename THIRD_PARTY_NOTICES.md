# 第三方数据与模型声明（THIRD_PARTY_NOTICES）

本项目的**自有代码**（crates/）采用 MIT OR Apache-2.0 双许可；以下第三方数据/模型/库按各自许可使用。

## 1. 明月拼音词典（rime-luna-pinyin）
- 来源：https://github.com/rime/rime-luna-pinyin （文件 `luna_pinyin.dict.yaml`）
- 许可：GNU LGPL-3.0
- 用途：音节表、多音字备选读音、补词。构建产物 `data/lexicon.bin` 由它派生，再分发 `lexicon.bin` 时请遵守 LGPL-3.0（提供对应源码/构建脚本即可，本仓库已包含 `crates/ime-dict`）。

## 2. jieba 词典
- 来源：https://github.com/fxsjy/jieba （文件 `jieba/dict.txt`）
- 许可：MIT License（Copyright (c) 2013 Sun Junyi）
- 用途：词条与语料词频（`data/lexicon.bin` 的主要词频来源）。

## 3. pinyin crate（rust-pinyin）
- 来源：https://crates.io/crates/pinyin （版本 0.11.0）
- 许可：MIT OR Apache-2.0
- 用途：构建期推导短语级主读音。

## 4. chinese-ime-lm 重排模型与推理代码
- 模型：`msime/pinyin-ime-reranker-4M`（https://huggingface.co/msime/pinyin-ime-reranker-4M）
- 文件：`data/sentence-model-4m.safetensors`，4,486,280 字节
- SHA-256：`86ac529510cb3b4968a5e6ade83ec8080f5b34a0a681e75c362accbbd387d1c1`
- 许可：Apache-2.0（权重与推理 crate `chinese-ime-lm` 0.2.1 均为 Apache-2.0）
- 语料署名（模型卡要求随权重重分发保留，亦内嵌在权重文件 `__metadata__` 中）：
  > Trained on the Chinese portion of C4 (ODC-BY, https://huggingface.co/datasets/allenai/c4)
  > and LCCC (MIT, https://github.com/thu-coai/CDial-GPT).
- 说明：`models/` 目录下保留了模型卡随附的 `LICENSE-reranker-4M.txt` 与 `NOTICE-reranker-4M.txt`。

## 5. windows / windows-core crate
- 来源：crates.io（Microsoft，MIT OR Apache-2.0），仅 `ime-tsf` 使用。