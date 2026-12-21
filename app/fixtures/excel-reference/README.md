# Nookrel Excel 独立参考工作簿集（T081 / EC-10）

本目录保存由独立已授权桌面版 **Microsoft Excel 16.0.20625.20206（x64，zh-cn）** 生成的合成参考工作簿与逐格期望清单，作为 `T081`、`T086–T092`、`T096`、`T097` 及 `T171 (A11)` 的唯一独立对照基准。所有期望值均由真实 Excel 计算与刷新得到，严禁由被测引擎自造期望或使用缓存值替代重算。

## 参考样本清单

| 编号 | 文件 | 日期系统 | 覆盖范围 |
| --- | --- | --- | --- |
| `ref_01_conditional_stats` | `ref_01_conditional_stats.xlsx` | 1900 | 多层 `IF`、`IFS`、`AND`、`OR`、`IFERROR`、空值与错误传播、`SUMIFS`、`COUNTIFS`、`AVERAGEIFS`、`SUMPRODUCT`、`SUBTOTAL` 与隐藏/筛选行 |
| `ref_02_lookup_dynarray` | `ref_02_lookup_dynarray.xlsx` | 1900 | `XLOOKUP`、`VLOOKUP`、`INDEX`/`MATCH`、跨表命名区域、`FILTER`、`SORT`、`UNIQUE`、`SEQUENCE`、动态数组溢出与 `#SPILL!` 冲突及解除 |
| `ref_03_text_date_1900` | `ref_03_text_date_1900.xlsx` | 1900 | `TEXT`、`TEXTJOIN`（中英混排）、`DAYS`、`DATEDIF`、`EOMONTH`（闰年/跨年）、`WORKDAY`、`NETWORKDAYS`、固定时钟基准 |
| `ref_04_date_1904` | `ref_04_date_1904.xlsx` | 1904 | 1904 日期系统下的 `DATE`、`EOMONTH`、`WORKDAY`、`DAYS`、`TEXT` 及闰年/跨年边界 |
| `ref_05_numeric_financial_composite` | `ref_05_numeric_financial_composite.xlsx` | 1900 | `ROUND`、精度边界、金额显示精度、`PMT`、`NPV`、`IRR`（收敛与 `#NUM!` 不收敛）、`LET`、嵌套表达式、混合引用、200 行大范围依赖、独立 `CircularRef` 循环引用表 |
| `ref_06_charts_pivot` | `ref_06_charts_pivot.xlsx` | 1900 | 柱状图、折线图、饼图三类图表及真实数据透视表（分组、求和、计数），含修改源数据刷新后的前后期望值 |

## 比对规则（PRD §8.3）

- **金额（`currency_display_exact`）**：按显示精度与约定舍入结果精确比对（差值必须为 0）。
- **一般浮点（`float_1e9`）**：绝对误差 `<= 1e-9` 或相对误差 `<= 1e-9`。
- **日期、文本、逻辑值、错误类型与数组尺寸**：逐项精确相等。
- **固定时间与随机条件**：固定基准日期 `2026-12-15`（1900 序列号 `46371`，1904 序列号 `44909`）；`RAND()`/`RANDBETWEEN` 约定区间与确定性种子 `20261215`。

## 兼容边界声明（R08/8.3#11a）

不作等价承诺的桌面 Excel 历史/扩展能力包括：VBA 宏（`.xlsm` / `vbaProject.bin`）、Excel 4.0 宏表、外部数据连接与 Power Query（`connections.xml` / `externalLinks`）、第三方插件与 XLL。遇到未支持元素时必须列出位置与影响、保留不可变原件，并提供只读查看或经确认生成转换副本，禁止静默丢弃。
