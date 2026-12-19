// src/arch/aarch64/timer.rs
use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

pub fn freq() -> u64 {
    let freq: u64;
    unsafe {
        core::arch::asm!("mrs {}, cntfrq_el0", out(reg) freq);
    }
    freq
}

/* --- Перезарядка физического таймера EL1 (CNTP) ---
   Таймер ОДНОРАЗОВЫЙ: CVAL — абсолютная точка сравнения, и пока
   CNTPCT >= CVAL, сигнал остаётся активным. Без перезарядки после
   EOIR ID30 мгновенно снова pending — бесконечный шторм. Каждый
   тик обязан двигать CVAL вперёд. Используем ТОЛЬКО CVAL:
   TVAL не трогаем после init — не смешиваем два взгляда на регистр. */
pub fn rearm() {
    unsafe {
        let cnt: u64;
        asm!("mrs {}, cntpct_el0", out(reg) cnt);
        let new_cval = cnt + freq() / TICKS_PER_SEC;
        if new_cval <= cnt {
            panic!("[TIMER] ошибка перезарядки: CVAL <= CNTPCT!");
        }
        asm!("msr cntp_cval_el0, {0}", in(reg) new_cval);
    }
}

// Период тика: 1 — раз в секунду, 10 — 10 Гц и т.д.
const TICKS_PER_SEC: u64 = 10;

static LAST_TICK: AtomicU64 = AtomicU64::new(0);

/* init() записывает LAST_TICK при первом включении —
   первый тик не даёт ложного «большого интервала». */
pub fn init() {
    unsafe {
        let interrupt_cells = crate::dtb::InterruptCells::get();
        crate::println!("[TIMER] INTERRUPT_CELLS при инициализации = {}", interrupt_cells);

        let f = freq();
        let f_dtb = crate::dtb::timer_freq() as u64;

        const MIN_FREQ: u64 = 100_000;
        const MAX_FREQ: u64 = 200_000_000;
        const FREQ_TOLERANCE: i64 = 1000;

        // Проверка частоты таймера
        if f < MIN_FREQ || f > MAX_FREQ {
            panic!("[TIMER] недопустимая частота: {}", f);
        }

        // Проверка частоты из DTB
        if f_dtb != 0 {
            let diff = (f as i64 - f_dtb as i64).abs();
            if diff < FREQ_TOLERANCE {
                crate::println!("[TIMER] freq={} Hz (CNTFRQ_EL0, дерево подтверждает)", f);
            } else {
                crate::println!("[TIMER] РАСХОЖДЕНИЕ: CNTFRQ_EL0={} дерево={} — работаем на регистре", f, f_dtb);
            }
        } else {
            crate::println!("[TIMER] freq={} Hz (CNTFRQ_EL0; clock-frequency в дереве нет)", f);
        }
        
        // Проверка TVAL
        let tval = f / TICKS_PER_SEC;
        if tval == 0 {
            panic!("[TIMER] некорректное значение TVAL");
        }
        
        /* Первый CVAL — от текущего CNTPCT (не TVAL!) */
        let cnt: u64;
        asm!("mrs {}, cntpct_el0", out(reg) cnt);
        asm!("msr cntp_cval_el0, {0}", in(reg) cnt + tval);

        // Настройка таймера
        /* ENABLE=1, IMASK=0 */
        asm!("msr cntp_ctl_el0, {0}", in(reg) 1u64);
        
        /* Читаем назад — проверяем, что ENABLE прочитался как 1 */
        let enabled: u64;
        asm!("mrs {}, cntp_ctl_el0", out(reg) enabled);
        if (enabled & 1) == 0 {
            panic!("[TIMER] не удалось включить таймер");
        }

        /* Инициализация счётчиков: первый тик не даст ложного интервала */
        LAST_TICK.store(cnt, Ordering::Relaxed);

        crate::println!("[TIMER] инициализация завершена успешно (cval={})", cnt + tval);
    }
}
