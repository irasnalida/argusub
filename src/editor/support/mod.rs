//! Editor-only support code: automation, benchmarks and shortcuts metadata.

#[cfg(all(feature = "automation", debug_assertions))]
pub(crate) mod automation_hooks;
#[cfg(feature = "bench")]
pub(crate) mod bench_support;
pub(crate) mod shortcuts_catalog;
