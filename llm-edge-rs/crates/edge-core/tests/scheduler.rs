use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use edge_core::mock::{MockConfig, MockEngine};
use edge_core::*;
use tokio::sync::mpsc::Receiver;

#[derive(Default)]
struct Log(Mutex<Vec<JobReport>>);

impl Observer for Log {
    fn on_finish(&self, r: &JobReport) {
        self.0.lock().unwrap().push(r.clone());
    }
}

impl Log {
    fn wait(&self, n: usize) -> Vec<JobReport> {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let v = self.0.lock().unwrap().clone();
            if v.len() >= n {
                return v;
            }
            assert!(
                Instant::now() < end,
                "{n} rapor beklendi, {} geldi",
                v.len()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn params(max_tokens: usize) -> GenParams {
    GenParams {
        seed: 1,
        temperature: 0.8,
        top_p: None,
        max_tokens,
    }
}

fn mock(decode_ms: u64) -> Arc<dyn Engine> {
    Arc::new(MockEngine::new(MockConfig {
        context_len: 64,
        prefill_per_token: Duration::ZERO,
        decode_per_token: Duration::from_millis(decode_ms),
    }))
}

fn sched(engine: Arc<dyn Engine>, cfg: SchedulerConfig) -> (Scheduler, Arc<Log>) {
    let log = Arc::new(Log::default());
    (Scheduler::new(engine, cfg, log.clone()).unwrap(), log)
}

fn one_slot(queue_capacity: usize) -> SchedulerConfig {
    SchedulerConfig {
        slots: 1,
        queue_capacity,
        ..Default::default()
    }
}

fn collect(mut rx: Receiver<Event>) -> (Option<Summary>, Option<String>) {
    let (mut done, mut err) = (None, None);
    while let Some(ev) = rx.blocking_recv() {
        match ev {
            Event::Started | Event::Text(_) => {}
            Event::Done(s) => done = Some(s),
            Event::Error(e) => err = Some(e),
        }
    }
    (done, err)
}

fn wait_started(rx: &mut Receiver<Event>) {
    assert!(matches!(rx.blocking_recv(), Some(Event::Started)));
}

#[test]
fn full_queue_rejects_immediately() {
    let (s, _) = sched(mock(5), one_slot(1));
    let mut running = s.submit(vec![1], params(50)).unwrap();
    wait_started(&mut running);
    let _queued = s.submit(vec![2], params(1)).unwrap();
    assert_eq!(
        s.submit(vec![3], params(1)).unwrap_err(),
        SubmitError::QueueFull
    );
}

#[test]
fn abandoned_queued_jobs_free_their_place_and_never_run() {
    let (s, log) = sched(mock(5), one_slot(1));
    let mut running = s.submit(vec![1], params(50)).unwrap();
    wait_started(&mut running);
    drop(s.submit(vec![2], params(1)).unwrap());
    let third = s.submit(vec![3], params(1)).expect("ölü iş yer açmalı");
    let dead = &log.wait(1)[0];
    assert_eq!(dead.outcome, Outcome::Cancelled);
    assert_eq!(dead.completion_tokens, 0);
    drop(running);
    assert!(collect(third).0.is_some());
}

#[test]
fn dropping_receiver_stops_generation_early() {
    let (s, log) = sched(mock(5), one_slot(4));
    let mut rx = s.submit(vec![1], params(60)).unwrap();
    wait_started(&mut rx);
    rx.blocking_recv();
    drop(rx);
    let r = &log.wait(1)[0];
    assert_eq!(r.outcome, Outcome::Cancelled);
    assert!(r.completion_tokens < 30, "{} token", r.completion_tokens);
}

#[test]
fn client_that_never_reads_is_cut_off() {
    let cfg = SchedulerConfig {
        token_buffer: 2,
        stall_timeout: Duration::from_millis(50),
        ..one_slot(4)
    };
    let (s, log) = sched(mock(0), cfg);
    let _rx = s.submit(vec![1], params(60)).unwrap();
    let r = &log.wait(1)[0];
    assert_eq!(r.outcome, Outcome::Stalled);
    assert!(r.completion_tokens <= 2);
}

#[test]
fn stops_when_context_window_is_full() {
    let (s, _) = sched(mock(0), one_slot(4));
    let done = collect(s.submit(vec![7; 60], params(50)).unwrap())
        .0
        .unwrap();
    assert_eq!(done.outcome, Outcome::ContextLength);
    assert_eq!(done.completion_tokens, 4); // 64 - 60
}

#[test]
fn shutdown_finishes_queued_work_but_rejects_new() {
    let (s, log) = sched(mock(1), one_slot(4));
    let a = s.submit(vec![1], params(5)).unwrap();
    let b = s.submit(vec![2], params(5)).unwrap();
    s.shutdown();
    assert_eq!(
        s.submit(vec![3], params(1)).unwrap_err(),
        SubmitError::ShuttingDown
    );
    assert!(collect(a).0.is_some() && collect(b).0.is_some());
    s.join();
    assert_eq!(log.wait(2).len(), 2);
}

/// İstem `[0]` ise panikleyen, değilse mock gibi davranan motor.
struct Faulty(EngineInfo);
struct Boom;

impl Engine for Faulty {
    fn info(&self) -> &EngineInfo {
        &self.0
    }
    fn tokenize(&self, _: &str) -> Vec<u32> {
        vec![]
    }
    fn start(&self, prompt: &[u32], p: &GenParams) -> Result<Box<dyn Session>, EngineError> {
        if prompt == [0] {
            return Ok(Box::new(Boom));
        }
        MockEngine::new(MockConfig::default()).start(prompt, p)
    }
}

impl Session for Boom {
    fn prefill_step(&mut self) -> Result<bool, EngineError> {
        panic!("test paniği")
    }
    fn next_token(&mut self) -> Result<Step, EngineError> {
        unreachable!()
    }
}

#[test]
fn engine_panic_does_not_lose_the_slot() {
    let engine = Faulty(EngineInfo {
        name: "faulty".into(),
        context_len: 64,
        kv_bytes_per_token: 0,
    });
    let (s, log) = sched(Arc::new(engine), one_slot(4));
    let (done, err) = collect(s.submit(vec![0], params(3)).unwrap());
    assert!(done.is_none() && err.is_some());
    assert_eq!(log.wait(1)[0].outcome, Outcome::Error);
    assert!(collect(s.submit(vec![1], params(3)).unwrap()).0.is_some());
    log.wait(2);
    assert_eq!(s.active(), 0);
}
