//! icc-bench — M0 latency/throughput harness for dragon-icc.
//!
//! Usage: icc-bench [doctor | spsc-rtt | spsc-tp | bcast-lat | bcast-fanout | all]
//!
//! Pinning: set DRAGON_PIN to a comma-separated core list, e.g.
//! `DRAGON_PIN=2,3,4,5,6,7`. Role assignment:
//!   [0] main / producer / publisher
//!   [1] echo / consumer / first subscriber
//!   [2..] additional fan-out subscribers
//! Linux only; elsewhere the request is reported and ignored.
//!
//! M0 exit criteria (architecture.org): measured on tuned Linux/x86 with
//! isolated cores — SPSC one-way < 100 ns p50; broadcast fan-out to 4
//! subscribers with publisher-cost regression < 10% vs 0 subscribers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use dragon_icc::{affinity, spsc, Bus, Clock, RecvError};

/// 64-byte POD message, one cache line (architecture D4).
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Msg {
    stamp: u64,
    seq: u64,
    _pad: [u64; 6],
}

// ---------------------------------------------------------------- pinning

fn pins() -> Vec<usize> {
    std::env::var("DRAGON_PIN")
        .ok()
        .map(|s| {
            s.split(',')
                .filter_map(|t| t.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Pin the calling thread to the core assigned to `role`, if any.
fn pin_role(role: usize) {
    if let Some(&core) = pins().get(role) {
        if let Err(e) = affinity::pin_to_core(core) {
            eprintln!("  ! pin role {role} -> core {core} failed: {e}");
        }
    }
}

// ---------------------------------------------------------------- reporting

fn percentile(sorted: &[u64], p: f64) -> u64 {
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx]
}

struct Stats {
    p50: f64,
    p90: f64,
    p99: f64,
    p999: f64,
    max: f64,
    mean: f64,
    n: usize,
}

fn stats(clock: &Clock, mut ticks: Vec<u64>) -> Stats {
    ticks.sort_unstable();
    let n = ticks.len();
    let mean = ticks.iter().sum::<u64>() as f64 / n as f64 / clock.ticks_per_ns();
    Stats {
        p50: clock.ns(percentile(&ticks, 0.50)),
        p90: clock.ns(percentile(&ticks, 0.90)),
        p99: clock.ns(percentile(&ticks, 0.99)),
        p999: clock.ns(percentile(&ticks, 0.999)),
        max: clock.ns(*ticks.last().unwrap()),
        mean,
        n,
    }
}

fn report(clock: &Clock, name: &str, unit_note: &str, ticks: Vec<u64>) -> Stats {
    let s = stats(clock, ticks);
    println!("  {name} ({} samples{unit_note})", s.n);
    println!(
        "    p50 {:>8.1} ns   p90 {:>8.1} ns   p99 {:>8.1} ns   p99.9 {:>8.1} ns   max {:>9.1} ns   mean {:>8.1} ns",
        s.p50, s.p90, s.p99, s.p999, s.max, s.mean
    );
    s
}

// ---------------------------------------------------------------- doctor

#[cfg(target_os = "linux")]
fn doctor() {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();

    let cpuinfo = read("/proc/cpuinfo");
    let model = cpuinfo
        .lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split(':').nth(1))
        .unwrap_or("?")
        .trim();
    let flags = cpuinfo
        .lines()
        .find(|l| l.starts_with("flags"))
        .unwrap_or("");
    let cores = cpuinfo.lines().filter(|l| l.starts_with("processor")).count();

    println!("  cpu           : {model} ({cores} logical cpus)");
    println!(
        "  tsc           : constant_tsc={} nonstop_tsc={}  (both should be true for rdtsc timing)",
        flags.contains("constant_tsc"),
        flags.contains("nonstop_tsc")
    );
    let isolated = read("/sys/devices/system/cpu/isolated").trim().to_string();
    println!(
        "  isolated cpus : {}  (empty => no isolcpus; numbers usable but jittery)",
        if isolated.is_empty() { "<none>" } else { &isolated }
    );
    let cmdline = read("/proc/cmdline");
    println!(
        "  cmdline flags : isolcpus={} nohz_full={} rcu_nocbs={}",
        cmdline.contains("isolcpus"),
        cmdline.contains("nohz_full"),
        cmdline.contains("rcu_nocbs")
    );
    let governor = read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
        .trim()
        .to_string();
    println!(
        "  governor(cpu0): {}  (want: performance)",
        if governor.is_empty() { "?".into() } else { governor }
    );
    let smt = read("/sys/devices/system/cpu/smt/active").trim().to_string();
    println!(
        "  smt active    : {smt}  (want: 0, or pin only one sibling per physical core)"
    );
    let p = pins();
    println!(
        "  DRAGON_PIN    : {}",
        if p.is_empty() {
            "<unset> — set e.g. DRAGON_PIN=2,3,4,5,6,7 (roles: [0] producer, [1] consumer, [2..] extra subs)".into()
        } else {
            format!("{p:?}")
        }
    );
}

#[cfg(not(target_os = "linux"))]
fn doctor() {
    println!(
        "  non-Linux host ({}) — no pinning, no isolation; numbers are indicative only.",
        std::env::consts::OS
    );
    if !pins().is_empty() {
        println!("  DRAGON_PIN is set but ignored on this OS.");
    }
}

// ---------------------------------------------------------------- benches

/// Round-trip through two SPSC rings (A→B→A), reported as one-way (RTT/2).
/// K round trips per sample to beat coarse counters.
fn spsc_rtt(clock: &Clock, step_ns: f64) {
    const WARMUP: usize = 20_000;
    const SAMPLES: usize = 100_000;
    let k: u64 = if step_ns > 4.0 { 16 } else { 1 };

    let (mut tx_ab, mut rx_ab) = spsc::channel::<Msg>(256);
    let (mut tx_ba, mut rx_ba) = spsc::channel::<Msg>(256);

    std::thread::scope(|s| {
        s.spawn(move || {
            pin_role(1);
            loop {
                if let Some(m) = rx_ab.try_pop() {
                    if m.seq == u64::MAX {
                        return;
                    }
                    while tx_ba.try_push(m).is_err() {
                        core::hint::spin_loop();
                    }
                } else {
                    core::hint::spin_loop();
                }
            }
        });

        pin_role(0);
        let mut samples = Vec::with_capacity(SAMPLES);
        let mut msg = Msg::default();
        for i in 0..(WARMUP + SAMPLES) {
            let t0 = Clock::raw_serialized_start();
            for _ in 0..k {
                msg.seq += 1;
                while tx_ab.try_push(msg).is_err() {
                    core::hint::spin_loop();
                }
                loop {
                    if let Some(back) = rx_ba.try_pop() {
                        assert_eq!(back.seq, msg.seq);
                        break;
                    }
                    core::hint::spin_loop();
                }
            }
            let t1 = Clock::raw_serialized_stop();
            if i >= WARMUP {
                samples.push((t1 - t0) / k / 2);
            }
        }
        msg.seq = u64::MAX;
        while tx_ab.try_push(msg).is_err() {
            core::hint::spin_loop();
        }
        let s = report(
            clock,
            "spsc one-way (2-ring ping-pong, 64 B)",
            &format!(", {k} trips/sample"),
            samples,
        );
        println!(
            "    M0 exit criterion: p50 < 100 ns  =>  {}",
            if s.p50 < 100.0 { "PASS" } else { "MISS" }
        );
    });
}

/// Sustained throughput through one ring with batch push/drain.
fn spsc_tp(_clock: &Clock) {
    const TOTAL: u64 = 20_000_000;
    let (mut tx, mut rx) = spsc::channel::<Msg>(4096);

    let start = Instant::now();
    std::thread::scope(|s| {
        s.spawn(move || {
            pin_role(0);
            let mut batch = [Msg::default(); 64];
            let mut seq = 0u64;
            while seq < TOTAL {
                let n = (TOTAL - seq).min(64) as usize;
                for slot in batch.iter_mut().take(n) {
                    slot.seq = seq;
                    seq += 1;
                }
                let mut sent = 0;
                while sent < n {
                    sent += tx.push_slice(&batch[sent..n]);
                }
            }
        });
        s.spawn(move || {
            pin_role(1);
            let mut got = 0u64;
            while got < TOTAL {
                got += rx.drain(|_| {}) as u64;
                core::hint::spin_loop();
            }
        });
    });
    let dt = start.elapsed();
    println!(
        "  spsc throughput (64 B msgs, batch 64): {:.1} M msgs/s ({TOTAL} msgs in {:.2?})",
        TOTAL as f64 / dt.as_secs_f64() / 1e6,
        dt
    );
}

/// One-way latency across the broadcast plane: publisher stamps, subscriber
/// measures on receipt. Publisher paced ~1 µs apart (the queues-mostly-idle
/// regime the Mantra blog also measures).
fn bcast_lat(clock: &Clock) {
    const WARMUP: u64 = 5_000;
    const SAMPLES: u64 = 50_000;
    let pace_ticks = (1_000.0 * clock.ticks_per_ns()) as u64;

    let bus = Bus::<Msg>::new(4096);
    let mut publisher = bus.publisher();
    let stop = AtomicBool::new(false);

    std::thread::scope(|s| {
        let sub_bus = bus.clone();
        let stop_ref = &stop;
        let collector = s.spawn(move || {
            pin_role(1);
            let mut sub = sub_bus.subscribe();
            let mut out = Msg::default();
            let mut deltas = Vec::with_capacity(SAMPLES as usize);
            loop {
                match sub.try_recv(&mut out) {
                    Ok(()) => {
                        let now = Clock::raw();
                        if out.seq == u64::MAX {
                            return deltas;
                        }
                        if out.seq >= WARMUP {
                            deltas.push(now.saturating_sub(out.stamp));
                        }
                    }
                    Err(RecvError::Empty) => {
                        if stop_ref.load(Ordering::Relaxed) {
                            return deltas;
                        }
                        core::hint::spin_loop();
                    }
                    Err(RecvError::Lapped { .. }) => panic!("lapped in paced bench"),
                }
            }
        });

        pin_role(0);
        let mut next = Clock::raw();
        for seq in 0..(WARMUP + SAMPLES) {
            while Clock::raw() < next {
                core::hint::spin_loop();
            }
            next = Clock::raw() + pace_ticks;
            let m = Msg { stamp: Clock::raw(), seq, _pad: [0; 6] };
            publisher.publish(&m);
        }
        publisher.publish(&Msg { stamp: Clock::raw(), seq: u64::MAX, _pad: [0; 6] });
        stop.store(true, Ordering::Relaxed);

        let deltas = collector.join().unwrap();
        report(
            clock,
            "broadcast one-way (paced 1/µs, 64 B, 1 subscriber)",
            "",
            deltas,
        );
    });
}

/// The fan-out exit criterion: publisher cost with N subscribers attached
/// vs 0. Producers must be (nearly) oblivious to consumers — architecture
/// D1, same property Mantra demonstrates.
fn bcast_fanout(clock: &Clock, step_ns: f64, nsubs: usize) {
    const WARMUP: u64 = 5_000;
    const SAMPLES: u64 = 50_000;
    let pace_ticks = (1_000.0 * clock.ticks_per_ns()) as u64;

    let run_phase = |subs: usize| -> Vec<u64> {
        let bus = Bus::<Msg>::new(4096);
        let mut publisher = bus.publisher();
        let stop = AtomicBool::new(false);

        std::thread::scope(|s| {
            let stop_ref = &stop;
            for i in 0..subs {
                let sub_bus = bus.clone();
                s.spawn(move || {
                    pin_role(1 + i);
                    let mut sub = sub_bus.subscribe();
                    let mut out = Msg::default();
                    let mut skipped = 0u64;
                    loop {
                        match sub.try_recv(&mut out) {
                            Ok(()) => {
                                if out.seq == u64::MAX {
                                    break;
                                }
                            }
                            Err(RecvError::Empty) => {
                                if stop_ref.load(Ordering::Relaxed) {
                                    break;
                                }
                                core::hint::spin_loop();
                            }
                            Err(RecvError::Lapped { skipped: n }) => skipped += n,
                        }
                    }
                    assert_eq!(skipped, 0, "subscriber lapped in paced fan-out bench");
                });
            }

            pin_role(0);
            let mut costs = Vec::with_capacity(SAMPLES as usize);
            let mut next = Clock::raw();
            for seq in 0..(WARMUP + SAMPLES) {
                while Clock::raw() < next {
                    core::hint::spin_loop();
                }
                next = Clock::raw() + pace_ticks;
                let m = Msg { stamp: 0, seq, _pad: [0; 6] };
                // serialized stamps: a ~10 ns region can't be measured with
                // plain counter reads the CPU overlaps with the stores.
                // Inflates absolute cost identically in both phases; the
                // regression comparison is what the criterion uses.
                let t0 = Clock::raw_serialized_start();
                publisher.publish(&m);
                let t1 = Clock::raw_serialized_stop();
                if seq >= WARMUP {
                    costs.push(t1 - t0);
                }
            }
            publisher.publish(&Msg { stamp: 0, seq: u64::MAX, _pad: [0; 6] });
            stop.store(true, Ordering::Relaxed);
            costs
        })
    };

    let base = stats(clock, run_phase(0));
    let loaded = report(
        clock,
        &format!("publish cost with {nsubs} subscribers (incl. serialized-stamp overhead)"),
        "",
        run_phase(nsubs),
    );
    println!(
        "    baseline (0 subscribers): p50 {:>6.1} ns   p99 {:>6.1} ns",
        base.p50, base.p99
    );
    if base.p50 < 3.0 * step_ns {
        println!(
            "    M0 exit criterion: N/A on this host — publish cost (p50 {:.1} ns) is below \
             3x the counter step ({step_ns:.1} ns); run on the Linux/x86 box",
            base.p50
        );
        return;
    }
    let regression = (loaded.p50 - base.p50) / base.p50 * 100.0;
    println!(
        "    M0 exit criterion: p50 regression < 10%  =>  {:+.1}%  {}",
        regression,
        if regression < 10.0 { "PASS" } else { "MISS" }
    );
}

// ---------------------------------------------------------------- main

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "all".into());
    let clock = Clock::new();
    let step_ns = clock.ns(Clock::measure_step_ticks());

    println!(
        "dragon-icc bench | arch {} | os {} | counter {:.4} ticks/ns | effective step {:.1} ns | pins {:?}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        clock.ticks_per_ns(),
        step_ns,
        pins(),
    );
    if cfg!(target_os = "macos") {
        println!("  (macOS: threads UNPINNED — numbers indicative; exit criteria are Linux+isolcpus)");
    }

    match mode.as_str() {
        "doctor" => doctor(),
        "spsc-rtt" => spsc_rtt(&clock, step_ns),
        "spsc-tp" => spsc_tp(&clock),
        "bcast-lat" => bcast_lat(&clock),
        "bcast-fanout" => bcast_fanout(&clock, step_ns, 4),
        "all" => {
            doctor();
            spsc_rtt(&clock, step_ns);
            spsc_tp(&clock);
            bcast_lat(&clock);
            bcast_fanout(&clock, step_ns, 4);
        }
        other => {
            eprintln!("unknown mode {other}; use doctor | spsc-rtt | spsc-tp | bcast-lat | bcast-fanout | all");
            std::process::exit(2);
        }
    }
}
