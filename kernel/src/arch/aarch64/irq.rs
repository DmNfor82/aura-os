// src/arch/aarch64/irq.rs
use core::arch::asm;
use crate::config::{GICD_BASE, GICC_BASE, UART_BASE};
use crate::dtb::InterruptCells;
use crate::println;
use core::sync::atomic::{AtomicUsize, AtomicBool, Ordering};

/* ===== Шаг 22: реестр владельцев IRQ =====
 * Паттерн 21b: endpoint перестал быть task id — здесь IntID перестаёт
 * быть «прерыванием всех». Регистрация — в единственной точке выдачи
 * гранта (caps::grant_resource через initrd::grant_apply);
 * IntID < 32 не отдаётся никогда: SGI межпроцессорные, PPI банковские
 * по ядрам; правило автоматически защищает и ядерный тик (30). */
static IRQ_OWNERS: [AtomicUsize; 64] =
    [const { AtomicUsize::new(usize::MAX) }; 64];

const SPI_FIRST: u32 = 32;   // первый SPI в QEMU virt; < 32 — не выдаётся

/// PL011 в QEMU virt: SPI 1 → IntID 33. Нажатие клавиши в -nographic
/// порождает RX-прерывание.
pub const UART_IRQ: u32 = 33;

/// PL031 RTC в QEMU virt: SPI 2 → IntID 34. Alarm-прерывание (уровень).
pub const RTC_IRQ: u32 = 34;

/// Первичная регистрация владельца IntID. false — IntID не выдаётся
/// (< 32) или уже занят другой задачей.
pub fn register_owner(intid: u32, task: usize) -> bool {
    if (intid as usize) >= IRQ_OWNERS.len() { return false; }
    if intid < SPI_FIRST { return false; }
    match IRQ_OWNERS[intid as usize].compare_exchange(
        usize::MAX, task, Ordering::AcqRel, Ordering::Acquire)
    {
        Ok(_) => {
            // Шаг 22: владелец зарегистрирован — включаем линию в GIC
            // (idempotent: для уже включённых IntID запись безвредна)
            unsafe {
                write32(GICD_BASE + 0x100 + (intid as usize / 32) * 4,
                        1 << (intid % 32));
            }
            true
        }
        Err(cur) if cur == task => true,
        Err(_) => false,
    }
}

/// Шаг 22: снять владение задачей всеми прерываниями. Вызов из пути
/// смерти задачи. compare_exchange: стирается ТОЛЬКО слот умершей
/// задачи — чужие владельцы не трогаются.
pub fn release_owner(task: usize) {
    for id in SPI_FIRST as usize..IRQ_OWNERS.len() {
        if IRQ_OWNERS[id].compare_exchange(
            task, usize::MAX, Ordering::AcqRel, Ordering::Acquire).is_ok()
        {
            if id == UART_IRQ as usize {
                // владелец умер, а RXIM мог остаться замаскированным
                unsafe {
                    let b = crate::config::UART_BASE as usize;
                    write32(b + 0x038, read32(b + 0x038) | 0x10);
                }
                RX_MASKED.store(false, Ordering::Relaxed);
            }
            if id == RTC_IRQ as usize {
                // К7 (шаг 28): владелец умер — вернуть alarm в исходное
                // состояние: IMSC=1 (как при старте), флаги сброшены.
                // Если RIS ещё стоит (MR<=DR), придёт ОДИН IRQ в путь
                // «нет владельца» — тот замаскирует и погасит ICR (шаг 26).
                // Если RIS чист — линия просто вооружена для следующего
                // владельца: vrtc при рестарте ставит MR в будущее и
                // включает IMSC сам.
                unsafe {
                    write32(RTC_MMIO + 0x010, read32(RTC_MMIO + 0x010) | 1);
                }
                RTC_MASKED.store(false, Ordering::Relaxed);
                RTC_NOTIFIED.store(false, Ordering::Relaxed);
            }
        }
    }
}

pub fn owner_of(intid: u32) -> Option<usize> {
    if (intid as usize) >= IRQ_OWNERS.len() || intid < SPI_FIRST {
        return None;
    }
    match IRQ_OWNERS[intid as usize].load(Ordering::Acquire) {
        usize::MAX => None,
        t => Some(t),
    }
}

/// Известное знание (шаг 3): non-secure физический таймер — PPI 14,
/// IntID 14+16=30. Фолбэк, если дерево не сказало (шаг 14д).
const TIMER_IRQ_FALLBACK: u32 = 30;

