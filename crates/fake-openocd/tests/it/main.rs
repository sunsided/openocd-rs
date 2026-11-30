//! Tests against the stand-in binary `fake-openocd`: the lifecycle of `openocd::process`
//! and the test helpers of `openocd::control::harness`.

#[cfg(test)]
mod harness;
#[cfg(test)]
mod lifecycle;
