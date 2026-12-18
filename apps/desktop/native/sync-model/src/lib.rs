//! 多台电脑同步的参考模型（规格 `docs/multi-device-sync.md` §8；WI-04 交付）。
//!
//! 与生产代码无关的纯函数：不依赖 store、service、sync-protocol，单元表、外键表、组合行都在这里独立写一遍。
//! 生产实现（`atm_store::sync::apply` 等）拿它比对；之后各 WI 也拿它比对（R1-P2-05）。
//!
//! | 块 | 模块 | 规格 |
//! | --- | --- | --- |
//! | 版本合并（取最大、并集、活动时间、墓碑） | [`merge`] | §8.2 |
//! | 可应用集合（暂存的不动点） | [`applicable`] | §8.3 |
//! | 物化与投影 | [`materialize`] | §8.4 |
//! | 覆盖、检查点、换钥边界、缺块去向 | [`coverage`] | §8.5、§6.10 `route` |
//! | 带种子的生成器（3 台机器的随机操作与交付） | [`generate`] | §8.6 末尾 |
//!
//! 只建模一个项目：项目之间没有外键（§5.8），逐项目应用互不影响。

pub mod applicable;
pub mod coverage;
pub mod generate;
pub mod materialize;
pub mod merge;
pub mod types;

pub use types::*;
