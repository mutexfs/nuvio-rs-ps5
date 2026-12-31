//! Background downloads, so the screen keeps moving while add-ons answer.
//! A few worker threads run jobs; the UI thread collects the results. Workers
//! never touch app state.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_int, c_void};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::account::{Account, LoginSession, LoginStep, SyncData};
use crate::addons::{AddonManifest, MetaDetail, MetaPreview, StreamItem};
use crate::debrid::TokenResult;
use crate::extras::{OutsideSub, Person, Skip};
use crate::streams::StreamEntry;
use crate::subtitles::SubtitleCue;

const WORKERS: usize = 10;
const STACK: usize = 1024 * 1024;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    Home,
    Discover,
    Search,
    Manifest,
    Streams,
    /// One add-on's sources for the title on screen.
    Source,
    /// Details of a Continue Watching title.
    Meta,
    Login,
    /// The TorBox sign-in check.
    Debrid,
    Sync,
    /// A folder on a connected drive.
    Files,
    /// Font files for the subtitles.
    Fonts,
    /// Parts to skip, subtitles outside the video and one such file, for the player.
    Skips,
    Subs,
    SubFile,
    /// Auto sync of that file.
    SubSync,
    /// Photos of the cast.
    Cast,
    /// The page of one of them: 0 who it is, 1 the films, 2 the text, 3 the series.
    Person,
    /// The trailer, when a title's own add-on has none.
    Trailer,
    /// Details of the title that was opened.
    Detail,
    /// How long its episodes are.
    Lengths,
    /// The newest version of Nuvio RS.
    Update,
    /// Tells the Usenet helper that the app is open. No answer needed.
    Warm,
}

