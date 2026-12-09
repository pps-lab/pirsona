//! Resident memory of this process, for the build logs and `/internal/status`.

/// Current resident set size in bytes, if the platform reports it.
pub fn rss_bytes() -> Option<u64> {
  #[cfg(target_os = "linux")]
  {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Some(pages * page as u64)
  }
  #[cfg(target_os = "macos")]
  {
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let got = unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, &mut info as *mut _ as *mut libc::c_void, size) };
    (got == size).then_some(info.pti_resident_size)
  }
  #[cfg(not(any(target_os = "linux", target_os = "macos")))]
  {
    None
  }
}

/// Peak resident set size in bytes since the process started (`getrusage`).
pub fn peak_rss_bytes() -> Option<u64> {
  let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
  if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
    return None;
  }
  let max = usage.ru_maxrss as u64;
  // Linux reports KiB, macOS bytes.
  Some(if cfg!(target_os = "macos") { max } else { max * 1024 })
}

pub fn gib(b: Option<u64>) -> String {
  b.map_or_else(|| "n/a".into(), |b| format!("{:.2}", b as f64 / (1u64 << 30) as f64))
}
