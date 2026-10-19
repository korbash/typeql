//! Reproducible wall time and sampled process-tree memory for an external command.
//! Usage: measure_process OUTPUT RUNS CWD COMMAND [ARGS...]
//! Each run starts a fresh process; this does not evict the OS filesystem cache.
use serde_json::json;
use std::{
    collections::BTreeSet,
    env, fs,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
fn memory(pid: u32, seen: &mut BTreeSet<u32>) -> (u64, u64) {
    if !seen.insert(pid) {
        return (0, 0);
    }
    let text = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    let value = |key: &str| {
        text.lines()
            .find_map(|line| {
                line.strip_prefix(key)?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .unwrap_or(0)
    };
    let mut total = (value("Pss:"), value("Rss:"));
    // A worker may fork from a non-main thread. Inspect all thread child lists.
    if let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) {
        for task in tasks.flatten() {
            if let Ok(children) = fs::read_to_string(task.path().join("children")) {
                for child in children
                    .split_whitespace()
                    .filter_map(|id| id.parse::<u32>().ok())
                {
                    let (pss, rss) = memory(child, seen);
                    total.0 += pss;
                    total.1 += rss;
                }
            }
        }
    }
    total
}
#[cfg(not(target_os = "linux"))]
fn memory(_: u32, _: &mut BTreeSet<u32>) -> (u64, u64) {
    (0, 0)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() < 4 {
        return Err("usage: measure_process OUTPUT RUNS CWD COMMAND [ARGS...]".into());
    }
    let output = Path::new(&args[0]);
    let runs: usize = args[1].to_string_lossy().parse()?;
    if runs == 0 {
        return Err("RUNS must be positive".into());
    }
    fs::create_dir_all(output)?;
    let mut measurements = Vec::new();
    for run in 1..=runs {
        let stdout = fs::File::create(output.join(format!("run-{run:03}.stdout")))?;
        let stderr = fs::File::create(output.join(format!("run-{run:03}.stderr")))?;
        let start = Instant::now();
        let mut child = Command::new(&args[3])
            .args(&args[4..])
            .current_dir(&args[2])
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .spawn()?;
        let mut peak_pss = 0;
        let mut peak_rss = 0;
        let mut samples = 0;
        let status = loop {
            let (pss, rss) = memory(child.id(), &mut BTreeSet::new());
            peak_pss = peak_pss.max(pss);
            peak_rss = peak_rss.max(rss);
            samples += 1;
            if let Some(status) = child.try_wait()? {
                break status;
            }
            thread::sleep(Duration::from_millis(10));
        };
        let measurement = json!({"run":run,"wall_ms":start.elapsed().as_secs_f64()*1000.,"sampled_peak_tree_pss_kib":peak_pss,"sampled_peak_tree_rss_kib":peak_rss,"memory_samples":samples,"exit_code":status.code(),"success":status.success()});
        eprintln!("{measurement}");
        measurements.push(measurement);
        fs::write(
            output.join("measurements.json"),
            serde_json::to_vec_pretty(
                &json!({"command":args[3..].iter().map(|v|v.to_string_lossy()).collect::<Vec<_>>(),"cwd":args[2].to_string_lossy(),"fresh_process_per_run":true,"filesystem_cache":"not evicted","memory":"Linux /proc process-tree PSS/RSS, sampled every 10ms plus sampling overhead; not an exact kernel high-water mark","runs":measurements}),
            )?,
        )?;
        if !status.success() {
            return Err(format!("measurement run {run} failed: {status}; see saved stderr").into());
        }
    }
    Ok(())
}
