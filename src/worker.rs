//! Worker threads of one window: they read the document and render its pages in
//! strips.
//!
//! The window tells which strips it wants, most important first. A worker takes
//! the first of them that is neither ready nor in work. Strips that are no
//! longer wanted are cancelled.
//!
//! A decoder cannot be interrupted. When all workers are stuck in heavy pages,
//! the window gets a spare one, so that the other pages can still be read.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use djvu_rs::djvu_render::CancelToken;
use djvu_rs::render_cache;

use crate::document::{self, Document};
use crate::lang::strings;
use crate::layout::{Sheet, Strip};
use crate::outline::{Entry, Names};
use crate::render::{Failure, Picture, render, sheet};
use crate::{guard, module};

const MB: usize = 1 << 20;

/// Rendered strips kept for one window, and what djvu-rs may keep for all of
/// them. One thread for 32-bit Total Commander, where address space is scarce:
/// two heavy pages at a time could use it up. The share of the library has to
/// hold the decoded layers of one large photo, otherwise every strip of the
/// page decodes it anew.
#[cfg(target_pointer_width = "64")]
const LIMITS: Limits = Limits {
    threads: 2,
    spare: 2,
    pictures: 192 * MB,
    thumbnails: 32 * MB,
    library: 64 * MB,
};
#[cfg(not(target_pointer_width = "64"))]
const LIMITS: Limits = Limits {
    threads: 1,
    spare: 1,
    pictures: 96 * MB,
    thumbnails: 16 * MB,
    library: 48 * MB,
};

/// How long a page may take before the others stop waiting for it.
#[cfg(not(feature = "selftest"))]
const PATIENCE: Duration = Duration::from_secs(5);
#[cfg(feature = "selftest")]
const PATIENCE: Duration = Duration::from_secs(1);

struct Limits {
    threads: usize,
    /// More threads, while the others are stuck.
    spare: usize,
    pictures: usize,
    thumbnails: usize,
    library: usize,
}

/// A strip, or the reason why its page cannot be shown.
pub type Outcome = Result<Picture, String>;

/// What is known about the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Opening,
    Ready(Arc<Contents>),
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Contents {
    pub sheets: Vec<Sheet>,
    pub outline: Vec<Entry>,
    pub names: Names,
    pub has_text: bool,
    /// A remark on the document as a whole.
    pub note: Option<String>,
}

/// What the window needs, the most important strips first.
#[derive(Default)]
pub struct Wanted {
    /// Strips on the screen.
    pub visible: Vec<Strip>,
    /// Small pictures of pages on the screen.
    pub thumbnails: Vec<Strip>,
    /// Strips that may be needed next.
    pub ahead: Vec<Strip>,
}

/// Called with the state locked whenever something changes. It must not block.
type Notify = Box<dyn Fn() + Send>;

/// Handle of the window. Dropping it stops the workers without waiting: a
/// running decoder cannot be interrupted, so its thread ends on its own.
pub struct Renderer(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    work: Condvar,
}

struct State {
    /// `None` once the window is gone.
    notify: Option<Notify>,
    status: Status,
    document: Option<Arc<Document>>,
    /// The most important first, without the thumbnails.
    wanted: Vec<Strip>,
    /// How many of the wanted ones are on the screen now.
    visible: usize,
    thumbnails: Vec<Strip>,
    running: Vec<Job>,
    threads: usize,
    cache: Cache,
    /// Thumbnails have a cache of their own: every one costs as much work as a
    /// page.
    small: Cache,
}

/// A strip that a worker renders now.
struct Job {
    strip: Strip,
    cancel: CancelToken,
    started: Instant,
}

impl Job {
    fn is_stuck(&self) -> bool {
        self.started.elapsed() > PATIENCE
    }
}

impl Shared {
    /// Locks even after a panic in another thread: no code can panic halfway
    /// through a change of the state.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Tells djvu-rs how much it may keep for all documents.
pub fn limit_library() {
    render_cache::set_budget(LIMITS.library);
}

impl Renderer {
    /// Starts the threads. `notify` is called from them.
    pub fn start(path: PathBuf, notify: impl Fn() + Send + 'static) -> io::Result<Self> {
        limit_library();
        let renderer = Self(Arc::new(Shared {
            state: Mutex::new(State {
                notify: Some(Box::new(notify)),
                status: Status::Opening,
                document: None,
                wanted: Vec::new(),
                visible: 0,
                thumbnails: Vec::new(),
                running: Vec::new(),
                threads: LIMITS.threads,
                cache: Cache::new(LIMITS.pictures),
                small: Cache::new(LIMITS.thumbnails),
            }),
            work: Condvar::new(),
        }));
        let mut path = Some(path);
        for _ in 0..LIMITS.threads {
            // An early return drops the renderer, which stops the others.
            spawn(&renderer.0, path.take())?;
        }
        Ok(renderer)
    }