pub enum Got {
    Failed,
    Catalog(Vec<MetaPreview>),
    Manifest(Box<AddonManifest>),
    Streams(Vec<StreamItem>),
    /// Playable sources, and how many torrents were found before the TorBox check.
    Sources(Vec<StreamEntry>, usize),
    Meta(Box<MetaDetail>),
    LoginStarted(Result<LoginSession, &'static str>),
    LoginStep(LoginStep),
    DebridStep(TokenResult),
    Fonts(Vec<String>),
    Files(Result<crate::files::Listing, &'static str>),
    Synced(Box<Account>, Result<SyncData, &'static str>),
    /// Something was sent to the account: which ones arrived, and what went wrong.
    Pushed(Box<Account>, Vec<u32>, String),
    Skips(Vec<Skip>),
    Subs(Vec<OutsideSub>),
    Cues(Option<Vec<SubtitleCue>>),
    Sync(crate::autosync::Outcome),
    /// The same while playing, and from how many times.
    LiveSync(crate::autosync::Outcome, usize),
    Cast(Vec<Person>),
    Person(Option<Box<crate::people::Facts>>),
    Shows(Vec<crate::people::Show>),
    Bio(String),
    Bytes(Vec<u8>),
    Trailer(String),
    Detail(String, Option<Box<MetaDetail>>),
    Lengths(String, Vec<(u16, u16, u16)>),
}

pub type Work = Box<dyn FnOnce() -> Got + Send>;

struct Job {
    slot: Slot,
    gen: u32,
    idx: usize,
    work: Work,
}

pub struct Done {
    pub slot: Slot,
    pub gen: u32,
    pub idx: usize,
    pub got: Got,
}

extern "C" {
    fn pthread_create(t: *mut *mut c_void, attr: *const c_void, f: extern "C" fn(*mut c_void) -> *mut c_void, arg: *mut c_void) -> c_int;
    fn pthread_attr_init(attr: *mut c_void) -> c_int;
    fn pthread_attr_setstacksize(attr: *mut c_void, size: usize) -> c_int;
    fn pthread_join(t: *mut c_void, ret: *mut *mut c_void) -> c_int;
    fn usleep(us: u32) -> c_int;
}

static LOCK: AtomicBool = AtomicBool::new(false);
static mut QUEUE: Vec<Job> = Vec::new();
static mut DONE: Vec<Done> = Vec::new();

/// Held for a few instructions only: never while a job runs.
fn locked<R>(f: impl FnOnce(&mut Vec<Job>, &mut Vec<Done>) -> R) -> R {
    while LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        unsafe { usleep(50) };
    }
    let r = unsafe { f(&mut *core::ptr::addr_of_mut!(QUEUE), &mut *core::ptr::addr_of_mut!(DONE)) };
    LOCK.store(false, Ordering::Release);
    r
}

extern "C" fn worker(_: *mut c_void) -> *mut c_void {
    loop {
        match locked(|q, _| if q.is_empty() { None } else { Some(q.remove(0)) }) {
            Some(job) => {
                let got = (job.work)();
                locked(|_, d| d.push(Done { slot: job.slot, gen: job.gen, idx: job.idx, got }));
            }
            None => unsafe {
                usleep(15_000);
            },
        }
    }
}

/// Returns how many workers started.
pub fn start() -> usize {
    let mut ok = 0;
    unsafe {
        // Large enough for pthread_attr_t on both FreeBSD (a pointer) and Linux.
        let mut attr = [0u64; 16];
        let a = attr.as_mut_ptr() as *mut c_void;
        pthread_attr_init(a);
        pthread_attr_setstacksize(a, STACK);
        for _ in 0..WORKERS {
            let mut t: *mut c_void = core::ptr::null_mut();
            if pthread_create(&mut t, a, worker, core::ptr::null_mut()) == 0 {
                ok += 1;
            }
        }
    }
    ok
}

/// `urgent` jobs go before waiting home rows.
pub fn submit(slot: Slot, gen: u32, idx: usize, urgent: bool, work: Work) {
    locked(|q, _| {
        let at = if slot == Slot::Source {
            q.iter().position(|j| j.slot != Slot::Source).unwrap_or(q.len())
        } else if urgent {
            q.iter().position(|j| j.slot == Slot::Home).unwrap_or(q.len())
        } else {
            q.len()
        };
        q.insert(at, Job { slot, gen, idx, work });
    });
}

/// Drops jobs of this kind that have not started.
pub fn cancel(slot: Slot) {
    let dropped = locked(|q, _| {
        let (gone, keep): (Vec<Job>, Vec<Job>) = core::mem::take(q).into_iter().partition(|j| j.slot == slot);
        *q = keep;
        gone
    });
    drop(dropped);
}

pub fn take() -> Option<Done> {
    locked(|_, d| {
        let i = d.iter().position(|x| !matches!(x.slot, Slot::Streams | Slot::Skips | Slot::Subs | Slot::SubFile | Slot::SubSync))?;
        Some(d.remove(i))
    })
}

/// The next answer of one kind, for the player: the others wait for the menus.
pub fn take_slot(slot: Slot) -> Option<Done> {
    locked(|_, d| {
        let i = d.iter().position(|x| x.slot == slot)?;
        Some(d.remove(i))
    })
}

/// Runs jobs side by side and waits for all of them, up to `timeout_ms`.
/// Slots that did not answer in time are `Failed`.
#[allow(dead_code)]
pub fn run_all(gen: u32, jobs: Vec<Work>, timeout_ms: u32) -> Vec<Got> {
    let n = jobs.len();
    let mut out: Vec<Got> = (0..n).map(|_| Got::Failed).collect();
    for (i, w) in jobs.into_iter().enumerate() {
        submit(Slot::Streams, gen, i, true, w);
    }
    let mut left = n;
    let mut waited = 0;
    while left > 0 && waited < timeout_ms {
        let got = locked(|_, d| d.iter().position(|x| x.slot == Slot::Streams).map(|i| d.remove(i)));
        match got {
            Some(x) if x.gen == gen => {
                if let Some(o) = out.get_mut(x.idx) {
                    *o = x.got;
                }
                left -= 1;
            }
            Some(_) => {}
            None => {
                unsafe { usleep(10_000) };
                waited += 10;
            }
        }
    }
    if left > 0 {
        cancel(Slot::Streams);
    }
    out
}

struct Beside {
    job: *mut (dyn FnMut() + 'static),
    done: AtomicBool,
}

extern "C" fn beside(arg: *mut c_void) -> *mut c_void {
    unsafe {
        let b = &*(arg as *const Beside);
        (*b.job)();
        b.done.store(true, Ordering::Release);
    }
    core::ptr::null_mut()
}

/// Runs `job` on its own thread while this one keeps calling `tick`, so the
/// screen stays alive. Returns when the job is done; `tick` must not touch
/// anything the job uses.
#[allow(dead_code)]
pub fn run_beside(job: &mut dyn FnMut(), tick: &mut dyn FnMut()) {
    unsafe {
        // The job outlives the thread: this function waits for it.
        let b = Beside { job: core::mem::transmute::<*mut (dyn FnMut() + '_), *mut (dyn FnMut() + 'static)>(job), done: AtomicBool::new(false) };
        let mut attr = [0u64; 16];
        let a = attr.as_mut_ptr() as *mut c_void;
        pthread_attr_init(a);
        pthread_attr_setstacksize(a, STACK * 4);
        let mut t: *mut c_void = core::ptr::null_mut();
        if pthread_create(&mut t, a, beside, &b as *const Beside as *mut c_void) != 0 {
            (*b.job)();
            return;
        }
        while !b.done.load(Ordering::Acquire) {
            tick();
            usleep(8_000);
        }
        pthread_join(t, core::ptr::null_mut());
    }
}
