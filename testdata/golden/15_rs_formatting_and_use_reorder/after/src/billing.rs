use std::collections::HashMap;
use std::path::PathBuf;

pub fn helper_a() -> usize { 1 }
pub fn helper_b() -> usize { 2 }
pub fn helper_c() -> usize { 3 }
pub fn helper_d() -> usize { 4 }
pub fn helper_e() -> usize { 5 }
pub fn helper_f() -> usize { 6 }
pub fn helper_g() -> usize { 7 }

pub fn build_summary(
    counts: &HashMap<String, usize>,
    out_path: &PathBuf,
) -> usize {
    counts.values().sum::<usize>() + out_path.as_os_str().len()
}