/// IntID таймера: сначала дерево (шаг 14д), фолбэк — константа.
fn timer_intid() -> u32 {
    let id = crate::dtb::timer_irq();
    if id != 0 { id } else { TIMER_IRQ_FALLBACK }
}

/// Бит в ISENABLER/ICPENDR для IntID таймера.
#[inline]
fn timer_bit() -> u32 { 1u32 << timer_intid() }

#[inline]
unsafe fn read32(addr: usize) -> u32 {
    unsafe { core::ptr::read_volatile(addr as *const u32) }
}

#[inline]
unsafe fn write32(addr: usize, val: u32) {
    unsafe { core::ptr::write_volatile(addr as *mut u32, val) }
}

#[inline]
unsafe fn write8(addr: usize, val: u8) {
    unsafe { core::ptr::write_volatile(addr as *mut u8, val) }
}

/// Доводка SPI 33 (UART RX) до живого состояния.
/// Вызывать ПОСЛЕ boot_secondary: init() работает при включённом только
/// cpu0, и QEMU маскирует/отклоняет записи ITARGETSR; байтовая запись
/// обходит особенности QEMU.
pub fn uart_gic_fix() {
    unsafe {
        let irq = UART_IRQ as usize;
        // ISENABLER: слово на 32 IntID → 0x100 + (33/32)*4 = 0x104
        write32(GICD_BASE + 0x100 + (irq / 32) * 4, 1 << (irq % 32));
        // ITARGETSR: БАЙТ на IntID → IntID 33 = 0x800 + 33 = 0x821
        write8(GICD_BASE + 0x800 + irq, 0xFF);
        // ICFGR: 2 бита на IntID, слово = 16 IntID → 0xC00 + (33/16)*4 = 0xC20
        let icr = read32(GICD_BASE + 0xC00 + (irq / 16) * 4);
        write32(GICD_BASE + 0xC00 + (irq / 16) * 4,
                icr & !(0b11 << ((irq % 16) * 2)));
    }
}

/// Шаг 26: доводка SPI 34 (RTC alarm) — зеркало uart_gic_fix:
/// включение линии, маршрутизация на все ядра байтовыми записями,
/// конфигурация уровня (alarm PL031 — level, как UART RX).
pub fn vrtc_gic_fix() {
    unsafe {
        let irq = RTC_IRQ as usize;
        // ISENABLER: 34/32 = 1 → 0x100 + 4 = 0x104, бит 2
        write32(GICD_BASE + 0x100 + (irq / 32) * 4, 1 << (irq % 32));
        // ITARGETSR: байт на IntID → 0x800 + 34 = 0x822.
        // Шаг Б: ТОЛЬКО cpu0 — мульти-таргет 0xFF дал broadcast-доставку
        // alarm на все 8 ядер (run120: 8×T, run121: кластеры 2..5) —
        // лишние ACK'и = лишние kernel_notify. Уровень снимает владелец,
        // дополнительной маршрутизации не нужно.
        write8(GICD_BASE + 0x800 + irq, 0x01);
        // ICFGR: 2 бита на IntID → 0xC00 + (34/16)*4 = 0xC08, биты (34%16)*2 = 4
        let icr = read32(GICD_BASE + 0xC00 + (irq / 16) * 4);
        write32(GICD_BASE + 0xC00 + (irq / 16) * 4,
                icr & !(0b11 << ((irq % 16) * 2)));
    }
}

/* Инициализация для cpu0 (шаг 3): дистрибьютор включается здесь
   единожды — он глобальный. */
pub fn init() {
    unsafe {
        let _interrupt_cells = InterruptCells::get();

        let bit = timer_bit();
        // сбросить возможное висящее прерывание таймера
        write32(GICD_BASE + 0x280, bit); // GICD_ICPENDR0: очистить pending таймера
        // дистрибьютор: включить
        write32(GICD_BASE + 0x000, 1);   // GICD_CTLR
        // разрешить IntID таймера (PPI, банковский регистр CPU0)
        write32(GICD_BASE + 0x100, bit); // GICD_ISENABLER0
        
        // интерфейс CPU: включить и пропустить все приоритеты
        write32(GICC_BASE + 0x000, 1);   // GICC_CTLR
        write32(GICC_BASE + 0x004, 0xFF);// GICC_PMR
        // Шаг 22c: ядро — единственный писатель IMSC. RXIM|RTIM включены
        // здесь; маску/размаску RXIM ведут uart_mask_rx/uart_rearm_check.
        write32(UART_BASE + 0x038, 0x50); // UARTIMSC = RXIM|RTIM
    }
}

