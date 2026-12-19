/* ============================================================
   src/lock.rs —  spinlock на ldaxr/stxr.
  ============================================================*/
use core::sync::atomic::{AtomicBool, Ordering};


pub struct SpinLock {
    raw: AtomicBool,
}

unsafe impl Sync for SpinLock { }

impl SpinLock {
    pub const fn new() -> Self {
        SpinLock {
            raw: AtomicBool::new(false),           
        }
    }

    // Возвращает сохранённое состояние DAIF
    pub fn lock(&self) -> u64 {
        let daif: u64;
        unsafe {
            core::arch::asm!("mrs {}, daif", out(reg) daif);
            core::arch::asm!("msr daifset, #0x3");
        }
        while self.raw.swap(true, Ordering::Acquire) {}
        daif
    }

    // Восстанавливает сохранённое состояние DAIF
    pub fn unlock(&self, saved_daif: u64) {
        self.raw.store(false, Ordering::Release);
        unsafe {
            core::arch::asm!("msr daif, {}", in(reg) saved_daif);
        }
    }
}

// Исправленный UART_LOCK
pub static UART_LOCK: SpinLock = SpinLock::new();