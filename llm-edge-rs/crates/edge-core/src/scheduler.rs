//! Sınırlı FIFO kuyruk + sabit sayıda slot (işletim sistemi iş parçacığı).
//!
//! * Kuyruk doluysa `submit` beklemez, `QueueFull` döner (yük atma).
//! * Alıcı (`Receiver`) düşürülürse iş iptal sayılır: kuyruktaysa hiç başlamaz,
//!   çalışıyorsa iki adım arasında durur ve KV önbelleği serbest kalır.
//! * Token kanalı sınırlıdır: yavaş istemci üretimi yavaşlatır, belleği büyütmez.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{self, error::TrySendError};

use crate::engine::{Engine, EngineError, GenParams, Step};
use crate::utf8::Utf8Stream;

#[derive(Debug, Clone)]
pub struct SchedulerConfig {
    /// Aynı anda üretim yapan istek sayısı.
    pub slots: usize,
    /// Slot bekleyebilecek istek sayısı (çalışanlar hariç).
    pub queue_capacity: usize,
    /// İstemciye henüz iletilmemiş en fazla olay.
    pub token_buffer: usize,
    /// Tampon bu süre boyunca dolu kalırsa istek kesilir.
    pub stall_timeout: Duration,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            slots: 2,
            queue_capacity: 16,
            token_buffer: 32,
            stall_timeout: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubmitError {
    #[error("istek kuyruğu dolu")]
    QueueFull,
    #[error("sunucu kapanıyor")]
    ShuttingDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Model EOS üretti.
    Stop,
    /// `max_tokens` doldu.
    Length,
    /// Bağlam penceresi doldu.
    ContextLength,
    /// İstemci bağlantıyı bıraktı.
    Cancelled,
    /// İstemci bağlı ama okumuyor.
    Stalled,
    Error,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Length => "length",
            Self::ContextLength => "context_length",
            Self::Cancelled => "cancelled",
            Self::Stalled => "stalled",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Summary {
    pub outcome: Outcome,
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
}

#[derive(Debug)]
pub enum Event {
    /// Slot atandı, istem işleniyor.
    Started,
    Text(String),
    Done(Summary),
    Error(String),
}

/// Biten her iş için bir kez üretilir (kuyrukta iptal edilenler dahil).
#[derive(Debug, Clone)]
pub struct JobReport {
    pub outcome: Outcome,
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    pub queue_wait: Duration,
    /// Kuyruğa girişten ilk token'a kadar.
    pub ttft: Option<Duration>,
    /// İlk token'dan son token'a kadar.
    pub decode: Duration,
}

pub trait Observer: Send + Sync + 'static {
    fn on_finish(&self, report: &JobReport);
}

struct Job {
    prompt: Vec<u32>,
    params: GenParams,
    tx: mpsc::Sender<Event>,
    enqueued: Instant,
}

struct Queue {
    jobs: VecDeque<Job>,
    open: bool,
}

struct Shared {
    engine: Arc<dyn Engine>,
    cfg: SchedulerConfig,
    observer: Arc<dyn Observer>,
    queue: Mutex<Queue>,
    ready: Condvar,
    active: AtomicUsize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        // Kilit altında motor/istemci kodu çalışmaz; zehirlenme durumu bozamaz.
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn report_abandoned(&self, job: &Job) {
        self.observer.on_finish(&JobReport {
            outcome: Outcome::Cancelled,
            prompt_tokens: job.prompt.len(),
            completion_tokens: 0,
            queue_wait: job.enqueued.elapsed(),
            ttft: None,
            decode: Duration::ZERO,
        });
    }
}

pub struct Scheduler {
    shared: Arc<Shared>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Scheduler {
    pub fn new(
        engine: Arc<dyn Engine>,
        cfg: SchedulerConfig,
        observer: Arc<dyn Observer>,
    ) -> std::io::Result<Self> {
        assert!(cfg.slots > 0 && cfg.queue_capacity > 0 && cfg.token_buffer > 0);
        let shared = Arc::new(Shared {
            engine,
            observer,
            queue: Mutex::new(Queue {
                jobs: VecDeque::with_capacity(cfg.queue_capacity),
                open: true,
            }),
            ready: Condvar::new(),
            active: AtomicUsize::new(0),
            cfg,
        });
        let workers = (0..shared.cfg.slots)
            .map(|i| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name(format!("slot-{i}"))
                    .spawn(move || worker(&shared))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            shared,
            workers: Mutex::new(workers),
        })
    }

    pub fn engine(&self) -> &Arc<dyn Engine> {
        &self.shared.engine
    }

    /// İşi kuyruğa alır; asla beklemez. Dönen alıcıyı düşürmek işi iptal eder.
    pub fn submit(
        &self,
        prompt: Vec<u32>,
        params: GenParams,
    ) -> Result<mpsc::Receiver<Event>, SubmitError> {
        let (tx, rx) = mpsc::channel(self.shared.cfg.token_buffer);
        let mut abandoned = VecDeque::new();
        let accepted = {
            let mut q = self.shared.lock();
            if !q.open {
                return Err(SubmitError::ShuttingDown);
            }
            if q.jobs.len() >= self.shared.cfg.queue_capacity {
                // Vazgeçmiş istemciler canlı bir isteğin yerini işgal etmesin.
                (abandoned, q.jobs) = q.jobs.drain(..).partition(|j| j.tx.is_closed());
            }
            let has_room = q.jobs.len() < self.shared.cfg.queue_capacity;
            if has_room {
                q.jobs.push_back(Job {
                    prompt,
                    params,
                    tx,
                    enqueued: Instant::now(),
                });
            }
            has_room
        };
        for job in &abandoned {
            self.shared.report_abandoned(job);
        }
        if !accepted {
            return Err(SubmitError::QueueFull);
        }
        self.shared.ready.notify_one();
        Ok(rx)
    }