    pub fn status(&self) -> Status {
        self.0.lock().status.clone()
    }

    /// The document, once it is open.
    pub fn document(&self) -> Option<Arc<Document>> {
        self.0.lock().document.clone()
    }

    /// Replaces the list of wanted strips.
    pub fn want(&self, wanted: Wanted) {
        let mut state = self.0.lock();
        state.visible = wanted.visible.len();
        state.wanted = wanted.visible;
        for strip in wanted.ahead {
            if !state.wanted.contains(&strip) {
                state.wanted.push(strip);
            }
        }
        state.thumbnails = wanted.thumbnails;
        for job in &state.running {
            if !state.wanted.contains(&job.strip) && !state.thumbnails.contains(&job.strip) {
                job.cancel.cancel();
            }
        }
        self.0.work.notify_all();
    }

    /// How many of `strips` are not ready yet.
    pub fn missing(&self, strips: &[Strip]) -> usize {
        let state = self.0.lock();
        let ready = |strip: &&Strip| state.is_ready(**strip);
        strips.len() - strips.iter().filter(ready).count()
    }

    /// The finished strip, if there is one.
    pub fn get(&self, strip: Strip) -> Option<Arc<Outcome>> {
        let mut state = self.0.lock();
        let found = state.cache.get(strip);
        found.or_else(|| state.small.get(strip))
    }

    /// Strips of the same page in another size, to show until the right ones
    /// are ready.
    pub fn get_other_size(&self, strip: Strip) -> Vec<(Strip, Arc<Outcome>)> {
        let state = self.0.lock();
        let found = state.cache.get_other_size(strip);
        match found.is_empty() {
            true => state.small.get_other_size(strip),
            false => found,
        }
    }

    /// What is wrong with a page, as far as it is known. `Ok` if the page is
    /// shown all the same.
    pub fn problem(&self, page: usize) -> Option<Result<String, String>> {
        self.0.lock().cache.problem(page)
    }

    /// Whether a page has been in work for too long.
    pub fn is_slow(&self, page: usize) -> bool {
        self.0.lock().is_stuck(page)
    }

    /// Adds a worker if all of them are stuck and there is work for it. To be
    /// called now and then while something is missing.
    pub fn relieve(&self) {
        let mut state = self.0.lock();
        let stuck = state.running.len() == state.threads && state.running.iter().all(Job::is_stuck);
        if stuck
            && state.threads < LIMITS.threads + LIMITS.spare
            && state.next_strip().is_some()
            && spawn(&self.0, None).is_ok()
        {
            state.threads += 1;
        }
    }
}

fn spawn(shared: &Arc<Shared>, path: Option<PathBuf>) -> io::Result<()> {
    let shared = shared.clone();
    module::spawn(move || work(&shared, path))
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.notify = None;
        for job in &state.running {
            job.cancel.cancel();
        }
        // Do not keep the memory until the last worker is done.
        state.cache = Cache::new(0);
        state.small = Cache::new(0);
        state.document = None;
        self.0.work.notify_all();
    }
}

fn work(shared: &Shared, path: Option<PathBuf>) {
    if let Some(path) = path {
        let stopped = || shared.lock().notify.is_none();
        let result = guard(None, || {
            Some(document::open(&path, &stopped).map(|document| {
                let names = document.names();
                let contents = Contents {
                    sheets: sheets(&document),
                    outline: document.outline(&names),
                    names,
                    has_text: document.has_text(),
                    note: document.note(),
                };
                (document, contents)
            }))
        });
        let mut state = shared.lock();
        state.status = match result {
            Some(Ok((_, contents))) if contents.sheets.is_empty() => {
                Status::Failed(strings().no_pages.into())
            }
            Some(Ok((document, contents))) => {
                state.document = Some(Arc::new(document));
                Status::Ready(Arc::new(contents))
            }
            Some(Err(error)) => Status::Failed(error.to_string()),
            None => Status::Failed(strings().decoder_panic.into()),
        };
        state.notify();
    }
    while let Some((document, strip, cancel)) = next(shared) {
        let panic = Failure::Message(strings().decoder_panic.into());
        let result = guard(Err(panic), || {
            #[cfg(feature = "selftest")]
            selftest::delay(strip.page);
            let page = document.page(strip.page).map_err(Failure::Message)?;
            let mut picture = render(page, strip, &cancel)?;
            let flaw = document.flaw(strip.page).map(String::from);
            picture.warning = flaw.or(picture.warning);
            Ok(picture)
        });
        drop(document);
        let mut state = shared.lock();
        state.running.retain(|job| job.strip != strip);
        let outcome = match result {
            Ok(picture) => Some(Ok(picture)),
            Err(Failure::Message(message)) => Some(Err(message)),
            Err(Failure::Cancelled) => None,
        };
        if let Some(outcome) = outcome
            && state.notify.is_some()
        {
            let state = &mut *state;
            if state.thumbnails.contains(&strip) && !state.wanted.contains(&strip) {
                let visible = state.thumbnails.len();
                let wanted = &mut state.thumbnails;
                state.small.insert(strip, outcome, wanted, visible);
            } else {
                let (wanted, visible) = (&mut state.wanted, state.visible);
                state.cache.insert(strip, outcome, wanted, visible);
            }
            state.notify();
        }
        // What was held back by this strip may be taken now, also by a worker
        // that waits.
        shared.work.notify_all();
        // Spare workers are for the time while others are stuck.
        let stuck = state.running.iter().filter(|job| job.is_stuck()).count();
        if state.threads > LIMITS.threads + stuck {
            state.threads -= 1;
            return;
        }
    }
}

