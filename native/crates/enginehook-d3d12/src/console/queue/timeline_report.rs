//! The `timeline-held` report's text, from the ledger's facts alone: every
//! clock with what is still on the CPU for it, for each one that stands the
//! chain of what it waits for, and the issues worth reading, each finished or
//! not.

use std::fmt::Write as _;

use enginehook_core::point::{Point, QueueId};

use enginehook_core::timeline::{Kept, Wanted};

use super::engine_timeline::HeldNow;
use super::ledger::{Issue, Labels, value_of};

/// The newest issues listed, over all clocks.
pub const LISTED: usize = 64;
/// Listed of each clock besides: its oldest unfinished issues and its last
/// finished ones. The queues that go on fill the newest of all by themselves
/// and would push out those of the one that stopped.
const OPEN_LISTED: usize = 8;
const DONE_LISTED: usize = 2;
/// A clock with work left that has not moved for this long gets its chain in
/// a report: a look ago, so that the detectors quicker than the ledger's own
/// bound still name what it waits for.
const CHAINED_MS: u64 = 1_000;

/// One clock as read.
#[derive(Debug)]
pub struct QueueView {
    pub queue: QueueId,
    pub issued: u64,
    pub completed: u64,
    /// The device is removed: `completed` is the last value read before.
    pub removed: bool,
    /// How long ago `completed` was read (0: now).
    pub read_ms_ago: u64,
    /// Milliseconds without a move, with work left.
    pub still_ms: u64,
    /// The kept issues, oldest first.
    pub issues: Vec<Issue>,
}

/// Everything the text is made from.
pub struct View {
    pub now_ms: u64,
    pub queues: Vec<QueueView>,
    /// Last completed values of the DirectStorage fences.
    // VINT, 2026-12-31. Include Direct's independent BC texture clock.
    pub storage: [u64; enginehook_contract::plan::LoadLane::COUNT],
    /// The work held on the CPU, per timeline; `None`: one was in use.
    pub held: Option<Vec<HeldNow>>,
}

impl View {
    fn queue(&self, id: QueueId) -> Option<&QueueView> {
        self.queues.iter().find(|q| q.queue == id)
    }

    /// The completed value of the fence `point` names.
    fn reached(&self, point: Point) -> Option<u64> {
        match point {
            Point::Queue(q, _) => self.queue(q).map(|q| q.completed),
            Point::Storage(lane, _) => self.storage.get(lane as usize).copied(),
        }
    }

    fn done(&self, point: Point) -> bool {
        self.reached(point).is_some_and(|at| at >= value_of(point))
    }
}

fn wait_text(view: &View, point: Point) -> String {
    let what = match point {
        Point::Queue(q, v) => format!("{q}>={v}"),
        Point::Storage(lane, v) => format!("storage-{}>={v}", lane.name()),
    };
    let at = view.reached(point).map_or_else(|| "?".to_owned(), |v| v.to_string());
    let state = if view.done(point) { "completed" } else { "NOT-completed" };
    format!("{what}:{state}(at {at})")
}

fn labels_text<const N: usize>(out: &mut String, name: &str, labels: &Labels<N>) {
    let kept: Vec<String> = labels.entries().map(|(label, value)| format!("label{label}={value}")).collect();
    let _ = write!(out, " {name}=[{}]", kept.join(" "));
    if labels.dropped != 0 {
        let _ = write!(out, " {name}-not-kept={}", labels.dropped);
    }
}

fn issue_text(view: &View, queue: QueueId, issue: &Issue) -> String {
    let finished = view.done(Point::Queue(queue, issue.value));
    let mut out = format!(
        "{queue}#{} {} {} ms ago lists={}",
        issue.value,
        if finished { "finished" } else { "handed in, NOT finished," },
        view.now_ms.saturating_sub(issue.at_ms),
        issue.lists
    );
    if issue.lists != 0 {
        let kept: Vec<String> = issue.lists_kept().iter().map(|l| format!("{l:#x}")).collect();
        let more = if issue.lists as usize > kept.len() { ",.." } else { "" };
        let _ = write!(out, "[{}{more}]", kept.join(","));
    }
    out.push_str(" waits=[");
    for (n, point) in issue.waits().iter().enumerate() {
        let gap = if n == 0 { "" } else { " " };
        let _ = write!(out, "{gap}{}", wait_text(view, *point));
    }
    out.push(']');
    if issue.waits_dropped != 0 {
        let _ = write!(out, " waits-not-kept={}", issue.waits_dropped);
    }
    labels_text(&mut out, "labels-waited", &issue.asked);
    labels_text(&mut out, "writes", &issue.writes);
    out
}

