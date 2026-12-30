//! 多台电脑同步（机器空间）的线上格式：`docs/multi-device-sync.md` §1、§2、§5、§6.17、§7.2（WI-06）。
//!
//! 与手机空间完全分开：键前缀 `atm2`（手机 `atm1`）、HKDF salt `atm-desk/v1`（手机 `atm-sync/v1`）、配对码
//! `atmd1:`（手机 `atm1:`）、信封 v2（分片键带密文摘要）。这里只有纯函数与文档结构：编码、解码、校验、规范化、
//! 尺寸检查与名册协商；不做网络、不碰磁盘、不持有令牌（连接器在 WI-07）。
//!
//! 文档明文的写法：可变文档与批、段按字段的声明顺序写紧凑 JSON（与规格的示例同序）；按内容校验、要比较 `h`
//! 的对象（分区、B、外置块）写 JCS，同样的内容一定得到同样的字节。

pub mod blob;
pub mod docs;
pub mod envelope;
pub mod ids;
pub mod keys;
pub mod lan;
pub mod limits;
pub mod manifest;
pub mod names;
pub mod pairing;
pub mod partition;
pub mod record;
pub mod rekey;
pub mod roster;
pub mod units;
pub mod wire;

pub use names::DeskKeys;
pub use wire::{Version, version};