    pub fn queued(&self) -> usize {
        self.shared.lock().jobs.len()
    }

    pub fn active(&self) -> usize {
        self.shared.active.load(Ordering::Relaxed)
    }

    /// Yeni iş almayı durdurur. Kuyruktaki ve çalışan işler tamamlanır.
    pub fn shutdown(&self) {
        self.shared.lock().open = false;
        self.shared.ready.notify_all();
    }

    /// `shutdown` sonrası işçilerin bitmesini bekler (bloklar).
    pub fn join(&self) {
        let workers =
            std::mem::take(&mut *self.workers.lock().unwrap_or_else(PoisonError::into_inner));
        for w in workers {
            let _ = w.join();
        }
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker(shared: &Shared) {
    loop {
        let job = {
            let mut q = shared.lock();
            loop {
                if let Some(job) = q.jobs.pop_front() {
                    break job;
                }
                if !q.open {
                    return;
                }
                q = shared.ready.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        if job.tx.is_closed() {
            shared.report_abandoned(&job);
            continue;
        }
        shared.active.fetch_add(1, Ordering::Relaxed);
        let report = run(shared, &job);
        shared.active.fetch_sub(1, Ordering::Relaxed);
        shared.observer.on_finish(&report);
    }
}

/// Üretimi erken bitiren durumlar.
enum Abort {
    Client(Outcome),
    Engine(String),
}

impl From<EngineError> for Abort {
    fn from(e: EngineError) -> Self {
        Self::Engine(e.to_string())
    }
}

#[derive(Default)]
struct Progress {
    tokens: usize,
    first: Option<Instant>,
    last: Option<Instant>,
}

fn run(shared: &Shared, job: &Job) -> JobReport {
    let queue_wait = job.enqueued.elapsed();
    let mut p = Progress::default();
    // Motor içindeki bir panik slotu kalıcı olarak düşürmesin.
    let result = catch_unwind(AssertUnwindSafe(|| generate(shared, job, &mut p)))
        .unwrap_or_else(|_| Err(Abort::Engine("motor beklenmedik biçimde durdu".into())));

    let outcome = match result {
        Ok(outcome) => {
            let done = Event::Done(Summary {
                outcome,
                prompt_tokens: job.prompt.len(),
                completion_tokens: p.tokens,
            });
            send(shared, &job.tx, done).err().unwrap_or(outcome)
        }
        Err(Abort::Client(outcome)) => outcome,
        Err(Abort::Engine(msg)) => {
            tracing::error!(error = %msg, "üretim başarısız");
            let _ = send(shared, &job.tx, Event::Error(msg));
            Outcome::Error
        }
    };
    JobReport {
        outcome,
        prompt_tokens: job.prompt.len(),
        completion_tokens: p.tokens,
        queue_wait,
        ttft: p.first.map(|t| t - job.enqueued),
        decode: match (p.first, p.last) {
            (Some(a), Some(b)) => b - a,
            _ => Duration::ZERO,
        },
    }
}

fn generate(shared: &Shared, job: &Job, p: &mut Progress) -> Result<Outcome, Abort> {
    let emit = |ev| send(shared, &job.tx, ev).map_err(Abort::Client);
    let check = || {
        if job.tx.is_closed() {
            return Err(Abort::Client(Outcome::Cancelled));
        }
        Ok(())
    };

    emit(Event::Started)?;
    let mut session = shared.engine.start(&job.prompt, &job.params)?;
    while !session.prefill_step()? {
        check()?;
    }

    let context_len = shared.engine.info().context_len;
    let room = context_len.saturating_sub(job.prompt.len());
    let mut utf8 = Utf8Stream::default();
    let outcome = loop {
        if p.tokens >= job.params.max_tokens {
            break Outcome::Length;
        }
        if p.tokens >= room {
            break Outcome::ContextLength;
        }
        check()?;
        match session.next_token()? {
            Step::Eos => break Outcome::Stop,
            Step::Token(bytes) => {
                let now = Instant::now();
                p.first.get_or_insert(now);
                p.last = Some(now);
                p.tokens += 1;
                let text = utf8.push(&bytes);
                if !text.is_empty() {
                    emit(Event::Text(text))?;
                }
            }
        }
    };
    let tail = utf8.finish();
    if !tail.is_empty() {
        emit(Event::Text(tail))?;
    }
    Ok(outcome)
}

/// Sınırlı kanala yazar. Kanal doluysa `stall_timeout` kadar bekler.
fn send(shared: &Shared, tx: &mpsc::Sender<Event>, mut ev: Event) -> Result<(), Outcome> {
    let mut deadline = None;
    loop {
        match tx.try_send(ev) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Closed(_)) => return Err(Outcome::Cancelled),
            Err(TrySendError::Full(back)) => {
                let now = Instant::now();
                if now >= *deadline.get_or_insert(now + shared.cfg.stall_timeout) {
                    return Err(Outcome::Stalled);
                }
                ev = back;
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}
