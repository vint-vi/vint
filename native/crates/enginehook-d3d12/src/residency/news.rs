//! Windows says when the card's budget of this process changed.

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Dxgi::IDXGIAdapter3;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use super::Budget;
use crate::error::{Result, Step, hr};

/// The registered event; dropping this ends the registration.
pub struct BudgetNews {
    adapter: IDXGIAdapter3,
    event: HANDLE,
    cookie: u32,
}

// SAFETY: a kernel event and an adapter, both free of threads; the handle is
// closed once, by the drop.
unsafe impl Send for BudgetNews {}
// SAFETY: as above; `came` only waits on the event.
unsafe impl Sync for BudgetNews {}

impl BudgetNews {
    /// Asks the adapter of `budget` to tell every change.
    pub fn register(budget: &Budget) -> Result<Self> {
        // SAFETY: an unnamed event, reset by the wait that sees it.
        let event = hr(Step::MemoryBudget, unsafe { CreateEventW(None, false, false, None) })?;
        // SAFETY: a live adapter and event.
        let cookie = hr(Step::MemoryBudget, unsafe { budget.adapter.RegisterVideoMemoryBudgetChangeNotificationEvent(event) });
        match cookie {
            Ok(cookie) => Ok(Self { adapter: budget.adapter.clone(), event, cookie }),
            Err(why) => {
                // SAFETY: made above and given to nobody.
                let _ = unsafe { CloseHandle(event) };
                Err(why)
            }
        }
    }

    /// Whether there was news since the last call. Never waits.
    pub fn came(&self) -> bool {
        // SAFETY: a live event, owned by `self`.
        unsafe { WaitForSingleObject(self.event, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for BudgetNews {
    fn drop(&mut self) {
        // SAFETY: the registration and the event of `self`, each ended once.
        unsafe {
            self.adapter.UnregisterVideoMemoryBudgetChangeNotification(self.cookie);
            let _ = CloseHandle(self.event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_takes_the_event_and_an_event_is_news_once() {
        let budget = Budget::for_device(&crate::texture::gpu_detile::tests::warp_device()).unwrap();
        let news = BudgetNews::register(&budget).unwrap();
        news.came();
        // SAFETY: a live event.
        unsafe { windows::Win32::System::Threading::SetEvent(news.event) }.unwrap();
        assert!(news.came());
    }
}
