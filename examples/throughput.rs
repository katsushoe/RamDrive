//! Sequential I/O test. Only creates new delete-on-close files on the specified volume.
use std::{
    env,
    fs::OpenOptions,
    io::{self, Read, Seek, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    thread,
    time::Instant,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING};

const MIB: usize = 1024 * 1024;
const TOTAL: usize = 512 * MIB;
#[link(name = "kernel32")]
extern "system" {
    fn GetSystemTimes(idle: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
}
fn cpu() -> io::Result<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (0, 0, 0);
    // GetSystemTimes はカーネル時間にアイドル時間を含める。
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((idle, kernel + user))
}
fn usage(a: (u64, u64), b: (u64, u64)) -> f64 {
    let elapsed = b.1.saturating_sub(a.1);
    if elapsed == 0 {
        return 100.0;
    }
    100.0 * elapsed.saturating_sub(b.0.saturating_sub(a.0)) as f64 / elapsed as f64
}
fn quiet(deadline: Instant) -> io::Result<f64> {
    loop {
        let before = cpu()?;
        thread::sleep(std::time::Duration::from_secs(5));
        let load = usage(before, cpu()?);
        if load <= 20.0 {
            return Ok(load);
        }
        println!("waiting CPU {load:.1}%");
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "CPU above 20%"));
        }
    }
}
fn run_parallel<T: Send>(
    items: &mut [T],
    job: impl Fn(&mut T) -> io::Result<()> + Sync,
) -> io::Result<f64> {
    let start = Instant::now();
    thread::scope(|s| {
        let jobs: Vec<_> = items.iter_mut().map(|item| s.spawn(|| job(item))).collect();
        for j in jobs {
            j.join().map_err(|_| io::Error::other("worker panic"))??;
        }
        Ok::<(), io::Error>(())
    })?;
    Ok(TOTAL as f64 / start.elapsed().as_secs_f64() / 1e9)
}
fn median(mut numbers: Vec<f64>) -> f64 {
    numbers.sort_by(f64::total_cmp);
    numbers[numbers.len() / 2]
}
fn test(root: &Path, n: usize, block: usize) -> io::Result<()> {
    if n == 0 || block == 0 || !TOTAL.is_multiple_of(n) || !(TOTAL / n).is_multiple_of(block) {
        return Err(io::Error::other("Invalid transfer size"));
    }
    let mut files = Vec::new();
    let count = TOTAL / n / block;
    let mut pattern = vec![0u8; block];
    let mut seed = 123456789u32;
    for b in &mut pattern {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *b = seed as u8;
    }
    for index in 0..n {
        let path = root.join(format!("ramdrive-bench-{}-{index}.tmp", std::process::id()));
        let f = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_DELETE_ON_CLOSE)
            .open(path)?;
        let mut storage = vec![0u8; block + 4096];
        let offset = storage.as_ptr().align_offset(4096);
        storage[offset..offset + block].copy_from_slice(&pattern);
        files.push((index, f, storage, offset));
    }
    let mut reads = vec![];
    let mut writes = vec![];
    let load = quiet(Instant::now() + std::time::Duration::from_secs(120))?;
    let before = cpu()?;
    for pass in 0..6 {
        let w = run_parallel(&mut files, |(index, f, data, off)| {
            let buf = &mut data[*off..*off + block];
            f.rewind()?;
            for i in 0..count {
                buf[..8].copy_from_slice(&(((pass * n + *index) * count + i) as u64).to_le_bytes());
                f.write_all(buf)?;
            }
            f.sync_all()
        })?;
        let r = run_parallel(&mut files, |(_, f, data, off)| {
            f.rewind()?;
            for _ in 0..count {
                f.read_exact(&mut data[*off..*off + block])?;
            }
            Ok(())
        })?;
        run_parallel(&mut files, |(index, f, data, off)| {
            f.rewind()?;
            let buf = &mut data[*off..*off + block];
            for i in 0..count {
                f.read_exact(buf)?;
                if buf[..8] != (((pass * n + *index) * count + i) as u64).to_le_bytes()
                    || buf[8..] != pattern[8..]
                {
                    return Err(io::Error::other("data mismatch"));
                }
            }
            Ok(())
        })?;
        if pass > 0 {
            reads.push(r);
            writes.push(w);
        }
    }
    println!("CPU before={load:.1}% during={:.1}%", usage(before, cpu()?));
    println!(
        "threads={n} KiB={} read={:.3} write={:.3} GB/s verified samples={reads:.2?}/{writes:.2?}",
        block / 1024,
        median(reads.clone()),
        median(writes.clone())
    );
    Ok(())
}
fn main() -> io::Result<()> {
    let root = env::args_os().nth(1).ok_or_else(|| {
        io::Error::other("Specify an empty test directory with at least 512 MiB free")
    })?;
    for (n, b) in [
        (1, 1024),
        (1, 2048),
        (2, 1024),
        (4, 1024),
        (4, 256),
        (4, 2048),
        (4, 4096),
        (1, 1024),
    ] {
        test(Path::new(&root), n, b * 1024)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn load_boundaries() {
        assert_eq!(usage((10, 30), (90, 130)), 20.0);
        assert_eq!(usage((10, 30), (10, 30)), 100.0);
        assert_eq!(usage((10, 30), (110, 130)), 0.0);
    }
}