/// Lets the test host make the first pages slow.
#[cfg(feature = "selftest")]
pub mod selftest {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
    use std::time::Duration;

    pub static SLOW_PAGES: AtomicUsize = AtomicUsize::new(0);
    pub static MILLISECONDS: AtomicU64 = AtomicU64::new(0);

    pub fn delay(page: usize) {
        if page < SLOW_PAGES.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(MILLISECONDS.load(Relaxed)));
        }
    }
}

/// Sizes of all pages. A page that cannot be read gets the size of the first
/// good one, its error shows up when it is rendered.
fn sheets(document: &Document) -> Vec<Sheet> {
    let sizes: Vec<_> = (0..document.page_count())
        .map(|page| document.page(page).map(sheet).ok())
        .collect();
    let usual = sizes.iter().flatten().next().copied();
    let usual = usual.unwrap_or(Sheet::new(2480, 3508, 300));
    sizes
        .into_iter()
        .map(|size| size.unwrap_or(usual))
        .collect()
}

/// Waits for a strip to render. `None` when the window is gone.
fn next(shared: &Shared) -> Option<(Arc<Document>, Strip, CancelToken)> {
    let mut state = shared.lock();
    loop {
        state.notify.as_ref()?;
        if let (Some(document), Some(strip)) = (&state.document, state.next_strip()) {
            let document = document.clone();
            let cancel = CancelToken::new();
            state.running.push(Job {
                strip,
                cancel: cancel.clone(),
                started: Instant::now(),
            });
            return Some((document, strip, cancel));
        }
        state = shared
            .work
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

impl State {
    fn notify(&self) {
        if let Some(notify) = &self.notify {
            notify();
        }
    }

    fn is_stuck(&self, page: usize) -> bool {
        let mut running = self.running.iter();
        running.any(|job| job.strip.page == page && job.is_stuck())
    }

    fn is_ready(&self, strip: Strip) -> bool {
        self.cache.contains(strip) || self.small.contains(strip)
    }

    fn next_strip(&self) -> Option<Strip> {
        // While a page is stuck, the free workers are kept for what is visible:
        // other pages may be as heavy.
        let stuck = self.running.iter().any(Job::is_stuck);
        let (visible, ahead) = self.wanted.split_at(self.visible.min(self.wanted.len()));
        let later = self.thumbnails.iter().chain(ahead).filter(|_| !stuck);
        let mut wanted = visible.iter().chain(later).copied();
        wanted.find(|&strip| {
            let running = self.running.iter().any(|job| job.strip == strip);
            // The rest of a stuck page would only hold up another worker.
            !self.is_ready(strip) && !running && !self.is_stuck(strip.page)
        })
    }
}

/// Finished strips, the least recently used first.
struct Cache {
    entries: Vec<(Strip, Arc<Outcome>)>,
    budget: usize,
}

fn size(outcome: &Outcome) -> usize {
    outcome.as_ref().map_or(0, |picture| picture.pixels.len())
}

impl Cache {
    fn new(budget: usize) -> Self {
        Self {
            entries: Vec::new(),
            budget,
        }
    }

    fn contains(&self, strip: Strip) -> bool {
        self.entries.iter().any(|(entry, _)| *entry == strip)
    }

    fn get(&mut self, strip: Strip) -> Option<Arc<Outcome>> {
        let index = self.entries.iter().position(|(entry, _)| *entry == strip)?;
        let entry = self.entries.remove(index);
        let outcome = entry.1.clone();
        self.entries.push(entry);
        Some(outcome)
    }

    fn get_other_size(&self, wanted: Strip) -> Vec<(Strip, Arc<Outcome>)> {
        let good = |(strip, outcome): &&(Strip, Arc<Outcome>)| {
            let same = (strip.page, strip.turns) == (wanted.page, wanted.turns);
            let other = (strip.size, strip.smoothing) != (wanted.size, wanted.smoothing);
            same && other && outcome.is_ok()
        };
        let Some((newest, _)) = self.entries.iter().rfind(good) else {
            return Vec::new();
        };
        let same_size = self.entries.iter().filter(good);
        same_size
            .filter(|(strip, _)| (strip.size, strip.smoothing) == (newest.size, newest.smoothing))
            .cloned()
            .collect()
    }

    fn problem(&self, page: usize) -> Option<Result<String, String>> {
        let mut entries = self.entries.iter().filter(|(strip, _)| strip.page == page);
        entries.find_map(|(_, outcome)| match &**outcome {
            Ok(picture) => picture.warning.clone().map(Ok),
            Err(message) => Some(Err(message.clone())),
        })
    }

    /// Adds a strip and drops others until the cache is within its budget: first
    /// those that nobody wants, then the least important wanted ones. The
    /// latter also leave the `wanted` list, otherwise they would be rendered
    /// and dropped again and again. The first `visible` wanted strips always
    /// stay: a screen with very many pixels may need more than the budget.
    fn insert(&mut self, strip: Strip, outcome: Outcome, wanted: &mut Vec<Strip>, visible: usize) {
        self.entries.retain(|(entry, _)| *entry != strip);
        self.entries.push((strip, Arc::new(outcome)));
        while self
            .entries
            .iter()
            .map(|(_, entry)| size(entry))
            .sum::<usize>()
            > self.budget
        {
            let unwanted = |(entry, _): &(Strip, _)| !wanted.contains(entry);
            if let Some(index) = self.entries.iter().position(unwanted) {
                self.entries.remove(index);
            } else if wanted.len() > visible
                && let Some(last) = wanted.pop()
            {
                self.entries.retain(|(entry, _)| *entry != last);
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale::Smoothing;

    fn request(page: usize) -> Strip {
        Strip {
            page,
            turns: 0,
            size: (10, 10),
            top: 0,
            rows: 10,
            smoothing: Smoothing::Grey,
        }
    }

    fn picture(bytes: usize) -> Outcome {
        Ok(Picture {
            width: 1,
            height: 1,
            pixels: vec![0; bytes],
            warning: None,
        })
    }

    fn pages(cache: &Cache) -> Vec<usize> {
        cache.entries.iter().map(|(entry, _)| entry.page).collect()
    }

    #[test]
    fn drops_the_least_recently_used_strip() {
        let mut cache = Cache::new(30);
        for page in 0..3 {
            cache.insert(request(page), picture(10), &mut vec![request(page)], 1);
        }
        cache.get(request(0));
        cache.insert(request(3), picture(10), &mut vec![request(3)], 1);
        assert_eq!(pages(&cache), [2, 0, 3]);
    }

    #[test]
    fn gives_up_neighbours_that_do_not_fit() {
        let mut cache = Cache::new(25);
        let mut wanted = vec![request(5), request(6), request(4)];
        for page in [5, 6, 4] {
            cache.insert(request(page), picture(10), &mut wanted, 1);
        }
        assert_eq!(pages(&cache), [5, 6]);
        assert_eq!(wanted, [request(5), request(6)]);
    }

    #[test]
    fn keeps_what_is_visible_even_over_budget() {
        let mut cache = Cache::new(5);
        let mut wanted = vec![request(1), request(2), request(3)];
        for page in [3, 2, 1] {
            cache.insert(request(page), picture(100), &mut wanted, 2);
        }
        assert_eq!(pages(&cache), [2, 1]);
        assert_eq!(wanted, [request(1), request(2)]);
    }

    #[test]
    fn finds_the_newest_picture_of_another_size() {
        let mut cache = Cache::new(100);
        let sized = |side, top| Strip {
            size: (side, side),
            top,
            ..request(1)
        };
        for (strip, outcome) in [
            (sized(5, 0), picture(1)),
            (sized(7, 0), picture(2)),
            (sized(7, 3), picture(3)),
            (request(1), Err("no".into())),
            (request(2), picture(4)),
        ] {
            cache.insert(strip, outcome, &mut vec![], 0);
        }
        let found = |size| -> Vec<usize> {
            let strips = cache.get_other_size(sized(size, 0));
            strips
                .iter()
                .map(|(_, outcome)| super::size(outcome))
                .collect()
        };
        assert_eq!(found(10), [2, 3]);
        assert_eq!(found(7), [1]);
        assert_eq!(cache.get_other_size(request(3)).len(), 0);
        let turned = Strip {
            turns: 1,
            ..sized(1, 0)
        };
        assert_eq!(cache.get_other_size(turned).len(), 0);
        assert_eq!(cache.problem(1), Some(Err("no".into())));
        assert_eq!(cache.problem(2), None);
    }
}