/* Шаг 13d: инициализация вторичного ядра. GICC — банковские регистры:
   каждый CPU видит СВОЮ копию по тем же адресам. GICC_CTLR/GICC_PMR
   у ядра свои; разрешение таймерного IntID (PPI) — банковская часть
   GICD_ISENABLER0. GICD_CTLR не трогаем — дистрибьютор уже включён
   cpu0 и глобален. */
pub fn init_cpu() {
    unsafe {
        let bit = timer_bit();
        // сбросить висящее прерывание таймера ЭТОГО ядра
        write32(GICD_BASE + 0x280, bit); // GICD_ICPENDR0 (banked)
        // интерфейс этого ядра: включить и пропустить все приоритеты
        write32(GICC_BASE + 0x000, 1);   // GICC_CTLR (banked)
        write32(GICC_BASE + 0x004, 0xFF);// GICC_PMR (banked)
        // разрешить таймер на ЭТОМ ядре (PPI — банковская часть)
        write32(GICD_BASE + 0x100, bit); // GICD_ISENABLER0 (banked)
    }
}

/// Страховка переполнения очереди владельца: событие уже потеряно,
/// но байты надо снять из FIFO, иначе level-IRQ не спадёт.
fn drain_uart_fifo() {
    unsafe {
        let b = crate::config::UART_BASE as usize;
        let mut n = 0usize;
        while read32(b + 0x018) & 0x10 == 0 {  // пока не RXFE
            let _c = read32(b);                // чтение DR снимает байт
            n += 1;
        }
        if n > 0 { println!("[IRQ] очередь полна: UART FIFO дренирован, потеряно байт: {}", n); }
    }
}

/* ===== Шаг 22c: deferred-обработка UART RX =====
 * RXIM замаскирован обработчиком IRQ; размаску делает тик таймера.
 * Единственный писатель IMSC — ядро (гонка RMW «ядро vs user» устранена). */
static RX_MASKED: AtomicBool = AtomicBool::new(false);

pub fn uart_mask_rx() {
    unsafe {
        let b = crate::config::UART_BASE as usize;
        write32(b + 0x038, read32(b + 0x038) & !0x10);
    }
    RX_MASKED.store(true, Ordering::Relaxed);
}

pub fn uart_rearm_check(owner: usize) {
    if !RX_MASKED.load(Ordering::Relaxed) { return; }
    unsafe {
        let b = crate::config::UART_BASE as usize;
        if read32(b + 0x018) & 0x10 == 0 {
            // FIFO не пуст, а IRQ замаскирован — будим владельца
            let _ = crate::ipc::kernel_notify(owner, 33);
        } else {
            write32(b + 0x038, read32(b + 0x038) | 0x10);
            RX_MASKED.store(false, Ordering::Relaxed);
        }
    }
}

const RTC_MMIO: usize = 0x0901_0000;

/// RTC alarm замаскирован ядром: уровень снимает владелец (ICR).
static RTC_MASKED: AtomicBool = AtomicBool::new(false);

/// Шаг Б: коалесценция notify. true — уведомление владельца уже
/// доставлено (успешный kernel_notify); повторные тики не дублируют.
/// false — доставка не удалась (очередь была полна): тик повторяет.
static RTC_NOTIFIED: AtomicBool = AtomicBool::new(false);

/// Шаг 26: маска RTC alarm до EOI. Без маски level-линия пере-pend'ится
/// сразу после EOI — шторм, глодающий CPU владельца.
pub fn rtc_mask_alarm() {
    unsafe {
        let b = RTC_MMIO;
        write32(b + 0x010, read32(b + 0x010) & !1); // RTCIMSC: снять бит alarm
    }
    RTC_MASKED.store(true, Ordering::Relaxed);    
}


