use super::*;

pub(super) struct Monitor {
    pub(super) token: u64,
    pub(super) context: usize,
    pub(super) callback: usize,
    pub(super) removed: bool,
    pub(super) running: Vec<std::thread::ThreadId>,
}

#[derive(Default)]
pub(super) struct Monitors {
    pub(super) entries: Mutex<Vec<Monitor>>,
    pub(super) done: Condvar,
}

impl Monitors {
    pub(super) fn register(&self, token: u64, context: usize, callback: usize) {
        lock(&self.entries).push(Monitor {
            token,
            context,
            callback,
            removed: false,
            running: Vec::new(),
        });
    }

    pub(super) fn notify(&self, queue: *const Queue, port: u32) {
        let tokens: Vec<u64> = {
            let entries = lock(&self.entries);
            if entries.is_empty() {
                return;
            }
            entries
                .iter()
                .filter(|m| !m.removed)
                .map(|m| m.token)
                .collect()
        };
        let me = std::thread::current().id();
        for token in tokens {
            let invocation = {
                let mut entries = lock(&self.entries);
                entries
                    .iter_mut()
                    .find(|m| m.token == token && !m.removed)
                    .map(|m| {
                        m.running.push(me);
                        (m.context, m.callback)
                    })
            };
            let Some((context, callback)) = invocation else {
                continue;
            };
            struct Active<'a> {
                monitors: &'a Monitors,
                token: u64,
                thread: std::thread::ThreadId,
            }
            impl Drop for Active<'_> {
                fn drop(&mut self) {
                    let mut entries = lock(&self.monitors.entries);
                    if let Some(pos) = entries.iter().position(|m| m.token == self.token) {
                        let entry = &mut entries[pos];
                        if let Some(i) = entry.running.iter().position(|&t| t == self.thread) {
                            entry.running.swap_remove(i);
                        }
                        if entry.removed && entry.running.is_empty() {
                            entries.remove(pos);
                            self.monitors.done.notify_all();
                        }
                    }
                }
            }
            let _active = Active {
                monitors: self,
                token,
                thread: me,
            };
            let callback: MonitorCallback = unsafe { std::mem::transmute(callback) };
            callback(context as *mut c_void, queue, port);
        }
    }

    pub(super) fn unregister(&self, token: u64) {
        let me = std::thread::current().id();
        let mut entries = lock(&self.entries);
        let Some(pos) = entries.iter().position(|m| m.token == token) else {
            return;
        };
        entries[pos].removed = true;
        if entries[pos].running.is_empty() {
            entries.remove(pos);
            return;
        }
        if entries[pos].running.contains(&me) {
            return;
        }
        drop(
            self.done
                .wait_while(entries, |entries| entries.iter().any(|m| m.token == token))
                .unwrap_or_else(|e| poisoned("xasync", e)),
        );
    }
}
