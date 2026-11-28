# 项目规范

## 语言

1. 注释优先使用中文
2. 报错与诊断输出优先使用 ASCII

## 注释

1. 代码自解释，不注释显然逻辑
2. public 函数需保证文档注释覆盖率

## 代码审查

1. 审查算法和数据时尽量追溯原论文、标准或官方实现，核对适用条件与本项目的实现差异。出处无法确认时标明待核实。

## 提交检查

克隆后执行 `git config core.hooksPath .githooks`。提交钩子使用 rustfmt 和 clang-format 检查暂存的 Rust、Slang 和 Java 文件。