/// Тик cpu0: alarm был замаскирован ядром. Смотрим RTCRIS (сырой статус,
/// НЕ MIS: IMSC сейчас нулевой — MIS читался бы как 0 всегда).
/// Уровень снят владельцем → размаска и сброс флага коалесценции.
/// Уровень ещё стоит → будим владельца ОДИН раз на alarm (шаг Б):
/// повторная доставка — только если первая не дошла (очередь была полна).
pub fn rtc_rearm_check(owner: usize) {
    if !RTC_MASKED.load(Ordering::Relaxed) { return; }
    unsafe {
        let b = RTC_MMIO;
        if read32(b + 0x014) & 1 == 0 { // RTCRIS: уровень снят
            write32(b + 0x010, read32(b + 0x010) | 1); // размаска
            RTC_MASKED.store(false, Ordering::Relaxed);
            RTC_NOTIFIED.store(false, Ordering::Relaxed);
        } else if !RTC_NOTIFIED.swap(true, Ordering::AcqRel) {
            let ok = crate::ipc::kernel_notify(owner, RTC_IRQ as u64);
            if !ok {
                // очередь была полна: снять флаг — повтор на следующем тике
                RTC_NOTIFIED.store(false, Ordering::Relaxed);
            }
        }
    }
}

pub fn enable_irqs() {
    unsafe { asm!("msr daifclr, #2"); } // разомаскировать бит I
}

// Вызывается из irq_entry в boot.S (на каждом ядре свой)
#[no_mangle]
pub extern "C" fn irq_dispatch(frame: usize) -> usize {

    if crate::panicked() {
        loop { core::hint::spin_loop(); }
    }

    let original_sp = frame;
    let iar = unsafe { read32(GICC_BASE + 0x00C) };
    let id = iar & 0x3FF;

    // Spurious interrupt (ID 1023): запись в GICC_EOIR для GICv2
    // UNPREDICTABLE — не ACK-им и не EOI-им.
    if id == 0x3FF {
        return original_sp;
    }

    if id == timer_intid() {
        crate::arch::aarch64::timer::rearm();
        crate::sched::on_tick();
        // Шаг 22c: тик cpu0 проверяет, пора ли вернуть RXIM.
        // FIFO не пуст → будим владельца дренировать; пуст → размаскируем.
        if crate::config::current_cpu_id() == 0 {
            if let Some(t) = owner_of(UART_IRQ) { uart_rearm_check(t); }
            if let Some(t) = owner_of(RTC_IRQ) { rtc_rearm_check(t); }
        }
    } else if id >= SPI_FIRST {
        match owner_of(id) {
            Some(t) => {
                if id == UART_IRQ {
                    //  22c: маска RXIM до EOI — единственный писатель
                    // IMSC ядро. Размаску делает тик через uart_rearm_check.
                    uart_mask_rx();
                }
                if id == RTC_IRQ {
                    // Шаг 26: маска alarm до EOI — уровень снимает владелец
                    rtc_mask_alarm();
                    // Шаг Б: одна доставка на один alarm — структурно. Первая
                    // доставка (dispatch или тик) поднимает RTC_NOTIFIED; до
                    // размаски на тике повторы того же alarm подавляются молча —
                    // владелец уже уведомлён. Неудачная доставка (очередь полна)
                    // снимает флаг: повтор на следующем IRQ или тике.
                    if !RTC_NOTIFIED.swap(true, Ordering::AcqRel) {
                        let ok = crate::ipc::kernel_notify(t, id as u64);
                        RTC_NOTIFIED.store(ok, Ordering::Relaxed);
                        if !ok {
                            println!("[IRQ] очередь владельца полна, событие дропнуто ID={}", id);
                        }
                    }
                } else {
                    let delivered = crate::ipc::kernel_notify(t, id as u64);
                    if !delivered {
                        println!("[IRQ] очередь владельца полна, событие дропнуто ID={}", id);
                        if id == UART_IRQ { drain_uart_fifo(); }
                    }
                }
            }
            None => {
                println!("[IRQ] Неизвестное прерывание ID={}", id);
                if id == UART_IRQ {
                    // level-IRQ: FIFO не пуст → без маски лог затопит
                    uart_mask_rx();
                    drain_uart_fifo();
                }
                if id == RTC_IRQ {
                    // владельца нет: маскируем (долговечно) и гасим RIS.
                    // Один ICR не решает: MR<=DR переустанавливает RIS сразу
                    // после EOI — каждый IRQ снова попал бы в лог.
                    unsafe {
                        write32(RTC_MMIO + 0x010,
                                read32(RTC_MMIO + 0x010) & !1); // RTCIMSC = 0
                        write32(RTC_MMIO + 0x01C, 1);           // RTCICR: сброс RIS
                    }
                }
            }
        }
    } else {
        println!("[IRQ] Неизвестное прерывание ID={}", id);
    }

    unsafe { write32(GICC_BASE + 0x010, iar) };

    original_sp
}