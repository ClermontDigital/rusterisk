//! How much memory the engine uses.

use std::fs;

/// In bytes, without files that the kernel can read again. `None` where the system does not say it
/// like Linux.
pub fn used() -> Option<usize> {
    anonymous(&fs::read_to_string("/proc/self/status").ok()?)
}

fn anonymous(status: &str) -> Option<usize> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"))?;
    let kilobytes: usize = line.trim().strip_suffix(" kB")?.parse().ok()?;
    kilobytes.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_kernel_says() {
        let status =
            "Name:\trusterisk\nVmRSS:\t    5000 kB\nRssAnon:\t     152 kB\nRssFile:\t 9 kB\n";
        assert_eq!(anonymous(status), Some(152 * 1024));
        for other in [
            "",
            "RssAnon:",
            "RssAnon: 152",
            "RssAnon: x kB",
            "VmRSS: 1 kB",
        ] {
            assert_eq!(anonymous(other), None, "{other}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn what_it_uses_grows_with_what_it_keeps() {
        let before = used().unwrap();
        let kept = vec![1_u8; 32 * 1024 * 1024];
        assert!(used().unwrap() > before + kept.len() / 2);
    }
}