/// Follows what `from`'s oldest unfinished issue waits for, to work that runs,
/// a signal nobody handed in, or a queue met before.
fn chain(view: &View, from: QueueId, out: &mut String) {
    let mut visited: Vec<QueueId> = Vec::new();
    let mut queue = from;
    let mut say = |text: String| {
        let _ = writeln!(out, "timeline-held:   {text}");
    };
    loop {
        if visited.contains(&queue) {
            return say(format!("end: {queue} again, the queues wait for one another"));
        }
        visited.push(queue);
        let Some(clock) = view.queue(queue) else {
            return say(format!("end: no clock of {queue}"));
        };
        let unfinished = clock.issues.iter().filter(|i| i.value > clock.completed).min_by_key(|i| i.value);
        let Some(issue) = unfinished else {
            return say(format!("end: {queue} has no kept issue above its completed value {}", clock.completed));
        };
        say(issue_text(view, queue, issue));
        let Some(&wait) = issue.waits().iter().find(|w| !view.done(**w)) else {
            let kept = if issue.waits_dropped == 0 { "every wait" } else { "every kept wait" };
            return say(format!("end: {kept} of this issue completed: its own work on {queue} has not finished"));
        };
        queue = match wait {
            Point::Queue(other, value) => {
                if view.queue(other).is_some_and(|c| c.issued < value) {
                    return say(format!("end: {other} was never handed a Signal of {value}"));
                }
                other
            }
            Point::Storage(lane, value) => {
                return say(format!("end: waits the disk, DirectStorage {} value {value}", lane.name()));
            }
        };
    }
}

fn wants_text(wants: &[Wanted]) -> String {
    let one = |wanted: &Wanted| match wanted {
        Wanted::Label(label, value) => format!("label{label}>={value}"),
        Wanted::Update(value) => format!("the CPU's update signal {value}"),
    };
    match wants {
        [] => "only for those in front".to_owned(),
        wants => "for ".to_owned() + &wants.iter().map(one).collect::<Vec<_>>().join(" and "),
    }
}

/// What the timelines keep of `queue`, as the end of its line.
fn kept_text(view: &View, queue: QueueId) -> String {
    let Some(held) = &view.held else {
        return "held on the CPU: not told, another thread is submitting".to_owned();
    };
    let of: Vec<String> = held
        .iter()
        .flat_map(|now| &now.queues)
        .filter(|(kept, _)| kept.queue == queue)
        .map(|(kept, ms)| {
            let wants = match kept.first.first() {
                Some(item) if !item.wants.is_empty() => wants_text(&item.wants),
                _ => "for nothing written: it is being handed in, or a present in front of it is being made".to_owned(),
            };
            let since = ms.map_or("less than a second".to_owned(), |ms| format!("{ms} ms"));
            format!("held on the CPU: {} items up to {}, the first has waited {since} {wants}", kept.items, kept.ends_at)
        })
        .collect();
    if of.is_empty() { "held on the CPU: nothing".to_owned() } else { of.join("; ") }
}

/// The items of `kept`, one line each.
fn kept_lines(kept: &Kept, out: &mut String) {
    for item in &kept.first {
        let at = if item.value == 0 { String::new() } else { format!("#{}", item.value) };
        let writes: Vec<String> = item.writes.iter().map(|(label, value)| format!("label{label}={value}")).collect();
        let (queue, wants) = (kept.queue, wants_text(&item.wants));
        let _ = writeln!(out, "timeline-held: item {queue}{at} HELD on the CPU: {}, waits {wants}, writes=[{}]", item.work, writes.join(" "));
    }
    if kept.items > kept.first.len() {
        let _ = writeln!(out, "timeline-held: item {}: {} more HELD behind these", kept.queue, kept.items - kept.first.len());
    }
}

/// The whole report, one fact per line, every line marked `timeline-held`:
/// first the work held on the CPU, then the clocks.
pub fn render(view: &View) -> String {
    let mut out = String::new();
    for now in view.held.iter().flatten() {
        out.push_str(&now.chains);
        now.queues.iter().for_each(|(kept, _)| kept_lines(kept, &mut out));
    }
    for q in &view.queues {
        let removed = if q.removed { format!(" (device removed: read {} ms ago)", q.read_ms_ago) } else { String::new() };
        let _ = writeln!(
            out,
            "timeline-held: queue {} issued={} completed={}{removed} still-ms={} {}",
            q.queue,
            q.issued,
            q.completed,
            q.still_ms,
            kept_text(view, q.queue)
        );
    }
    for q in view.queues.iter().filter(|q| q.completed < q.issued && (q.removed || q.still_ms >= CHAINED_MS)) {
        let _ = writeln!(out, "timeline-held: {} stands:", q.queue);
        chain(view, q.queue, &mut out);
    }
    for (queue, issue) in listed(view) {
        let _ = writeln!(out, "timeline-held: issue {}", issue_text(view, queue, issue));
    }
    out
}

/// The issues told, in the order they were made: the newest [`LISTED`] of all,
/// and of each clock the [`OPEN_LISTED`] oldest unfinished and the
/// [`DONE_LISTED`] last finished.
fn listed(view: &View) -> Vec<(QueueId, &Issue)> {
    let mut all: Vec<(QueueId, bool, &Issue)> = Vec::new();
    for q in &view.queues {
        // Oldest first, so the finished ones come first.
        let done = q.issues.partition_point(|i| i.value <= q.completed);
        let own = done.saturating_sub(DONE_LISTED)..done + OPEN_LISTED;
        all.extend(q.issues.iter().enumerate().map(|(at, i)| (q.queue, own.contains(&at), i)));
    }
    all.sort_by_key(|(_, _, i)| i.order);
    let newest = all.len().saturating_sub(LISTED);
    all.into_iter().enumerate().filter(|(at, (_, own, _))| *own || *at >= newest).map(|(_, (q, _, i))| (q, i)).collect()
}
